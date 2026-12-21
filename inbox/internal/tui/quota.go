package tui

import (
	"context"
	"encoding/json"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/charmbracelet/lipgloss"

	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
	"github.com/vzsoares/dotfiles/inbox/internal/view"
)

const (
	// QuotaStaleAfter is when a provider's quota counts as stale.
	QuotaStaleAfter = 15 * time.Minute
	// QuotaCollectEvery is the least gap between `zen quota collect` runs.
	QuotaCollectEvery = 30 * time.Second
	collectTimeout    = 10 * time.Second
)

var (
	warnStyle  = lipgloss.NewStyle().Foreground(lipgloss.Color("3"))
	quotaStyle = lipgloss.NewStyle()
)

// quotaWindow is one window of ~/.cache/zen/quota.json (`zen quota collect`).
type quotaWindow struct {
	Name     string  `json:"name"`
	UsedPct  float64 `json:"used_pct"`
	ResetsAt *int64  `json:"resets_at"`
}

type quotaProvider struct {
	ID           string        `json:"id"`
	Source       string        `json:"source"` // ok, missing, or none (no collector)
	UpdatedAt    *int64        `json:"updated_at"`
	Windows      []quotaWindow `json:"windows"`
	LimitReached bool          `json:"limit_reached"`
}

// quota is every provider's usage; ok is false when no file could be read.
type quota struct {
	Providers []quotaProvider `json:"providers"`
	ok        bool
}

func zenCacheDir() string {
	home, err := os.UserHomeDir()
	if err != nil {
		return ""
	}
	return filepath.Join(home, ".cache", "zen")
}

func quotaPath() string       { return filepath.Join(zenCacheDir(), "quota.json") }
func claudeQuotaPath() string { return filepath.Join(zenCacheDir(), "claude-quota.json") }

// claudeFile is the statusline's claude-quota.json; nil fields were missing
// from Claude Code's input.
type claudeFile struct {
	FiveHour  claudeWindow `json:"five_hour"`
	SevenDay  claudeWindow `json:"seven_day"`
	UpdatedAt int64        `json:"updated_at"`
}

type claudeWindow struct {
	Used     *float64 `json:"used_percentage"`
	ResetsAt *int64   `json:"resets_at"`
}

// readClaudeQuota is the fallback while quota.json does not exist yet.
func readClaudeQuota(path string) quota {
	var f claudeFile
	raw, err := os.ReadFile(path)
	if err != nil || json.Unmarshal(raw, &f) != nil {
		return quota{}
	}
	p := quotaProvider{ID: "claude", Source: "ok"}
	if f.UpdatedAt != 0 {
		p.UpdatedAt = &f.UpdatedAt
	}
	for _, w := range []struct {
		name string
		w    claudeWindow
	}{{"5h", f.FiveHour}, {"week", f.SevenDay}} {
		if w.w.Used != nil {
			p.Windows = append(p.Windows, quotaWindow{w.name, *w.w.Used, w.w.ResetsAt})
		}
	}
	p.LimitReached = limitWindow(p.Windows) != nil
	return quota{Providers: []quotaProvider{p}, ok: true}
}

// readQuota reads quota.json, else the Claude statusline file.
func readQuota(path, claudePath string) quota {
	var q quota
	if raw, err := os.ReadFile(path); err == nil && json.Unmarshal(raw, &q) == nil {
		q.ok = true
		return q
	}
	return readClaudeQuota(claudePath)
}

// collectQuota runs `zen quota collect`; a failure leaves the old file.
func collectQuota() {
	bin, err := exec.LookPath("zen")
	if err != nil {
		bin = filepath.Join(zenCacheDir(), "bin", "zen")
	}
	ctx, cancel := context.WithTimeout(context.Background(), collectTimeout)
	defer cancel()
	_ = exec.CommandContext(ctx, bin, "quota", "collect").Run()
}

// collectDue reports whether a collect should start now, and records it.
func (m *Model) collectDue() bool {
	if m.collect == nil || m.now().Sub(m.collectAt) < QuotaCollectEvery {
		return false
	}
	m.collectAt = m.now()
	return true
}

// quotaLevel styles a used percentage: error from 95, warning from 80.
func quotaLevel(pct float64) lipgloss.Style {
	switch {
	case pct >= 95:
		return failStyle
	case pct >= 80:
		return warnStyle
	}
	return quotaStyle
}

func passed(w quotaWindow, now time.Time) bool {
	return w.ResetsAt != nil && *w.ResetsAt > 0 && !now.Before(time.Unix(*w.ResetsAt, 0))
}

// limitWindow is the window that is at 100 %, nil when none is.
func limitWindow(ws []quotaWindow) *quotaWindow {
	for i := range ws {
		if ws[i].UsedPct >= 100 {
			return &ws[i]
		}
	}
	return nil
}

type quotaPart struct {
	full, short string
	pct         float64
	// reset marks a window whose resets_at has passed; its percentage is old.
	reset bool
}

// part is "5h 42% · resets 15:20", or "5h reset" once resets_at has passed;
// the week names a weekday, other windows a clock time.
func (w quotaWindow) part(now time.Time, loc *time.Location) quotaPart {
	if passed(w, now) {
		s := w.Name + " reset"
		return quotaPart{full: s, short: s, reset: true}
	}
	pct := math.Floor(w.UsedPct)
	short := w.Name + " " + strconv.Itoa(int(pct)) + "%"
	full := short
	if w.ResetsAt != nil && *w.ResetsAt > 0 {
		layout := "15:04"
		if w.Name == "week" {
			layout = "Mon"
		}
		full += " · resets " + time.Unix(*w.ResetsAt, 0).In(loc).Format(layout)
	}
	return quotaPart{full, short, pct, false}
}

// warning is "⚠ claude limit hit · back 15:22" while the limit still holds.
func (p quotaProvider) warning(now time.Time, loc *time.Location) string {
	var back int64
	hit := false
	for _, w := range p.Windows {
		if w.UsedPct >= 100 && !passed(w, now) {
			hit = true
			if w.ResetsAt != nil && *w.ResetsAt > back {
				back = *w.ResetsAt
			}
		}
	}
	// The flag alone counts only when no window shows 100 %: a window at 100 %
	// whose reset has passed means the limit lifted.
	if !hit && !(p.LimitReached && limitWindow(p.Windows) == nil && (len(p.Windows) == 0 || !allPassed(p.Windows, now))) {
		return ""
	}
	s := "⚠ " + p.ID + " limit hit"
	if back > 0 {
		s += " · back " + time.Unix(back, 0).In(loc).Format("15:04")
	}
	return s
}

func allPassed(ws []quotaWindow, now time.Time) bool {
	for _, w := range ws {
		if !passed(w, now) {
			return false
		}
	}
	return true
}

// segment is one provider's text in the full and short forms, painted.
func (p quotaProvider) segment(now time.Time, loc *time.Location) (full, short string) {
	switch {
	case p.Source == "none" || (p.Source == "ok" && len(p.Windows) == 0):
		s := readStyle.Render(p.ID + " ?")
		return s, s
	case p.Source != "ok":
		s := readStyle.Render(p.ID + " n/a")
		return s, s
	}
	stale, age := false, ""
	if p.UpdatedAt != nil {
		updated := time.Unix(*p.UpdatedAt, 0)
		if stale = now.Sub(updated) > QuotaStaleAfter; stale {
			age = " · " + view.Age(inbox.Stamp(updated), now) + " old"
		}
	}
	var fulls, shorts []string
	for _, w := range p.Windows {
		part := w.part(now, loc)
		paint := func(s string) string {
			if stale || part.reset {
				return readStyle.Render(s)
			}
			return quotaLevel(part.pct).Render(s)
		}
		fulls, shorts = append(fulls, paint(part.full)), append(shorts, paint(part.short))
	}
	sep := sepStyle.Render(" · ")
	tail := readStyle.Render(age)
	id := readStyle.Render(p.ID + " ")
	return id + strings.Join(fulls, sep) + tail, id + strings.Join(shorts, sep) + tail
}

const quotaGap = "  ·  "

// warnings are the red limit-hit lines, one per provider at its limit.
func (q quota) warnings(now time.Time, loc *time.Location) []string {
	var out []string
	for _, p := range q.Providers {
		if w := p.warning(now, loc); w != "" {
			out = append(out, failStyle.Render(w))
		}
	}
	return out
}

// warnWidth is how wide the warnings alone are, 0 when there are none.
func (q quota) warnWidth(now time.Time, loc *time.Location) int {
	w := q.warnings(now, loc)
	if len(w) == 0 {
		return 0
	}
	return lipgloss.Width(strings.Join(w, quotaGap))
}

// text is the header's quota segment no wider than width, or "" when it does
// not fit. Limit-hit warnings come first and are never dropped; providers go
// from the right, and the short form is tried before dropping any.
func (q quota) text(now time.Time, loc *time.Location, width int) string {
	if !q.ok {
		if width < len("quota n/a") {
			return ""
		}
		return readStyle.Render("quota n/a")
	}
	warns := q.warnings(now, loc)
	fulls := make([]string, len(q.Providers))
	shorts := make([]string, len(q.Providers))
	for i, p := range q.Providers {
		fulls[i], shorts[i] = p.segment(now, loc)
	}
	join := func(parts []string) string {
		return strings.Join(parts, sepStyle.Render(quotaGap))
	}
	fits := func(parts []string) bool { return lipgloss.Width(join(parts)) <= width }
	if fits(append(warns[:len(warns):len(warns)], fulls...)) {
		return join(append(warns[:len(warns):len(warns)], fulls...))
	}
	for n := len(shorts); n >= 0; n-- {
		if parts := append(warns[:len(warns):len(warns)], shorts[:n]...); fits(parts) {
			return join(parts)
		}
	}
	if len(warns) > 0 {
		return lipgloss.NewStyle().MaxWidth(width).Render(join(warns))
	}
	return ""
}
