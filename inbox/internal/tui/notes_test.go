package tui

import (
	"strconv"
	"strings"
	"testing"

	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"
	"github.com/muesli/termenv"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
)

func (d *drv) addNote(task, title, body string) inbox.Note {
	d.t.Helper()
	if am.Find(d.am.sessions, "c1") == nil {
		d.am.sessions = append(d.am.sessions, am.Session{"id": "c1", "name": inbox.NoteSender, "status": "idle", "running": true})
	}
	n, err := d.other.AddNote(inbox.NoteInput{Task: task, Title: title, Body: body, SessionID: "c1",
		Name: inbox.NoteSender})
	if err != nil {
		d.t.Fatal(err)
	}
	return n
}

func (d *drv) noteRow(id int64) inbox.Note {
	d.t.Helper()
	n, err := d.ib.Note(id)
	if err != nil {
		d.t.Fatal(err)
	}
	return n
}

// notesFixture is an open decision, an unread note and a read one.
func (d *drv) notesFixture() {
	d.ask("7", "s1", "Which way?", "left", "right")
	d.addNote("707", "Task 707 merged", "Tag v1.2.3; follow-up #708.")
	d.addNote("", "Session spec-s2 died after a revive", "")
	if err := d.other.MarkNotes([]int64{2}, true); err != nil {
		d.t.Fatal(err)
	}
	d.poll()
}

// cursorTo moves the list cursor onto the row whose label holds text.
func (d *drv) cursorTo(text string) {
	d.t.Helper()
	for i, it := range d.m.listItems() {
		if strings.Contains(it.label, text) {
			d.m.cursor = i
			return
		}
	}
	d.t.Fatalf("no row %q:\n%s", text, d.view())
}

func (d *drv) last() string {
	lines := strings.Split(d.view(), "\n")
	return lines[len(lines)-1]
}

// line is the view's row i.
func (d *drv) line(i int) string { return strings.Split(d.view(), "\n")[i] }

// head is the header's status, without the quota on its right.
func (d *drv) head() string {
	return strings.TrimRight(strings.TrimSuffix(d.line(0), "quota n/a"), " ")
}

func TestNotesListGoldens(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	for _, sz := range [][2]int{{92, 30}, {60, 20}, {40, 15}} {
		d := newDrv(t, sz[0], sz[1])
		d.notesFixture()
		v := d.view()
		if !strings.Contains(v, "No task · 0 unread") || !strings.Contains(v, "Task 707 m") ||
			!strings.Contains(v, "Session spec-s2") {
			t.Fatalf("no notes section:\n%s", v)
		}
		d.fits()
		golden(t, "notes-list-"+strconv.Itoa(sz[0])+"x"+strconv.Itoa(sz[1]), v)
		if d.head() != pyfmtClip("cockpit", sz[0]) {
			t.Errorf("header %q", d.head())
		}
		if !strings.HasPrefix(d.last(), "enter open · a answer") && !strings.HasPrefix(d.last(), "↑↓ · enter open · a answer") {
			t.Errorf("footer %q", d.last())
		}
	}
}

func pyfmtClip(s string, w int) string {
	r := []rune(s)
	if len(r) <= w {
		return s
	}
	return string(r[:w-1]) + "…"
}

func TestNotesOnlyStatusAndCursorAcrossRows(t *testing.T) {
	d := newDrv(t, 60, 12)
	if d.head() != "cockpit · all clear" {
		t.Fatal(d.head())
	}
	d.addNote("", "one", "")
	d.poll()
	if d.head() != "cockpit" {
		t.Fatalf("%q", d.head())
	}
	if d.last() != "enter open · m read · f reply · c chief · S agents · q quit" {
		t.Fatalf("footer %q", d.last())
	}
	d.ask("7", "s1", "Q?", "a", "b")
	d.poll()
	d.keys("down")
	if n, ok := d.m.cursorNote(); !ok || n.Title != "one" {
		t.Fatalf("cursor did not reach the note row:\n%s", d.view())
	}
	if !strings.Contains(d.view(), "› note one") {
		t.Fatalf("%s", d.view())
	}
}

func TestNoteScreenScrollsLongMarkdown(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	var body []string
	for i := range 30 {
		body = append(body, "## Part "+strconv.Itoa(i)+"\n\n"+words(100))
	}
	md := strings.Join(body, "\n\n")
	if len(md) < 3000 {
		t.Fatalf("body is %d bytes", len(md))
	}
	d := newDrv(t, 60, 20)
	d.addNote("707", "Long report", md)
	d.poll()
	d.keys("enter")
	if d.m.scr != scNote {
		t.Fatalf("not on the note:\n%s", d.view())
	}
	if !d.noteRow(1).Unread() {
		t.Fatal("opening the note marked it read")
	}
	d.fits()
	golden(t, "note-top", d.view())
	if !strings.HasPrefix(d.line(1), "note n1 · #707 · chief · 0s") {
		t.Fatalf("%s", d.view())
	}
	d.keys("j")
	if d.m.scroll != 1 {
		t.Fatalf("j scrolled to %d", d.m.scroll)
	}
	for range 40 {
		d.keys("pgdown")
	}
	d.fits()
	golden(t, "note-end", d.view())
	if !strings.Contains(d.text(), "Part 29") {
		t.Fatalf("end not reached:\n%s", d.view())
	}
	d.send(tea.MouseMsg{Action: tea.MouseActionPress, Button: tea.MouseButtonWheelUp})
	before := d.m.scroll
	d.keys("ctrl+u")
	if d.m.scroll >= before {
		t.Fatal("ctrl+u did not scroll up")
	}
	d.keys("esc")
	if d.m.scr != scList {
		t.Fatal("esc did not go back")
	}
}

func TestMarkKeysChangeTheDB(t *testing.T) {
	d := newDrv(t, 60, 20)
	d.notesFixture()
	d.cursorTo("Task 707")
	d.keys("m")
	if d.noteRow(1).Unread() {
		t.Fatal("m on the list did not mark read")
	}
	d.cursorTo("Task 707")
	d.keys("m")
	if !d.noteRow(1).Unread() {
		t.Fatal("m again did not mark unread")
	}
	d.keys("M")
	if d.noteRow(1).Unread() || d.noteRow(2).Unread() {
		t.Fatal("M did not mark all read")
	}
	d.cursorTo("Task 707")
	d.keys("enter", "m")
	if !d.noteRow(1).Unread() || d.m.scr != scNote {
		t.Fatal("m on the note screen did not toggle")
	}
	for _, k := range []string{"left", "right", "shift+tab", "l"} {
		d.keys(k)
		if d.m.scr != scNote {
			t.Fatalf("%s left the note screen", k)
		}
	}
}

func TestReplySendsOnceAndMarksRead(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	d := newDrv(t, 60, 20)
	d.addNote("707", "Task 707 merged", "body")
	d.poll()
	d.keys("enter", "f")
	if d.m.scr != scReply {
		t.Fatalf("f did not open the reply box:\n%s", d.view())
	}
	d.keys("ctrl+d")
	if d.m.scr != scNote || len(d.am.sends) != 0 {
		t.Fatal("an empty reply sent or stayed")
	}
	d.keys("f")
	d.keys("thanks, ship it")
	d.fits()
	golden(t, "note-reply", d.view())
	_, cmd := d.m.Update(tea.KeyMsg{Type: tea.KeyCtrlD})
	if d.m.busy == "" {
		t.Fatal("no send in flight")
	}
	golden(t, "note-sending", d.view())
	d.run(cmd)
	want := "[zen-inbox] Reply to your note n1 (#707 Task 707 merged):\nthanks, ship it"
	if len(d.am.sends) != 1 || d.am.sends[0] != [2]string{"c1", want} {
		t.Fatalf("%q", d.am.sends)
	}
	if d.m.scr != scList || !d.m.flashOK || !strings.HasPrefix(d.line(1), "» reply sent to chief") {
		t.Fatalf("%s", d.view())
	}
	golden(t, "note-sent-flash", d.view())
	if n := d.noteRow(1); n.Unread() || n.Delivery != "sent" {
		t.Fatalf("%+v", n)
	}
	if !strings.Contains(d.view(), "Task 707 merged · chief · #707 · 0s ↩") {
		t.Fatalf("no reply mark:\n%s", d.view())
	}
	d.cursorTo("Task 707")
	if !strings.Contains(d.view(), "f reply") {
		t.Fatalf("f reply hidden after a reply:\n%s", d.view())
	}
	d.keys("enter", "f")
	if d.m.scr != scReply {
		t.Fatalf("f on a replied note:\n%s", d.view())
	}
	d.keys("and one more")
	_, cmd = d.m.Update(tea.KeyMsg{Type: tea.KeyCtrlD})
	d.run(cmd)
	want = "[zen-inbox] Reply 2 to your note n1 (#707 Task 707 merged):\nand one more"
	if len(d.am.sends) != 2 || d.am.sends[1] != [2]string{"c1", want} {
		t.Fatalf("%q", d.am.sends)
	}
	d.cursorTo("Task 707")
	d.keys("enter")
	txt := d.text()
	first, second := strings.Index(txt, "thanks, ship it"), strings.Index(txt, "and one more")
	if first < 0 || second < first || !strings.Contains(txt, "↩ 1 · ") || !strings.Contains(txt, "↩ 2 · ") {
		t.Fatalf("replies missing or out of order:\n%s", d.view())
	}
}

func TestFailedReplyRetryRowAndStatus(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	d := newDrv(t, 60, 20)
	d.addNote("707", "Task 707 merged", "")
	if err := d.other.Exec("UPDATE notes SET reply = 'thanks', delivery = 'failed', delivery_error = 'gone',"+
		" replied_at = ? WHERE id = 1", inbox.Stamp(inbox.Now())); err != nil {
		t.Fatal(err)
	}
	d.poll()
	if !strings.Contains(d.view(), "retry reply n1") || d.head() != "cockpit · ✕ delivery failed · chief · r retry" {
		t.Fatalf("%s", d.view())
	}
	d.fits()
	golden(t, "note-failed", d.view())
	d.keys("r")
	if len(d.am.sends) != 1 || d.am.sends[0][0] != "c1" {
		t.Fatalf("r did not retry: %v", d.am.sends)
	}
	if strings.Contains(d.view(), "retry reply") {
		t.Fatalf("%s", d.view())
	}
}

func TestNoteScreensFit(t *testing.T) {
	for _, sz := range [][2]int{{92, 30}, {60, 20}, {40, 15}} {
		d := newDrv(t, sz[0], sz[1])
		d.notesFixture()
		d.addNote("", strings.Repeat("t", inbox.TitleMax), "# Report\n\n"+words(3000))
		d.poll()
		d.fits()
		d.cursorTo("ttt")
		d.keys("enter")
		d.fits()
		d.keys("?")
		d.fits()
		d.keys("?", "f")
		d.keys(words(2000))
		d.fits()
		d.run(func() tea.Msg { _, cmd := d.m.Update(tea.KeyMsg{Type: tea.KeyCtrlD}); return cmd() })
		d.fits()
		d.cursorTo("ttt")
		d.keys("enter")
		for range 60 {
			d.keys("pgdown")
		}
		d.fits()
	}
}

func TestNoteNeverRingsAndShowsOnNextPoll(t *testing.T) {
	d := newDrv(t, 60, 20)
	d.addNote("", "background", "")
	if strings.Contains(d.view(), "background") {
		t.Fatal("shown before a poll")
	}
	d.poll()
	if !strings.Contains(d.view(), "background") {
		t.Fatalf("not shown after the poll:\n%s", d.view())
	}
	if len(d.am.bells) != 0 {
		t.Fatalf("a note rang: %v", d.am.bells)
	}
}

func TestFailedReplyKeepsCursorOnItsNote(t *testing.T) {
	d := newDrv(t, 60, 20)
	d.addNote("", "older", "")
	d.addNote("", "newer", "")
	d.poll()
	d.cursorTo("older")
	d.keys("enter", "f", "hi")
	d.am.fail = "session gone"
	d.keys("ctrl+d")
	if !strings.Contains(d.view(), "retry reply n1") {
		t.Fatalf("%s", d.view())
	}
	if n, ok := d.m.cursorNote(); !ok || n.ID != 1 {
		t.Fatalf("cursor moved off the replied note:\n%s", d.view())
	}
}

func TestRefusedReplyKeepsText(t *testing.T) {
	d := newDrv(t, 60, 20)
	d.addNote("", "raced", "")
	d.poll()
	d.keys("enter", "f", "my words")
	d.am.fail = "session gone"
	if _, err := d.other.Reply(1, "other panel"); err != nil {
		t.Fatal(err)
	}
	d.am.fail = ""
	d.keys("ctrl+d")
	if d.m.scr != scNote || !strings.Contains(d.view(), "retry it first") {
		t.Fatalf("%s", d.view())
	}
	if d.m.ta.Value() != "my words" {
		t.Fatalf("text lost: %q", d.m.ta.Value())
	}
}

func TestEnterOnUnreadNoteMarksReadAndGoesBack(t *testing.T) {
	d := newDrv(t, 92, 29)
	d.notesFixture()
	d.cursorTo("Task 707")
	row := d.m.focusedRow()
	d.keys("enter")
	if d.m.scr != scNote || !strings.Contains(d.view(), "● unread") {
		t.Fatalf("not on the unread note:\n%s", d.view())
	}
	d.keys("enter")
	if d.noteRow(1).Unread() {
		t.Fatal("enter did not mark the note read")
	}
	if d.m.scr != scList || d.m.focusedRow() != row {
		t.Fatalf("scr %v row %q, want the list on %q:\n%s", d.m.scr, d.m.focusedRow(), row, d.view())
	}
	if !strings.Contains(d.view(), "Threads · 2") || !strings.Contains(d.view(), "note Task 707") {
		t.Fatalf("list not refreshed:\n%s", d.view())
	}
}

func TestEnterOnReadNoteGoesBackWithoutWrite(t *testing.T) {
	d := newDrv(t, 92, 29)
	d.notesFixture()
	d.cursorTo("spec-s2 died")
	d.keys("enter")
	if d.m.scr != scNote || !strings.Contains(d.view(), "✓ read") {
		t.Fatalf("not on the read note:\n%s", d.view())
	}
	d.keys("enter")
	if d.m.scr != scList || d.noteRow(2).Unread() {
		t.Fatalf("scr %v:\n%s", d.m.scr, d.view())
	}
}

func TestNoteHeaderShowsReadStateAt92x29(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	d := newDrv(t, 92, 29)
	d.notesFixture()
	for _, c := range []struct{ row, mark string }{{"Task 707", "● unread"}, {"spec-s2 died", "✓ read"}} {
		d.cursorTo(c.row)
		d.keys("enter")
		d.fits()
		if !strings.Contains(d.line(1), c.mark) || !strings.Contains(d.view(), "enter read · back") {
			t.Fatalf("%s:\n%s", c.mark, d.view())
		}
		d.keys("esc")
	}
}

func TestOneLineRowsDropMarkdownMarkers(t *testing.T) {
	d := newDrv(t, 92, 29)
	d.ask("7", "s1", "Keep **glamour** as `the renderer`?", "yes", "no")
	d.addNote("", "Ship **it** via `zen-release`", "")
	d.poll()
	list := d.view()
	if !strings.Contains(list, "Ship it via zen-release") || strings.ContainsAny(list, "*`") {
		t.Fatalf("list rows keep markers:\n%s", list)
	}
	d.openWalk()
	d.keys("esc")
	if d.m.scr != scJump {
		t.Fatalf("not on the jump list:\n%s", d.view())
	}
	jump := d.view()
	if !strings.Contains(jump, "Keep glamour as the") || strings.ContainsAny(jump, "*`") {
		t.Fatalf("jump list keeps markers:\n%s", jump)
	}
}

func TestNoteEnterOpensNextUnreadElseReturnsToList(t *testing.T) {
	d := newDrv(t, 92, 29)
	a := d.addNote("", "Alpha", "")
	b := d.addNote("", "Beta", "")
	c := d.addNote("", "Gamma", "")
	if err := d.ib.MarkNotes([]int64{a.ID}, true); err != nil {
		t.Fatal(err)
	}
	d.poll()
	var order []int64
	for _, it := range d.m.listItems() {
		if id, ok := strings.CutPrefix(it.value, "n:"); ok {
			n, _ := strconv.ParseInt(id, 10, 64)
			order = append(order, n)
		}
	}
	if len(order) != 3 || order[2] != a.ID {
		t.Fatalf("list order %v, a=%d b=%d c=%d", order, a.ID, b.ID, c.ID)
	}
	d.m.refocus("n:" + strconv.FormatInt(order[0], 10))
	d.keys("enter")
	if d.m.scr != scNote || d.m.note.ID != order[0] {
		t.Fatalf("not on the first note:\n%s", d.view())
	}
	d.keys("enter")
	if d.m.scr != scNote || d.m.note.ID != order[1] {
		t.Fatalf("next unread did not open:\n%s", d.view())
	}
	d.keys("enter")
	if d.m.scr != scList {
		t.Fatalf("next read note should return to the list:\n%s", d.view())
	}
	if n, _ := d.ib.Note(order[0]); n.Unread() {
		t.Fatal("first note not marked read")
	}
}

// Unread is bold and read is faint in the list; the text carries no dot, so
// the lead's ● stays the only one.
func TestNoteRowsShowUnreadAsBoldAndReadAsFaint(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	prev := lipgloss.ColorProfile()
	t.Cleanup(func() { lipgloss.SetColorProfile(prev) })
	lipgloss.SetColorProfile(termenv.ANSI256)
	d := newDrv(t, 92, 30)
	d.addNote("", "Unread one", "")
	d.addNote("", "Read one", "")
	if err := d.other.MarkNotes([]int64{2}, true); err != nil {
		t.Fatal(err)
	}
	d.poll()
	d.cursorTo("Read one")
	unread := lineWith(d.view(), "Unread one")
	d.cursorTo("Unread one")
	read := lineWith(d.view(), "Read one")
	if !strings.Contains(unread, "\x1b[1m") || strings.Contains(unread, "\x1b[2m") {
		t.Errorf("unread row not bold: %q", unread)
	}
	if !strings.Contains(read, "\x1b[2m") || strings.Contains(read, "\x1b[1m") {
		t.Errorf("read row not faint: %q", read)
	}
	for _, l := range []string{unread, read} {
		if strings.ContainsAny(l, "●○") {
			t.Errorf("a dot is left in the row text: %q", l)
		}
	}
}

func TestOpenNoteDeletedUnderTheScreenGoesBackToTheList(t *testing.T) {
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	d := newDrv(t, 92, 30)
	d.addNote("707", "Doomed", "body")
	d.poll()
	d.keys("enter")
	if d.m.scr != scNote {
		t.Fatalf("not on the note:\n%s", d.view())
	}
	if res, err := d.other.Delete([]string{"n1"}, "", false, false); err != nil || res.Refused {
		t.Fatalf("%+v %v", res, err)
	}
	d.poll()
	if d.m.scr != scList || !strings.Contains(d.view(), "note was deleted") {
		t.Fatalf("screen %v:\n%s", d.m.scr, d.view())
	}
}
