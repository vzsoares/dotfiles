package tui

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"

	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
)

// picDrv is a panel whose viewer records the owners it was asked to open.
type picDrv struct {
	*drv
	opened []string
	fail   string
	file   string
}

func newPicDrv(t *testing.T, w, h int) *picDrv {
	t.Helper()
	t.Setenv("HOME", t.TempDir())
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	p := &picDrv{drv: newDrv(t, w, h)}
	p.m.viewer = func(owner string) string {
		p.opened = append(p.opened, owner)
		return p.fail
	}
	p.file = filepath.Join(t.TempDir(), "shot.png")
	if err := os.WriteFile(p.file, []byte("png"), 0o644); err != nil {
		t.Fatal(err)
	}
	return p
}

func (p *picDrv) askPic(task, sid, q, body string, files ...string) inbox.Decision {
	p.t.Helper()
	d, err := p.other.Ask(inbox.AskInput{Task: task, Question: q, Body: body, Options: []string{"a", "b"},
		SessionID: sid, Name: "spec-" + sid, Attach: files})
	if err != nil {
		p.t.Fatal(err)
	}
	return d
}

func (p *picDrv) notePic(task, title, body string, files ...string) inbox.Note {
	p.t.Helper()
	p.addNote("", "x", "")
	n, err := p.other.AddNote(inbox.NoteInput{Task: task, Title: title, Body: body, SessionID: "c1",
		Name: inbox.NoteSender, Attach: files})
	if err != nil {
		p.t.Fatal(err)
	}
	return n
}

const fence = "```mermaid\ngraph TD\n A-->B\n```\n"

func TestFenceCount(t *testing.T) {
	for body, want := range map[string]int{
		"":                                   0,
		"mermaid in prose":                   0,
		fence:                                1,
		fence + "text\n" + fence:             2,
		"```mermaid\nnever closed":           0,
		"  ```mermaid\r\nA-->B\r\n  ```\r\n": 1,
		"```go\nx\n```":                      0,
	} {
		if got := fenceCount(body); got != want {
			t.Errorf("fenceCount(%q) = %d, want %d", body, got, want)
		}
	}
}

func TestMarkerOnRowsOnlyWithPictures(t *testing.T) {
	for _, w := range []int{40, 80, 140} {
		p := newPicDrv(t, w, 30)
		p.askPic("7", "s1", "Plain question with a long enough title to need clipping at forty", "")
		p.askPic("8", "s2", "Pictured question with a long enough title to need clipping", "", p.file)
		p.notePic("", "A note with a fence", fence)
		p.poll()
		v := p.view()
		lines := strings.Split(v, "\n")
		marked := 0
		for _, l := range lines {
			if lipgloss.Width(l) > w {
				t.Errorf("w=%d line wider than the pane: %q", w, l)
			}
			if strings.Contains(l, "▣ 1") {
				marked++
			}
		}
		if marked != 2 {
			t.Errorf("w=%d: %d marked rows, want 2:\n%s", w, marked, v)
		}
		if strings.Contains(v, "▣ 0") || strings.Count(v, "▣") != 2 {
			t.Errorf("w=%d: marker without pictures:\n%s", w, v)
		}
	}
}

func TestQuestionFenceIsNotCounted(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	p.askPic("7", "s1", "Is this drawn?\n"+fence, "")
	p.poll()
	if strings.Contains(p.view(), "▣") {
		t.Fatalf("a fence in the question counted:\n%s", p.view())
	}
}

func TestOnAskRowOpensItsOwner(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	d := p.askPic("8", "s2", "Which?", "", p.file)
	p.poll()
	p.cursorTo("spec-s2")
	p.keys("o")
	if len(p.opened) != 1 || p.opened[0] != "d"+d.ID {
		t.Fatalf("opened %q", p.opened)
	}
	if !strings.Contains(p.view(), "opened pictures of d"+d.ID) {
		t.Fatalf("no flash:\n%s", p.view())
	}
}

func TestNoPicturesFlash(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	p.askPic("8", "s2", "Which?", "")
	p.poll()
	p.cursorTo("spec-s2")
	p.keys("o")
	if len(p.opened) != 0 || !strings.Contains(p.view(), noPictures) {
		t.Fatalf("opened %q:\n%s", p.opened, p.view())
	}
}

func TestViewerFailureIsOneLine(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	p.fail = noViewer
	p.askPic("8", "s2", "Which?", "", p.file)
	p.poll()
	p.cursorTo("spec-s2")
	p.keys("o")
	if !strings.Contains(p.view(), noViewer) {
		t.Fatalf("no flash:\n%s", p.view())
	}
}

func TestOpenRunsOffTheUIThread(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	p.askPic("8", "s2", "Which?", "", p.file)
	p.poll()
	p.cursorTo("spec-s2")
	_, cmd := p.m.Update(tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune("o")})
	if cmd == nil || len(p.opened) != 0 {
		t.Fatalf("viewer ran inside the key handler: cmd=%v opened=%q", cmd != nil, p.opened)
	}
	if p.m.busy != "" {
		t.Fatal("panel locked while the viewer runs")
	}
}

func TestOnNoteRowAndNoteScreen(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	n := p.notePic("", "Proof", "", p.file)
	p.poll()
	p.cursorTo("Proof")
	p.keys("o")
	p.keys("enter")
	if p.m.scr != scNote || !strings.Contains(p.view(), "▣ 1") {
		t.Fatalf("note header lacks the marker:\n%s", p.view())
	}
	p.keys("o")
	want := inbox.NoteOwner(n.ID)
	if len(p.opened) != 2 || p.opened[0] != want || p.opened[1] != want {
		t.Fatalf("opened %q, want %s twice", p.opened, want)
	}
}

func TestOnWalkScreenAndPicksUnchanged(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	d := p.askPic("8", "s2", "Which?", "", p.file)
	p.poll()
	p.cursorTo("spec-s2")
	p.keys("a")
	if p.m.scr != scWalk || !strings.Contains(p.view(), "▣ 1") {
		t.Fatalf("walk header lacks the marker:\n%s", p.view())
	}
	p.keys("o")
	if len(p.opened) != 1 || p.opened[0] != "d"+d.ID {
		t.Fatalf("opened %q", p.opened)
	}
	if _, staged := p.m.drafts[d.ID]; staged {
		t.Fatal("o staged an answer")
	}
	p.keys("b")
	if got := p.m.drafts[d.ID]; got.Option != "b" {
		t.Fatalf("pick b: %+v", got)
	}
}

func TestSessionRowOpensNewestItemWithPictures(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	old := p.askPic("8", "s2", "Old with pictures", "", p.file)
	p.askPic("8", "s2", "Middle plain", "")
	p.poll()
	p.cursorTo("spec-s2")
	if !strings.Contains(p.view(), "▣ 1") {
		t.Fatalf("session row lacks the sum:\n%s", p.view())
	}
	p.keys("?")
	if !strings.Contains(p.view(), "newest item that has some (d"+old.ID+")") {
		t.Fatalf("help does not say which:\n%s", p.view())
	}
	p.keys("o")
	if len(p.opened) != 1 || p.opened[0] != "d"+old.ID {
		t.Fatalf("opened %q", p.opened)
	}
}

func TestThreadScreenPrefersFocusedThenNewest(t *testing.T) {
	p := newPicDrv(t, 92, 40)
	a := p.askPic("9", "s1", "First ask", "", p.file)
	n := p.notePic("9", "Second item", "", p.file)
	p.poll()
	for i := 0; i < 10 && p.m.focusedRow() != "t:9"; i++ {
		p.rawKeys("down")
	}
	if p.m.focusedRow() != "t:9" {
		t.Fatalf("no thread row:\n%s", p.view())
	}
	p.rawKeys("o")
	if p.m.scr != scThread {
		t.Fatalf("o on a thread header must still open the thread, screen %v", p.m.scr)
	}
	p.poll()
	p.rawKeys("o")
	if len(p.opened) != 1 {
		t.Fatalf("opened %q", p.opened)
	}
	items := p.m.thread.data.Items
	if len(items) < 2 {
		t.Fatalf("thread has %d items", len(items))
	}
	want := inbox.DecisionOwner(a.ID)
	if items[p.m.cursor].Note != nil {
		want = inbox.NoteOwner(n.ID)
	}
	if p.opened[0] != want {
		t.Fatalf("opened %q, want %s", p.opened, want)
	}
}

func TestOTypesInTextBoxAndNotOnAgents(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	p.askPic("8", "s2", "Which?", "", p.file)
	p.poll()
	p.cursorTo("spec-s2")
	p.keys("a", "f")
	if p.m.scr != scFree {
		t.Fatalf("screen %v", p.m.scr)
	}
	p.rawKeys("o")
	if p.m.ta.Value() != "o" || len(p.opened) != 0 {
		t.Fatalf("text %q opened %q", p.m.ta.Value(), p.opened)
	}
	p.rawKeys("esc")
	p.m.scr = scAgents
	p.rawKeys("o")
	if len(p.opened) != 0 {
		t.Fatalf("o fired on the Agents screen: %q", p.opened)
	}
}

func TestMarkerAppearsAfterAttachingToAnOpenPanel(t *testing.T) {
	p := newPicDrv(t, 92, 30)
	n := p.notePic("", "Late proof", "")
	p.poll()
	if strings.Contains(p.view(), "▣") {
		t.Fatalf("marker before attach:\n%s", p.view())
	}
	rev := p.noteRow(n.ID)
	if _, err := p.other.Attach(rev.Label(), rev.SessionID, true, []string{p.file}); err != nil {
		t.Fatal(err)
	}
	p.poll()
	if !strings.Contains(p.view(), "▣ 1") {
		t.Fatalf("marker missing on the next refresh:\n%s", p.view())
	}
}

func TestZenViewReportsMissingAndFailing(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("PATH", dir)
	if got := zenView("n1"); got != noViewer {
		t.Fatalf("missing: %q", got)
	}
	script := "#!/bin/sh\necho \"args:$#:$1\" > " + filepath.Join(dir, "args") + "\necho noise >&2\necho 'zen-view: bad id' >&2\nexit 2\n"
	if err := os.WriteFile(filepath.Join(dir, "zen-view"), []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	if got := zenView("d1.1"); got != "zen-view: bad id" {
		t.Fatalf("failing: %q", got)
	}
	args, _ := os.ReadFile(filepath.Join(dir, "args"))
	if strings.TrimSpace(string(args)) != "args:1:d1.1" {
		t.Fatalf("argv %q", args)
	}
	if err := os.WriteFile(filepath.Join(dir, "zen-view"), []byte("#!/bin/sh\nexit 0\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	if got := zenView("n1"); got != "" {
		t.Fatalf("ok: %q", got)
	}
	if err := os.WriteFile(filepath.Join(dir, "zen-view"), []byte("#!/bin/sh\nexit 3\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	if got := zenView("n1"); !strings.Contains(got, "exit status 3") {
		t.Fatalf("silent failure: %q", got)
	}
}

func TestMarkerOnNestedRowsStaysInsideNarrowPane(t *testing.T) {
	for _, w := range []int{20, 40, 80} {
		p := newPicDrv(t, w, 30)
		p.askPic("9", "s1", "First ask", "", p.file)
		p.notePic("9", "A nested note with a long title for clipping", "", p.file, p.file)
		p.poll()
		p.cursorTo("#9")
		p.rawKeys("right")
		for _, l := range strings.Split(p.view(), "\n") {
			if lipgloss.Width(l) > w {
				t.Errorf("w=%d wide line %q", w, l)
			}
		}
		if w == 80 && strings.Count(p.view(), "▣") < 2 {
			t.Errorf("nested rows lack markers:\n%s", p.view())
		}
	}
}
