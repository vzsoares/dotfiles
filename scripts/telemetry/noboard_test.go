package main

import (
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const day = 24 * time.Hour

func TestReportMakesNoBoardCall(t *testing.T) {
	db := fixture(t, reportCalls)
	if _, err := db.Exec(`INSERT INTO telemetry_meta (key, value) VALUES ('sink_task', '900')`); err != nil {
		t.Fatal(err)
	}
	var requests []string
	board := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		requests = append(requests, r.Method+" "+r.URL.Path)
	}))
	defer board.Close()
	t.Setenv("ZEN_NOTION_API", board.URL)
	bin := t.TempDir()
	calls := filepath.Join(bin, "calls")
	stub := "#!/bin/sh\necho \"$@\" >>'" + calls + "'\n"
	if err := os.WriteFile(filepath.Join(bin, "zen-board"), []byte(stub), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))

	var out strings.Builder
	if code := run([]string{"report"}, nil, &out, io.Discard, now); code != 0 {
		t.Fatalf("report: exit %d", code)
	}
	if !strings.Contains(out.String(), "## Time-sink candidates") || !strings.Contains(out.String(), "bash:bun") {
		t.Fatalf("no sink list:\n%s", out.String())
	}
	if strings.Contains(out.String(), "checklist") {
		t.Fatalf("still tells a reader to edit the board:\n%s", out.String())
	}
	if _, err := os.Stat(calls); !os.IsNotExist(err) || len(requests) != 0 {
		t.Fatalf("board called: %v %v", err, requests)
	}
	var task string
	if err := db.QueryRow(`SELECT value FROM telemetry_meta WHERE key = 'sink_task'`).Scan(&task); err != nil || task != "900" {
		t.Fatalf("sink_task row %q %v", task, err)
	}
}
