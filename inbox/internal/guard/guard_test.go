package guard

import (
	"errors"
	"fmt"
	"os"
	"strings"
	"testing"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
)

// proc's args is the command line; comm, when empty, is its first field.
type proc struct {
	ppid int
	args string
	comm string
}

// tree is tmux → -zsh → zen-inbox's parent chain, extended per test.
func tree(extra map[int]proc) Parent {
	procs := map[int]proc{40: {30, "-zsh", ""}, 30: {20, "/opt/homebrew/bin/tmux", ""}, 20: {1, "launchd", ""}}
	for k, v := range extra {
		procs[k] = v
	}
	return func(pid int) (int, string, string, error) {
		p, ok := procs[pid]
		if !ok {
			return 0, "", "", fmt.Errorf("no pid %d", pid)
		}
		comm := p.comm
		if comm == "" {
			comm, _, _ = strings.Cut(p.args, " ")
		}
		return p.ppid, comm, p.args, nil
	}
}

func env(kv map[string]string) func(string) string {
	return func(k string) string { return kv[k] }
}

func TestCleanChainPasses(t *testing.T) {
	if ok, reason := Check(env(nil), tree(nil), 40); !ok || reason != "" {
		t.Fatalf("%v %q", ok, reason)
	}
}

func TestEnvVarRefuses(t *testing.T) {
	for _, v := range EnvVars {
		ok, reason := Check(env(map[string]string{v: "1"}), tree(nil), 40)
		if ok || reason != v+" is set" {
			t.Fatalf("%s: %v %q", v, ok, reason)
		}
	}
}

func TestAgentAncestor(t *testing.T) {
	cases := []struct {
		name  string
		args  string
		agent string // empty: the chain must pass
	}{
		{"plain claude", "claude", "claude"},
		{"claude with flags", "claude --resume", "claude"},
		{"codex path", "/usr/local/bin/codex", "codex"},
		{"native versioned", "/Users/x/.local/share/claude/versions/2.1.50", "claude"},
		{"native versioned with args", "/Users/x/.local/share/claude/versions/2.1.50 --foo", "claude"},
		{"node-run", "node /opt/homebrew/lib/node_modules/@anthropic-ai/claude-code/cli.js", "claude-code"},
		{"node-run after flag", "/usr/bin/node --no-warnings /usr/lib/node_modules/@anthropic-ai/claude-code/cli.js", "claude-code"},
		{"node with flag value", "node --require ./preload.js /usr/lib/node_modules/@anthropic-ai/claude-code/cli.js", "claude-code"},
		{"bun run", "bun run /x/node_modules/@anthropic-ai/claude-code/cli.js", "claude-code"},
		{"login shell", "-zsh", ""},
		{"tmux", "tmux", ""},
		{"coincidental name", "/usr/bin/claude-notes-viewer", ""},
		{"agent name as file argument", "vim claude.txt", ""},
		{"claude-code shim", "/opt/x/claude-code --resume", "claude-code"},
		{"dir named claude-tools", "/home/x/code/claude-tools/bin/zen-inbox", ""},
		{"dir named claude", "/home/x/code/claude/tools/zen-inbox watch", ""},
		{"dir named codex under node", "node /home/x/codex/server.js", ""},
		{"openai npm codex", "node /usr/lib/node_modules/@openai/codex/bin/codex.js", "codex"},
		{"agent dir as plain argument", "vim /home/x/claude/notes.md", ""},
		{"node running unrelated script", "node /srv/app/server.js", ""},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			parent := tree(map[int]proc{40: {35, "-zsh", ""}, 35: {30, c.args, ""}})
			ok, reason := Check(env(nil), parent, 40)
			if c.agent == "" {
				if !ok || reason != "" {
					t.Fatalf("%v %q", ok, reason)
				}
				return
			}
			if want := fmt.Sprintf("inside %s (pid 35)", c.agent); ok || reason != want {
				t.Fatalf("%v %q, want %q", ok, reason, want)
			}
		})
	}
}

func TestExecutablePathWithSpaces(t *testing.T) {
	cases := []struct {
		name, comm, args, agent string
	}{
		{"native cli", "/some directory/codex", "/some directory/codex --resume", "codex"},
		{"app dir", "/Users/x/My Apps/claude", "/Users/x/My Apps/claude --yolo", "claude"},
		{"versioned", "/a b/claude/versions/2.0.1", "/a b/claude/versions/2.0.1 -p x", "claude"},
		{"linux bare comm", "codex", "/some directory/codex --resume", "codex"},
		{"linux version comm", "2.0.1", "/a b/claude/versions/2.0.1 -p", "claude"},
		{"login prefix", "-/some directory/codex", "-/some directory/codex", "codex"},
		{"runtime npm", "/my dir/node", "/my dir/node /x/@openai/codex/bin/codex.js", "codex"},
		{"linux runtime", "node", "/my dir/node /x/@anthropic-ai/claude-code/cli.js", "claude-code"},
		{"editor in spaced dir", "/some directory/vim", "/some directory/vim notes.txt", ""},
		{"agent-named dir", "/claude dir/tools/run", "/claude dir/tools/run claude.txt", ""},
		{"runtime unrelated args", "/my dir/node", "/my dir/node server.js claude.txt", ""},
		{"linux runtime unrelated", "node", "/my dir/node server.js", ""},
		{"agent-prefixed name", "/some directory/codex-notes/x", "/some directory/codex-notes/x", ""},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			parent := tree(map[int]proc{40: {35, "-zsh", ""}, 35: {30, c.args, c.comm}})
			ok, reason := Check(env(nil), parent, 40)
			if c.agent == "" {
				if !ok || reason != "" {
					t.Fatalf("%v %q", ok, reason)
				}
				return
			}
			if want := fmt.Sprintf("inside %s (pid 35)", c.agent); ok || reason != want {
				t.Fatalf("%v %q, want %q", ok, reason, want)
			}
		})
	}
}

func TestAgentPIDRefuses(t *testing.T) {
	ok, reason := Check(env(map[string]string{"AGENT_MANAGER_AGENT_PID": "30"}), tree(nil), 40)
	if ok || reason == "" {
		t.Fatalf("%v %q", ok, reason)
	}
}

func TestLookupErrorRefuses(t *testing.T) {
	broken := func(int) (int, string, string, error) { return 0, "", "", errors.New("ps: exit 1") }
	if ok, reason := Check(env(nil), broken, 40); ok || !strings.Contains(reason, "unreadable") {
		t.Fatalf("%v %q", ok, reason)
	}
	if ok, _ := Check(env(nil), tree(map[int]proc{20: {7, "launchd", ""}}), 40); ok {
		t.Fatal("a missing ancestor passed")
	}
}

func TestCycleRefuses(t *testing.T) {
	loop := tree(map[int]proc{20: {40, "launchd", ""}})
	if ok, reason := Check(env(nil), loop, 40); ok || !strings.Contains(reason, "deeper") {
		t.Fatalf("%v %q", ok, reason)
	}
}

func TestPSReadsThisProcess(t *testing.T) {
	ppid, comm, args, err := ps(os.Getpid())
	if err != nil || ppid != os.Getppid() || comm == "" || args == "" {
		t.Fatalf("%d %q %q %v", ppid, comm, args, err)
	}
}

func TestSSHConnectionAloneDoesNotRefuse(t *testing.T) {
	e := env(map[string]string{"SSH_CONNECTION": "1.2.3.4 5 6.7.8.9 22"})
	if ok, reason := Check(e, tree(nil), 40); !ok || reason != "" {
		t.Fatalf("%v %q", ok, reason)
	}
}

func TestYoloCockpit(t *testing.T) {
	for _, tc := range []struct {
		name, extra string
		parent      Parent
		verified    bool
		reason      string
	}{
		{"cockpit", "", tree(nil), true, ""},
		{"refused", "", tree(nil), false, "wrong pane"},
		{"agent pid", "AGENT_MANAGER_AGENT_PID", tree(nil), true, "AGENT_MANAGER_AGENT_PID is set"},
		{"claude env", "CLAUDECODE", tree(nil), true, "CLAUDECODE is set"},
		{"ancestor", "", tree(map[int]proc{40: {30, "codex", ""}}), true, "inside codex (pid 40)"},
		{"unreadable", "", func(int) (int, string, string, error) { return 0, "", "", errors.New("bad tree") }, true, "process tree unreadable at pid 40: bad tree"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			vars := env(map[string]string{"AGENT_MANAGER_SESSION_ID": "cockpit", tc.extra: "1"})
			ok, reason := yoloCockpit(vars, tc.parent, 40, func() (am.CockpitVerification, string) {
				if !tc.verified {
					return am.CockpitRefused, "wrong pane"
				}
				return am.CockpitVerified, ""
			})
			want := am.CockpitRefused
			if tc.reason == "" {
				want = am.CockpitVerified
			}
			if ok != want || reason != tc.reason {
				t.Fatal(ok, reason)
			}
			if user, _ := Check(vars, tc.parent, 40); user {
				t.Fatal("normal guard opened")
			}
		})
	}
}

func TestYoloCockpitNeedsSessionMarker(t *testing.T) {
	called := false
	ok, reason := yoloCockpit(env(nil), tree(nil), 40, func() (am.CockpitVerification, string) { called = true; return am.CockpitVerified, "" })
	if ok != am.CockpitRefused || reason != "missing cockpit session ID" || called {
		t.Fatal(ok, reason, called)
	}
}

func TestYoloCockpitUnknown(t *testing.T) {
	vars := env(map[string]string{"AGENT_MANAGER_SESSION_ID": "cockpit"})
	got, reason := yoloCockpit(vars, tree(nil), 40, func() (am.CockpitVerification, string) {
		return am.CockpitUnknown, "timeout"
	})
	if got != am.CockpitUnknown || reason != "timeout" {
		t.Fatal(got, reason)
	}
}
