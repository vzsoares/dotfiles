package main

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func fillDB(t *testing.T, dbp string, now time.Time) {
	t.Helper()
	db := openTest(t, dbp)
	if err := initSchema(db); err != nil {
		t.Fatal(err)
	}
	for i, c := range []call{
		{SessionID: "s1", AMSession: "am1"},
		{SessionID: "s3", AMSession: "am3"},
		{SessionID: "s4-old", AMSession: "am4"},
		{SessionID: "s5", AMSession: "gone"},
	} {
		c.ToolUseID, c.TS, c.Tool, c.Source = "toolu_"+string(rune('a'+i)), now.Add(-time.Hour), "Read", "hook"
		c.Cwd = "/nowhere/demo-worktrees/x"
		if _, err := db.Exec(hookInsertSQL, c.args()...); err != nil {
			t.Fatal(err)
		}
	}
	if err := upsertSession(db, sessionMeta{SessionID: "s1", Name: "keep-me", Role: "worker", Repo: "demo"}, now); err != nil {
		t.Fatal(err)
	}
}

type metaRow struct{ name, grp, role, repo string }

func metas(t *testing.T, dbp string) map[string]metaRow {
	t.Helper()
	q, err := openTest(t, dbp).Query(`SELECT session_id, name, grp, role, repo FROM tool_sessions`)
	if err != nil {
		t.Fatal(err)
	}
	defer q.Close()
	out := map[string]metaRow{}
	for q.Next() {
		var id string
		var m metaRow
		if err := q.Scan(&id, &m.name, &m.grp, &m.role, &m.repo); err != nil {
			t.Fatal(err)
		}
		out[id] = m
	}
	return out
}

const fillAM = `[
 {"id":"am1","name":"other","group":"g","directory":"/x","agent_session_id":"s1"},
 {"id":"am3","name":"spec-1200","group":"dotfiles","directory":"/nowhere/dotfiles","agent_session_id":"s3"},
 {"id":"am4","name":"chief","group":"home","directory":"/nowhere/home","agent_session_id":"s4-new"}
]`

func TestFillWritesMissingMetaOnly(t *testing.T) {
	_, dbp := env(t, fillAM)
	fillDB(t, dbp, time.Now())
	out, err := exec.Command(binPath, "fill").CombinedOutput()
	if err != nil {
		t.Fatalf("fill: %v\n%s", err, out)
	}
	if !strings.Contains(string(out), "filled 3 sessions") {
		t.Fatalf("output: %s", out)
	}
	got := metas(t, dbp)
	want := map[string]metaRow{
		"s1":     {"keep-me", "", "worker", "demo"},
		"s3":     {"spec-1200", "dotfiles", "spec-writer", "dotfiles"},
		"s4-old": {"chief", "home", "chief", "home"},
		"s5":     {"", "", "worker", "demo"},
	}
	for id, w := range want {
		if got[id] != w {
			t.Errorf("%s: got %+v, want %+v", id, got[id], w)
		}
	}
	out, err = exec.Command(binPath, "fill").CombinedOutput()
	if err != nil || !strings.Contains(string(out), "filled 0 sessions") {
		t.Fatalf("rerun: %v %s", err, out)
	}
}

func TestFillWithoutAgentManagerWritesNothing(t *testing.T) {
	_, dbp := env(t, fillAM)
	fillDB(t, dbp, time.Now())
	bin := t.TempDir()
	if err := os.WriteFile(filepath.Join(bin, "agent-manager"), []byte("#!/bin/sh\nexit 127\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	out, err := exec.Command(binPath, "fill").CombinedOutput()
	if err == nil {
		t.Fatalf("fill without agent-manager succeeded: %s", out)
	}
	if got := metas(t, dbp); len(got) != 1 {
		t.Fatalf("wrote meta without agent-manager: %+v", got)
	}
}
