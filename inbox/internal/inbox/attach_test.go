package inbox

import (
	"database/sql"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/vzsoares/dotfiles/inbox/internal/attach"
)

// home points HOME at a temp dir, so copies never land in the real one.
func home(t *testing.T) string {
	t.Helper()
	h := t.TempDir()
	t.Setenv("HOME", h)
	return h
}

func pic(t *testing.T, dir, name string, n int) string {
	t.Helper()
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	p := filepath.Join(dir, name)
	if err := os.WriteFile(p, []byte(strings.Repeat("x", n)), 0o644); err != nil {
		t.Fatal(err)
	}
	return p
}

func askWith(ib *Inbox, task string, paths ...string) (Decision, error) {
	return ib.Ask(AskInput{Task: task, Question: "Q?", Options: []string{"a", "b"}, SessionID: "s1", Name: "spec-s1", Attach: paths})
}

func TestAskAttachCopiesAndLists(t *testing.T) {
	h := home(t)
	ib, _, _ := open(t)
	src := t.TempDir()
	d, err := askWith(ib, "5", pic(t, src, "list-before.png", 4), pic(t, src, "flow.mmd", 2))
	if err != nil {
		t.Fatal(err)
	}
	as, err := ib.Attachments(d.ID)
	if err != nil || len(as) != 2 || as[0].Name != "list-before.png" || as[0].Kind != "image" ||
		as[1].Kind != "diagram" || as[0].Bytes != 4 || as[0].Missing() {
		t.Fatalf("%+v %v", as, err)
	}
	want := filepath.Join(attach.Root(h), "d5.1", "list-before.png")
	if as[0].Path != want {
		t.Fatalf("%s, want %s", as[0].Path, want)
	}
	if err := os.Remove(want); err != nil {
		t.Fatal(err)
	}
	as, _ = ib.Attachments(d.ID)
	if !as[0].Missing() || as[1].Missing() {
		t.Fatalf("a vanished copy shows missing, the rest stays: %+v", as)
	}
}

func TestRefusedAttachLeavesNothingBehind(t *testing.T) {
	h := home(t)
	ib, _, _ := open(t)
	src := t.TempDir()
	good := pic(t, src, "ok.png", 1)
	for name, bad := range map[string]string{
		"missing": filepath.Join(src, "nope.png"),
		"type":    pic(t, src, "x.txt", 1),
		"big":     pic(t, src, "big.png", attach.MaxFile+1),
	} {
		_, err := askWith(ib, "5", good, bad)
		if err == nil || code(err) != 2 || !strings.Contains(err.Error(), filepath.Base(bad)) {
			t.Fatalf("%s: %v", name, err)
		}
		if _, err := ib.AddNote(NoteInput{Title: "t", Name: NoteSender, SessionID: "c1", Attach: []string{good, bad}}); code(err) != 2 {
			t.Fatalf("%s note: %v", name, err)
		}
	}
	if n := count(t, ib, "SELECT COUNT(*) FROM decisions") + count(t, ib, "SELECT COUNT(*) FROM notes") +
		count(t, ib, "SELECT COUNT(*) FROM attachments"); n != 0 {
		t.Fatalf("%d rows left", n)
	}
	if _, err := os.Stat(attach.Root(h)); !os.IsNotExist(err) {
		t.Fatal("files left behind")
	}
}

func TestNoteAttachAndSameNamesSurvive(t *testing.T) {
	home(t)
	ib, _, _ := open(t)
	src := t.TempDir()
	n, err := ib.AddNote(NoteInput{Title: "t", Name: NoteSender, SessionID: "c1",
		Attach: []string{pic(t, filepath.Join(src, "1"), "s.png", 1), pic(t, filepath.Join(src, "2"), "s.png", 2)}})
	if err != nil {
		t.Fatal(err)
	}
	as, err := ib.Attachments(n.Label())
	if err != nil || len(as) != 2 || as[0].Name != "s.png" || as[1].Name != "s-2.png" || as[0].Path == as[1].Path {
		t.Fatalf("%+v %v", as, err)
	}
	bare, err := ib.Attachments("1")
	if err != nil || len(bare) != 2 {
		t.Fatalf("bare note number: %v", err)
	}
}

func TestAttachLaterAndCapsCountWhatIsHeld(t *testing.T) {
	home(t)
	ib, _, _ := open(t)
	src := t.TempDir()
	d, err := askWith(ib, "5")
	if err != nil {
		t.Fatal(err)
	}
	var paths []string
	for i := 0; i < attach.MaxCount; i++ {
		paths = append(paths, pic(t, src, string(rune('a'+i))+".png", 1))
	}
	added, err := ib.Attach(d.ID, "s1", false, paths)
	if err != nil || len(added) != attach.MaxCount {
		t.Fatalf("%v %v", added, err)
	}
	if _, err := ib.Attach(d.ID, "s1", false, []string{pic(t, src, "z.png", 1)}); code(err) != 2 || !strings.Contains(err.Error(), "z.png") {
		t.Fatalf("a 13th file: %v", err)
	}
	if as, _ := ib.Attachments(d.ID); len(as) != attach.MaxCount {
		t.Fatal(len(as))
	}
	if _, err := ib.Attachments("5.9"); code(err) != 2 {
		t.Fatalf("unknown ask: %v", err)
	}
	if _, err := ib.Attachments("n77"); code(err) != 2 {
		t.Fatalf("unknown note: %v", err)
	}
	if _, err := ib.Attachments("c1"); code(err) != 2 {
		t.Fatalf("chat: %v", err)
	}
}

func TestAmendAttach(t *testing.T) {
	home(t)
	ib, _, _ := open(t)
	src := t.TempDir()
	d, _ := askWith(ib, "5")
	before, _ := ib.Get(d.ID)
	if _, err := ib.Amend(d.ID, "s1", false, AmendInput{Attach: []string{pic(t, src, "a.png", 1)}}); err != nil {
		t.Fatal(err)
	}
	as, _ := ib.Attachments(d.ID)
	if len(as) != 1 {
		t.Fatalf("%+v", as)
	}
	got, _ := ib.Get(d.ID)
	want := before
	want.Amended, want.Rev, want.UpdatedAt = true, before.Rev+1, got.UpdatedAt
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("amend --attach changes only amended, rev and the files:\n got %+v\nwant %+v", got, want)
	}
	if _, err := ib.Amend(d.ID, "s1", false, AmendInput{Question: p("New?"), Attach: []string{filepath.Join(src, "no.png")}}); code(err) != 2 {
		t.Fatal(err)
	}
	if got, _ := ib.Get(d.ID); got.Question != "Q?" {
		t.Fatal("a refused attach must not amend")
	}
}

func TestPurgeRemovesCopiesOnlyInsideTheOwnerFolder(t *testing.T) {
	h := home(t)
	ib, _, _ := open(t)
	src := t.TempDir()
	d, _ := askWith(ib, "5", pic(t, src, "a.png", 1))
	other, _ := askWith(ib, "6", pic(t, src, "b.png", 1))
	outside := pic(t, t.TempDir(), "precious.png", 1)
	if err := ib.Exec("UPDATE attachments SET path = ? WHERE owner = 'd5.1'", outside); err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{d.ID, other.ID} {
		if _, err := ib.Answer(id, p("a"), nil, "", nil); err != nil {
			t.Fatal(err)
		}
	}
	del(t, ib, []string{d.ID}, "", false, false)
	if _, err := os.Stat(filepath.Join(attach.Root(h), "d5.1")); err != nil {
		t.Fatal("a hide must keep the copies")
	}
	del(t, ib, []string{d.ID}, "", true, true)
	if _, err := os.Stat(filepath.Join(attach.Root(h), "d5.1")); err != nil {
		t.Fatal("a dry run removed files")
	}
	del(t, ib, []string{d.ID}, "", true, false)
	if _, err := os.Stat(filepath.Join(attach.Root(h), "d5.1")); err != nil {
		t.Fatal("a stored path outside the folder was the only row; the folder holds nothing of it")
	}
	if _, err := os.Stat(outside); err != nil {
		t.Fatal("purge touched a stored path outside the attach folder")
	}
	if _, err := os.Stat(filepath.Join(attach.Root(h), "d6.1", "b.png")); err != nil {
		t.Fatal("another item's copies went")
	}
	if n := count(t, ib, "SELECT COUNT(*) FROM attachments"); n != 1 {
		t.Fatalf("%d rows", n)
	}
}

func TestPurgeNoteTaskSweepRemovesNoteCopies(t *testing.T) {
	h := home(t)
	ib, _, _ := open(t)
	n, err := ib.AddNote(NoteInput{Task: "9", Title: "t", Name: NoteSender, SessionID: "c1", Attach: []string{pic(t, t.TempDir(), "a.png", 1)}})
	if err != nil {
		t.Fatal(err)
	}
	del(t, ib, nil, "9", true, false)
	if _, err := os.Stat(filepath.Join(attach.Root(h), n.Label())); !os.IsNotExist(err) {
		t.Fatal("note copies stay")
	}
	if c := count(t, ib, "SELECT COUNT(*) FROM attachments"); c != 0 {
		t.Fatal(c)
	}
}

func TestOldReadNotePruneRemovesItsCopies(t *testing.T) {
	h := home(t)
	ib, _, _ := open(t)
	n, err := ib.AddNote(NoteInput{Title: "old", Name: NoteSender, SessionID: "c1", Attach: []string{pic(t, t.TempDir(), "a.png", 1)}})
	if err != nil {
		t.Fatal(err)
	}
	if err := ib.Exec("UPDATE notes SET read_at = ? WHERE id = ?", Stamp(Now().Add(-KeepFor-time.Hour)), n.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := ib.AddNote(NoteInput{Title: "new", Name: NoteSender, SessionID: "c1"}); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(attach.Root(h), n.Label())); !os.IsNotExist(err) {
		t.Fatal("pruned note's copies stay")
	}
	if c := count(t, ib, "SELECT COUNT(*) FROM attachments"); c != 0 {
		t.Fatal(c)
	}
}

func TestV18DBMigratesToV19KeepingEveryRow(t *testing.T) {
	home(t)
	path := filepath.Join(t.TempDir(), "zen-flow.db")
	raw, err := sql.Open("sqlite", path)
	if err != nil {
		t.Fatal(err)
	}
	for v := 1; v <= 18; v++ {
		for _, stmt := range strings.Split(Migrations[v], ";") {
			if strings.TrimSpace(stmt) == "" {
				continue
			}
			if _, err := raw.Exec(stmt); err != nil {
				t.Fatalf("v%d: %v", v, err)
			}
		}
	}
	for _, stmt := range []string{
		"PRAGMA user_version = 18",
		"INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, created_at, updated_at)" +
			" VALUES ('7.1', '7', 1, 0, 's1', 'spec-s1', 'Q?', 'x', 'x')",
		"INSERT INTO decision_options VALUES ('7.1', 'a', 'x'), ('7.1', 'b', 'y')",
		"INSERT INTO notes (task, session_id, session_name, title, created_at) VALUES ('7', 'c1', 'chief', 'n', 'x')",
		"INSERT INTO note_grants (session_id, issued_by, created_at, expires_at) VALUES ('s1', 'user', 'x', 'y')",
	} {
		if _, err := raw.Exec(stmt); err != nil {
			t.Fatal(err)
		}
	}
	_ = raw.Close()
	ib, err := Open(path, &fakeAM{})
	if err != nil {
		t.Fatal(err)
	}
	defer ib.Close()
	if v, _ := ib.userVersion(); v != 19 {
		t.Fatalf("user_version %d", v)
	}
	for table, want := range map[string]int{"decisions": 1, "decision_options": 2, "notes": 1, "note_grants": 1, "attachments": 0} {
		if got := count(t, ib, "SELECT COUNT(*) FROM "+table); got != want {
			t.Fatalf("%s: %d rows, want %d", table, got, want)
		}
	}
	if as, err := ib.Attachments("7.1"); err != nil || len(as) != 0 {
		t.Fatalf("%v %v", as, err)
	}
	if _, err := ib.Attach("n1", "c1", false, []string{pic(t, t.TempDir(), "a.png", 1)}); err != nil {
		t.Fatal(err)
	}
}

func TestPurgeUsesStoredPathsUnderAnotherHome(t *testing.T) {
	home(t)
	ib, _, _ := open(t)
	d, _ := askWith(ib, "5", pic(t, t.TempDir(), "a.png", 1))
	as, _ := ib.Attachments(d.ID)
	t.Setenv("HOME", t.TempDir())
	if _, err := ib.Answer(d.ID, p("a"), nil, "", nil); err != nil {
		t.Fatal(err)
	}
	del(t, ib, []string{d.ID}, "", true, false)
	if _, err := os.Stat(as[0].Path); !os.IsNotExist(err) {
		t.Fatal("copy written under the earlier HOME stays")
	}
	if _, err := os.Stat(filepath.Dir(as[0].Path)); !os.IsNotExist(err) {
		t.Fatal("empty owner folder stays")
	}
}

func TestPurgeLeavesAForeignRowAlone(t *testing.T) {
	home(t)
	ib, _, _ := open(t)
	d, _ := askWith(ib, "5", pic(t, t.TempDir(), "a.png", 1))
	foreign := pic(t, filepath.Join(t.TempDir(), "attach", "d9.9"), "f.png", 1)
	if err := ib.Exec("UPDATE attachments SET path = ?", foreign); err != nil {
		t.Fatal(err)
	}
	if _, err := ib.Answer(d.ID, p("a"), nil, "", nil); err != nil {
		t.Fatal(err)
	}
	del(t, ib, []string{d.ID}, "", true, false)
	if _, err := os.Stat(foreign); err != nil {
		t.Fatal("a row pointing into another owner's folder deleted that file")
	}
}

func TestAttachOwnershipAndRev(t *testing.T) {
	home(t)
	ib, _, _ := open(t)
	src := t.TempDir()
	d, _ := askWith(ib, "5")
	b4, _ := ib.Get(d.ID)
	if _, err := ib.Attach(d.ID, "s2", false, []string{pic(t, src, "a.png", 1)}); code(err) != 1 {
		t.Fatalf("another session: %v", err)
	}
	if _, err := ib.Attach(d.ID, "", false, []string{pic(t, src, "a.png", 1)}); code(err) != 1 {
		t.Fatalf("no session: %v", err)
	}
	if _, err := ib.Attach(d.ID, "s2", true, []string{pic(t, src, "a.png", 1)}); err != nil {
		t.Fatalf("force: %v", err)
	}
	after, _ := ib.Get(d.ID)
	if after.Rev != b4.Rev+1 || after.Amended != b4.Amended {
		t.Fatalf("rev %d -> %d, amended %v", b4.Rev, after.Rev, after.Amended)
	}
	if _, err := ib.Answer(d.ID, p("a"), nil, "", nil); err != nil {
		t.Fatal(err)
	}
	if _, err := ib.Attach(d.ID, "s1", true, []string{pic(t, src, "b.png", 1)}); code(err) != 1 {
		t.Fatalf("a closed ask: %v", err)
	}
	n, _ := ib.AddNote(NoteInput{Title: "t", Name: NoteSender, SessionID: "c1"})
	if _, err := ib.Attach(n.Label(), "s1", false, []string{pic(t, src, "c.png", 1)}); code(err) != 1 {
		t.Fatalf("another session's note: %v", err)
	}
	if _, err := ib.Attach(n.Label(), "c1", false, []string{pic(t, src, "c.png", 1)}); err != nil {
		t.Fatal(err)
	}
}

// failAfterCopy makes the next write after the copies fail, so the call
// rolls back with files already on disk.
func TestFailedWriteRemovesOnlyItsOwnCopies(t *testing.T) {
	h := home(t)
	ib, _, _ := open(t)
	src := t.TempDir()
	d, _ := askWith(ib, "5", pic(t, src, "keep.png", 1))
	folder := filepath.Join(attach.Root(h), "d5.1")
	if err := ib.Exec("CREATE TRIGGER boom BEFORE UPDATE ON decisions BEGIN SELECT RAISE(ABORT, 'boom'); END"); err != nil {
		t.Fatal(err)
	}
	if _, err := ib.Attach(d.ID, "s1", false, []string{pic(t, src, "new.png", 1)}); err == nil {
		t.Fatal("expected the trigger to fail the call")
	}
	if _, err := os.Stat(filepath.Join(folder, "new.png")); !os.IsNotExist(err) {
		t.Fatal("the rolled-back copy stays")
	}
	if _, err := os.Stat(filepath.Join(folder, "keep.png")); err != nil {
		t.Fatal("a file this call did not create was removed")
	}
	if as, _ := ib.Attachments(d.ID); len(as) != 1 {
		t.Fatalf("%+v", as)
	}

	if err := ib.Exec("DROP TRIGGER boom"); err != nil {
		t.Fatal(err)
	}
	if err := ib.Exec("CREATE TRIGGER boom2 BEFORE INSERT ON decision_briefs BEGIN SELECT RAISE(ABORT, 'boom'); END"); err != nil {
		t.Fatal(err)
	}
	_, err := ib.Ask(AskInput{Task: "6", Question: "Q?", Options: []string{"a", "b"}, SessionID: "s1", Name: "x",
		Title: "t", Attach: []string{pic(t, src, "z.png", 1)}})
	if err == nil {
		t.Fatal("expected the trigger to fail the ask")
	}
	if _, err := os.Stat(filepath.Join(attach.Root(h), "d6.1", "z.png")); !os.IsNotExist(err) {
		t.Fatal("the failed ask's copy stays")
	}
	if n := count(t, ib, "SELECT COUNT(*) FROM decisions WHERE task = '6'"); n != 0 {
		t.Fatal(n)
	}
}
