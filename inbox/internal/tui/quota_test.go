package tui

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"
)

// writeQuota writes quota.json; writeClaude the statusline's claude-quota.json.
func (d *drv) writeQuota(body string) {
	d.t.Helper()
	if err := os.WriteFile(d.m.quotaFile, []byte(body), 0o644); err != nil {
		d.t.Fatal(err)
	}
}

func (d *drv) writeClaude(body string) {
	d.t.Helper()
	if err := os.WriteFile(d.m.claudeQuotaFile, []byte(body), 0o644); err != nil {
		d.t.Fatal(err)
	}
}

// pinned: Tue 2026-11-10 12:00 UTC (1794312000); 15:20 the same day, Fri the 13th.
const claudeFresh = `{"five_hour":{"used_percentage":42.7,"resets_at":1794324000},` +
	`"seven_day":{"used_percentage":63,"resets_at":1794560400},"updated_at":1794311940}`

const claudeProv = `{"id":"claude","source":"ok","updated_at":1794311940,"limit_reached":false,"windows":[` +
	`{"name":"5h","used_pct":42.7,"resets_at":1794324000,"window_minutes":300},` +
	`{"name":"week","used_pct":63,"resets_at":1794560400,"window_minutes":10080}]}`

const codexProv = `{"id":"codex","source":"ok","updated_at":1794311900,"limit_reached":false,"windows":[` +
	`{"name":"5h","used_pct":24,"resets_at":1794326400,"window_minutes":300},` +
	`{"name":"week","used_pct":4,"resets_at":1794816000,"window_minutes":10080}]}`

// codexHit is a Codex at its 5h limit until 12:22.
const codexHit = `{"id":"codex","source":"ok","updated_at":1794311900,"limit_reached":true,"windows":[` +
	`{"name":"5h","used_pct":100,"resets_at":1794313320,"window_minutes":300},` +
	`{"name":"week","used_pct":4,"resets_at":1794816000,"window_minutes":10080}]}`

func doc(providers ...string) string {
	return `{"updated_at":1794311990,"providers":[` + strings.Join(providers, ",") + `]}`
}

func pinnedQuota(t *testing.T, body string) quota {
	t.Helper()
	path := filepath.Join(t.TempDir(), "quota.json")
	if err := os.WriteFile(path, []byte(body), 0o644); err != nil {
		t.Fatal(err)
	}
	q := readQuota(path, filepath.Join(t.TempDir(), "none.json"))
	if !q.ok {
		t.Fatalf("%s read as not ok", body)
	}
	return q
}

func quotaNow() time.Time { return time.Unix(1794312000, 0).UTC() }

func TestReadQuotaFallsBackToTheClaudeFile(t *testing.T) {
	dir := t.TempDir()
	main, claude := filepath.Join(dir, "quota.json"), filepath.Join(dir, "claude-quota.json")
	if q := readQuota(main, claude); q.ok {
		t.Fatal("both files missing read as ok")
	}
	if err := os.WriteFile(claude, []byte(`{"five_hour":{"used_percentage":7,"resets_at":null},"updated_at":5}`), 0o644); err != nil {
		t.Fatal(err)
	}
	q := readQuota(main, claude)
	if !q.ok || len(q.Providers) != 1 || q.Providers[0].ID != "claude" || len(q.Providers[0].Windows) != 1 {
		t.Fatalf("%+v", q)
	}
	if got := q.text(time.Unix(10, 0), time.UTC, 92); got != "claude 5h 7%" {
		t.Fatalf("partial claude file renders %q", got)
	}
	if err := os.WriteFile(main, []byte("{not json"), 0o644); err != nil {
		t.Fatal(err)
	}
	if q := readQuota(main, claude); !q.ok || q.Providers[0].ID != "claude" {
		t.Fatalf("corrupt quota.json did not fall back: %+v", q)
	}
	if err := os.WriteFile(main, []byte(doc(codexProv)), 0o644); err != nil {
		t.Fatal(err)
	}
	if q := readQuota(main, claude); q.Providers[0].ID != "codex" {
		t.Fatalf("quota.json should win over the claude file: %+v", q)
	}
}

func TestQuotaLevels(t *testing.T) {
	for _, c := range []struct {
		pct  float64
		want lipgloss.Style
	}{{0, quotaStyle}, {79.9, quotaStyle}, {80, warnStyle}, {94.9, warnStyle}, {95, failStyle}, {100, failStyle}} {
		if got := quotaLevel(c.pct); got.GetForeground() != c.want.GetForeground() {
			t.Errorf("%v%% → %v, want %v", c.pct, got.GetForeground(), c.want.GetForeground())
		}
	}
}

func TestQuotaTextForms(t *testing.T) {
	loc := time.UTC
	now := quotaNow()
	stale := strings.Replace(claudeProv, "1794311940", "1794309600", 1)
	passedReset := strings.Replace(claudeProv, "1794324000", "1794311000", 1)
	cases := []struct {
		name, body string
		width      int
		want       string
	}{
		{"one provider full", doc(claudeProv), 92, "claude 5h 42% · resets 15:20 · week 63% · resets Fri"},
		{"two providers share the width in short form", doc(claudeProv, codexProv), 92, "claude 5h 42% · week 63%  ·  codex 5h 24% · week 4%"},
		{"two providers full when wide", doc(claudeProv, codexProv), 200, "claude 5h 42% · resets 15:20 · week 63% · resets Fri  ·  codex 5h 24% · resets 16:00 · week 4% · resets Mon"},
		{"providers drop from the right", doc(claudeProv, codexProv), 30, "claude 5h 42% · week 63%"},
		{"nothing fits", doc(claudeProv, codexProv), 10, ""},
		{"stale is dimmed with its age", doc(stale), 92, "claude 5h 42% · resets 15:20 · week 63% · resets Fri · 40m old"},
		{"passed resets_at reads reset", doc(passedReset), 92, "claude 5h reset · week 63% · resets Fri"},
		{"enabled without collector", doc(`{"id":"zed","source":"none","windows":[]}`), 92, "zed ?"},
		{"missing source", doc(`{"id":"codex","source":"missing","windows":[]}`), 92, "codex n/a"},
		{"ok with no windows", doc(`{"id":"claude","source":"ok","windows":[]}`), 92, "claude ?"},
	}
	for _, c := range cases {
		if got := pinnedQuota(t, c.body).text(now, loc, c.width); got != c.want {
			t.Errorf("%s: %q, want %q", c.name, got, c.want)
		}
	}
}

func TestQuotaLimitHitWarning(t *testing.T) {
	now := quotaNow()
	q := pinnedQuota(t, doc(claudeProv, codexHit))
	const warn = "⚠ codex limit hit · back 12:22"
	if got := q.text(now, time.UTC, 200); !strings.HasPrefix(got, warn+"  ·  claude 5h 42%") {
		t.Fatalf("wide: %q", got)
	}
	if got := q.text(now, time.UTC, len(warn)+2); got != warn {
		t.Fatalf("the warning must outlive the providers, got %q", got)
	}
	// limit_reached alone (Codex's rate_limit_reached_type) warns without a back time.
	reached := strings.Replace(codexProv, `"limit_reached":false`, `"limit_reached":true`, 1)
	if got := pinnedQuota(t, doc(reached)).text(now, time.UTC, 200); !strings.HasPrefix(got, "⚠ codex limit hit  ·") {
		t.Fatalf("reached flag: %q", got)
	}
	// Once resets_at has passed the limit is lifted.
	lifted := strings.Replace(codexHit, "1794313320", "1794311000", 1)
	if got := pinnedQuota(t, doc(lifted)).text(now, time.UTC, 200); strings.Contains(got, "⚠") || !strings.Contains(got, "5h reset") {
		t.Fatalf("passed reset: %q", got)
	}
}

func TestQuotaHeaderGoldens(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	cases := []struct {
		name, quota, claude, want string
	}{
		{"quota-fresh-92x29", doc(claudeProv, codexProv), "", "claude 5h 42% · week 63%  ·  codex 5h 24% · week 4%"},
		{"quota-claude-fallback-92x29", "", claudeFresh, "claude 5h 42% · resets 15:20 · week 63% · resets Fri"},
		{"quota-missing-92x29", "", "", "quota n/a"},
		{"quota-limit-hit-92x29", doc(claudeProv, codexHit), "", "⚠ codex limit hit · back 12:22  ·  claude 5h 42% · week 63%"},
	}
	for _, c := range cases {
		d := newDrv(t, 92, 29)
		if c.quota != "" {
			d.writeQuota(c.quota)
		}
		if c.claude != "" {
			d.writeClaude(c.claude)
		}
		d.ask("7", "s1", "Q?", "a", "b")
		d.poll()
		d.fits()
		if head := d.line(0); !strings.HasPrefix(head, "cockpit") || !strings.HasSuffix(head, c.want) {
			t.Errorf("%s header %q, want …%q", c.name, head, c.want)
		}
		golden(t, c.name, d.view())
	}
}

func TestQuotaWarningSurvivesANarrowHeader(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	d := newDrv(t, 92, 29)
	d.writeQuota(doc(claudeProv, codexHit))
	d.ask("7", "s1", "Q?", "a", "b")
	d.addNote("", "one", "")
	d.poll()
	d.send(tea.WindowSizeMsg{Width: 44, Height: 29})
	head := d.line(0)
	if !strings.HasSuffix(head, "⚠ codex limit hit · back 12:22") || strings.Contains(head, "claude") || lipgloss.Width(head) != 44 {
		t.Fatalf("narrow header lost the warning: %q", head)
	}
	d.send(tea.WindowSizeMsg{Width: 24, Height: 15})
	if head := d.line(0); lipgloss.Width(head) > 24 || !strings.Contains(head, "⚠ codex limit") && !strings.Contains(head, "⚠") {
		t.Fatalf("tiny header: %q", head)
	}
}

func TestQuotaShrinksThenDropsOnANarrowHeader(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	d := newDrv(t, 92, 29)
	d.writeQuota(doc(claudeProv))
	d.ask("7", "s1", "Q?", "a", "b")
	d.addNote("", "one", "")
	d.poll()
	d.send(tea.WindowSizeMsg{Width: 52, Height: 29})
	if head := d.line(0); !strings.HasSuffix(head, "  claude 5h 42% · week 63%") || lipgloss.Width(head) != 52 {
		t.Fatalf("long status did not get the short quota: %q", head)
	}
	d.send(tea.WindowSizeMsg{Width: 24, Height: 15})
	if head := d.line(0); strings.Contains(head, "5h") || head != "cockpit" {
		t.Fatalf("narrow header kept the quota: %q", head)
	}
}

func TestQuotaCollectIsThrottled(t *testing.T) {
	d := newDrv(t, 92, 29)
	runs := 0
	d.m.collect = func() { runs++ }
	clock := time.Unix(1794312000, 0)
	d.m.now = func() time.Time { return clock }
	load := func() { d.m.loadCmd(false)() }
	load()
	clock = clock.Add(QuotaCollectEvery - time.Second)
	load()
	if runs != 1 {
		t.Fatalf("collected %d times inside 30s, want 1", runs)
	}
	clock = clock.Add(time.Second)
	load()
	if runs != 2 {
		t.Fatalf("collected %d times after 30s, want 2", runs)
	}
	d.m.collect = nil
	clock = clock.Add(time.Hour)
	load()
	if runs != 2 {
		t.Fatal("a nil collect ran")
	}
}
