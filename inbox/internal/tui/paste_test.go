package tui

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	tea "github.com/charmbracelet/bubbletea"

	"github.com/vzsoares/dotfiles/inbox/internal/attach"
	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
)

type pasteDrv struct {
	*drv
	home, src string
	read      clipReader
}

// newPasteDrv runs the panel on a private HOME with a fake clipboard.
func newPasteDrv(t *testing.T, w, h int) *pasteDrv {
	t.Helper()
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("ZEN_INBOX_NOW", pinnedNow)
	t.Setenv("SSH_CONNECTION", "")
	t.Setenv("SSH_TTY", "")
	p := &pasteDrv{drv: newDrv(t, w, h), home: home, src: t.TempDir()}
	p.m.paste.reader = func(ctx context.Context, dir string) (clipData, error) { return p.read(ctx, dir) }
	p.read = func(context.Context, string) (clipData, error) { return clipData{}, nil }
	return p
}

func (p *pasteDrv) file(name string, size int) string {
	p.t.Helper()
	path := filepath.Join(p.src, name)
	if err := os.WriteFile(path, make([]byte, size), 0o644); err != nil {
		p.t.Fatal(err)
	}
	return path
}

func (p *pasteDrv) paste(text string) {
	p.send(tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune(text), Paste: true})
}

func (p *pasteDrv) drafts() []string {
	p.t.Helper()
	dirs, _ := filepath.Glob(filepath.Join(attach.Root(p.home), "draft", "*"))
	var out []string
	for _, d := range dirs {
		fs, _ := os.ReadDir(d)
		for _, f := range fs {
			out = append(out, filepath.Join(d, f.Name()))
		}
	}
	return out
}

func (p *pasteDrv) allDirs() []string {
	dirs, _ := filepath.Glob(filepath.Join(attach.Root(p.home), "draft", "*"))
	return dirs
}

func TestPastePathsTable(t *testing.T) {
	src := t.TempDir()
	mk := func(name string) string {
		p := filepath.Join(src, name)
		if err := os.WriteFile(p, []byte("x"), 0o644); err != nil {
			t.Fatal(err)
		}
		return p
	}
	plain, spaced, paren, uni := mk("a.png"), mk("my shot.png"), mk("x (1).png"), mk("café ü.txt")
	home := t.TempDir()
	if err := os.WriteFile(filepath.Join(home, "h.txt"), nil, 0o644); err != nil {
		t.Fatal(err)
	}
	esc := func(s string) string { return strings.NewReplacer(" ", `\ `, "(", `\(`, ")", `\)`).Replace(s) }
	cases := []struct {
		name, in string
		want     []string
	}{
		{"plain", plain, []string{plain}},
		{"single quoted", "'" + spaced + "'", []string{spaced}},
		{"double quoted", `"` + spaced + `"`, []string{spaced}},
		{"escaped spaces", esc(spaced), []string{spaced}},
		{"escaped parens", esc(paren), []string{paren}},
		{"bare path with spaces", spaced, []string{spaced}},
		{"file url", "file://" + strings.ReplaceAll(spaced, " ", "%20"), []string{spaced}},
		{"file url utf8", "file://" + src + "/caf%C3%A9%20%C3%BC.txt", []string{uni}},
		{"file url localhost", "file://localhost" + plain, []string{plain}},
		{"tilde", "~/h.txt", []string{filepath.Join(home, "h.txt")}},
		{"newlines", plain + "\n" + spaced + "\r\n", []string{plain, spaced}},
		{"unescaped spaces", plain + " " + esc(spaced) + " '" + paren + "'", []string{plain, spaced, paren}},
		{"twice is once", plain + "\n" + plain, []string{plain}},
		{"one bad entry", plain + "\n" + filepath.Join(src, "nope.png"), nil},
		{"bad among spaces", plain + " " + filepath.Join(src, "nope.png"), nil},
		{"relative", "a.png", nil},
		{"tilde alone", "~", nil},
		{"missing", filepath.Join(src, "nope.png"), nil},
		{"prose", "see the file please", nil},
		{"empty", "", nil},
		{"blank", " \n ", nil},
		{"open quote", "'" + plain, nil},
		{"remote url", "file://host" + plain, nil},
		{"http url", "https://example.com/a.png", nil},
		{"escape code", plain + "\x1b[31m", nil},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got, ok := pastePaths(c.in, home)
			if ok != (c.want != nil) || strings.Join(got, "|") != strings.Join(c.want, "|") {
				t.Fatalf("pastePaths(%q) = %q, %v; want %q", c.in, got, ok, c.want)
			}
		})
	}
}

func TestPastePathsAFolderCountsAsAPath(t *testing.T) {
	dir := t.TempDir()
	got, ok := pastePaths(dir, "")
	if !ok || len(got) != 1 {
		t.Fatalf("%q %v", got, ok)
	}
}

func TestChipShowsNameAndSizeAndReceiverGetsTheAttachedLine(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	shot := p.file("shot.png", 214*1024)
	doc := p.file("notes.txt", 10)
	p.keys("c", "look at ")
	p.paste(shot + "\n" + doc)
	box := p.m.chiefTA.Value()
	for _, want := range []string{"[Image #1: shot.png · 214 KB]", "[File #2: notes.txt · 10 B]"} {
		if !strings.Contains(box, want) {
			t.Fatalf("no chip %q in %q", want, box)
		}
	}
	p.keys("thanks")
	if !strings.Contains(p.view(), "[Image #1: shot.png · 214 KB]") {
		t.Fatalf("chip not on screen:\n%s", p.view())
	}
	files := p.drafts()
	if len(files) != 2 {
		t.Fatalf("copies: %v", files)
	}
	st, _ := os.Stat(files[0])
	dir, _ := os.Stat(filepath.Dir(files[0]))
	if st.Mode().Perm() != 0o600 || dir.Mode().Perm() != 0o700 {
		t.Fatalf("modes %v %v", st.Mode().Perm(), dir.Mode().Perm())
	}
	p.keys("ctrl+d")
	d1 := filepath.Join(filepath.Dir(files[0]), "notes.txt")
	d2 := filepath.Join(filepath.Dir(files[0]), "shot.png")
	want := "look at\n[Attached: " + d2 + " (214 KB)]\n" + "[Attached: " + d1 + " (10 B)]\nthanks"
	if len(p.am.chiefs) != 1 || p.am.chiefs[0] != want {
		t.Fatalf("receiver got\n%q\nwant\n%q", p.am.chiefs, want)
	}
	if len(p.drafts()) != 2 {
		t.Fatalf("a send must keep the copies: %v", p.drafts())
	}
	p.keys("c")
	if p.m.chiefTA.Value() != "" || len(p.m.paste.boxes) != 0 {
		t.Fatalf("chips came back after a send: %q", p.m.chiefTA.Value())
	}
}

func TestAWrongGuessIsPlainTextAndCostsNothing(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	ok := p.file("a.png", 5)
	bad := ok + "\n" + filepath.Join(p.src, "gone.png")
	p.keys("c")
	p.paste(bad)
	if got := p.m.chiefTA.Value(); got != strings.ReplaceAll(bad, "\n", "") && got != bad {
		t.Fatalf("paste changed: %q", got)
	}
	if strings.Contains(p.m.chiefTA.Value(), "[File") || len(p.allDirs()) != 0 {
		t.Fatalf("a chip or folder came from a wrong guess: %q %v", p.m.chiefTA.Value(), p.allDirs())
	}
}

func TestBackspaceRemovesTheChipAndItsCopy(t *testing.T) {
	for _, w := range []int{92, 24} {
		p := newPasteDrv(t, w, 29)
		p.keys("c", "é ")
		p.paste(p.file("zażółć shot.png", 2048))
		if len(p.drafts()) != 1 {
			t.Fatalf("width %d: %v", w, p.drafts())
		}
		p.keys("backspace")
		if got := p.m.chiefTA.Value(); got != "é " {
			t.Fatalf("width %d: chip left %q", w, got)
		}
		if len(p.drafts()) != 0 || len(p.allDirs()) != 0 {
			t.Fatalf("width %d: copy or folder left: %v %v", w, p.drafts(), p.allDirs())
		}
	}
}

func TestEditedLabelIsPlainTextAndLosesItsCopy(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c")
	p.paste(p.file("a.png", 5))
	p.keys("left", "left", "X")
	p.keys("ctrl+d")
	if len(p.am.chiefs) != 1 || strings.Contains(p.am.chiefs[0], "[Attached") {
		t.Fatalf("sent %q", p.am.chiefs)
	}
	if len(p.drafts()) != 0 {
		t.Fatalf("copy of a broken chip kept: %v", p.drafts())
	}
}

func TestDiscardingTheMessageRemovesItsFolder(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c")
	p.paste(p.file("a.png", 5))
	p.keys("esc")
	if len(p.drafts()) != 1 {
		t.Fatalf("esc keeps the chief draft and its copy: %v", p.drafts())
	}
	p.m.chiefTA.Reset()
	p.pollKeep()
	if len(p.allDirs()) != 0 {
		t.Fatalf("folder left after the text was discarded: %v", p.allDirs())
	}
}

func TestAFailedSendKeepsTextChipsAndFiles(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.am.chiefErr = "chief is busy"
	p.keys("c", "hi ")
	p.paste(p.file("a.png", 5))
	before := p.m.chiefTA.Value()
	p.keys("ctrl+d")
	if p.m.scr != scChief || p.m.chiefTA.Value() != before || len(p.drafts()) != 1 {
		t.Fatalf("failed send lost something: scr %d %q %v", p.m.scr, p.m.chiefTA.Value(), p.drafts())
	}
	p.keys("backspace", "backspace")
	if len(p.drafts()) != 0 {
		t.Fatalf("chip removal after a failed send must delete the copy: %v", p.drafts())
	}
	p.paste(p.file("b.png", 5))
	p.am.chiefErr = ""
	p.keys("ctrl+d")
	if len(p.am.chiefs) != 1 || !strings.Contains(p.am.chiefs[0], "[Attached: ") || len(p.drafts()) != 1 {
		t.Fatalf("retry: %q %v", p.am.chiefs, p.drafts())
	}
}

func TestCapRefusalNamesTheFileAndInsertsNothing(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c")
	p.paste(p.file("big.bin", attach.MaxFile+1))
	if !strings.Contains(p.view(), "not pasted: big.bin: over the per-file cap (10 MiB)") {
		t.Fatalf("no refusal line:\n%s", p.view())
	}
	if p.m.chiefTA.Value() != "" || len(p.allDirs()) != 0 {
		t.Fatalf("refusal inserted or copied: %q %v", p.m.chiefTA.Value(), p.allDirs())
	}
	p.keys("x")
	if strings.Contains(p.view(), "not pasted") {
		t.Fatalf("line stays after the next key:\n%s", p.view())
	}
}

func TestCountAndTotalCapsCountTheWholeMessage(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c")
	for i := range attach.MaxCount {
		p.paste(p.file(string(rune('a'+i))+".txt", 10))
	}
	if len(p.drafts()) != attach.MaxCount {
		t.Fatalf("%d copies", len(p.drafts()))
	}
	p.paste(p.file("extra.txt", 10))
	if !strings.Contains(p.view(), "extra.txt: over the file count cap (12 files)") || len(p.drafts()) != attach.MaxCount {
		t.Fatalf("13th file:\n%s", p.view())
	}
	q := newPasteDrv(t, 92, 29)
	q.keys("c")
	q.paste(q.file("a.bin", attach.MaxFile) + "\n" + q.file("b.bin", attach.MaxFile))
	q.paste(q.file("c.bin", attach.MaxFile))
	if !strings.Contains(q.view(), "c.bin: over the total size cap (25 MiB)") || len(q.drafts()) != 2 {
		t.Fatalf("total cap:\n%s", q.view())
	}
}

func TestADirectoryAndADanglingLinkAreRefused(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c")
	p.paste(p.src)
	if !strings.Contains(p.view(), "not a regular file") || p.m.chiefTA.Value() != "" {
		t.Fatalf("directory:\n%s", p.view())
	}
	link := filepath.Join(p.src, "dangling.png")
	if err := os.Symlink(filepath.Join(p.src, "nowhere"), link); err != nil {
		t.Fatal(err)
	}
	p.keys("x")
	p.paste(link)
	if !strings.Contains(p.view(), "dangling.png: missing") || strings.Contains(p.m.chiefTA.Value(), "[File") {
		t.Fatalf("dangling:\n%s", p.view())
	}
	if len(p.allDirs()) != 0 {
		t.Fatalf("folder for a refusal: %v", p.allDirs())
	}
}

func TestCtrlVReadsTheClipboardOffTheUIThread(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	release := make(chan struct{})
	p.read = func(_ context.Context, dir string) (clipData, error) {
		<-release
		png := filepath.Join(dir, "clip.png")
		return clipData{image: png}, os.WriteFile(png, make([]byte, 3000), 0o644)
	}
	p.keys("c")
	_, cmd := p.m.Update(tea.KeyMsg{Type: tea.KeyCtrlV})
	if cmd == nil || !strings.Contains(p.view(), "reading clipboard…") {
		t.Fatalf("no busy line:\n%s", p.view())
	}
	p.keys("typed meanwhile")
	if !strings.Contains(p.m.chiefTA.Value(), "typed meanwhile") {
		t.Fatalf("box blocked while reading")
	}
	close(release)
	p.send(cmd())
	if !strings.Contains(p.m.chiefTA.Value(), "[Image #1: screenshot-120000.png · 3 KB]") {
		t.Fatalf("no image chip: %q\n%s", p.m.chiefTA.Value(), p.view())
	}
	if strings.Contains(p.view(), "reading clipboard") {
		t.Fatalf("busy line stays:\n%s", p.view())
	}
	if len(p.drafts()) != 1 {
		t.Fatalf("copies %v", p.drafts())
	}
}

func TestEmptyBracketedPasteReadsTheClipboardToo(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.read = func(context.Context, string) (clipData, error) {
		return clipData{files: []string{p.file("f.txt", 7)}}, nil
	}
	p.keys("c")
	p.paste("")
	if !strings.Contains(p.m.chiefTA.Value(), "[File #1: f.txt · 7 B]") {
		t.Fatalf("%q", p.m.chiefTA.Value())
	}
}

func TestClipboardTextAndFailuresAreLines(t *testing.T) {
	cases := []struct {
		name string
		data clipData
		err  error
		ssh  bool
		line string
		box  string
	}{
		{"text", clipData{text: "copied words"}, nil, false, "", "copied words"},
		{"none", clipData{}, nil, false, "nothing to paste: the clipboard has no image, file or text", ""},
		{"none over ssh", clipData{}, nil, true, "over ssh this reads the Mac's clipboard, not yours: paste a path instead", ""},
		{"timeout", clipData{}, errClipTimeout, false, "clipboard read timed out after 5 s", ""},
		{"exit", clipData{}, errors.New("osascript exited 1: no window server"), false, "clipboard read failed: osascript exited 1: no window server", ""},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			p := newPasteDrv(t, 140, 29)
			if c.ssh {
				t.Setenv("SSH_TTY", "/dev/pts/1")
			}
			p.read = func(context.Context, string) (clipData, error) { return c.data, c.err }
			p.keys("c")
			p.send(tea.KeyMsg{Type: tea.KeyCtrlV})
			if c.line != "" && !strings.Contains(p.text(), c.line) {
				t.Fatalf("no line %q:\n%s", c.line, p.view())
			}
			if p.m.chiefTA.Value() != c.box {
				t.Fatalf("box %q", p.m.chiefTA.Value())
			}
		})
	}
}

func TestClipboardTextThatIsAPathBecomesAChip(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	f := p.file("p.png", 9)
	p.read = func(context.Context, string) (clipData, error) { return clipData{text: f}, nil }
	p.keys("c")
	p.send(tea.KeyMsg{Type: tea.KeyCtrlV})
	if !strings.Contains(p.m.chiefTA.Value(), "[Image #1: p.png · 9 B]") {
		t.Fatalf("%q", p.m.chiefTA.Value())
	}
}

// startRead runs the first ctrl+v of a box and returns the read to finish.
func (p *pasteDrv) startRead() tea.Cmd {
	_, cmd := p.m.Update(tea.KeyMsg{Type: tea.KeyCtrlV})
	return cmd
}

func (p *pasteDrv) imageRead(release chan struct{}, made *string) {
	p.read = func(_ context.Context, dir string) (clipData, error) {
		<-release
		png := filepath.Join(dir, "clip.png")
		*made = dir
		return clipData{image: png}, os.WriteFile(png, make([]byte, 100), 0o644)
	}
}

func TestAReadFinishingAfterTheBoxClosedIsDropped(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	release, made := make(chan struct{}), ""
	p.imageRead(release, &made)
	p.keys("c")
	cmd := p.startRead()
	p.keys("esc")
	p.keys("c")
	close(release)
	p.send(cmd())
	if p.m.chiefTA.Value() != "" || len(p.allDirs()) != 0 {
		t.Fatalf("dropped read landed: %q %v", p.m.chiefTA.Value(), p.allDirs())
	}
	if _, err := os.Stat(made); !os.IsNotExist(err) {
		t.Fatalf("temp copy left: %s", made)
	}
}

func TestAReadFinishingInAnotherBoxNeverLandsThere(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	release, made := make(chan struct{}), ""
	p.imageRead(release, &made)
	p.keys("c")
	cmd := p.startRead()
	p.keys("esc")
	p.addNote("707", "merged", "body")
	p.poll()
	p.keys("enter", "f")
	if p.m.scr != scReply {
		t.Fatalf("screen %d", p.m.scr)
	}
	close(release)
	p.send(cmd())
	if p.m.ta.Value() != "" || p.m.chiefTA.Value() != "" || len(p.allDirs()) != 0 {
		t.Fatalf("read crossed boxes: %q %q", p.m.ta.Value(), p.m.chiefTA.Value())
	}
}

func TestAReadFinishingAfterASendIsDropped(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	release, made := make(chan struct{}), ""
	p.imageRead(release, &made)
	p.keys("c", "hello")
	cmd := p.startRead()
	p.keys("ctrl+d")
	close(release)
	p.send(cmd())
	if len(p.am.chiefs) != 1 || strings.Contains(p.am.chiefs[0], "Attached") || len(p.allDirs()) != 0 {
		t.Fatalf("late read joined a sent message: %q %v", p.am.chiefs, p.allDirs())
	}
	p.keys("c")
	if p.m.chiefTA.Value() != "" {
		t.Fatalf("late read landed in the next message: %q", p.m.chiefTA.Value())
	}
}

func TestOnlyOneReadAtATime(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	release, made := make(chan struct{}), ""
	p.imageRead(release, &made)
	p.keys("c")
	first := p.startRead()
	if second := p.startRead(); second != nil {
		t.Fatal("a second read started")
	}
	close(release)
	p.send(first())
	if strings.Count(p.m.chiefTA.Value(), "[Image") != 1 {
		t.Fatalf("%q", p.m.chiefTA.Value())
	}
}

func TestEveryBoxTakesAPaste(t *testing.T) {
	cases := []struct {
		name string
		open func(d *drv)
		scr  screen
		val  func(m *Model) string
		chip bool
	}{
		{"free", func(d *drv) { d.ask("7", "s1", "Q?", "a", "b"); d.poll(); d.keys("enter", "enter", "f") }, scFree, func(m *Model) string { return m.ta.Value() }, true},
		{"reply", func(d *drv) { d.addNote("707", "merged", "body"); d.poll(); d.keys("enter", "f") }, scReply, func(m *Model) string { return m.ta.Value() }, true},
		{"chief", func(d *drv) { d.keys("c") }, scChief, func(m *Model) string { return m.chiefTA.Value() }, true},
		{"review note", func(d *drv) { d.reviewAtThree(); d.keys("n") }, scReviewNote, func(m *Model) string { return m.ti.Value() }, true},
		{"refile", func(d *drv) {
			d.addNote("", "loose", "")
			d.poll()
			d.cursorTo("loose")
			d.keys("T", "ctrl+u")
		}, scRefile, func(m *Model) string { return m.ti.Value() }, false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			p := newPasteDrv(t, 92, 29)
			c.open(p.drv)
			if p.m.scr != c.scr {
				t.Fatalf("screen %d\n%s", p.m.scr, p.view())
			}
			p.paste(p.file("a.png", 5))
			if got := strings.Contains(c.val(p.m), "[Image #1: a.png"); got != c.chip {
				t.Fatalf("chip %v in %q\n%s", got, c.val(p.m), p.view())
			}
			if !c.chip && !strings.Contains(p.view(), "a task takes text, not files") {
				t.Fatalf("no refusal:\n%s", p.view())
			}
			p.paste("plain words")
			if !strings.Contains(c.val(p.m), "plain words") {
				t.Fatalf("plain paste lost: %q", c.val(p.m))
			}
		})
	}
}

func TestReplyAndFreeAndNoteSendTheAttachedLine(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.addNote("707", "merged", "body")
	p.poll()
	p.keys("enter", "f", "see ")
	p.paste(p.file("r.txt", 4))
	p.keys("ctrl+d")
	if len(p.am.sends) != 1 || !strings.Contains(p.am.sends[0][1], "\n[Attached: "+p.home) || !strings.HasSuffix(p.am.sends[0][1], "r.txt (4 B)]") {
		t.Fatalf("reply: %q", p.am.sends)
	}
	if !strings.Contains(p.am.sends[0][1], "see\n[Attached:") {
		t.Fatalf("label not on its own line: %q", p.am.sends[0][1])
	}

	q := newPasteDrv(t, 92, 29)
	id := q.ask("7", "s1", "Q?", "a", "b")
	q.poll()
	q.keys("enter", "enter", "f")
	q.paste(q.file("answer.txt", 4))
	q.keys("ctrl+d")
	got := q.m.p.staged[id].Text
	if !strings.HasPrefix(got, "[Attached: "+q.home) || !strings.HasSuffix(got, "answer.txt (4 B)]") {
		t.Fatalf("free answer: %q", got)
	}
	if len(q.drafts()) != 1 {
		t.Fatalf("a staged answer keeps its copy: %v", q.drafts())
	}

	r := newPasteDrv(t, 92, 29)
	r.reviewAtThree()
	r.keys("n", "ok ")
	r.paste(r.file("n.txt", 4))
	r.keys("ctrl+d")
	if len(r.am.sends) == 0 || !strings.Contains(r.am.sends[0][1], "ok\n[Attached: "+r.home) {
		t.Fatalf("review note %q", r.am.sends)
	}
}

func TestFreeEscKeepsTheCopyTheDraftPointsAt(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	id := p.ask("7", "s1", "Q?", "a", "b")
	p.poll()
	p.keys("enter", "enter", "f")
	p.paste(p.file("keep.txt", 4))
	p.keys("esc")
	if !strings.Contains(p.m.drafts[id].Text, "[Attached: ") {
		t.Fatalf("draft text %q", p.m.drafts[id].Text)
	}
	p.keys("enter", "enter", "f")
	p.pollKeep()
	if len(p.drafts()) != 1 {
		t.Fatalf("copy of a saved draft was removed: %v", p.drafts())
	}
}

func TestHostileFileNamesStayOneSafeLine(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	names := []string{
		"a[b].png",
		"x\x1b[31mred\x1b[0m.txt",
		"t\x1b]0;pwned\x07.txt",
		"c\u202etxt.exe",
		"tab\there.txt",
		"c1\u009bK.txt",
	}
	p.keys("c")
	for _, n := range names {
		src := filepath.Join(p.src, n)
		if err := os.WriteFile(src, []byte("x"), 0o644); err != nil {
			t.Fatalf("write %q: %v", n, err)
		}
		p.paste(src)
	}
	nl := filepath.Join(p.src, "line\nbreak.txt")
	if err := os.WriteFile(nl, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	p.read = func(context.Context, string) (clipData, error) { return clipData{files: []string{nl}}, nil }
	p.send(tea.KeyMsg{Type: tea.KeyCtrlV})
	names = append(names, "line\nbreak.txt")
	if got := len(p.drafts()); got != len(names) {
		t.Fatalf("%d copies for %d files: %q\n%s", got, len(names), p.m.chiefTA.Value(), p.view())
	}
	p.keys("ctrl+d")
	if len(p.am.chiefs) != 1 {
		t.Fatalf("sent %q", p.am.chiefs)
	}
	lines := strings.Split(p.am.chiefs[0], "\n")
	if len(lines) != len(names) {
		t.Fatalf("%d lines for %d files:\n%q", len(lines), len(names), p.am.chiefs[0])
	}
	for _, l := range lines {
		body := strings.TrimSuffix(strings.TrimPrefix(l, "[Attached: "), " (1 B)]")
		if !strings.HasPrefix(l, "[Attached: ") || !strings.HasSuffix(l, " (1 B)]") || strings.ContainsAny(filepath.Base(body), "[]") {
			t.Fatalf("broken line %q", l)
		}
		for _, r := range l {
			if r < 0x20 || (r >= 0x7f && r < 0xa0) || r == 0x202e {
				t.Fatalf("control character in %q", l)
			}
		}
	}
}

func TestHostileNamesNeverReachTheScreenRaw(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c")
	src := filepath.Join(p.src, "t\x1b]0;pwned\x07\x1b[2Jx.txt")
	if err := os.WriteFile(src, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	p.paste(src)
	v := p.view()
	for _, bad := range []string{"\x1b]0;", "\x1b[2J", "\x07"} {
		if strings.Contains(v, bad) {
			t.Fatalf("%q reached the screen:\n%q", bad, v)
		}
	}
	big := filepath.Join(p.src, "big\x1b[31m.bin")
	if err := os.WriteFile(big, make([]byte, attach.MaxFile+1), 0o644); err != nil {
		t.Fatal(err)
	}
	p.keys("x")
	p.paste(big)
	v = p.view()
	if !strings.Contains(v, "not pasted") || strings.Contains(v, "\x1b[31m") {
		t.Fatalf("refusal line unsafe:\n%q", v)
	}
}

func TestTwelveLongPathsFitTheSendLimit(t *testing.T) {
	long := strings.Repeat("n", 100)
	p := newPasteDrv(t, 92, 29)
	p.home = filepath.Join(p.home, strings.Repeat("h", 80))
	t.Setenv("HOME", p.home)
	p.keys("c", "context ")
	for i := range attach.MaxCount {
		p.paste(p.file(long+string(rune('a'+i))+".txt", 5))
	}
	text := p.m.paste.boxes[&p.m.chiefTA].expand(p.m.chiefTA.Value())
	if limit := inbox.SendLimit() - inbox.SendMargin; len(text) >= limit {
		t.Fatalf("12 long paths take %d of %d bytes", len(text), limit)
	}
	p.keys("ctrl+d")
	if len(p.am.chiefs) != 1 || strings.Count(p.am.chiefs[0], "[Attached: ") != attach.MaxCount {
		t.Fatalf("sent %q", p.am.chiefs)
	}
	for _, l := range strings.Split(p.am.chiefs[0], "\n")[1:] {
		if !strings.HasPrefix(l, "[Attached: "+p.home) || !strings.HasSuffix(l, " (5 B)]") {
			t.Fatalf("cut line %q", l)
		}
	}
}

func TestAReplyThatWouldBeCutIsRefusedHere(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.addNote("707", "merged", "body")
	p.poll()
	p.keys("enter", "f")
	p.paste(p.file("tail.txt", 5))
	p.m.ta.InsertString(strings.Repeat("w ", 4100))
	p.keys("ctrl+d")
	if len(p.am.sends) != 0 || p.m.scr != scReply || !strings.Contains(p.text(), "over the") {
		t.Fatalf("cut reply went out or no line:\n%s", p.view())
	}
}

func TestAChiefMessageOverTheLimitStaysInTheBox(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c")
	p.paste(p.file("tail.txt", 5))
	p.m.chiefTA.InsertString(strings.Repeat("w ", 4100))
	p.keys("ctrl+d")
	if len(p.am.chiefs) != 0 || p.m.scr != scChief || !strings.Contains(p.m.chiefTA.Value(), "[File #1") || len(p.drafts()) != 1 {
		t.Fatalf("refused send lost the chip: scr %d\n%s", p.m.scr, p.view())
	}
}

func TestWithoutPasteABoxIsAsBefore(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c", "plain ")
	p.paste("just words")
	p.keys("ctrl+d")
	if len(p.am.chiefs) != 1 || p.am.chiefs[0] != "plain just words" || len(p.allDirs()) != 0 || len(p.m.paste.boxes) != 0 {
		t.Fatalf("%q %v", p.am.chiefs, p.allDirs())
	}
}

func TestPruneDraftsRemovesOldFoldersOnly(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	root := attach.Root(home)
	old, err := attach.NewDraft(root, time.Date(2026, 1, 1, 0, 0, 0, 0, time.UTC))
	if err != nil {
		t.Fatal(err)
	}
	fresh, _ := attach.NewDraft(root, time.Date(2026, 12, 20, 0, 0, 0, 0, time.UTC))
	other := filepath.Join(root, "n12")
	_ = os.MkdirAll(other, 0o700)
	pruneDrafts(time.Date(2026, 12, 22, 0, 0, 0, 0, time.UTC))
	for dir, want := range map[string]bool{old: false, fresh: true, other: true} {
		if _, err := os.Stat(dir); (err == nil) != want {
			t.Fatalf("%s exists=%v want %v", dir, err == nil, want)
		}
	}
}

func TestAChiplessSendDropsAReadInFlight(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	release, made := make(chan struct{}), ""
	p.imageRead(release, &made)
	p.keys("c", "only text")
	cmd := p.startRead()
	p.keys("ctrl+d")
	close(release)
	p.send(cmd())
	if p.m.chiefTA.Value() != "" || len(p.allDirs()) != 0 {
		t.Fatalf("late read joined a sent message: %q %v", p.m.chiefTA.Value(), p.allDirs())
	}
}

func TestQuitCancelsTheRead(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	stopped := make(chan struct{})
	p.read = func(ctx context.Context, _ string) (clipData, error) {
		<-ctx.Done()
		close(stopped)
		return clipData{}, ctx.Err()
	}
	p.keys("c")
	cmd := p.startRead()
	go cmd()
	p.send(tea.KeyMsg{Type: tea.KeyCtrlC})
	select {
	case <-stopped:
	case <-time.After(2 * time.Second):
		t.Fatal("quit left the read running")
	}
}

func TestOneEditedLabelCanBeUndone(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c")
	p.paste(p.file("a.png", 5))
	p.keys("left", "left", "X")
	if len(p.drafts()) != 1 {
		t.Fatalf("copy deleted on a typo: %v", p.drafts())
	}
	p.keys("backspace")
	p.keys("ctrl+d")
	if len(p.am.chiefs) != 1 || !strings.Contains(p.am.chiefs[0], "[Attached: ") {
		t.Fatalf("undone typo lost the file: %q", p.am.chiefs)
	}
}

func TestARefusedReplyThenResetLeavesNoFolder(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.addNote("707", "merged", "body")
	p.poll()
	p.keys("enter", "f")
	p.paste(p.file("a.png", 5))
	p.m.sendText(&p.m.ta)
	p.m.scr = scNote
	p.pollKeep()
	p.m.ta.Reset()
	p.pollKeep()
	if len(p.allDirs()) != 0 {
		t.Fatalf("folder left after a send that did not happen: %v", p.allDirs())
	}
}

func TestChipCapsCountAttachedLinesAlreadyInTheBox(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.keys("c")
	p.m.chiefTA.SetValue(strings.Repeat("[Attached: /x/y (1 B)]\n", attach.MaxCount))
	p.paste(p.file("one.txt", 1))
	if !strings.Contains(p.view(), "over the file count cap") || len(p.allDirs()) != 0 {
		t.Fatalf("%s", p.view())
	}
}

func TestSavingAFreeAnswerOverTheLimitIsRefused(t *testing.T) {
	p := newPasteDrv(t, 92, 29)
	p.ask("7", "s1", "Q?", "a", "b")
	p.poll()
	p.keys("enter", "enter", "f")
	p.paste(p.file("a.png", 5))
	p.m.ta.InsertString(strings.Repeat("w ", 3000))
	p.keys("esc")
	if p.m.scr != scFree || !strings.Contains(p.text(), "over the") {
		t.Fatalf("saved a cut answer:\n%s", p.view())
	}
}
