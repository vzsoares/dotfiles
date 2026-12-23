package tui

import (
	"bytes"
	"context"
	"os/exec"
	"regexp"
	"strconv"
	"strings"
	"time"

	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"

	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
	"github.com/vzsoares/dotfiles/inbox/internal/view"
)

const (
	noPictures = "no pictures on this item"
	noViewer   = "zen-view not installed: run ./link-bin"
	viewerName = "zen-view"
	// viewerTimeout bounds one zen-view run; it only builds a page and opens it.
	viewerTimeout = 60 * time.Second
)

// mermaidFence mirrors zen-view's fence pattern, so the marker counts what the page draws.
var mermaidFence = regexp.MustCompile("(?ms)^[ \t]*```mermaid[^\n]*\n.*?^[ \t]*```[ \t]*$")

func fenceCount(body string) int {
	if !strings.Contains(body, "mermaid") {
		return 0
	}
	return len(mermaidFence.FindAllStringIndex(strings.ReplaceAll(body, "\r\n", "\n"), -1))
}

// marker is " ▣ n" after a row or header, empty without pictures.
func marker(n int) string {
	if n <= 0 {
		return ""
	}
	return " ▣ " + strconv.Itoa(n)
}

// fitMark drops the marker when less than minLabel cells would be left for the label.
func fitMark(mark string, room int) string {
	const minLabel = 8
	if room-lipgloss.Width(mark) < minLabel {
		return ""
	}
	return mark
}

// picItem is one item that may hold pictures: its owner key, when it was written, its count.
type picItem struct {
	owner, at string
	n         int
}

func (m *Model) askItem(d inbox.Decision) picItem {
	owner := inbox.DecisionOwner(d.ID)
	return picItem{owner, d.CreatedAt, m.snap.pics[owner] + fenceCount(d.Body)}
}

func (m *Model) noteItem(n inbox.Note) picItem {
	owner := inbox.NoteOwner(n.ID)
	return picItem{owner, n.CreatedAt, m.snap.pics[owner] + fenceCount(n.Body)}
}

func (m *Model) sessionItems(sid string) []picItem {
	var out []picItem
	for _, d := range m.snap.open {
		if d.SessionID == sid {
			out = append(out, m.askItem(d))
		}
	}
	return out
}

func sumPics(items []picItem) int {
	n := 0
	for _, it := range items {
		n += it.n
	}
	return n
}

// openTarget is what o opens: the item, and how many items it was picked from.
type openTarget struct {
	picItem
	of int
}

// newestWithPictures is the newest item holding pictures; a tie takes the later one.
func newestWithPictures(items []picItem) openTarget {
	t := openTarget{of: len(items)}
	for _, it := range items {
		if it.n > 0 && (t.n == 0 || it.at >= t.at) {
			t.picItem = it
		}
	}
	return t
}

func single(it picItem) openTarget { return openTarget{it, 1} }

// openTarget resolves o on the current screen; ok is false where o is not
// this feature's key (it then keeps its other meaning, if any).
func (m *Model) openTarget() (t openTarget, ok bool) {
	switch m.scr {
	case scList:
		row := m.focusedRow()
		kind, id, _ := strings.Cut(row, ":")
		switch kind {
		case "n":
			if n, found := m.cursorNote(); found {
				return single(m.noteItem(n)), true
			}
		case "s":
			if m.inboxOpen && m.cursor < len(m.snap.open) {
				return single(m.askItem(m.snap.open[m.cursor])), true
			}
			return newestWithPictures(m.sessionItems(id)), true
		}
	case scSession:
		return newestWithPictures(m.sessionItems(m.sid)), true
	case scWalk:
		if m.p != nil {
			if d, found := m.decision(m.p.cur); found {
				return single(m.askItem(d)), true
			}
		}
	case scNote:
		return single(m.noteItem(m.note)), true
	case scThread:
		return m.threadTarget(), true
	}
	return openTarget{}, false
}

// threadTarget is the focused entry when it holds pictures, else the newest entry that does.
func (m *Model) threadTarget() openTarget {
	var items []picItem
	for _, it := range m.thread.data.Items {
		switch {
		case it.Decision != nil:
			items = append(items, m.askItem(*it.Decision))
		case it.Note != nil:
			items = append(items, m.noteItem(*it.Note))
		default:
			items = append(items, picItem{})
		}
	}
	if m.cursor < len(items) && items[m.cursor].n > 0 {
		return single(items[m.cursor])
	}
	return newestWithPictures(items)
}

type openedMsg struct{ owner, err string }

// keyOpen handles o; ok is false when o means something else on this row.
func (m *Model) keyOpen() (tea.Cmd, bool) {
	t, ok := m.openTarget()
	if !ok {
		return nil, false
	}
	if t.n == 0 {
		m.say(noPictures, true)
		return nil, true
	}
	run := m.viewer
	return func() tea.Msg { return openedMsg{t.owner, run(t.owner)} }, true
}

func (m *Model) onOpened(msg openedMsg) {
	if msg.err != "" {
		m.say(msg.err, false)
		return
	}
	m.say("opened pictures of "+msg.owner, true)
}

// say shows one line: the banner on the screens that keep the copy banner, else the flash.
func (m *Model) say(text string, ok bool) {
	switch m.scr {
	case scList:
		m.flash, m.flashOK, m.flashAt = text, ok, m.now()
	default:
		m.copied = text
	}
}

// zenView runs zen-view for owner and returns "" or the one line that says why it failed.
func zenView(owner string) string {
	path, err := exec.LookPath(viewerName)
	if err != nil {
		return noViewer
	}
	ctx, cancel := context.WithTimeout(context.Background(), viewerTimeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, path, owner)
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		return lastLine(stderr.String(), err.Error())
	}
	return ""
}

// lastLine is the last non-empty line of s without control characters, else fallback.
func lastLine(s, fallback string) string {
	lines := strings.Split(strings.TrimSpace(s), "\n")
	line := strings.Map(func(r rune) rune {
		if r < ' ' || r == 0x7f {
			return -1
		}
		return r
	}, lines[len(lines)-1])
	if line = strings.TrimSpace(line); line != "" {
		return line
	}
	return fallback
}

// picKeys is the footer hint for o on the current screen, none without pictures.
// s may be scLocked (a walk on a prod ask) while m.scr is scWalk; any other screen
// but the current one gets no hint.
func (m *Model) picKeys(s screen) []key {
	if s == scList || m.scr != s && s != scLocked {
		return nil
	}
	if t, ok := m.openTarget(); ok && t.n > 0 {
		return []key{{"o", "pictures"}}
	}
	return nil
}

// helpFor is the screen's help text, with the o line when the screen's item has pictures.
func (m *Model) helpFor(s screen) []string {
	lines := helpLines(s, m.w)
	if m.scr != s && s != scLocked {
		return lines
	}
	t, ok := m.openTarget()
	if !ok || t.n == 0 {
		return lines
	}
	text := "o opens this item's pictures in the browser."
	if t.of > 1 {
		text = "o opens the pictures of the newest item that has some (" + t.owner + ")."
	}
	return append(lines, view.Wrap(text, m.w, "")...)
}

// tags is the walk's pinned lead, with the picture marker.
func (m *Model) tags(d inbox.Decision) []string {
	return tagLines(d, m.projectOf(d.Task), marker(m.askItem(d).n), m.w)
}

// threadMark appends the marker to entry i's first line when it fits the pane.
func (m *Model) threadMark(line string, i int) string {
	items := m.thread.data.Items
	if i >= len(items) {
		return line
	}
	var n int
	switch it := items[i]; {
	case it.Decision != nil:
		n = m.askItem(*it.Decision).n
	case it.Note != nil:
		n = m.noteItem(*it.Note).n
	}
	mark := marker(n)
	if mark == "" || lipgloss.Width(line)+lipgloss.Width(mark) > max(m.w-2, view.MinWidth) {
		return line
	}
	return line + mark
}
