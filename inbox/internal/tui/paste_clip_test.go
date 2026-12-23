package tui

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"

	tea "github.com/charmbracelet/bubbletea"
)

// stubBin puts executable scripts first on PATH.
func stubBin(t *testing.T, scripts map[string]string) {
	t.Helper()
	dir := t.TempDir()
	for name, body := range scripts {
		if err := os.WriteFile(filepath.Join(dir, name), []byte("#!/bin/sh\n"+body+"\n"), 0o755); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("PATH", dir+":/usr/bin:/bin")
}

func TestReadMacUsesOsascriptAnswer(t *testing.T) {
	cases := []struct {
		name, out string
		want      clipData
	}{
		{"files", `{"files":["/a/b.png","/c d.txt"]}`, clipData{files: []string{"/a/b.png", "/c d.txt"}}},
		{"text", `{"text":"hi"}`, clipData{text: "hi"}},
		{"none", `{"text":""}`, clipData{}},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			stubBin(t, map[string]string{"osascript": "echo '" + c.out + "'"})
			got, err := readMac(context.Background(), t.TempDir())
			if err != nil || got.text != c.want.text || strings.Join(got.files, "|") != strings.Join(c.want.files, "|") {
				t.Fatalf("%+v %v", got, err)
			}
		})
	}
	t.Run("image", func(t *testing.T) {
		stubBin(t, map[string]string{"osascript": `echo '{"image":true}'`})
		dir := t.TempDir()
		got, err := readMac(context.Background(), dir)
		if err != nil || got.image != filepath.Join(dir, "clip.png") {
			t.Fatalf("%+v %v", got, err)
		}
	})
	t.Run("exit", func(t *testing.T) {
		stubBin(t, map[string]string{"osascript": "echo 'no window server' >&2; exit 1"})
		_, err := readMac(context.Background(), t.TempDir())
		if err == nil || !strings.Contains(err.Error(), "osascript exited 1: no window server") {
			t.Fatalf("%v", err)
		}
	})
	t.Run("garbage", func(t *testing.T) {
		stubBin(t, map[string]string{"osascript": "echo nonsense"})
		if _, err := readMac(context.Background(), t.TempDir()); err == nil {
			t.Fatal("garbage accepted")
		}
	})
}

func TestReadLinuxPicksImageThenFilesThenText(t *testing.T) {
	t.Setenv("WAYLAND_DISPLAY", "")
	cases := []struct {
		name, targets, data string
		want                func(clipData) bool
	}{
		{"image", "image/png text/plain", "PNGDATA", func(d clipData) bool { return d.image != "" }},
		{"files", "text/uri-list text/plain", "file:///a/b%20c.png\nfile:///d.txt", func(d clipData) bool {
			return strings.Join(d.files, "|") == "/a/b c.png|/d.txt"
		}},
		{"text", "text/plain", "words", func(d clipData) bool { return d.text == "words" }},
		{"nothing", "", "", func(d clipData) bool { return d.image == "" && d.text == "" && len(d.files) == 0 }},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			stubBin(t, map[string]string{"xclip": `case "$*" in *TARGETS*) printf '%s\n' ` + shQuote(c.targets) + `;; *) printf '%s' ` + shQuote(c.data) + `;; esac`})
			got, err := readLinux(context.Background(), t.TempDir())
			if err != nil || !c.want(got) {
				t.Fatalf("%+v %v", got, err)
			}
		})
	}
	t.Run("no tool", func(t *testing.T) {
		stubBin(t, nil)
		if _, err := readLinux(context.Background(), t.TempDir()); err == nil {
			t.Fatal("no tool, no error")
		}
	})
}

func shQuote(s string) string { return "'" + strings.ReplaceAll(s, "'", `'\''`) + "'" }

func TestATimedOutReadKillsTheProcessAndItsChildren(t *testing.T) {
	pidFile := filepath.Join(t.TempDir(), "pid")
	stubBin(t, map[string]string{"osascript": "sleep 30 &\necho $! > " + pidFile + "\nwait"})
	ctx, cancel := context.WithTimeout(context.Background(), 300*time.Millisecond)
	defer cancel()
	start := time.Now()
	_, err := readMac(ctx, t.TempDir())
	if err == nil || time.Since(start) > 3*time.Second {
		t.Fatalf("read did not stop: %v after %v", err, time.Since(start))
	}
	raw, rerr := os.ReadFile(pidFile)
	if rerr != nil {
		t.Fatal(rerr)
	}
	var pid int
	for _, c := range strings.TrimSpace(string(raw)) {
		pid = pid*10 + int(c-'0')
	}
	for range 50 {
		if syscall.Kill(pid, 0) != nil {
			return
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Fatalf("child %d still running", pid)
}

func TestAReadPastItsDeadlineIsATimeoutLine(t *testing.T) {
	p := newPasteDrv(t, 140, 29)
	old := clipTimeout
	clipTimeout = 100 * time.Millisecond
	defer func() { clipTimeout = old }()
	p.m.paste.reader = func(ctx context.Context, _ string) (clipData, error) {
		<-ctx.Done()
		return clipData{}, ctx.Err()
	}
	p.keys("c")
	p.send(tea.KeyMsg{Type: tea.KeyCtrlV})
	if !strings.Contains(p.text(), "clipboard read timed out after 5 s") {
		t.Fatalf("%s", p.view())
	}
}

func TestLinuxListThatHangsIsATimeoutNotNothing(t *testing.T) {
	t.Setenv("WAYLAND_DISPLAY", "")
	stubBin(t, map[string]string{"xclip": "sleep 30"})
	ctx, cancel := context.WithTimeout(context.Background(), 200*time.Millisecond)
	defer cancel()
	if _, err := readLinux(ctx, t.TempDir()); err == nil {
		t.Fatal("a hung list read as an empty clipboard")
	}
}
