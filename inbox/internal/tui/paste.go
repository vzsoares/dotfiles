package tui

import (
	"context"
	"errors"
	"fmt"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/charmbracelet/bubbles/textarea"
	tea "github.com/charmbracelet/bubbletea"

	"github.com/vzsoares/dotfiles/inbox/internal/attach"
	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
	"github.com/vzsoares/dotfiles/inbox/internal/pyfmt"
	"github.com/vzsoares/dotfiles/inbox/internal/view"
)

const (
	readingLine = "reading clipboard…"
	emptyLine   = "nothing to paste: the clipboard has no image, file or text"
	sshLine     = "over ssh this reads the Mac's clipboard, not yours: paste a path instead"
	maxPasted   = 64
	// sendReserve is what a header takes of the send limit where the
	// store does not check the message itself.
	sendReserve = 1000
	labelName   = 48
)

// pasteChip is one pasted file: label is what the box shows, path the copy
// in the draft folder the receiver reads.
type pasteChip struct {
	label, path string
	bytes       int64
}

// pasteBox is the draft of one text box: a folder per message and its chips.
// sending keeps the copies when the chips leave the box on a send; kept
// keeps them for good (a saved or staged answer points at them). scr is the
// box the chips were pasted in.
type pasteBox struct {
	dir           string
	chips         []pasteChip
	n             int
	sending, kept bool
	scr           screen
}

// pasteRead is the clipboard read in flight.
type pasteRead struct {
	token  int
	ta     *textarea.Model
	cancel context.CancelFunc
}

type pasteState struct {
	boxes   map[*textarea.Model]*pasteBox
	read    *pasteRead
	reader  clipReader
	seq     int
	lastScr screen
	note    string
}

type pasteReadMsg struct {
	token int
	dir   string
	data  clipData
	err   error
}

// pasteBox is the text box on screen that takes pastes; the model box and
// every other screen take none.
func (m *Model) pasteTA() *textarea.Model {
	switch m.scr {
	case scFree, scReply:
		return &m.ta
	case scTalkNote, scReviewNote, scRefile:
		return &m.ti
	case scChief:
		return &m.chiefTA
	}
	return nil
}

func (m *Model) pasteNote(s string) { m.paste.note = cleanLine(s) }

// cancelRead drops the read in flight: its process is killed and its result
// is ignored when it arrives.
func (m *Model) cancelRead() {
	if r := m.paste.read; r != nil {
		r.cancel()
		m.paste.read = nil
	}
}

// pasteSync runs after every update: leaving a box drops a running read.
// A box whose chips are all gone from its text was sent or kept (copies stay)
// or discarded (copies go). A box left with its chips still in it did not
// send. Chips with only some labels gone may still be undone by typing.
func (m *Model) pasteSync() {
	if m.scr != m.paste.lastScr {
		m.paste.lastScr, m.paste.note = m.scr, ""
		m.cancelRead()
	}
	for ta, b := range m.paste.boxes {
		val := ta.Value()
		present := 0
		for _, c := range b.chips {
			if strings.Contains(val, c.label) {
				present++
			}
		}
		switch {
		case len(b.chips) == 0:
			_ = os.Remove(b.dir)
			delete(m.paste.boxes, ta)
		case present > 0:
			if b.sending && m.scr != b.scr {
				b.sending = false
			}
		case b.sending || b.kept:
			delete(m.paste.boxes, ta)
		case pyfmt.Blank(val) || m.scr != b.scr:
			for _, c := range b.chips {
				removeCopy(b.dir, c.path)
			}
			_ = os.Remove(b.dir)
			delete(m.paste.boxes, ta)
		}
	}
}

func removeCopy(dir, path string) {
	if dir != "" && filepath.Dir(path) == dir {
		_ = os.Remove(path)
	}
}

// pasteLine is the line under a box's header while it has something to say.
func (m *Model) pasteLine() string {
	if m.pasteTA() == nil {
		return ""
	}
	if r := m.paste.read; r != nil && r.ta == m.pasteTA() {
		return readingLine
	}
	return m.paste.note
}

func (m *Model) pasteFrame(f frame) frame {
	if line := m.pasteLine(); line != "" {
		f.top = append(f.top, section{lines: view.WrapRest("» "+line, m.w, "", "  "), style: &bannerStyle})
	}
	return f
}

// keyPaste handles ctrl+v, a paste, a backspace after a chip and a send over
// the limit; everything else is the box's own.
func (m *Model) keyPaste(msg tea.KeyMsg) (tea.Cmd, bool) {
	ta := m.pasteTA()
	if ta == nil {
		return nil, false
	}
	m.paste.note = ""
	b := m.paste.boxes[ta]
	if b != nil {
		b.sending = false
	}
	switch {
	case msg.String() == "ctrl+v":
		return m.startRead(ta), true
	case msg.Paste:
		text := string(msg.Runes)
		if text == "" {
			return m.startRead(ta), true
		}
		home, _ := os.UserHomeDir()
		paths, ok := pastePaths(text, home)
		if !ok {
			return nil, false
		}
		m.importPaths(ta, paths)
		return nil, true
	case msg.Type == tea.KeyBackspace && b != nil:
		return nil, m.backspaceChip(ta, b)
	case msg.String() == "ctrl+d" || (msg.String() == "esc" && m.scr == scFree):
		text := ta.Value()
		if b != nil {
			text = b.expand(text)
		}
		if why := m.tooLong(text); why != "" {
			m.pasteNote(why)
			return nil, true
		}
	}
	return nil, false
}

// sendText is the text a box sends: its chips expanded to [Attached: ...]
// lines. The copies stay when the box is sent, and a read in flight is
// dropped. keepText is the same for a text that is saved, not sent.
func (m *Model) sendText(ta *textarea.Model) string { return m.takeText(ta, false) }
func (m *Model) keepText(ta *textarea.Model) string { return m.takeText(ta, true) }

func (m *Model) takeText(ta *textarea.Model, keep bool) string {
	m.cancelRead()
	text := ta.Value()
	b := m.paste.boxes[ta]
	if b == nil {
		return text
	}
	live := b.chips[:0:0]
	for _, c := range b.chips {
		if strings.Contains(text, c.label) {
			live = append(live, c)
		} else {
			removeCopy(b.dir, c.path)
		}
	}
	b.chips = live
	b.sending, b.kept = !keep, b.kept || keep
	return b.expand(text)
}

// expand replaces each intact chip label with its own [Attached: ...] line;
// a label that was edited is plain text and attaches nothing.
func (b *pasteBox) expand(text string) string {
	for _, c := range b.chips {
		text = strings.Replace(text, c.label, "\x00"+fmt.Sprintf("[Attached: %s (%s)]", c.path, sizeText(c.bytes))+"\x00", 1)
	}
	var out []string
	for _, ln := range strings.Split(text, "\n") {
		if !strings.Contains(ln, "\x00") {
			out = append(out, ln)
			continue
		}
		for i, seg := range strings.Split(ln, "\x00") {
			if s := strings.TrimSpace(seg); i%2 == 1 || s != "" {
				out = append(out, s)
			}
		}
	}
	return strings.Join(out, "\n")
}

// tooLong says why text with attachments will not fit the send limit, or "".
// The chat is checked by the store. A reply is cut silently by the store, so
// it is checked here against its header; the other boxes share a message with
// other text, so they get half the limit.
func (m *Model) tooLong(text string) string {
	if m.scr == scChief || !strings.Contains(text, "[Attached: ") {
		return ""
	}
	budget := inbox.SendLimit() - inbox.SendMargin
	if m.scr == scReply {
		budget -= len(inbox.ReplyHeader(m.note)) + 64
	} else {
		budget /= 2
	}
	if len(text) <= budget {
		return ""
	}
	return fmt.Sprintf("message with attachments is %d bytes, over the %d byte limit here: remove a file or shorten it", len(text), budget)
}

// backspaceChip deletes a whole chip when the cursor sits right after it.
func (m *Model) backspaceChip(ta *textarea.Model, b *pasteBox) bool {
	lines := strings.Split(ta.Value(), "\n")
	if ta.Line() >= len(lines) {
		return false
	}
	info := ta.LineInfo()
	runes := []rune(lines[ta.Line()])
	col := info.StartColumn + info.ColumnOffset
	if col > len(runes) {
		return false
	}
	before := string(runes[:col])
	for _, c := range b.chips {
		for _, tail := range []string{c.label + " ", c.label} {
			if strings.HasSuffix(before, tail) {
				for range utf8.RuneCountInString(tail) {
					*ta, _ = ta.Update(tea.KeyMsg{Type: tea.KeyBackspace})
				}
				removeCopy(b.dir, c.path)
				b.chips = slices.DeleteFunc(b.chips, func(o pasteChip) bool { return o.path == c.path })
				return true
			}
		}
	}
	return false
}

// pasteText puts text in the box: existing files become chips, else it is
// typed in as it is.
func (m *Model) pasteText(ta *textarea.Model, text string) {
	home, _ := os.UserHomeDir()
	if paths, ok := pastePaths(text, home); ok {
		m.importPaths(ta, paths)
		return
	}
	ta.InsertString(text)
}

// importPaths copies files into the box's draft folder and inserts a chip
// for each. Any refusal inserts nothing.
func (m *Model) importPaths(ta *textarea.Model, paths []string) {
	if m.scr == scRefile {
		m.pasteNote("not pasted: a task takes text, not files")
		return
	}
	home, err := os.UserHomeDir()
	if err != nil {
		m.pasteNote("not pasted: " + err.Error())
		return
	}
	b := m.paste.boxes[ta]
	var have attach.Usage
	if b != nil {
		if have, err = attach.Used(b.dir); err != nil {
			m.pasteNote("not pasted: " + err.Error())
			return
		}
	}
	have.Count += strings.Count(ta.Value(), "[Attached: ")
	files, err := attach.Resolve(paths, nil, have)
	if err != nil {
		m.pasteNote("not pasted: " + err.Error())
		return
	}
	for i := range files {
		files[i].Name = cleanName(files[i].Name)
	}
	if b == nil {
		b = &pasteBox{scr: m.scr}
	}
	if b.dir == "" {
		if b.dir, err = attach.NewDraft(attach.Root(home), m.now()); err != nil {
			m.pasteNote("not pasted: " + err.Error())
			return
		}
	}
	stored, err := attach.Copy(b.dir, files)
	if err != nil {
		if len(b.chips) == 0 {
			_ = os.Remove(b.dir)
		}
		m.pasteNote("not pasted: " + err.Error())
		return
	}
	var labels []string
	for _, s := range stored {
		b.n++
		word := "File"
		if attach.ItemTypes[strings.ToLower(filepath.Ext(s.Name))] == attach.KindImage {
			word = "Image"
		}
		c := pasteChip{label: fmt.Sprintf("[%s #%d: %s · %s]", word, b.n, shortName(s.Name), sizeText(s.Bytes)), path: s.Path, bytes: s.Bytes}
		b.chips = append(b.chips, c)
		labels = append(labels, c.label)
	}
	if m.paste.boxes == nil {
		m.paste.boxes = map[*textarea.Model]*pasteBox{}
	}
	m.paste.boxes[ta] = b
	ta.InsertString(strings.Join(labels, " ") + " ")
}

// startRead reads the clipboard off the UI thread. One read at a time.
func (m *Model) startRead(ta *textarea.Model) tea.Cmd {
	if m.paste.read != nil {
		return nil
	}
	read := m.paste.reader
	if read == nil {
		read = readClipboard
	}
	ctx, cancel := context.WithTimeout(context.Background(), clipTimeout)
	m.paste.seq++
	token := m.paste.seq
	m.paste.read = &pasteRead{token: token, ta: ta, cancel: cancel}
	return func() tea.Msg {
		defer cancel()
		dir, err := os.MkdirTemp("", "zen-paste-")
		if err != nil {
			return pasteReadMsg{token: token, err: err}
		}
		data, err := read(ctx, dir)
		if ctx.Err() != nil {
			_ = os.RemoveAll(dir)
			if errors.Is(ctx.Err(), context.DeadlineExceeded) {
				return pasteReadMsg{token: token, err: errClipTimeout}
			}
			return pasteReadMsg{token: token, err: ctx.Err()}
		}
		return pasteReadMsg{token, dir, data, err}
	}
}

// onPasteRead puts a clipboard read in the box it started in; one for a box
// that was left, sent or closed meanwhile is dropped with its temp copy.
func (m *Model) onPasteRead(msg pasteReadMsg) tea.Cmd {
	if msg.dir != "" {
		defer os.RemoveAll(msg.dir)
	}
	r := m.paste.read
	if r == nil || r.token != msg.token {
		return nil
	}
	m.cancelRead()
	if m.pasteTA() != r.ta {
		return nil
	}
	switch {
	case msg.err != nil:
		m.pasteNote(clipFailure(msg.err))
	case msg.data.image != "":
		name := filepath.Join(filepath.Dir(msg.data.image), "screenshot-"+m.now().Format("150405")+".png")
		if err := os.Rename(msg.data.image, name); err != nil {
			name = msg.data.image
		}
		m.importPaths(r.ta, []string{name})
	case len(msg.data.files) > 0:
		m.importPaths(r.ta, msg.data.files)
	case msg.data.text != "":
		m.pasteText(r.ta, msg.data.text)
	default:
		m.pasteNote(withSSH(emptyLine))
	}
	return nil
}

func clipFailure(err error) string {
	if errors.Is(err, errClipTimeout) {
		return withSSH("clipboard read timed out after 5 s")
	}
	return withSSH("clipboard read failed: " + err.Error())
}

func withSSH(s string) string {
	if os.Getenv("SSH_CONNECTION") != "" || os.Getenv("SSH_TTY") != "" {
		return s + "; " + sshLine
	}
	return s
}

// pruneDrafts removes paste copies past their keep time.
func pruneDrafts(now time.Time) {
	if home, err := os.UserHomeDir(); err == nil {
		_, _ = attach.PruneDrafts(attach.Root(home), now)
	}
}

// -------------------------------------------------------- path parsing --

// pastePaths reads a paste as absolute paths of things that exist: one per
// line, or several on a line split by unescaped spaces; quoted, backslash
// escaped, file:// URLs and ~/ all work. ok is false for anything else, and
// the paste then stays the text it is.
func pastePaths(text, home string) (paths []string, ok bool) {
	text = strings.TrimSpace(strings.ReplaceAll(text, "\r\n", "\n"))
	if text == "" {
		return nil, false
	}
	for _, ln := range strings.Split(text, "\n") {
		if ln = strings.TrimSpace(ln); ln == "" {
			continue
		}
		var got []string
		if p, ok := existingPath(ln, home); ok {
			got = []string{p}
		} else {
			toks, ok := splitWords(ln)
			if !ok {
				return nil, false
			}
			for _, t := range toks {
				p, ok := existingPath(t, home)
				if !ok {
					return nil, false
				}
				got = append(got, p)
			}
		}
		for _, p := range got {
			if !slices.Contains(paths, p) {
				paths = append(paths, p)
			}
		}
		if len(paths) > maxPasted {
			return nil, false
		}
	}
	return paths, len(paths) > 0
}

// existingPath expands one token and reports whether it names something.
func existingPath(tok, home string) (string, bool) {
	switch {
	case strings.HasPrefix(strings.ToLower(tok), "file://"):
		p, ok := fileURLPath(tok)
		if !ok {
			return "", false
		}
		tok = p
	case strings.HasPrefix(tok, "~/") && home != "":
		tok = filepath.Join(home, tok[2:])
	}
	if !filepath.IsAbs(tok) || strings.ContainsRune(tok, 0) {
		return "", false
	}
	tok = filepath.Clean(tok)
	if _, err := os.Lstat(tok); err != nil {
		return "", false
	}
	return tok, true
}

// fileURLPath is the decoded path of a file:// URL on this machine.
func fileURLPath(s string) (string, bool) {
	u, err := url.Parse(s)
	if err != nil || !strings.EqualFold(u.Scheme, "file") || (u.Host != "" && u.Host != "localhost") || u.Path == "" {
		return "", false
	}
	return u.Path, true
}

// splitWords splits on unescaped spaces, honouring '...', "..." and \x.
func splitWords(s string) ([]string, bool) {
	var out []string
	var cur strings.Builder
	in, quote := false, rune(0)
	rs := []rune(s)
	for i := 0; i < len(rs); i++ {
		r := rs[i]
		switch {
		case quote == '\'':
			if r == '\'' {
				quote = 0
			} else {
				cur.WriteRune(r)
			}
		case quote == '"':
			switch {
			case r == '"':
				quote = 0
			case r == '\\' && i+1 < len(rs) && strings.ContainsRune("\"\\$`", rs[i+1]):
				i++
				cur.WriteRune(rs[i])
			default:
				cur.WriteRune(r)
			}
		case r == '\\' && i+1 < len(rs):
			i++
			cur.WriteRune(rs[i])
			in = true
		case r == '\'' || r == '"':
			quote, in = r, true
		case r == ' ' || r == '\t':
			if in {
				out = append(out, cur.String())
				cur.Reset()
				in = false
			}
		default:
			cur.WriteRune(r)
			in = true
		}
	}
	if quote != 0 {
		return nil, false
	}
	if in {
		out = append(out, cur.String())
	}
	return out, len(out) > 0
}

// ------------------------------------------------------------- display --

// cleanLine makes outside text safe for one screen line: no control
// characters, escape codes, line breaks or invisible formatting.
func cleanLine(s string) string {
	return strings.Map(func(r rune) rune {
		if r == utf8.RuneError || !unicode.IsGraphic(r) {
			return ' '
		}
		return r
	}, s)
}

// cleanName is a stored file name the [Attached: ...] line and the chip
// label can carry: graphic characters only, and no brackets.
func cleanName(s string) string {
	return strings.Map(func(r rune) rune {
		if r == utf8.RuneError || !unicode.IsGraphic(r) || r == '[' || r == ']' {
			return '_'
		}
		return r
	}, s)
}

// shortName keeps a long name's start and its extension.
func shortName(s string) string {
	if utf8.RuneCountInString(s) <= labelName {
		return s
	}
	ext := filepath.Ext(s)
	if utf8.RuneCountInString(ext) > 8 {
		ext = ""
	}
	stem := []rune(strings.TrimSuffix(s, ext))
	return string(stem[:max(labelName-utf8.RuneCountInString(ext)-1, 1)]) + "…" + ext
}

func sizeText(n int64) string {
	switch {
	case n < 1<<10:
		return fmt.Sprintf("%d B", n)
	case n < 1<<20:
		return fmt.Sprintf("%d KB", (n+512)>>10)
	}
	return fmt.Sprintf("%.1f MB", float64(n)/(1<<20))
}
