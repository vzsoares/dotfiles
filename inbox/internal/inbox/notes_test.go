package inbox

import (
	"database/sql"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
	"unicode/utf8"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
)

func at(t *testing.T, stamp string) { t.Setenv("ZEN_INBOX_NOW", stamp) }

func addNote(t *testing.T, ib *Inbox, task, title string) Note {
	t.Helper()
	n, err := ib.AddNote(NoteInput{Task: task, Title: title, SessionID: "c1", Name: NoteSender})
	if err != nil {
		t.Fatal(err)
	}
	return n
}

func labels(t *testing.T, ib *Inbox, all bool) string {
	t.Helper()
	ns, err := ib.Notes(all)
	if err != nil {
		t.Fatal(err)
	}
	var out []string
	for _, n := range ns {
		out = append(out, n.Label())
	}
	return strings.Join(out, " ")
}

func TestNoteIDsIncreaseAndSurvivePrune(t *testing.T) {
	ib, _, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	a, b := addNote(t, ib, "707", "one"), addNote(t, ib, "", "two")
	if a.Label() != "n1" || b.Label() != "n2" {
		t.Fatalf("%s %s", a.Label(), b.Label())
	}
	if err := ib.MarkNotes([]int64{1, 2}, true); err != nil {
		t.Fatal(err)
	}
	at(t, "2026-02-15T00:00:00+00:00")
	c := addNote(t, ib, "", "three")
	if c.Label() != "n3" {
		t.Fatalf("id reused: %s", c.Label())
	}
	if got := labels(t, ib, true); got != "n3" {
		t.Fatalf("prune kept %q", got)
	}
}

func TestPruneOnlyReadOverThirtyDays(t *testing.T) {
	ib, _, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "old unread")
	addNote(t, ib, "", "old read")
	if err := ib.MarkNotes([]int64{2}, true); err != nil {
		t.Fatal(err)
	}
	at(t, "2026-01-20T00:00:00+00:00")
	addNote(t, ib, "", "recent read")
	if err := ib.MarkNotes([]int64{3}, true); err != nil {
		t.Fatal(err)
	}
	at(t, "2026-02-05T00:00:00+00:00")
	addNote(t, ib, "", "new")
	if got := labels(t, ib, true); got != "n4 n3 n1" {
		t.Fatalf("%q", got)
	}
}

func TestVisibleIsUnreadOrReadWithinADay(t *testing.T) {
	ib, _, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "a")
	addNote(t, ib, "", "b")
	addNote(t, ib, "", "c")
	if err := ib.MarkNotes([]int64{2, 3}, true); err != nil {
		t.Fatal(err)
	}
	at(t, "2026-01-01T23:59:00+00:00")
	if got := labels(t, ib, false); got != "n3 n2 n1" {
		t.Fatalf("%q", got)
	}
	at(t, "2026-01-02T00:01:00+00:00")
	if got := labels(t, ib, false); got != "n1" {
		t.Fatalf("%q", got)
	}
	if got := labels(t, ib, true); got != "n3 n2 n1" {
		t.Fatalf("--all %q", got)
	}
}

func TestMarkToggleAndMarkAll(t *testing.T) {
	ib, _, _ := open(t)
	addNote(t, ib, "", "a")
	addNote(t, ib, "", "b")
	if err := ib.MarkNotes([]int64{1}, true); err != nil {
		t.Fatal(err)
	}
	first, _ := ib.Note(1)
	if first.Unread() {
		t.Fatal("not read")
	}
	if err := ib.MarkNotes([]int64{1}, true); err != nil {
		t.Fatal(err)
	}
	if again, _ := ib.Note(1); again.ReadAt != first.ReadAt {
		t.Fatal("marking read again moved read_at")
	}
	if err := ib.MarkNotes([]int64{1}, false); err != nil {
		t.Fatal(err)
	}
	if n, _ := ib.Note(1); !n.Unread() {
		t.Fatal("not unread")
	}
	if err := ib.MarkNotes([]int64{1, 9}, true); code(err) != 2 {
		t.Fatalf("unknown id: %v", err)
	}
	if n, _ := ib.Note(1); !n.Unread() {
		t.Fatal("a refused mark changed a note")
	}
	if err := ib.MarkAllNotes(true); err != nil {
		t.Fatal(err)
	}
	ns, _ := ib.Notes(false)
	if Unread(ns) != 0 || len(ns) != 2 {
		t.Fatalf("%+v", ns)
	}
	if err := ib.MarkAllNotes(false); err != nil {
		t.Fatal(err)
	}
	ns, _ = ib.Notes(false)
	if Unread(ns) != 2 {
		t.Fatalf("%+v", ns)
	}
}

func TestNoteInputLimits(t *testing.T) {
	ib, _, _ := open(t)
	for _, in := range []NoteInput{
		{Title: " "},
		{Title: "two\nlines"},
		{Title: strings.Repeat("é", TitleMax+1)},
		{Title: "ok", Body: strings.Repeat("x", BodyMax+1)},
		{Title: "ok", Task: "bad task"},
	} {
		in.SessionID, in.Name = "c1", NoteSender
		if _, err := ib.AddNote(in); code(err) != 2 {
			t.Errorf("%q: %v", in.Title, err)
		}
	}
	if _, err := ib.AddNote(NoteInput{Title: strings.Repeat("é", TitleMax), Body: strings.Repeat("x", BodyMax),
		SessionID: "c1", Name: NoteSender}); err != nil {
		t.Fatal(err)
	}
	if _, err := ib.AddNote(NoteInput{Title: "hi", SessionID: "w1", Name: "worker"}); code(err) != 1 {
		t.Fatalf("non-chief: %v", err)
	}
}

func TestReplyOnceMarksReadAndFormats(t *testing.T) {
	ib, fake, _ := open(t)
	addNote(t, ib, "707", "Task done")
	res, err := ib.Reply(1, "thanks")
	if err != nil || !res.OK {
		t.Fatalf("%+v %v", res, err)
	}
	want := "[zen-inbox] Reply to your note n1 (#707 Task done):\nthanks"
	if len(fake.sends) != 1 || fake.sends[0] != [2]string{"c1", want} {
		t.Fatalf("%q", fake.sends)
	}
	n, _ := ib.Note(1)
	if n.Unread() || n.Delivery != "sent" || n.MessageID != "42" || fake.followed != 1 {
		t.Fatalf("%+v", n)
	}
	addNote(t, ib, "", "No task")
	if _, err := ib.Reply(2, " "); code(err) != 2 {
		t.Fatalf("blank reply: %v", err)
	}
	if _, err := ib.Reply(2, "ok"); err != nil {
		t.Fatal(err)
	}
	if got := fake.sends[1][1]; !strings.HasPrefix(got, "[zen-inbox] Reply to your note n2 (No task):\n") {
		t.Fatalf("%q", got)
	}
}

func TestReplyMessageTruncatesAtUTF8Boundary(t *testing.T) {
	n := Note{ID: 3, Task: "707", Title: "t"}
	msg := ReplyMessage(n, strings.Repeat("é", SendLimit()))
	if len(msg) > SendLimit() || !utf8.ValidString(msg) || !strings.HasPrefix(msg, ReplyHeader(n)+"\n") {
		t.Fatalf("%d bytes, valid %v", len(msg), utf8.ValidString(msg))
	}
	if short := ReplyMessage(n, "hi"); short != ReplyHeader(n)+"\nhi" {
		t.Fatalf("%q", short)
	}
}

func TestTwoRepliesAreDeliveredNumberedAndKeptInOrder(t *testing.T) {
	ib, fake, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "707", "Task done")
	if _, err := ib.Reply(1, "first"); err != nil {
		t.Fatal(err)
	}
	at(t, "2026-01-01T00:05:00+00:00")
	res, err := ib.Reply(1, "second")
	if err != nil || !res.OK {
		t.Fatalf("%+v %v", res, err)
	}
	want := [][2]string{
		{"c1", "[zen-inbox] Reply to your note n1 (#707 Task done):\nfirst"},
		{"c1", "[zen-inbox] Reply 2 to your note n1 (#707 Task done):\nsecond"},
	}
	if !slices.Equal(fake.sends, want) {
		t.Fatalf("%q", fake.sends)
	}
	n, _ := ib.Note(1)
	wantReplies := []NoteReply{{"first", "2026-01-01T00:00:00+00:00"}, {"second", "2026-01-01T00:05:00+00:00"}}
	if !slices.Equal(n.Replies, wantReplies) || n.Reply != "second" || n.Delivery != "sent" {
		t.Fatalf("%+v", n)
	}
}

func TestReplyWaitsForAFailedOrInFlightReply(t *testing.T) {
	ib, fake, _ := open(t)
	addNote(t, ib, "", "a")
	fake.fail = "session gone"
	if _, err := ib.Reply(1, "first"); err != nil {
		t.Fatal(err)
	}
	if _, err := ib.Reply(1, "second"); code(err) != 1 {
		t.Fatalf("reply over a failed one: %v", err)
	}
	fake.fail = ""
	if out, err := ib.RetryNotes("c1"); err != nil || len(out) != 1 || !out[0].OK {
		t.Fatalf("%+v %v", out, err)
	}
	if _, err := ib.Reply(1, "second"); err != nil {
		t.Fatal(err)
	}
	if n, _ := ib.Note(1); len(n.Replies) != 2 || n.Replies[1].Text != "second" {
		t.Fatalf("%+v", n.Replies)
	}
}

func TestRetriedSecondReplyKeepsItsNumber(t *testing.T) {
	ib, fake, _ := open(t)
	addNote(t, ib, "", "a")
	if _, err := ib.Reply(1, "first"); err != nil {
		t.Fatal(err)
	}
	fake.fail = "session gone"
	if _, err := ib.Reply(1, "second"); err != nil {
		t.Fatal(err)
	}
	fake.fail = ""
	if _, err := ib.RetryNote(1); err != nil {
		t.Fatal(err)
	}
	if got := fake.sends[len(fake.sends)-1][1]; !strings.HasPrefix(got, "[zen-inbox] Reply 2 to your note n1") {
		t.Fatalf("%q", got)
	}
}

func TestConcurrentRepliesAreNeverLost(t *testing.T) {
	ib, fake, path := open(t)
	addNote(t, ib, "", "race")
	other, err := Open(path, fake)
	if err != nil {
		t.Fatal(err)
	}
	defer other.Close()
	var wg sync.WaitGroup
	errs := make([]error, 2)
	for i, x := range []*Inbox{ib, other} {
		wg.Go(func() { _, errs[i] = x.Reply(1, "mine") })
	}
	wg.Wait()
	ok := 0
	for _, err := range errs {
		if err == nil {
			ok++
		}
	}
	n, _ := ib.Note(1)
	if ok == 0 || len(fake.sends) != ok || len(n.Replies) != ok {
		t.Fatalf("ok %d, sends %d, stored %d, errs %v", ok, len(fake.sends), len(n.Replies), errs)
	}
}

func TestFailedReplyKeptAndRetried(t *testing.T) {
	ib, fake, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "a")
	addNote(t, ib, "", "b")
	addNote(t, ib, "", "c")
	fake.fail = "session gone"
	res, err := ib.Reply(1, "first")
	if err != nil || res.OK {
		t.Fatalf("%+v %v", res, err)
	}
	n, _ := ib.Note(1)
	if n.Reply != "first" || n.DeliveryError != "session gone" || n.Delivery != "failed" || !n.Unread() {
		t.Fatalf("%+v", n)
	}
	// n2 is a fresh claim (in flight), n3 a crashed one.
	if err := ib.Exec("UPDATE notes SET reply = 'x', delivery = 'sending', claimed_at = ? WHERE id = 2",
		Stamp(Now())); err != nil {
		t.Fatal(err)
	}
	if err := ib.Exec("UPDATE notes SET reply = 'y', delivery = 'sending', claimed_at = ? WHERE id = 3",
		"2025-12-31T23:58:00+00:00"); err != nil {
		t.Fatal(err)
	}
	failed, _ := ib.FailedNotes()
	if len(failed) != 2 || failed[0].ID != 1 || failed[1].ID != 3 {
		t.Fatalf("%+v", failed)
	}
	fake.fail = ""
	out, err := ib.RetryNotes("c1")
	if err != nil || len(out) != 2 || !out[0].OK || !out[1].OK {
		t.Fatalf("%+v %v", out, err)
	}
	if n, _ := ib.Note(2); n.Delivery != "sending" {
		t.Fatalf("in-flight claim retried: %+v", n)
	}
	if n, _ := ib.Note(1); n.Delivery != "sent" || n.Unread() {
		t.Fatalf("%+v", n)
	}
	if out, _ := ib.RetryNotes("c1"); len(out) != 0 {
		t.Fatalf("%+v", out)
	}
}

func TestV4DumpMigratesToV5(t *testing.T) {
	dump, err := os.ReadFile("../../testdata/xver/v4.sql")
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "zen-flow.db")
	raw, err := sql.Open("sqlite", path)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := raw.Exec(string(dump)); err != nil {
		t.Fatal(err)
	}
	v4 := map[string]string{}
	counts := map[string]int{}
	for _, table := range []string{"decisions", "decision_options", "decision_briefs", "prod_actions", "decision_drafts"} {
		v4[table] = createSQL(t, raw, table)
		var n int
		if err := raw.QueryRow("SELECT COUNT(*) FROM " + table).Scan(&n); err != nil || n == 0 {
			t.Fatalf("%s: %d rows, %v", table, n, err)
		}
		counts[table] = n
	}
	_ = raw.Close()
	var wg sync.WaitGroup
	errs := make([]error, 4)
	for i := range errs {
		wg.Go(func() {
			ib, err := Open(path, &fakeAM{})
			if err == nil {
				_, err = ib.Notes(true)
				_ = ib.Close()
			}
			errs[i] = err
		})
	}
	wg.Wait()
	for _, err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	ib, err := Open(path, &fakeAM{})
	if err != nil {
		t.Fatal(err)
	}
	defer ib.Close()
	if v, _ := ib.userVersion(); v != SchemaVersion {
		t.Fatalf("user_version %d", v)
	}
	for table, want := range v4 {
		switch table {
		case "prod_actions":
			want = withCmd(want)
		case "decisions":
			want = withAdded(want)
		}
		if got := createSQL(t, ib.conn, table); got != want {
			t.Fatalf("%s changed:\n%s\n%s", table, got, want)
		}
		var n int
		if err := ib.conn.QueryRowContext(ctx, "SELECT COUNT(*) FROM "+table).Scan(&n); err != nil || n != counts[table] {
			t.Fatalf("%s: %d rows, want %d", table, n, counts[table])
		}
	}
	if d := get(t, ib, "9.1"); d.Prod == nil {
		t.Fatalf("%+v", d)
	}
	addNote(t, ib, "", "first")
}

func TestPruneKeepsUndeliveredReplies(t *testing.T) {
	ib, fake, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "read, reply failed")
	if err := ib.MarkNotes([]int64{1}, true); err != nil {
		t.Fatal(err)
	}
	fake.fail = "gone"
	if _, err := ib.Reply(1, "kept"); err != nil {
		t.Fatal(err)
	}
	at(t, "2026-03-01T00:00:00+00:00")
	addNote(t, ib, "", "new")
	if got := labels(t, ib, true); got != "n2 n1" {
		t.Fatalf("%q", got)
	}
}

func TestRetryKeepsRepliedAtAndMovesClaim(t *testing.T) {
	ib, fake, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "a")
	fake.fail = "session gone"
	if _, err := ib.Reply(1, "first"); err != nil {
		t.Fatal(err)
	}
	n, _ := ib.Note(1)
	if n.RepliedAt != "2026-01-01T00:00:00+00:00" || n.ClaimedAt != n.RepliedAt {
		t.Fatalf("%+v", n)
	}
	at(t, "2026-01-02T00:00:00+00:00")
	if _, err := ib.RetryNote(1); err != nil {
		t.Fatal(err)
	}
	n, _ = ib.Note(1)
	if n.RepliedAt != "2026-01-01T00:00:00+00:00" || n.ClaimedAt != "2026-01-02T00:00:00+00:00" {
		t.Fatalf("retry must move only the claim: %+v", n)
	}
}

func TestClaimExpiresAndReclaimsOnClaimedAt(t *testing.T) {
	ib, fake, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "a")
	// Replied long ago, claimed now: in flight, not stale.
	if err := ib.Exec("UPDATE notes SET reply = 'x', delivery = 'sending', replied_at = ?, claimed_at = ?"+
		" WHERE id = 1", "2025-12-01T00:00:00+00:00", "2026-01-01T00:00:00+00:00"); err != nil {
		t.Fatal(err)
	}
	if failed, _ := ib.FailedNotes(); len(failed) != 0 {
		t.Fatalf("a fresh claim is not stale: %+v", failed)
	}
	at(t, "2026-01-01T00:02:00+00:00")
	if failed, _ := ib.FailedNotes(); len(failed) != 1 {
		t.Fatalf("an expired claim is stale: %+v", failed)
	}
	out, err := ib.RetryNotes("c1")
	if err != nil || len(out) != 1 || !out[0].OK || len(fake.sends) != 1 {
		t.Fatalf("%+v %v", out, err)
	}
	n, _ := ib.Note(1)
	if n.RepliedAt != "2025-12-01T00:00:00+00:00" || n.ClaimedAt != "2026-01-01T00:02:00+00:00" {
		t.Fatalf("%+v", n)
	}
}

func TestV6DBMigratesToV7(t *testing.T) {
	path := filepath.Join(t.TempDir(), "zen-flow.db")
	raw, err := sql.Open("sqlite", path)
	if err != nil {
		t.Fatal(err)
	}
	for v := 1; v <= 6; v++ {
		for _, stmt := range strings.Split(Migrations[v], ";") {
			if strings.TrimSpace(stmt) != "" {
				if _, err := raw.Exec(stmt); err != nil {
					t.Fatal(err)
				}
			}
		}
	}
	for _, stmt := range []string{
		"PRAGMA user_version = 6",
		"INSERT INTO notes (task, session_id, session_name, title, created_at) VALUES ('', 'c1', 'chief', 'plain', '2026-01-01T00:00:00+00:00')",
		"INSERT INTO notes (task, session_id, session_name, title, created_at, reply, replied_at, delivery)" +
			" VALUES ('', 'c1', 'chief', 'sending', '2026-01-01T00:00:00+00:00', 'r', '2026-01-02T00:00:00+00:00', 'sending')",
		"INSERT INTO notes (task, session_id, session_name, title, created_at, reply, replied_at, delivery)" +
			" VALUES ('', 'c1', 'chief', 'sent', '2026-01-01T00:00:00+00:00', 'r', '2026-01-03T00:00:00+00:00', 'sent')",
	} {
		if _, err := raw.Exec(stmt); err != nil {
			t.Fatal(err)
		}
	}
	_ = raw.Close()
	var wg sync.WaitGroup
	errs := make([]error, 4)
	for i := range errs {
		wg.Go(func() {
			ib, err := Open(path, &fakeAM{})
			if err == nil {
				_, err = ib.Notes(true)
				_ = ib.Close()
			}
			errs[i] = err
		})
	}
	wg.Wait()
	for _, err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	for range 2 {
		ib, err := Open(path, &fakeAM{})
		if err != nil {
			t.Fatal(err)
		}
		if v, _ := ib.userVersion(); v != SchemaVersion {
			t.Fatalf("user_version %d", v)
		}
		ns, err := ib.Notes(true)
		if err != nil || len(ns) != 3 {
			t.Fatalf("%+v %v", ns, err)
		}
		want := map[string][2]string{
			"plain":   {"", ""},
			"sending": {"2026-01-02T00:00:00+00:00", "2026-01-02T00:00:00+00:00"},
			"sent":    {"2026-01-03T00:00:00+00:00", "2026-01-03T00:00:00+00:00"},
		}
		for _, n := range ns {
			if got := [2]string{n.RepliedAt, n.ClaimedAt}; got != want[n.Title] {
				t.Fatalf("%s: %v want %v", n.Title, got, want[n.Title])
			}
		}
		_ = ib.Close()
	}
}

func TestV6ClaimThroughRepliedAtIsNotStale(t *testing.T) {
	ib, _, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "a")
	if err := ib.Exec("UPDATE notes SET reply = 'x', delivery = 'sending', replied_at = ?, claimed_at = ''"+
		" WHERE id = 1", Stamp(Now())); err != nil {
		t.Fatal(err)
	}
	if failed, _ := ib.FailedNotes(); len(failed) != 0 {
		t.Fatalf("a v6 claim in flight is not stale: %+v", failed)
	}
}

func session(id, name, status string) am.Session {
	return am.Session{"id": id, "name": name, "status": status, "running": true}
}

func TestReplyGoesToTheLiveSessionByName(t *testing.T) {
	ib, fake, _ := open(t)
	addNote(t, ib, "", "a")
	fake.sessions = am.Sessions{session("c1", "chief", "dead"), session("c2", "chief", "idle")}
	res, err := ib.Reply(1, "hi")
	if err != nil || !res.OK || fake.sends[0][0] != "c2" {
		t.Fatalf("%+v %v %q", res, err, fake.sends)
	}
}

func TestReplyFallsBackToTheStoredIDOnlyWhileAlive(t *testing.T) {
	ib, fake, _ := open(t)
	addNote(t, ib, "", "a")
	addNote(t, ib, "", "b")
	fake.sessions = am.Sessions{session("c1", "renamed", "idle")}
	if res, err := ib.Reply(1, "hi"); err != nil || !res.OK || fake.sends[0][0] != "c1" {
		t.Fatalf("%+v %v %q", res, err, fake.sends)
	}
	fake.sessions = am.Sessions{session("c1", "renamed", "dead")}
	res, err := ib.Reply(2, "hi")
	if err != nil || res.OK || !strings.Contains(res.Error, "no live session named chief") || len(fake.sends) != 1 {
		t.Fatalf("%+v %v %q", res, err, fake.sends)
	}
	if n, _ := ib.Note(2); n.Delivery != "waiting" || !res.Waiting {
		t.Fatalf("%+v", n)
	}
}

func TestReplyRefusesSeveralLiveSessions(t *testing.T) {
	ib, fake, _ := open(t)
	addNote(t, ib, "", "a")
	fake.sessions = am.Sessions{session("c2", "chief", "idle"), session("c3", "chief", "idle")}
	res, err := ib.Reply(1, "hi")
	if err != nil || res.OK || !strings.Contains(res.Error, "2 live sessions") || len(fake.sends) != 0 {
		t.Fatalf("%+v %v %q", res, err, fake.sends)
	}
}

func TestRetryAfterWriteFailureDoesNotResend(t *testing.T) {
	ib, fake, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "a")
	// The send landed and its id was stored, but the sent mark never was.
	if err := ib.Exec("UPDATE notes SET reply = 'x', delivery = 'sending', claimed_at = ?,"+
		" message_id = '42' WHERE id = 1", "2025-12-31T23:58:00+00:00"); err != nil {
		t.Fatal(err)
	}
	fake.statuses = map[string]string{"42": "queued"}
	out, err := ib.RetryNotes("c1")
	if err != nil || len(out) != 1 || !out[0].OK || len(fake.sends) != 0 {
		t.Fatalf("%+v %v %q", out, err, fake.sends)
	}
	if n, _ := ib.Note(1); n.Delivery != "sent" || n.Unread() {
		t.Fatalf("%+v", n)
	}
}

func TestRetryResendsADroppedMessage(t *testing.T) {
	ib, fake, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "a")
	if err := ib.Exec("UPDATE notes SET reply = 'x', delivery = 'sending', claimed_at = ?,"+
		" message_id = '42' WHERE id = 1", "2025-12-31T23:58:00+00:00"); err != nil {
		t.Fatal(err)
	}
	fake.statuses = map[string]string{"42": "dropped"}
	out, err := ib.RetryNotes("c1")
	if err != nil || len(out) != 1 || !out[0].OK || len(fake.sends) != 1 {
		t.Fatalf("%+v %v %q", out, err, fake.sends)
	}
}

func TestRetryWithNothingFailedIsMarkedEmpty(t *testing.T) {
	ib, _, _ := open(t)
	_, err := ib.Retry("c1")
	var ie *Error
	if !errors.As(err, &ie) || ie.Code != 1 || !ie.Empty {
		t.Fatalf("%v", err)
	}
	if _, err := ib.Get("nope"); !errors.As(err, &ie) || ie.Empty {
		t.Fatalf("a missing decision is not an empty retry: %v", err)
	}
}

func TestV8ReplyMigratesIntoTheRepliesTable(t *testing.T) {
	path := filepath.Join(t.TempDir(), "zen-flow.db")
	raw, err := sql.Open("sqlite", path)
	if err != nil {
		t.Fatal(err)
	}
	for v := 1; v <= 8; v++ {
		for _, stmt := range strings.Split(Migrations[v], ";") {
			if strings.TrimSpace(stmt) != "" {
				if _, err := raw.Exec(stmt); err != nil {
					t.Fatal(err)
				}
			}
		}
	}
	for _, stmt := range []string{
		"PRAGMA user_version = 8",
		"INSERT INTO notes (task, session_id, session_name, title, created_at) VALUES ('', 'c1', 'chief', 'plain', '2026-01-01T00:00:00+00:00')",
		"INSERT INTO notes (task, session_id, session_name, title, created_at, reply, replied_at, claimed_at, delivery)" +
			" VALUES ('', 'c1', 'chief', 'sent', '2026-01-01T00:00:00+00:00', 'old', '2026-01-02T00:00:00+00:00', '2026-01-02T00:00:00+00:00', 'sent')",
	} {
		if _, err := raw.Exec(stmt); err != nil {
			t.Fatal(err)
		}
	}
	_ = raw.Close()
	at(t, "2026-01-03T00:00:00+00:00")
	ib, err := Open(path, &fakeAM{})
	if err != nil {
		t.Fatal(err)
	}
	defer ib.Close()
	if v, _ := ib.userVersion(); v != SchemaVersion {
		t.Fatalf("user_version %d", v)
	}
	n, err := ib.Note(2)
	if err != nil || !slices.Equal(n.Replies, []NoteReply{{"old", "2026-01-02T00:00:00+00:00"}}) || n.Reply != "old" {
		t.Fatalf("%+v %v", n, err)
	}
	if plain, _ := ib.Note(1); len(plain.Replies) != 0 {
		t.Fatalf("%+v", plain)
	}
	if _, err := ib.Reply(2, "new"); err != nil {
		t.Fatal(err)
	}
	if n, _ = ib.Note(2); len(n.Replies) != 2 || n.Replies[0].Text != "old" || n.Replies[1].Text != "new" {
		t.Fatalf("%+v", n.Replies)
	}
}

func TestPruneDropsTheRepliesOfPrunedNotes(t *testing.T) {
	ib, _, _ := open(t)
	at(t, "2026-01-01T00:00:00+00:00")
	addNote(t, ib, "", "old")
	if _, err := ib.Reply(1, "x"); err != nil {
		t.Fatal(err)
	}
	at(t, "2026-03-01T00:00:00+00:00")
	addNote(t, ib, "", "new")
	var n int
	if err := ib.conn.QueryRowContext(ctx, "SELECT COUNT(*) FROM note_replies").Scan(&n); err != nil || n != 0 {
		t.Fatalf("%d rows, %v", n, err)
	}
}

func TestWaitingChatSendsOnceErroredChiefIsRunning(t *testing.T) {
	ib, fake, _ := open(t)
	addNote(t, ib, "", "a")
	fake.sessions = am.Sessions{session("c1", "chief", "dead")}
	if res, err := ib.Reply(1, "hi"); err != nil || !res.Waiting {
		t.Fatalf("%+v %v", res, err)
	}
	fake.sessions = am.Sessions{session("c1", "chief", "errored")}
	pass(t, ib)
	if len(fake.sends) != 1 || fake.sends[0][0] != "c1" {
		t.Fatalf("%q", fake.sends)
	}
}

// grantRows is expr over note_grants by id, one row per line.
func grantRows(t *testing.T, ib *Inbox, expr string) string {
	t.Helper()
	rows, err := ib.conn.QueryContext(ctx, "SELECT "+expr+" FROM note_grants ORDER BY id")
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	var out []string
	for rows.Next() {
		var v string
		if err := rows.Scan(&v); err != nil {
			t.Fatal(err)
		}
		out = append(out, v)
	}
	return strings.Join(out, "\n")
}

func grant(t *testing.T, ib *Inbox, sid, task string, ttl time.Duration) Grant {
	t.Helper()
	g, err := ib.IssueGrant(GrantInput{SessionID: sid, Task: task, IssuedBy: "user", TTL: ttl})
	if err != nil {
		t.Fatal(err)
	}
	return g
}

func TestGrantLetsASessionPostOnce(t *testing.T) {
	ib, _, _ := open(t)
	at(t, "2026-12-17T06:00:00+00:00")
	g := grant(t, ib, "r1", "", GrantTTL)
	if g.Label() != "g1" || g.ExpiresAt != "2026-12-17T18:00:00+00:00" {
		t.Fatalf("%+v", g)
	}
	n, err := ib.AddNote(NoteInput{Title: "06h report", SessionID: "r1", Name: "report-06-1217"})
	if err != nil || n.SessionName != "report-06-1217" {
		t.Fatalf("%+v %v", n, err)
	}
	if got := grantRows(t, ib, "(used_at != '') || '|' || note_id"); got != "1|1" {
		t.Fatalf("%q", got)
	}
	_, err = ib.AddNote(NoteInput{Title: "again", SessionID: "r1", Name: "report-06-1217"})
	if code(err) != 1 || !strings.Contains(err.Error(), "needs a grant from zen-report or chief") {
		t.Fatalf("second use: %v", err)
	}
}

func TestGrantExpiresAndIsScoped(t *testing.T) {
	ib, _, _ := open(t)
	at(t, "2026-12-17T06:00:00+00:00")
	grant(t, ib, "a1", "", time.Hour)
	grant(t, ib, "t1", "707", time.Hour)
	if _, err := ib.AddNote(NoteInput{Title: "x", SessionID: "b1", Name: "b"}); code(err) != 1 {
		t.Fatalf("B used A's grant: %v", err)
	}
	if _, err := ib.AddNote(NoteInput{Task: "708", Title: "x", SessionID: "t1", Name: "t"}); code(err) != 1 {
		t.Fatalf("task grant on another task: %v", err)
	}
	if _, err := ib.AddNote(NoteInput{Task: "707", Title: "x", SessionID: "t1", Name: "t"}); err != nil {
		t.Fatal(err)
	}
	at(t, "2026-12-17T07:00:00+00:00")
	if _, err := ib.AddNote(NoteInput{Title: "x", SessionID: "a1", Name: "a"}); code(err) != 1 {
		t.Fatalf("expired grant: %v", err)
	}
}

func TestIssueGrantInputChecks(t *testing.T) {
	ib, _, _ := open(t)
	for _, in := range []GrantInput{
		{SessionID: " ", TTL: time.Hour},
		{SessionID: "r1", TTL: 0},
		{SessionID: "r1", Task: "bad task", TTL: time.Hour},
	} {
		if _, err := ib.IssueGrant(in); code(err) != 2 {
			t.Errorf("%+v: %v", in, err)
		}
	}
}

func TestNotePrunesUsedAndExpiredGrants(t *testing.T) {
	ib, _, _ := open(t)
	at(t, "2026-12-17T06:00:00+00:00")
	grant(t, ib, "r1", "", time.Hour)
	grant(t, ib, "x1", "", time.Hour)
	grant(t, ib, "live", "", 12*time.Hour)
	if _, err := ib.AddNote(NoteInput{Title: "x", SessionID: "r1", Name: "r"}); err != nil {
		t.Fatal(err)
	}
	at(t, "2026-12-17T08:00:00+00:00")
	addNote(t, ib, "", "chief note")
	if got := grantRows(t, ib, "session_id"); got != "live" {
		t.Fatalf("kept %q", got)
	}
	if got := labels(t, ib, false); got != "n2 n1" {
		t.Fatalf("chief notes changed: %q", got)
	}
}
