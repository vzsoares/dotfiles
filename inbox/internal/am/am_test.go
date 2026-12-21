package am

import (
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"testing"
	"time"
)

// fakes puts testdata/fakes first on PATH and returns the $FAKE_AM dir.
func fakes(t *testing.T, sessions string) string {
	t.Helper()
	bin, err := filepath.Abs("../../testdata/fakes")
	if err != nil {
		t.Fatal(err)
	}
	data := t.TempDir()
	if err := os.MkdirAll(filepath.Join(data, "sends"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(data, "sessions.json"), []byte(sessions), 0o644); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	t.Setenv("FAKE_AM", data)
	return data
}

func touch(t *testing.T, path string) {
	t.Helper()
	if err := os.WriteFile(path, []byte("1"), 0o644); err != nil {
		t.Fatal(err)
	}
}

func sends(t *testing.T, data string) [][]string {
	t.Helper()
	entries, _ := os.ReadDir(filepath.Join(data, "sends"))
	var names []string
	for _, e := range entries {
		names = append(names, e.Name())
	}
	sort.Strings(names)
	var out [][]string
	for _, n := range names {
		raw, _ := os.ReadFile(filepath.Join(data, "sends", n))
		parts := strings.Split(string(raw), "\x00")
		out = append(out, parts[:len(parts)-1])
	}
	return out
}

const live = `[{"id": "s1", "name": "spec-s1", "status": "idle", "running": true}]`

func TestSendArgvAndMessageID(t *testing.T) {
	data := fakes(t, live)
	ok, mid, errText := Exec{}.Send("s1", "hello")
	if !ok || mid != "42" || errText != "" {
		t.Fatal(ok, mid, errText)
	}
	want := []string{"send", "s1", "hello", "--from", "zen-inbox", "--json"}
	if got := sends(t, data); len(got) != 1 || !slices.Equal(got[0], want) {
		t.Fatal(got)
	}
}

func TestGoneSessionFailsWithoutSending(t *testing.T) {
	data := fakes(t, `[{"id": "s1", "status": "dead", "running": false}]`)
	ok, _, errText := Exec{}.Send("s1", "hello")
	if ok || !strings.Contains(errText, "gone") || len(sends(t, data)) != 0 {
		t.Fatal(ok, errText)
	}
}

func TestSenderRefusedFallsBackWithoutFrom(t *testing.T) {
	data := fakes(t, live)
	touch(t, filepath.Join(data, "refuse_from"))
	if ok, _, errText := (Exec{}).Send("s1", "hello"); !ok {
		t.Fatal(errText)
	}
	got := sends(t, data)
	if len(got) != 2 || !slices.Contains(got[0], "--from") || slices.Contains(got[1], "--from") || got[0][2] != got[1][2] {
		t.Fatal(got)
	}
}

func TestOtherFailureKeepsFrom(t *testing.T) {
	data := fakes(t, live)
	touch(t, filepath.Join(data, "send_rc"))
	ok, _, errText := Exec{}.Send("s1", "hello")
	if ok || errText != "send refused" {
		t.Fatal(ok, errText)
	}
	if got := sends(t, data); len(got) != 1 || !slices.Contains(got[0], "--from") {
		t.Fatal(got)
	}
}

func TestSessionsUnavailableIsNil(t *testing.T) {
	data := fakes(t, live)
	if err := os.Remove(filepath.Join(data, "sessions.json")); err != nil {
		t.Fatal(err)
	}
	if s := (Exec{}).Sessions(); s != nil {
		t.Fatal(s)
	}
	if Status(nil) != "gone" || Status(Session{"running": true}) != "unknown" {
		t.Fatal("status")
	}
}

func TestOptionsAndSwitchArgv(t *testing.T) {
	data := fakes(t, live)
	options := `{"tools":[{"name":"claude","effort":["low","high"],"model":true,"yolo":true}],"profiles":["claude-alt"]}`
	if err := os.WriteFile(filepath.Join(data, "options.json"), []byte(options), 0o644); err != nil {
		t.Fatal(err)
	}
	got, errText := (Exec{}).Options()
	if errText != "" || len(got.Tools) != 1 || got.Tools[0].Name != "claude" || !slices.Equal(got.Profiles, []string{"claude-alt"}) {
		t.Fatal(got, errText)
	}
	ok, errText := (Exec{}).Switch("s1", "", "claude-alt")
	if !ok || errText != "" {
		t.Fatal(ok, errText)
	}
	entries, err := os.ReadDir(filepath.Join(data, "sends"))
	if err != nil {
		t.Fatal(err)
	}
	var gotArgv []string
	for _, entry := range entries {
		if strings.HasPrefix(entry.Name(), "switch.") {
			raw, err := os.ReadFile(filepath.Join(data, "sends", entry.Name()))
			if err != nil {
				t.Fatal(err)
			}
			gotArgv = strings.Split(strings.TrimSuffix(string(raw), "\x00"), "\x00")
		}
	}
	want := []string{"switch", "s1", "--env", "claude-alt", "--json"}
	if !slices.Equal(gotArgv, want) {
		t.Fatal(gotArgv)
	}
}

func TestPopupArgvTargetsClient(t *testing.T) {
	for _, socket := range []string{"/tmp/tmux-501/agentmgr", "/tmp/tmux-501/default"} {
		argv := PopupArgv("ab12", socket, "/dev/ttys003")
		want := []string{"tmux", "-S", socket, "display-popup", "-c", "/dev/ttys003",
			"-E", "-w", "90%", "-h", "90%", "env -u TMUX tmux -L agentmgr attach -t am_ab12"}
		if !slices.Equal(argv, want) {
			t.Fatal(argv)
		}
	}
	if PopupArgv("ab12", "", "c") != nil || PopupArgv("ab12", "/s", "") != nil {
		t.Fatal("no socket or no client should mean no popup")
	}
	if got := AttachCommand("a b"); got != "tmux -L agentmgr attach -t 'am_a b'" {
		t.Fatal(got)
	}
}

func TestPickClientSkipsControlClients(t *testing.T) {
	out := "client-1\t1\t900\n/dev/ttys001\t0\t100\n/dev/ttys002\t0\t300\n"
	if got := PickClient(out); got != "/dev/ttys002" {
		t.Fatal(got)
	}
	if got := PickClient("client-1\t1\t900\n"); got != "" {
		t.Fatalf("control-only server picked %q", got)
	}
	if PickClient("") != "" {
		t.Fatal("empty")
	}
}

func TestPopupRunsTmuxAndReportsErrors(t *testing.T) {
	data := fakes(t, live)
	e := Exec{TmuxEnv: "/tmp/sock,1,2"}
	if err := e.Popup("ab12"); err == nil || !strings.Contains(err.Error(), "no terminal client") {
		t.Fatalf("control-only server: %v", err)
	}
	if err := os.WriteFile(filepath.Join(data, "clients"), []byte("client-1\t1\t900\n/dev/ttys009\t0\t5\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := e.Popup("ab12"); err != nil {
		t.Fatal(err)
	}
	raw, _ := os.ReadFile(filepath.Join(data, "tmux.argv"))
	argv := strings.Split(string(raw), "\x00")
	if !slices.Equal(argv[:5], []string{"-S", "/tmp/sock", "display-popup", "-c", "/dev/ttys009"}) || !strings.HasSuffix(argv[len(argv)-2], "attach -t am_ab12") {
		t.Fatal(argv)
	}
	if err := (Exec{}).Popup("ab12"); err == nil {
		t.Fatal("popup without $TMUX")
	}
	touch(t, filepath.Join(data, "tmux_rc"))
	if err := e.Popup("ab12"); err == nil {
		t.Fatal("failed tmux reported success")
	}
}

func TestPopupFallsBackToDefaultServer(t *testing.T) {
	data := fakes(t, live)
	tmp := t.TempDir()
	t.Setenv("TMUX_TMPDIR", tmp)
	write := func(name, body string) {
		if err := os.WriteFile(filepath.Join(data, name), []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	write("clients.agentmgr", "client-1\t1\t900\n")
	write("clients.default", "/dev/ttys000\t0\t5\n")
	e := Exec{TmuxEnv: "/tmp/tmux-501/agentmgr,1,2"}
	if err := e.Popup("ab12"); err != nil {
		t.Fatal(err)
	}
	raw, _ := os.ReadFile(filepath.Join(data, "tmux.argv"))
	argv := strings.Split(string(raw), "\x00")
	want := []string{"-S", DefaultSocket(), "display-popup", "-c", "/dev/ttys000"}
	if !slices.Equal(argv[:5], want) || !strings.HasPrefix(want[1], tmp) {
		t.Fatal(argv)
	}
}

func TestDirName(t *testing.T) {
	for in, want := range map[string]string{"/x/dotfiles": "dotfiles", "/x/dotfiles/": "dotfiles", "": "", "/": "", "a/.": "a"} {
		if got := DirName(in); got != want {
			t.Errorf("%q → %q", in, got)
		}
	}
}

func TestCanPopupNeedsTmuxServer(t *testing.T) {
	if (Exec{}).CanPopup("ab12") == nil {
		t.Fatal("popup without a tmux server")
	}
}

func TestErroredRunningSessionIsLive(t *testing.T) {
	cases := []struct {
		name string
		s    Session
		live bool
	}{
		{"errored running", Session{"id": "s1", "status": "errored", "running": true}, true},
		{"errored not running", Session{"id": "s1", "status": "errored", "running": false}, false},
		{"dead", Session{"id": "s1", "status": "dead", "running": true}, false},
	}
	for _, c := range cases {
		if got := Live(c.s); got != c.live {
			t.Errorf("%s: Live = %v, want %v", c.name, got, c.live)
		}
	}
}

func TestTransient(t *testing.T) {
	for text, want := range map[string]bool{
		"too many messages to this session in the last minute": true,
		"agent-manager send timed out after 30s":               true,
		"agent-manager not found":                              true,
		"session s1 is gone (dead, archived or missing)":       false,
		"boom": false,
	} {
		if got := Transient(text); got != want {
			t.Errorf("%q: %v", text, got)
		}
	}
}

func switchArgs(t *testing.T, data string) []string {
	t.Helper()
	paths, err := filepath.Glob(filepath.Join(data, "sends", "switch.*"))
	if err != nil || len(paths) != 1 {
		t.Fatal(paths, err)
	}
	raw, err := os.ReadFile(paths[0])
	if err != nil {
		t.Fatal(err)
	}
	return strings.Split(strings.TrimSuffix(string(raw), "\x00"), "\x00")
}

func TestConfigureArgv(t *testing.T) {
	for _, tc := range []struct {
		set  Setting
		want []string
	}{
		{Setting{"yolo", "true"}, []string{"--yolo=true"}},
		{Setting{"yolo", "false"}, []string{"--yolo=false"}},
		{Setting{"model", "opus"}, []string{"--model", "opus"}},
		{Setting{"effort", "high"}, []string{"--effort", "high"}},
	} {
		data := fakes(t, live)
		reply := `{"id":"s1","tool":"codex","agent_session_id":"real","previous_agent_session_id":"c1"}`
		if err := os.WriteFile(filepath.Join(data, "switch.json"), []byte(reply), 0600); err != nil {
			t.Fatal(err)
		}
		resumed, msg := (Exec{}).Configure("s1", "c1", tc.set)
		if resumed != "real" {
			t.Fatal(msg)
		}
		want := append([]string{"switch", "s1", "--expect-conversation", "c1"}, tc.want...)
		want = append(want, "--json")
		if got := switchArgs(t, data); !slices.Equal(got, want) {
			t.Fatal(got)
		}
	}
}

func TestConfigureVerifiesReply(t *testing.T) {
	for _, tc := range []struct{ name, reply string }{
		{"unrelated conversation", `{"id":"s1","tool":"codex","agent_session_id":"other"}`},
		{"claude minted a new id", `{"id":"s1","tool":"claude","agent_session_id":"other","previous_agent_session_id":"c1"}`},
		{"other session", `{"id":"s2","tool":"claude","agent_session_id":"c1"}`},
		{"no conversation", `{"id":"s1","tool":"claude"}`},
		{"not json", `{}x`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			data := fakes(t, live)
			if err := os.WriteFile(filepath.Join(data, "switch.json"), []byte(tc.reply), 0600); err != nil {
				t.Fatal(err)
			}
			if resumed, msg := (Exec{}).Configure("s1", "c1", Setting{"yolo", "true"}); resumed != "" || msg == "" {
				t.Fatal(resumed, msg)
			}
		})
	}
	data := fakes(t, live)
	reply := `{"id":"s1","tool":"claude","agent_session_id":"c1"}`
	if err := os.WriteFile(filepath.Join(data, "switch.json"), []byte(reply), 0600); err != nil {
		t.Fatal(err)
	}
	if resumed, msg := (Exec{}).Configure("s1", "c1", Setting{"effort", "low"}); resumed != "c1" || msg != "" {
		t.Fatal(resumed, msg)
	}
}

func TestConfigureRefusedAndBusy(t *testing.T) {
	data := fakes(t, live)
	if err := os.WriteFile(filepath.Join(data, "switch_rc"), []byte("1"), 0600); err != nil {
		t.Fatal(err)
	}
	resumed, msg := (Exec{}).Configure("s1", "c1", Setting{"yolo", "true"})
	if resumed != "" || msg == "" || Busy(msg) {
		t.Fatal(resumed, msg)
	}
	if Busy("only the user can change YOLO: the session is busy-looking") || Busy("busy") {
		t.Fatal("only the daemon's busy refusal is retryable")
	}
	if err := os.WriteFile(filepath.Join(data, "switch_err"), []byte("agent-manager: session chief is busy: working; try again once it is idle"), 0600); err != nil {
		t.Fatal(err)
	}
	if _, msg := (Exec{}).Configure("s1", "c1", Setting{"model", "opus"}); !Busy(msg) {
		t.Fatal(msg)
	}
}

func TestConfigureTimeout(t *testing.T) {
	data := fakes(t, live)
	if err := os.WriteFile(filepath.Join(data, "switch_sleep"), []byte("5"), 0600); err != nil {
		t.Fatal(err)
	}
	old := SendTimeout
	SendTimeout = 100 * time.Millisecond
	t.Cleanup(func() { SendTimeout = old })
	if _, msg := (Exec{}).Configure("s1", "c1", Setting{"yolo", "true"}); msg != "agent-manager switch timed out" {
		t.Fatal(msg)
	}
}

func TestVerifyCockpit(t *testing.T) {
	data := fakes(t, live)
	for _, tc := range []struct {
		raw, reason string
		want        CockpitVerification
	}{
		{`{"verified":true}`, "", CockpitVerified},
		{`{"verified":false,"reason":"wrong pane"}`, "wrong pane", CockpitRefused},
		{`{"verified":false}`, "unverified cockpit terminal", CockpitRefused},
		{`{}`, "missing verified field", CockpitUnknown},
		{`{"verified":null}`, "missing verified field", CockpitUnknown},
		{`invalid`, "invalid user-terminal response", CockpitUnknown},
		{`{"verified":"false"}`, "invalid user-terminal response", CockpitUnknown},
	} {
		if err := os.WriteFile(filepath.Join(data, "user-terminal.json"), []byte(tc.raw), 0600); err != nil {
			t.Fatal(err)
		}
		if result, reason := VerifyCockpit(); result != tc.want || !strings.Contains(reason, tc.reason) {
			t.Fatal(result, reason)
		}
	}
	if err := os.Remove(filepath.Join(data, "user-terminal.json")); err != nil {
		t.Fatal(err)
	}
	if result, reason := VerifyCockpit(); result != CockpitUnknown || reason == "" {
		t.Fatal("nonzero exit", result, reason)
	}
	t.Setenv("PATH", t.TempDir())
	if result, reason := VerifyCockpit(); result != CockpitUnknown || reason == "" {
		t.Fatal("missing command", result, reason)
	}
	bin := t.TempDir()
	t.Setenv("PATH", bin)
	if err := os.WriteFile(filepath.Join(bin, "agent-manager"), []byte("#!/bin/sh\nexec /bin/sleep 5\n"), 0700); err != nil {
		t.Fatal(err)
	}
	old := SendTimeout
	SendTimeout = 10 * time.Millisecond
	t.Cleanup(func() { SendTimeout = old })
	if result, reason := VerifyCockpit(); result != CockpitUnknown || !strings.Contains(reason, "timeout") {
		t.Fatal("timeout", result, reason)
	}
}

func TestConfigureRefusesValueThatLooksLikeAFlag(t *testing.T) {
	data := fakes(t, live)
	if _, msg := (Exec{}).Configure("s1", "c1", Setting{"model", "--yolo=true"}); msg == "" {
		t.Fatal("flag-shaped value sent")
	}
	if paths, _ := filepath.Glob(filepath.Join(data, "sends", "switch.*")); len(paths) != 0 {
		t.Fatal(paths)
	}
}

func statusCalls(t *testing.T, data string) string {
	t.Helper()
	raw, err := os.ReadFile(filepath.Join(data, "status_calls"))
	if err != nil {
		t.Fatal(err)
	}
	return string(raw)
}

func TestMessageStatusAsksAsZenInbox(t *testing.T) {
	data := fakes(t, live)
	if got, errText := (Exec{}).MessageStatus("42"); got != "queued" || errText != "" {
		t.Fatal(got, errText)
	}
	if got, want := statusCalls(t, data), "message-status 42 --from zen-inbox --json\n"; got != want {
		t.Fatalf("%q", got)
	}
}

func TestMessageStatusInsideASessionDropsFrom(t *testing.T) {
	data := fakes(t, live)
	touch(t, filepath.Join(data, "refuse_from"))
	if got, errText := (Exec{}).MessageStatus("42"); got != "queued" || errText != "" {
		t.Fatal(got, errText)
	}
	want := "message-status 42 --from zen-inbox --json\nmessage-status 42 --json\n"
	if got := statusCalls(t, data); got != want {
		t.Fatalf("%q", got)
	}
}
