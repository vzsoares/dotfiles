package tui

import (
	"slices"
	"strconv"
	"strings"

	"github.com/charmbracelet/lipgloss"

	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
	"github.com/vzsoares/dotfiles/inbox/internal/md"
	"github.com/vzsoares/dotfiles/inbox/internal/pyfmt"
	"github.com/vzsoares/dotfiles/inbox/internal/view"
)

// CutOrder is what a question screen gives up, in order, as rows run out.
var CutOrder = []string{"brief", "context", "asked-by", "help", "menu", "title"}

type item struct{ label, value string }

// questionMenu is the walk's menu; a locked prod ask offers no answer.
func questionMenu(d inbox.Decision, locked bool) []item {
	if locked {
		return []item{{"Skip", "skip"}, {"Talk", "talk"}, {"View full", "full"}, {"Back", "back"}}
	}
	var out []item
	for _, o := range d.Options {
		label := o.Letter
		if o.Letter == d.Rec {
			label += view.RecMark
		}
		out = append(out, item{label, o.Letter})
	}
	return append(out, item{"Free text", "free"}, item{"Skip", "skip"}, item{"Talk", "talk"},
		item{"View full", "full"}, item{"Back", "back"})
}

// walkFit is a question screen fitted to the pane.
type walkFit struct {
	top   []string
	body  []string
	menuH int
	help  bool
	cuts  []string
	// scroll means body overflows the pane and scrolls.
	scroll bool
}

// fitWalk cuts in CutOrder until the question, its options and the menu
// fit; when the question and options alone overflow, everything (context
// included) goes into a scrolling body so no option text is ever clipped.
func fitWalk(d inbox.Decision, b view.Brief, banner []string, notice string, width, height, items, footer, helpRows int,
	p view.Painter) walkFit {
	head := view.WrapRest(b.Head(), width, "", "  ")
	text := view.PanelBriefText(b, width, p)
	var asked []string
	if b.AskedBy != "" {
		asked = view.Wrap(b.AskedBy, width, "")
	}
	question := view.PanelAskLines(d, width, p)
	if notice != "" {
		question = append(question, view.WrapRest(notice, width, "", "  ")...)
	}
	ctx := view.PanelContextLines(d, width, p)
	opts := view.PanelOptionLines(d, width, p)
	full := []int{items}
	var paged []int
	for h := items - 1; h >= 1; h-- {
		paged = append(paged, h)
	}
	stages := []struct {
		cuts    int
		top     []string
		clip    bool
		help    bool
		heights []int
	}{
		{0, slices.Concat(banner, head, text, asked, []string{""}), false, true, full},
		{1, slices.Concat(banner, head, asked, []string{""}), false, true, full},
		{2, slices.Concat(banner, head, asked), true, true, full},
		{3, slices.Concat(banner, head), true, true, full},
		{4, slices.Concat(banner, head), true, false, full},
		{5, slices.Concat(banner, head), true, false, paged},
		{6, nil, true, false, paged},
	}
	for _, st := range stages {
		help := 0
		if st.help {
			help = helpRows
		}
		for _, h := range st.heights {
			room := height - footer - help - h - len(st.top) - len(question) - len(opts)
			need := len(ctx)
			if st.clip {
				need = min(len(ctx), 1)
			}
			if room < need {
				continue
			}
			shown := ctx
			if st.clip {
				shown = view.ClipLines(ctx, room, width)
			}
			return walkFit{top: st.top, body: slices.Concat(question, shown, opts), menuH: h,
				help: st.help, cuts: append([]string(nil), CutOrder[:st.cuts]...)}
		}
	}
	// The title stays pinned while the rest scrolls, when that leaves room.
	top := slices.Concat(banner, head)
	if height-footer-1-len(top) < 3 {
		top = nil
	}
	// Leave the body three rows, its two more-markers and a footer row for
	// the scroll hint.
	menuH := max(min(items, height-footer-1-len(top)-5), 1)
	return walkFit{top: top, body: slices.Concat(question, ctx, opts), menuH: menuH, help: true,
		cuts: append([]string(nil), CutOrder...), scroll: true}
}

// fitText picks the first variant that fits above a full menu, else above a
// paged one; failing both, the last variant goes above a one-row menu.
func fitText(variants [][]string, items, rows int) (text []string, menuH int) {
	for _, v := range variants {
		room := rows - len(v)
		if room >= items {
			return v, items
		}
		if room >= 1 {
			return v, room
		}
	}
	return variants[len(variants)-1], 1
}

// reviewLines paints each question and answer when p is set; without it each
// is one row with the question clipped to half the width.
func reviewLines(entries []entry, width int, p view.Painter) []string {
	out := []string{"Review: Send records these answers.", ""}
	for _, e := range entries {
		if p != nil {
			out = append(out, view.PanelReviewLines(e.d, e.staged, width, p)...)
			continue
		}
		q := pyfmt.Clip(md.Plain(e.d.Question), width/2)
		head := e.d.ID
		if q != "" {
			head += "  " + q
		}
		out = append(out, view.WrapRest(head+" → "+view.StagedText(e.d, e.staged), width, "", "    ")...)
	}
	return out
}

type key struct{ key, label string }

// spare hints are dropped when the footer would take more than two rows;
// both sit in the walk's menu too.
var spare = map[string]bool{"t talk": true, "v full": true, "T refile": true, "c chief": true}

// Footer labels stay short so the walk's keys fit in two rows at 40 columns;
// ? adds the longer explanation. The list builds its own from the cursor.
var footers = map[screen][]key{
	scYolo:           {{"↑↓", "move"}, {"enter", "select"}, {"esc", "cancel"}, {"?", "help"}},
	scYoloConfirm:    {{"y", "enable"}, {"n/esc", "back"}},
	scModel:          {{"ctrl+d", "save"}, {"esc", "cancel"}},
	scEffort:         {{"↑↓", "move"}, {"enter", "apply"}, {"esc", "cancel"}, {"?", "help"}},
	scAgents:         {{"↑↓", "move"}, {"enter/a", "account"}, {"p", "provider"}, {"y", "YOLO"}, {"m", "model"}, {"e", "effort"}, {"x", "cancel"}, {"esc", "back"}, {"?", "help"}},
	scSwitchTools:    {{"↑↓", "move"}, {"enter", "switch"}, {"esc", "back"}, {"?", "help"}},
	scSwitchProfiles: {{"↑↓", "move"}, {"enter", "switch"}, {"esc", "back"}, {"?", "help"}},
	scSession:        {{"↑↓", ""}, {"enter", ""}, {"r", "review"}, {"t", "talk"}, {"S", "account"}, {"p", "provider"}, {"esc", "back"}, {"?", "help"}},
	scWalk:           {{"↑↓", ""}, {"enter", ""}, {"a-d", "pick"}, {"f", "free"}, {"s", "skip"}, {"t", "talk"}, {"v", "full"}, {"y", "copy"}, {"←→", "move"}, {"esc", "list"}, {"?", "help"}},
	scReview:         {{"↑↓", ""}, {"enter", ""}, {"n", "note"}, {"←", "prev"}, {"l", "list"}, {"esc", "cancel"}, {"?", "help"}},
	scJump:           {{"↑↓", ""}, {"enter", "open"}, {"esc", "back"}, {"?", "help"}},
	scFree:           {{"ctrl+d", "send"}, {"enter", "newline"}, {"esc", "keep"}},
	scFreeBlank:      {{"ctrl+d", "send"}, {"enter", "newline"}, {"esc", "back"}},
	scFull:           {{"↑↓", "scroll"}, {"esc", "back"}},
	scAll:            {{"↑↓", "move"}, {"enter", "walk"}, {"t", "talk"}, {"esc", "back"}, {"?", "help"}},
	scTalkWho:        {{"↑↓", ""}, {"space", "mark"}, {"enter", "talk"}, {"esc", "back"}},
	scTalkPick:       {{"↑↓", ""}, {"space", "mark"}, {"enter", "done"}, {"esc", "none"}},
	scTalkNote:       {{"ctrl+d", "done"}, {"enter", "newline"}, {"esc", "no note"}},
	scReviewNote:     {{"ctrl+d", "send"}, {"enter", "newline"}, {"esc", "back"}},
	scConfirm:        {{"y", "approve"}, {"n/esc", "back"}},
	scConfirmManual:  {{"y", "I ran it"}, {"n/esc", "back"}, {"↑↓", "scroll"}},
	scNote:           {{"↑↓", ""}, {"enter", "read · back"}, {"m", "mark"}, {"f", "reply"}, {"T", "refile"}, {"y", "copy"}, {"esc", "back"}, {"?", "help"}},
	scReply:          {{"ctrl+d", "send"}, {"enter", "newline"}, {"esc", "back"}},
	scChief:          {{"ctrl+d", "send"}, {"enter", "newline"}, {"esc", "cancel"}},
	scThread:         {{"↑↓", ""}, {"tab", "next"}, {"enter", "open"}, {"f", "reply"}, {"a", "answer"}, {"m", "read"}, {"c", "chief"}, {"T", "refile"}, {"esc", "back"}, {"?", "help"}},
	scRefile:         {{"ctrl+d", "save"}, {"enter", "newline"}, {"esc", "cancel"}},
	scDelivery:       {{"↑↓", ""}, {"enter", "open"}, {"r", "resend"}, {"R", "to chief"}, {"x", "dismiss"}, {"a", "closed"}, {"esc", "back"}, {"?", "help"}},
	scDeliveryEntry:  {{"r", "resend"}, {"R", "to chief"}, {"x", "dismiss"}, {"esc", "back"}, {"?", "help"}},
	scLocked:         {{"↑↓", ""}, {"enter", ""}, {"s", "skip"}, {"t", "talk"}, {"v", "full"}, {"y", "copy"}, {"←→", "move"}, {"esc", "list"}, {"?", "help"}},
}

var helps = map[screen]string{
	scList: "Failed deliveries, one thread per task (prod first) holding its asks and notes, notes without a task, then held answers, most urgent first. S opens every agent session, including roles without an open ask." +
		" enter opens the row under the cursor (a thread opens its timeline), z or →← folds a thread, a answers a session's asks," +
		" f replies to a note, m marks a note read or unread (a thread: all its notes read), M marks them all read," +
		" T moves a note to another task, r retries a failed delivery, c writes to chief (about the thread under the cursor).",
	scThread: "Everything about this task, oldest first: notes with their replies, decisions with their answers, your messages to chief." +
		" tab and shift+tab move the › mark; enter opens the marked note or open ask; f replies to the marked note (else the newest)," +
		" m marks the thread's notes read, a answers its open asks, c writes to chief about it, T moves the marked note to another task. J/K scroll 3 lines; g and G jump to the top and end; y then a number copies that code block.",
	scRefile:         "Type the task to move this note to, then ctrl+d; - or empty moves it to No task.",
	scYolo:           "Choose Cancel or the YOLO change. Enabling asks for a typed y; disabling needs only enter. The restart resumes the same conversation once the session is idle.",
	scYoloConfirm:    "y enables YOLO for this session; any other key goes back.",
	scModel:          "Type the model name, then ctrl+d; empty keeps the current model. The restart resumes the same conversation once the session is idle.",
	scEffort:         "Choose an effort level. The restart resumes the same conversation once the session is idle.",
	scAgents:         "y changes YOLO, m the model, e the effort: the session restarts on the same conversation once it is idle, and a change waiting for idle shows on its row (x cancels it; it is lost if this panel exits). All active and stopped agent sessions, chief and orchestrator first. Enter or a picks another account profile for the same CLI and resumes the conversation; p changes provider and starts a fresh conversation with an automatic handoff.",
	scSwitchTools:    "Choose a different provider. Nanduti starts a fresh provider conversation and passes the original task and latest request as handoff context.",
	scSwitchProfiles: "Choose another account profile. Nanduti restarts the same CLI and resumes the current conversation.",
	scSession:        "Answer walks the questions one by one; Review all shows every open decision on one screen; Talk opens the agent in a popup. S changes account profile; p changes provider. y then a number copies that code block.",
	scAll:            "Every open decision of this session. ↑↓ moves the › mark, pgup/pgdn or J/K scroll; enter walks from the marked one, t talks to the agent about picked ones; y then a number copies that code block.",
	scWalk:           "a-d picks, f writes free text, s skips, t talks to the agent, v shows everything, y then a number copies that code block. ← or shift+tab goes back a question, → forward, esc or l lists them all. Answers are kept as drafts, even across leaving and restarts, and recorded only at Send. J/K scroll the question. Approve on a prod ask asks y/N first, and Done on a manual ask asks whether you ran it.",
	scJump: "Every decision of this session: ○ open, ● drafted, – skipped; changed: review means it was amended after you drafted it, so it is asked again before Send." +
		" Dimmed ones closed meanwhile. enter opens one on its draft; esc goes back to the cockpit list.",
	scReview:        "Send records the staged answers; n or Send with note adds one note to every answer, delivered once; Change one or l lists the questions to jump to one; ← goes back to the last.",
	scLocked:        "This panel runs inside an agent session, so it cannot answer a prod ask; answer it from the cockpit terminal. y then a number copies that code block.",
	scConfirm:       "y stages Approve for this exact sha; any other key goes back without staging it.",
	scConfirmManual: "y stages Done for the step shown; ↑↓, J/K and pgup/pgdn scroll it; any other key goes back without staging it.",
	scNote:          "enter marks this note read and goes back; m toggles read or unread; opening it does not mark it. f writes a reply to the sender (as many as you like) and marks it read. T moves it to another task. J/K scroll the text. y then a number copies that code block.",
	scDelivery: "agent-manager delivery problems, newest first: lost (dropped and not in the recipient's transcript), held (undelivered 5+ min)," +
		" refused (a send agent-manager turned away), unverified (no transcript to check). enter shows one in full; r resends it to its recipient," +
		" else to the one live session with its name; R sends it to chief instead; x dismisses it; a shows the closed ones, false drops included.",
	scDeliveryEntry: "r resends this message to its recipient, else to the one live session with its name; R sends it to chief instead; x dismisses it. J/K scroll.",
	scChief:         "ctrl+d sends the message to the live chief session, enter adds a line. esc cancels and keeps the draft for the next c.",
	scReply:         "ctrl+d sends the reply to the note's sender; an empty reply sends nothing.",
}

func (k key) text() string { return strings.TrimSpace(k.key + " " + k.label) }

// paintKeys is one footer row: keys bold, labels plain, faint separators.
func paintKeys(keys []key) string {
	parts := make([]string, len(keys))
	for i, k := range keys {
		parts[i] = keyStyle.Render(k.key)
		if k.label != "" {
			parts[i] += " " + k.label
		}
	}
	return strings.Join(parts, sepStyle.Render(" · "))
}

func keysWidth(keys []key) int {
	n := 0
	for i, k := range keys {
		if i > 0 {
			n += lipgloss.Width(" · ")
		}
		n += lipgloss.Width(k.text())
	}
	return n
}

// packKeys fills rows of width with whole keys, never splitting one.
func packKeys(keys []key, width int) [][]key {
	var rows [][]key
	var row []key
	for _, k := range keys {
		if len(row) > 0 && keysWidth(append(slices.Clone(row), k)) > width {
			rows = append(rows, row)
			row = nil
		}
		row = append(row, k)
	}
	if len(row) > 0 {
		rows = append(rows, row)
	}
	return rows
}

// scrollKey is the scroll hint; ctrl+u/d edit text on the input screens,
// so only pgup/dn scroll there.
func scrollKeys(s screen) []key {
	if s == scFree || s == scFreeBlank || s == scTalkNote || s == scReviewNote || s == scReply || s == scChief || s == scRefile || s == scModel {
		return []key{{"pgup/dn", "scroll"}}
	}
	return []key{{"^u/^d J/K", "scroll"}, {"g/G", "top/bottom"}}
}

func footerLines(s screen, width int, scroll bool, extra ...key) []string {
	keys := append(slices.Clone(footers[s]), extra...)
	if scroll {
		keys = append(keys, scrollKeys(s)...)
	}
	rows := packKeys(keys, width)
	if len(rows) > 2 {
		keys = slices.DeleteFunc(slices.Clone(keys), func(k key) bool { return spare[k.text()] })
		rows = packKeys(keys, width)
	}
	out := make([]string, len(rows))
	for i, r := range rows {
		out[i] = paintKeys(r)
	}
	return out
}

// ranked is a list footer key; the highest rank is dropped first when the
// row is too narrow.
type ranked struct {
	key
	rank int
}

// fitKeys keeps keys in order, dropping the highest-ranked (the last of a
// tie) until they fit one row.
func fitKeys(keys []ranked, width int) []key {
	keys = slices.Clone(keys)
	for {
		plain := make([]key, len(keys))
		for i, k := range keys {
			plain[i] = k.key
		}
		if len(keys) <= 1 || keysWidth(plain) <= width {
			return plain
		}
		drop := 0
		for i, k := range keys {
			if k.rank >= keys[drop].rank {
				drop = i
			}
		}
		keys = slices.Delete(keys, drop, drop+1)
	}
}

func helpLines(s screen, width int) []string {
	if helps[s] == "" {
		return nil
	}
	return view.Wrap(helps[s], width, "")
}

// menuWindow renders n rows of items around the cursor.
func menuWindow(items []item, cursor, n, width int) []string {
	start := 0
	if cursor >= n {
		start = cursor - n + 1
	}
	end := min(start+n, len(items))
	var out []string
	for i := start; i < end; i++ {
		prefix := "  "
		if i == cursor {
			prefix = "› "
		}
		label := items[i].label
		if i == start && n < len(items) {
			label += "  (" + strconv.Itoa(cursor+1) + "/" + strconv.Itoa(len(items)) + ")"
		}
		out = append(out, prefix+pyfmt.Clip(label, max(width-2, 1)))
	}
	return out
}
