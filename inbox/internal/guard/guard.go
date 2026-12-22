// Package guard decides whether the panel runs outside every agent session,
// the only place a prod-action ask may be answered.
package guard

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strconv"
	"strings"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
)

// EnvVars mark a process started by agent-manager or Claude Code.
var EnvVars = []string{"AGENT_MANAGER_SESSION_ID", "AGENT_MANAGER_AGENT_PID", "CLAUDECODE"}

// Binaries are the executable names of an agent CLI.
var Binaries = []string{"claude", "claude-code", "codex"}

// runtimes execute a script whose path names the agent.
var runtimes = []string{"node", "bun", "deno"}

// maxDepth stops a walk that never reaches pid 1.
const maxDepth = 256

// Parent returns pid's parent pid, executable (ps comm) and full command line.
type Parent func(pid int) (ppid int, comm, args string, err error)

// Check refuses when an agent env var is set or an ancestor of pid is an
// agent; it fails closed, so an unreadable process tree refuses too.
func Check(getenv func(string) string, parent Parent, pid int) (ok bool, reason string) {
	for _, v := range EnvVars {
		if getenv(v) != "" {
			return false, v + " is set"
		}
	}
	return walk(parent, pid)
}

func walk(parent Parent, pid int) (bool, string) {
	for range maxDepth {
		if pid <= 1 {
			return true, ""
		}
		ppid, comm, args, err := parent(pid)
		if err != nil {
			return false, fmt.Sprintf("process tree unreadable at pid %d: %v", pid, err)
		}
		if a := agentIn(comm, args); a != "" {
			return false, fmt.Sprintf("inside %s (pid %d)", a, pid)
		}
		pid = ppid
	}
	return false, "process tree deeper than " + strconv.Itoa(maxDepth)
}

// agentIn returns the agent named by a process's executable (comm, which may
// contain spaces) or first argument, or by any argument of a runtime
// (node --require x cli.js, bun run cli.js).
func agentIn(comm, args string) string {
	comm = strings.TrimPrefix(strings.TrimSpace(comm), "-")
	first, rest := splitExe(comm, args)
	first = strings.TrimPrefix(first, "-")
	for _, e := range []string{comm, first} {
		if e == "" {
			continue
		}
		if a := agentSegment(e); a != "" {
			return a
		}
	}
	if !slices.Contains(runtimes, filepath.Base(comm)) && !slices.Contains(runtimes, filepath.Base(first)) {
		return ""
	}
	for _, f := range strings.Fields(rest) {
		if a := agentSegment(f); a != "" {
			return a
		}
	}
	return ""
}

// splitExe splits a command line into its executable and the arguments after
// it. ps prints comm as the path (macOS) or the bare name (Linux), so a path
// with spaces is found by comm itself or by "/<comm>".
func splitExe(comm, args string) (exe, rest string) {
	args = strings.TrimSpace(args)
	fallback := func() (string, string) {
		first, rest, _ := strings.Cut(args, " ")
		return first, rest
	}
	if comm == "" {
		return fallback()
	}
	bare := strings.TrimPrefix(args, "-")
	if r, ok := strings.CutPrefix(bare, comm); ok && (r == "" || r[0] == ' ' || r[0] == '\t') {
		return bare[:len(comm)], r
	}
	needle := "/" + comm
	for from := 0; ; {
		i := strings.Index(args[from:], needle)
		if i < 0 {
			break
		}
		end := from + i + len(needle)
		if end == len(args) || args[end] == ' ' || args[end] == '\t' {
			return args[:end], args[end:]
		}
		from = end
	}
	return fallback()
}

// agentSegment names the agent a path points at: an executable called
// claude or codex, the native install (claude/versions/<ver>) or an npm
// package (@anthropic-ai/claude-code, @openai/codex). A directory that merely
// contains the name (~/code/claude/tools/x) does not match.
func agentSegment(path string) string {
	segs := strings.Split(path, "/")
	if base := segs[len(segs)-1]; slices.Contains(Binaries, base) {
		return base
	}
	for i := 0; i+1 < len(segs); i++ {
		switch {
		case segs[i] == "claude" && segs[i+1] == "versions":
			return "claude"
		case segs[i] == "@anthropic-ai" && segs[i+1] == "claude-code":
			return "claude-code"
		case segs[i] == "@openai" && segs[i+1] == "codex":
			return "codex"
		}
	}
	return ""
}

// Current checks this process's env and ancestors with ps.
func Current() (bool, string) {
	return Check(os.Getenv, ps, os.Getppid())
}

// psField runs ps for one field list with flags shared by macOS and Linux.
func psField(pid int, fields string) (string, error) {
	out, err := exec.Command("ps", "-o", fields, "-p", strconv.Itoa(pid)).Output()
	if err != nil {
		return "", err
	}
	return strings.TrimSpace(string(out)), nil
}

// ps reads one process; comm and args come from separate calls so spaces in
// the executable path survive.
func ps(pid int) (int, string, string, error) {
	head, err := psField(pid, "ppid=,comm=")
	if err != nil {
		return 0, "", "", err
	}
	ppidText, comm, _ := strings.Cut(head, " ")
	ppid, err := strconv.Atoi(ppidText)
	if err != nil {
		return 0, "", "", fmt.Errorf("ps output %q: %w", head, err)
	}
	args, err := psField(pid, "args=")
	if err != nil {
		return 0, "", "", err
	}
	return ppid, strings.TrimSpace(comm), args, nil
}

// YoloCockpit only exempts a verified cockpit's session marker.
func YoloCockpit(verify func() (am.CockpitVerification, string)) (am.CockpitVerification, string) {
	return yoloCockpit(os.Getenv, ps, os.Getppid(), verify)
}

func yoloCockpit(getenv func(string) string, parent Parent, pid int, verify func() (am.CockpitVerification, string)) (am.CockpitVerification, string) {
	const marker = "AGENT_MANAGER_SESSION_ID"
	if getenv(marker) == "" {
		return am.CockpitRefused, "missing cockpit session ID"
	}
	ok, reason := Check(func(k string) string {
		if k == marker {
			return ""
		}
		return getenv(k)
	}, parent, pid)
	if !ok {
		return am.CockpitRefused, reason
	}
	return verify()
}
