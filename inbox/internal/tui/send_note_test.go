package tui

import (
	"strings"
	"testing"

	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
)

// noteSkipFixture answers 7.1, skips 7.2 and 7.3, and stops on the review.
func noteSkipFixture(t *testing.T) *drv {
	t.Helper()
	d := newDrv(t, 92, 29)
	for range 3 {
		d.ask("7", "s1", "Which way?", "left", "right")
	}
	d.openWalk()
	d.keys("a", "s", "s")
	if d.m.scr != scReview {
		t.Fatalf("expected review, got %d", d.m.scr)
	}
	return d
}

func (d *drv) sendNote(note string) {
	d.keys("n")
	if d.m.scr != scReviewNote {
		d.t.Fatalf("no note prompt: screen %d", d.m.scr)
	}
	d.keys(note, "ctrl+d")
}

func TestNoteSendWithSkipsDeliversNow(t *testing.T) {
	d := noteSkipFixture(t)
	d.sendNote("go ahead")
	if len(d.am.sends) != 1 {
		t.Fatalf("sends %v", d.am.sends)
	}
	msg := d.am.sends[0][1]
	for _, want := range []string{"7.1 Which way? → a: left", "7.2 Which way? → closed by your note (no option picked)",
		"7.3 Which way? → closed by your note (no option picked)", "\nNote: go ahead"} {
		if !strings.Contains(msg, want) {
			t.Errorf("message lacks %q:\n%s", want, msg)
		}
	}
	if n := strings.Count(msg, "go ahead"); n != 1 || strings.Contains(msg, "Left open") {
		t.Errorf("note %d times or Left open present:\n%s", n, msg)
	}
	if got := d.get("7.1").Delivery; got != "sent" {
		t.Errorf("7.1 delivery %q", got)
	}
	if want := "sent 1 answer + your note to spec-s1; 2 closed by note"; d.m.flash != want {
		t.Errorf("flash %q, want %q", d.m.flash, want)
	}
}

func TestNoteSendClosesSkipped(t *testing.T) {
	d := noteSkipFixture(t)
	d.sendNote("go ahead")
	for _, id := range []string{"7.2", "7.3"} {
		s := d.get(id)
		if s.Status != "answered" || s.AnswerKind != "note" || s.Note != "go ahead" || s.Delivery != "sent" {
			t.Errorf("%s = %+v", id, s)
		}
	}
	d.poll()
	if open := d.m.sessionOpen(); len(open) != 0 {
		t.Fatalf("panel open %v", open)
	}
}

func TestPlainSendWithSkipsStillHolds(t *testing.T) {
	d := noteSkipFixture(t)
	d.sendNote("")
	if len(d.am.sends) != 0 {
		t.Fatalf("sends %v", d.am.sends)
	}
	if got := d.get("7.1").Delivery; got != "held" {
		t.Errorf("7.1 delivery %q", got)
	}
	for _, id := range []string{"7.2", "7.3"} {
		if s := d.get(id); s.Status != "open" {
			t.Errorf("%s = %+v", id, s)
		}
	}
}

func TestNoteWithAllSkippedClosesThem(t *testing.T) {
	d := newDrv(t, 92, 29)
	d.ask("7", "s1", "First?", "x", "y")
	d.ask("7", "s1", "Second?", "x", "y")
	d.openWalk()
	d.keys("s", "s")
	d.sendNote("need a day")
	if len(d.am.sends) != 1 || d.am.sends[0][0] != "s1" {
		t.Fatalf("sends %v", d.am.sends)
	}
	msg := d.am.sends[0][1]
	for _, want := range []string{"7.1 First? → closed by your note", "7.2 Second? → closed by your note", "\nNote: need a day"} {
		if !strings.Contains(msg, want) {
			t.Errorf("message lacks %q:\n%s", want, msg)
		}
	}
	for _, id := range []string{"7.1", "7.2"} {
		if s := d.get(id); s.Status != "answered" || s.AnswerKind != "note" || s.Delivery != "sent" {
			t.Errorf("%s = %+v", id, s)
		}
	}
	if want := "sent your note to spec-s1; 2 closed by note"; d.m.flash != want {
		t.Errorf("flash %q, want %q", d.m.flash, want)
	}
}

func TestNoteSendRetryDoesNotDuplicate(t *testing.T) {
	d := noteSkipFixture(t)
	d.am.fail = "session refused the message"
	d.sendNote("go ahead")
	for _, id := range []string{"7.1", "7.2", "7.3"} {
		if got := d.get(id).Delivery; got != "failed" {
			t.Fatalf("%s delivery %q", id, got)
		}
	}
	d.am.fail = ""
	res, err := d.ib.Retry("s1")
	if err != nil || !res.OK {
		t.Fatalf("retry %+v %v", res, err)
	}
	if retried := d.am.sends[1][1]; !strings.Contains(retried, "Note: go ahead") ||
		!strings.Contains(retried, "7.2 Which way? → closed by your note") || strings.Contains(retried, "Left open") {
		t.Errorf("retried message:\n%s", retried)
	}
	if _, err := d.ib.Retry("s1"); err == nil {
		t.Fatal("a second retry found something to send")
	}
	if len(d.am.sends) != 2 {
		t.Fatalf("sends %d, want 1 failed + 1 retry", len(d.am.sends))
	}
}

func TestNoteWithAllSkippedFailedSendSaysSo(t *testing.T) {
	d := newDrv(t, 92, 29)
	d.ask("7", "s1", "First?", "x", "y")
	d.openWalk()
	d.keys("s")
	d.am.fail = "session refused the message"
	d.sendNote("need a day")
	if s := d.get("7.1"); s.Status != "answered" || s.Delivery != "failed" {
		t.Errorf("7.1 = %+v", s)
	}
	d.am.fail = ""
	res, err := d.ib.Retry("s1")
	if err != nil || !res.OK {
		t.Fatalf("retry %+v %v", res, err)
	}
	if msg := d.am.sends[len(d.am.sends)-1][1]; !strings.Contains(msg, "Note: need a day") {
		t.Errorf("retried message:\n%s", msg)
	}
	if _, err := d.ib.Retry("s1"); err == nil {
		t.Fatal("a second retry found something to send")
	}
}

func TestNoteSendLeavesProdAndManualOpen(t *testing.T) {
	d := newDrvWith(t, 92, 29, userPanel)
	d.ask("7", "s1", "Plain?", "x", "y")
	man, err := d.other.Ask(inbox.AskInput{Task: "7", Question: "Rotate?", Body: "run it", Manual: true,
		SessionID: "s1", Name: "spec-s1", Title: "Rotate"})
	if err != nil {
		t.Fatal(err)
	}
	prod, err := d.other.AskProd(inbox.AskInput{Task: "7", SessionID: "s1", Name: "spec-s1"}, prodWant())
	if err != nil {
		t.Fatal(err)
	}
	d.openWalk()
	d.keys("s", "s", "s")
	d.sendNote("later")
	if s := d.get("7.1"); s.Status != "answered" || s.AnswerKind != "note" {
		t.Errorf("plain = %+v", s)
	}
	for _, id := range []string{man.ID, prod.ID} {
		if s := d.get(id); s.Status != "open" || s.AnswerKind != "" {
			t.Errorf("%s = %+v", id, s)
		}
	}
	if len(d.am.sends) != 1 {
		t.Fatalf("sends %v", d.am.sends)
	}
	msg := d.am.sends[0][1]
	if !strings.Contains(msg, "Left open: "+man.ID) || strings.Contains(msg, prod.ID) {
		t.Errorf("message:\n%s", msg)
	}
}

func TestNoteSendAmendedSkipStaysOpen(t *testing.T) {
	d := noteSkipFixture(t)
	q := "Which road?"
	if _, err := d.other.Amend("7.2", "s1", false, inbox.AmendInput{Question: &q, Options: []string{"up", "down"}}); err != nil {
		t.Fatal(err)
	}
	d.sendNote("go ahead")
	if s := d.get("7.2"); s.Status != "open" {
		t.Errorf("amended 7.2 closed: %+v", s)
	}
	if s := d.get("7.3"); s.Status != "answered" || s.AnswerKind != "note" {
		t.Errorf("7.3 = %+v", s)
	}
	if d.m.scr != scWalk || !strings.Contains(d.view(), "7.2 amended; shown again") {
		t.Fatalf("amended ask not asked again:\n%s", d.view())
	}
}

func TestNotePromptNamesClosures(t *testing.T) {
	d := noteSkipFixture(t)
	d.keys("n")
	if v := d.view(); !strings.Contains(v, "note for 1 answer; closes skipped 7.2, 7.3 (optional)") {
		t.Fatalf("prompt:\n%s", v)
	}
}

func TestNoteWithOnlyProdSkippedSaysItStayedOpen(t *testing.T) {
	d := newDrvWith(t, 92, 29, userPanel)
	prod := d.askProd("s1")
	d.openWalk()
	d.keys("s")
	d.sendNote("later")
	if len(d.am.sends) != 0 || d.get(prod).Status != "open" {
		t.Fatalf("sends %v, ask %+v", d.am.sends, d.get(prod))
	}
	if !strings.Contains(d.m.flash, prod+" left open") {
		t.Errorf("flash %q", d.m.flash)
	}
}
