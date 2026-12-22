package main

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

type attRow struct {
	ID      int64  `json:"id"`
	Kind    string `json:"kind"`
	Name    string `json:"name"`
	Path    string `json:"path"`
	Bytes   int64  `json:"bytes"`
	Missing bool   `json:"missing"`
}

func (f *fake) attachments(env []string, id string) []attRow {
	f.t.Helper()
	r := f.zen(env, "attachments", id, "--json")
	var rows []attRow
	if r.code != 0 || json.Unmarshal([]byte(r.stdout), &rows) != nil {
		f.t.Fatalf("%+v", r)
	}
	return rows
}

func TestAttachCLI(t *testing.T) {
	f := newFake(t)
	f.chief()
	home := []string{"HOME=" + f.root}
	asS1 := append([]string{"AGENT_MANAGER_SESSION_ID=s1"}, home...)
	asC1 := append([]string{"AGENT_MANAGER_SESSION_ID=c1"}, home...)
	src := filepath.Join(f.root, "src")
	shots := filepath.Join(src, "shots")
	if err := os.MkdirAll(shots, 0o755); err != nil {
		t.Fatal(err)
	}
	for name, body := range map[string]string{"x-before.png": "B", "x-after.png": "AA", "readme.txt": "no"} {
		if err := os.WriteFile(filepath.Join(shots, name), []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	diagram := filepath.Join(src, "flow.mmd")
	if err := os.WriteFile(diagram, []byte("graph TD; A-->B"), 0o644); err != nil {
		t.Fatal(err)
	}

	if r := f.zen(asS1, "ask", "77", "-q", "Q?", "-o", "a", "-o", "b", "--attach", shots, "--attach", diagram); r.code != 0 || r.stdout != "77.1\n" {
		t.Fatalf("%+v", r)
	}
	rows := f.attachments(home, "77.1")
	if len(rows) != 3 || rows[0].Name != "x-after.png" || rows[1].Name != "x-before.png" || rows[2].Kind != "diagram" || rows[0].Bytes != 2 || rows[0].Missing {
		t.Fatalf("%+v", rows)
	}
	if !strings.HasPrefix(rows[0].Path, filepath.Join(f.root, ".cache", "zen", "attach", "d77.1")) {
		t.Fatal(rows[0].Path)
	}

	if r := f.zen(asC1, "note", "77", "--title", "done", "--attach", diagram); r.code != 0 || r.stdout != "n1\n" {
		t.Fatalf("%+v", r)
	}
	if r := f.zen(asC1, "attach", "n1", filepath.Join(shots, "x-before.png")); r.code != 0 || !strings.Contains(r.stdout, "x-before.png") {
		t.Fatalf("%+v", r)
	}
	if rows := f.attachments(home, "n1"); len(rows) != 2 {
		t.Fatalf("%+v", rows)
	}
	if r := f.zen(asS1, "amend", "77.1", "--attach", diagram); r.code != 0 {
		t.Fatalf("%+v", r)
	}
	if rows := f.attachments(home, "77.1"); len(rows) != 4 || rows[3].Name != "flow-2.mmd" {
		t.Fatalf("%+v", rows)
	}

	if err := os.Remove(rows[0].Path); err != nil {
		t.Fatal(err)
	}
	if r := f.zen(home, "attachments", "77.1"); r.code != 0 || !strings.Contains(r.stdout, "missing: x-after.png") {
		t.Fatalf("%+v", r)
	}
	if got := f.attachments(home, "77.1"); !got[0].Missing || got[1].Missing {
		t.Fatalf("%+v", got)
	}

	if r := f.zen(asC1, "note", "--title", "plain"); r.stdout != "n2\n" {
		t.Fatalf("%+v", r)
	}
	if r := f.zen(home, "attachments", "n2", "--json"); r.code != 0 || r.stdout != "[]\n" {
		t.Fatalf("empty list is []: %+v", r)
	}
}

func TestAttachCLIRefusals(t *testing.T) {
	f := newFake(t)
	home := []string{"HOME=" + f.root}
	s1 := append([]string{"AGENT_MANAGER_SESSION_ID=s1"}, home...)
	bad := filepath.Join(f.root, "x.txt")
	if err := os.WriteFile(bad, []byte("t"), 0o644); err != nil {
		t.Fatal(err)
	}
	for _, args := range [][]string{
		{"ask", "77", "-q", "Q?", "--attach", bad},
		{"ask", "77", "-q", "Q?", "--attach", filepath.Join(f.root, "gone.png")},
		{"attachments", "9.9"},
		{"attachments", "n40"},
		{"attach", "9.9", bad},
		{"attach", "77.1", bad, "--force"},
	} {
		if r := f.zen(s1, args...); r.code != 2 || r.stderr == "" || r.stdout != "" {
			t.Errorf("%v: %+v", args, r)
		}
	}
	if got := f.sqlite("SELECT COUNT(*) FROM decisions"); strings.TrimSpace(got) != "0" {
		t.Fatalf("a refused ask left %s rows", got)
	}
	if _, err := os.Stat(filepath.Join(f.root, ".cache", "zen", "attach")); !os.IsNotExist(err) {
		t.Fatal("files left")
	}
}
