package main

import (
	"reflect"
	"strings"
	"testing"
)

func TestCommandExes(t *testing.T) {
	cases := []struct {
		cmd  string
		main string
		all  []string
	}{
		{"cd x && git status", "git", []string{"git"}},
		{"FOO=1 bun test", "bun", []string{"bun"}},
		{"sudo -E pacman -S go", "pacman", []string{"pacman"}},
		{"timeout 5 curl -s https://example.com", "curl", []string{"curl"}},
		{"/usr/bin/env python3 x.py", "python3", []string{"python3"}},
		{"./link-bin --check", "link-bin", []string{"link-bin"}},
		{"a | b; c", "a", []string{"a", "b", "c"}},
		{"nice -n 10 make build 2>&1 | tee log", "make", []string{"make", "tee"}},
		{"sudo -u root env A=1 B=2 ls", "ls", []string{"ls"}},
		{"echo 'a | b' && grep \"x;y\" f", "echo", []string{"echo", "grep"}},
		{"cat <<'EOF' > f\nnot a command | nor this\nEOF\ngo test ./...", "cat", []string{"cat", "go"}},
		{"ls > /dev/null 2>&1 && uv run x.py", "ls", []string{"ls", "uv"}},
		{"(cd sub && just) || exit 1", "just", []string{"just", "exit"}},
		{"git log --oneline # | not this", "git", []string{"git"}},
		{"export A=1 B=2 && make test", "make", []string{"make"}},
		{"sudo -n apt update", "apt", []string{"apt"}},
		{"time -p make build", "make", []string{"make"}},
		{"timeout -s KILL 5 make", "make", []string{"make"}},
		{"rtk git status", "git", []string{"git"}},
		{"cd x && rtk git diff", "git", []string{"git"}},
		{"rtk cargo test | tail", "cargo", []string{"cargo", "tail"}},
		{"rtk -v git log", "git", []string{"git"}},
		{"sudo rtk /usr/bin/git status", "git", []string{"git"}},
		{"rtk read f.go | head", "rtk", []string{"rtk", "head"}},
		{"rtk recall x && rtk bypass ls", "rtk", []string{"rtk", "rtk"}},
		{"rtk", "rtk", []string{"rtk"}},
		{"rtk sudo apt update", "apt", []string{"apt"}},
		{"rtk FOO=1 make", "make", []string{"make"}},
		{"", "", nil},
	}
	for _, c := range cases {
		main, all := commandExes(c.cmd)
		if main != c.main || !reflect.DeepEqual(all, c.all) {
			t.Errorf("%q: got %q %q, want %q %q", c.cmd, main, all, c.main, c.all)
		}
	}
}

func TestGroupKeySubcommand(t *testing.T) {
	sub := []string{"agent-manager"}
	if k := groupKey("Bash", "agent-manager", "agent-manager", "agent-manager wait abc --timeout 5m", nil, sub); k != "bash:agent-manager wait" {
		t.Fatal(k)
	}
	if k := groupKey("Bash", "git", "git", "git status", nil, sub); k != "bash:git" {
		t.Fatal(k)
	}
	if k := groupKey("Read", "", "", "/x", nil, sub); k != "Read" {
		t.Fatal(k)
	}
}

func TestGroupKeyRtk(t *testing.T) {
	primary := []string{"just", "git", "go"}
	sub := []string{"agent-manager", "rtk"}
	for _, c := range []struct{ input, want string }{
		{"rtk git status", "bash:git"},
		{"cd x && rtk git diff", "bash:git"},
		{"rtk cargo test | tail", "bash:cargo"},
		{"rtk read f.go", "bash:rtk read"},
		{"rtk -v recall foo | head", "bash:rtk recall"},
		{"rtk bypass ls", "bash:rtk bypass"},
		{"rtk read f && git status", "bash:git"},
		{"rtk go test ./...", "bash:go"},
	} {
		main, all := commandExes(c.input)
		if k := groupKey("Bash", main, strings.Join(all, " "), c.input, primary, sub); k != c.want {
			t.Errorf("%q: got %q want %q", c.input, k, c.want)
		}
	}
}

func TestGroupKeyPrimary(t *testing.T) {
	primary := []string{"just", "zen-lock", "agent-manager", "sleep", "python3"}
	sub := []string{"agent-manager"}
	for _, c := range []struct{ exe, exes, input, want string }{
		{"python3", "python3 zen-lock tail", "python3 x; zen-lock tail", "bash:zen-lock"},
		{"python3", "python3", "python3 x", "bash:python3"},
		{"cd", "cd foo", "cd foo", "bash:cd"},
		{"python3", "python3 agent-manager", "python3 x; agent-manager wait x", "bash:agent-manager wait"},
		{"sleep", "sleep just", "sleep 1; just check", "bash:just"},
		{"python3", "python3 /usr/bin/zen-lock", "python3 x", "bash:zen-lock"},
		{"python3", "python3 /usr/bin/agent-manager", "python3 x; /usr/bin/agent-manager wait x", "bash:agent-manager wait"},
	} {
		if k := groupKey("Bash", c.exe, c.exes, c.input, primary, sub); k != c.want {
			t.Errorf("%q: got %q want %q", c.exes, k, c.want)
		}
	}
	if k := groupKey("Bash", "python3", "python3 zen-lock", "x", nil, sub); k != "bash:python3" {
		t.Fatalf("no primary list: %s", k)
	}
	if k := groupKey("Read", "", "", "/x", primary, sub); k != "Read" {
		t.Fatal(k)
	}
}

func TestGroupKeyChainedCargo(t *testing.T) {
	jobs, err := loadJobs()
	if err != nil {
		t.Fatal(err)
	}
	cmd := "python3 - <<'EOF'\nEOF\ncargo test"
	main, all := commandExes(cmd)
	if k := groupKey("Bash", main, strings.Join(all, " "), cmd, jobs.Primary, jobs.Subcommands); k != "bash:cargo" {
		t.Fatalf("%q from %v", k, all)
	}
}

// Synthetic secrets only, assembled from parts so no source line matches a
// real token format.
var (
	awsKey    = "AK" + "IA" + "ABCDEFGHIJKLMNOP"
	ghToken   = "gh" + "p_" + "abcdefghijklmnopqrstuvwxyz0123"
	ghPAT     = "github" + "_pat_" + "11ABCDEFG0123456789_abcdefghijklmnop"
	antKey    = "sk" + "-ant-" + "api03-abcdefghijklmnop-qrstuv"
	oaiKey    = "sk" + "-proj" + "0123456789abcdefXYZ"
	slackTok  = "xo" + "xb-" + "123456789012-abcdefghij"
	jwtToken  = "ey" + "JhbGciOiJIUzI1NiJ9." + "eyJzdWIiOiIxIn0." + "c2lnbmF0dXJl" + "LXZhbHVl"
	dbPass    = "hunter" + "2pass"
	stripeKey = "rk" + "_live_" + "abc123"
)

var secrets = []struct{ in, secret string }{
	{"aws s3 ls --profile x " + awsKey, awsKey},
	{"git clone https://" + ghToken + "@github.com/x/y", ghToken},
	{"echo " + ghPAT, ghPAT},
	{"curl -d key=" + antKey + " x", antKey},
	{"openai --api " + oaiKey, oaiKey},
	{"slack post " + slackTok, slackTok},
	{"curl -H 'X: y' --oauth Bearer abc.def-ghi_jkl123 x", "abc.def-ghi_jkl123"},
	{"jwt " + jwtToken, jwtToken},
	{"psql postgres://admin:" + dbPass + "@db.local:5432/app", dbPass},
	{"GITHUB_TOKEN=plaintoken123 gh pr list", "plaintoken123"}, // gitleaks:allow
	{"export MY_SECRET='s3cr3t value'", "s3cr3t value"},
	{"DB_PASSWORD=\"pw-123-xyz\" ./run", "pw-123-xyz"},
	{"STRIPE_KEY=" + stripeKey + " node app", stripeKey},
	{"mysql --password hunter3pw -u x", "hunter3pw"},
	{"tool --password=hunter4pw", "hunter4pw"},
	{`curl -H "Authorization: Basic dXNlcjpwYXNz" https://x`, "dXNlcjpwYXNz"}, // gitleaks:allow
	{"curl -u bob:bobspassword https://x", "bobspassword"},                    // gitleaks:allow
	{"curl -H 'X-Api-Key: hdrkey123' https://x", "hdrkey123"},                 // gitleaks:allow
	{`curl -d '{"token": "jsontok123"}' https://x`, "jsontok123"},             // gitleaks:allow
}

func TestRedact(t *testing.T) {
	for _, s := range secrets {
		got := redact(s.in)
		if strings.Contains(got, s.secret) {
			t.Errorf("%q: secret survived in %q", s.in, got)
		}
		if !strings.Contains(got, redacted) {
			t.Errorf("%q: no redaction marker in %q", s.in, got)
		}
	}
	benign := []string{
		"git status --short",
		"cd /tmp/demo && go test ./...",
		"grep -rn 'func main' scripts/",
		"curl -s https://example.com/api?page=2",
		"ls -la ~/.ssh",
		"docker run --rm -e MODE=dev image",
		"rg --sort path pattern",
	}
	for _, b := range benign {
		if got := redact(b); got != b {
			t.Errorf("benign %q changed to %q", b, got)
		}
	}
}

// Every stored column, for every tool, never holds a secret.
func TestRedactAllColumns(t *testing.T) {
	_, dbp := env(t, "")
	for i, s := range secrets {
		id := "toolu_s" + string(rune('a'+i))
		hook(t, payload(t, map[string]any{
			"tool_use_id":     id + "1",
			"tool_input":      map[string]any{"command": s.in},
			"hook_event_name": "PostToolUseFailure",
			"error":           "Exit code 1\n" + s.in,
		}))
		hook(t, payload(t, map[string]any{"tool_use_id": id + "2", "tool_name": "WebSearch",
			"tool_input": map[string]any{"query": s.in}}))
		hook(t, payload(t, map[string]any{"tool_use_id": id + "3", "tool_name": "mcp__x__y",
			"tool_input": map[string]any{"q": s.in}}))
		hook(t, payload(t, map[string]any{"tool_use_id": id + "4", "tool_name": "Agent",
			"tool_input": map[string]any{"subagent_type": "Explore", "description": s.in}}))
		hook(t, payload(t, map[string]any{"tool_use_id": id + "5", "tool_name": "WebFetch",
			"tool_input": map[string]any{"url": "https://u:" + s.secret + "@example.com/p"}}))
	}
	db := openTest(t, dbp)
	if n := count(t, db, ""); n != 5*len(secrets) {
		t.Fatalf("rows %d", n)
	}
	text := allText(t, db)
	for _, s := range secrets {
		if strings.Contains(text, s.secret) {
			t.Errorf("secret %q stored", s.secret)
		}
	}
}
