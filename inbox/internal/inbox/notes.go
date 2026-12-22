package inbox

import (
	"cmp"
	"database/sql"
	"errors"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
	"github.com/vzsoares/dotfiles/inbox/internal/attach"
	"github.com/vzsoares/dotfiles/inbox/internal/pyfmt"
)

// schemaV5 adds chief's notes. No existing table changes, so a v4 reader
// still works. AUTOINCREMENT keeps a pruned note's id from being reused.
const schemaV5 = `
CREATE TABLE notes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task TEXT NOT NULL DEFAULT '',
    session_id TEXT NOT NULL,
    session_name TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    read_at TEXT NOT NULL DEFAULT '',
    reply TEXT NOT NULL DEFAULT '',
    replied_at TEXT NOT NULL DEFAULT '',
    delivery TEXT NOT NULL DEFAULT 'none',
    message_id TEXT NOT NULL DEFAULT '',
    delivery_error TEXT NOT NULL DEFAULT ''
);
`

// schemaV7 splits the claim clock from the reply time: replied_at stays when
// the user replied, claimed_at is when a send last took the reply. A v6
// reader still works but a retry there rewrites replied_at.
const schemaV7 = `
ALTER TABLE notes ADD COLUMN claimed_at TEXT NOT NULL DEFAULT '';
UPDATE notes SET claimed_at = replied_at WHERE reply != '';
`

// schemaV9 keeps every reply to a note; notes.reply and its delivery columns
// still describe the latest one. A v8 reader works but never sees the history.
const schemaV9 = `
CREATE TABLE note_replies (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    note_id INTEGER NOT NULL,
    text TEXT NOT NULL,
    replied_at TEXT NOT NULL
);
CREATE INDEX note_replies_note ON note_replies (note_id, id);
INSERT INTO note_replies (note_id, text, replied_at)
    SELECT id, reply, replied_at FROM notes WHERE reply != '' ORDER BY id;
`

// schemaV18 adds one-use note grants: a session other than chief posts one
// note by consuming a grant issued for its id. Additive: a v17 reader works.
const schemaV18 = `
CREATE TABLE note_grants (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    task TEXT NOT NULL DEFAULT '',
    issued_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    used_at TEXT NOT NULL DEFAULT '',
    note_id INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX note_grants_session ON note_grants (session_id, used_at);
`

const (
	NoteSender   = "chief"
	GrantTTL     = 12 * time.Hour
	noGrant      = "notes come from chief; send chief a message instead (a routine session needs a grant from zen-report or chief)"
	TitleMax     = 120
	BodyMax      = 16 * 1024
	VisibleFor   = 24 * time.Hour
	KeepFor      = 30 * 24 * time.Hour
	noteColumns  = "id, task, session_id, session_name, title, body, created_at, read_at, reply, replied_at, claimed_at, delivery, message_id, delivery_error, deleted_at"
	visibleNotes = "(read_at = '' OR read_at >= ? OR delivery IN ('sending', 'failed', 'waiting'))"
	// failedNotes is a failed reply, or a claim older than StaleSeconds. A v6
	// binary claims through replied_at only, so the later of the two counts.
	failedNotes = "(delivery = 'failed' OR (delivery = 'sending' AND max(claimed_at, replied_at) < ?))"
	// lateAfter is how long after it was written a queued message says so.
	lateAfter = 10 * time.Minute
)

// writtenAgo is stamp's age when it is lateAfter old or more.
func writtenAgo(stamp string) (string, bool) {
	t, ok := ParseStamp(stamp)
	if !ok || Now().Sub(t) < lateAfter {
		return "", false
	}
	return Age(stamp, Now()), true
}

// NoteReply is one reply to a note.
type NoteReply struct{ Text, RepliedAt string }

// Note is one message from chief; ID is shown as n<ID>. Reply and the
// delivery fields describe the latest reply; Replies holds all, oldest first.
type Note struct {
	ID                                  int64
	Task, SessionID, SessionName        string
	Title, Body                         string
	DeletedAt                           string
	CreatedAt, ReadAt, Reply, RepliedAt string
	ClaimedAt                           string
	Delivery, MessageID, DeliveryError  string
	Replies                             []NoteReply
}

// CanReply is false while the latest reply is in flight, waiting or failed: a
// new reply would overwrite its delivery state.
func (n Note) CanReply() bool { return n.Delivery == "none" || n.Delivery == "sent" }

func (n Note) Label() string { return "n" + strconv.FormatInt(n.ID, 10) }

func (n Note) Unread() bool { return n.ReadAt == "" }

// JSON is the note's --json shape; key order is part of the output.
func (n Note) JSON() pyfmt.Object {
	return pyfmt.Object{
		{Key: "id", Value: n.Label()},
		{Key: "task", Value: n.Task},
		{Key: "session_id", Value: n.SessionID},
		{Key: "session_name", Value: n.SessionName},
		{Key: "title", Value: n.Title},
		{Key: "body", Value: n.Body},
		{Key: "created_at", Value: n.CreatedAt},
		{Key: "read_at", Value: n.ReadAt},
		{Key: "reply", Value: n.Reply},
		{Key: "replied_at", Value: n.RepliedAt},
		{Key: "delivery", Value: n.Delivery},
		{Key: "replies", Value: n.repliesJSON()},
	}
}

func (n Note) repliesJSON() []any {
	out := make([]any, len(n.Replies))
	for i, r := range n.Replies {
		out[i] = pyfmt.Object{{Key: "text", Value: r.Text}, {Key: "replied_at", Value: r.RepliedAt}}
	}
	return out
}

// ParseNoteID reads n12 or 12.
func ParseNoteID(s string) (int64, error) {
	id, err := strconv.ParseInt(strings.TrimPrefix(s, "n"), 10, 64)
	if err != nil || id <= 0 || !digits(strings.TrimPrefix(s, "n")) {
		return 0, errf(2, "bad note id %s", pyfmt.Repr(s))
	}
	return id, nil
}

// NoteInput is one `zen-inbox note`.
type NoteInput struct {
	Task, Title, Body string
	SessionID, Name   string
	// Attach are files or folders to copy in with the note.
	Attach []string
}

func checkNote(in NoteInput) error {
	if in.Task != "" {
		if err := checkTask(in.Task); err != nil {
			return err
		}
	}
	switch {
	case pyfmt.Blank(in.Title):
		return errf(2, "a --title is required")
	case strings.ContainsAny(in.Title, "\r\n"):
		return errf(2, "--title must be one line")
	case utf8.RuneCountInString(in.Title) > TitleMax:
		return errf(2, "--title is over %d characters", TitleMax)
	case len(in.Body) > BodyMax:
		return errf(2, "--body is over %d bytes", BodyMax)
	}
	return nil
}

// GrantInput is one `zen-inbox note-grant`.
type GrantInput struct {
	SessionID, Task, IssuedBy string
	TTL                       time.Duration
}

// Grant lets SessionID post one note (on Task when set) before ExpiresAt.
type Grant struct {
	ID                  int64
	SessionID, Task     string
	IssuedBy, ExpiresAt string
}

func (g Grant) Label() string { return "g" + strconv.FormatInt(g.ID, 10) }

// IssueGrant stores a one-use note grant; the caller checks who may issue.
func (ib *Inbox) IssueGrant(in GrantInput) (Grant, error) {
	if pyfmt.Blank(in.SessionID) {
		return Grant{}, errf(2, "a session id is required")
	}
	if in.Task != "" {
		if err := checkTask(in.Task); err != nil {
			return Grant{}, err
		}
	}
	if in.TTL <= 0 {
		return Grant{}, errf(2, "--expires must be positive")
	}
	g := Grant{SessionID: in.SessionID, Task: in.Task, IssuedBy: in.IssuedBy, ExpiresAt: Stamp(Now().Add(in.TTL))}
	ib.mu.Lock()
	defer ib.mu.Unlock()
	err := ib.immediate(func() error {
		res, err := ib.conn.ExecContext(ctx, "INSERT INTO note_grants (session_id, task, issued_by, created_at,"+
			" expires_at) VALUES (?, ?, ?, ?, ?)", g.SessionID, g.Task, g.IssuedBy, stamp(), g.ExpiresAt)
		if err != nil {
			return err
		}
		g.ID, err = res.LastInsertId()
		return err
	})
	return g, err
}

// takeGrant marks the oldest unused, unexpired grant for in's session and
// task used and returns its id. The caller is inside immediate.
func (ib *Inbox) takeGrant(in NoteInput) (int64, error) {
	var id int64
	err := ib.conn.QueryRowContext(ctx, "SELECT id FROM note_grants WHERE session_id = ? AND used_at = ''"+
		" AND expires_at > ? AND (task = '' OR task = ?) ORDER BY id LIMIT 1", in.SessionID, stamp(), in.Task).Scan(&id)
	if errors.Is(err, sql.ErrNoRows) {
		return 0, errf(1, noGrant)
	}
	if err != nil {
		return 0, err
	}
	return id, ib.exec("UPDATE note_grants SET used_at = ? WHERE id = ?", stamp(), id)
}

// AddNote stores a note from chief, or from a session holding a grant, and
// prunes notes read over KeepFor ago, keeping any whose reply still awaits
// delivery, and grants used or expired.
func (ib *Inbox) AddNote(in NoteInput) (Note, error) {
	if err := checkNote(in); err != nil {
		return Note{}, err
	}
	files, err := checkAttach(in.Attach, attach.Usage{})
	if err != nil {
		return Note{}, err
	}
	ib.mu.Lock()
	defer ib.mu.Unlock()
	var id int64
	var pruned []string
	err = ib.immediate(func() error {
		pruned = nil
		var grant int64
		if in.Name != NoteSender {
			var err error
			if grant, err = ib.takeGrant(in); err != nil {
				return err
			}
		}
		gone := " FROM notes WHERE read_at != '' AND read_at < ? AND delivery NOT IN ('sending', 'failed', 'waiting')"
		cutoff := Stamp(Now().Add(-KeepFor))
		rows, err := ib.conn.QueryContext(ctx, "SELECT id"+gone, cutoff)
		if err != nil {
			return err
		}
		for rows.Next() {
			var nid int64
			if err := rows.Scan(&nid); err != nil {
				_ = rows.Close()
				return err
			}
			pruned = append(pruned, NoteOwner(nid))
		}
		if err := rows.Close(); err != nil {
			return err
		}
		if err := ib.exec("DELETE FROM note_replies WHERE note_id IN (SELECT id"+gone+")", cutoff); err != nil {
			return err
		}
		if err := ib.exec("DELETE FROM attachments WHERE owner IN (SELECT 'n' || id"+gone+")", cutoff); err != nil {
			return err
		}
		if err := ib.exec("DELETE"+gone, cutoff); err != nil {
			return err
		}
		if err := ib.exec("DELETE FROM note_grants WHERE id != ? AND (used_at != '' OR expires_at <= ?)",
			grant, stamp()); err != nil {
			return err
		}
		res, err := ib.conn.ExecContext(ctx, "INSERT INTO notes (task, session_id, session_name, title, body,"+
			" created_at) VALUES (?, ?, ?, ?, ?, ?)", in.Task, in.SessionID, in.Name, in.Title, in.Body, stamp())
		if err != nil {
			return err
		}
		if id, err = res.LastInsertId(); err != nil {
			return err
		}
		if grant != 0 {
			if err := ib.exec("UPDATE note_grants SET note_id = ? WHERE id = ?", id, grant); err != nil {
				return err
			}
		}
		_, err = ib.storeAttachments(NoteOwner(id), files)
		return err
	})
	if err != nil {
		if len(files) > 0 && id != 0 {
			ib.dropCopies([]string{NoteOwner(id)})
		}
		return Note{}, err
	}
	ib.dropCopies(pruned)
	n, err := ib.note(id)
	return n, dbErr(err)
}

// selNotes is the visible notes matching where; selNotesAny also reads hidden ones.
func (ib *Inbox) selNotes(where string, args ...any) ([]Note, error) {
	return ib.selNotesAny("deleted_at = '' AND ("+where+")", args...)
}

func (ib *Inbox) selNotesAny(where string, args ...any) ([]Note, error) {
	rows, err := ib.conn.QueryContext(ctx, "SELECT "+noteColumns+" FROM notes WHERE "+where+
		" ORDER BY created_at DESC, id DESC", args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Note
	for rows.Next() {
		var n Note
		if err := rows.Scan(&n.ID, &n.Task, &n.SessionID, &n.SessionName, &n.Title, &n.Body, &n.CreatedAt,
			&n.ReadAt, &n.Reply, &n.RepliedAt, &n.ClaimedAt, &n.Delivery, &n.MessageID, &n.DeliveryError, &n.DeletedAt); err != nil {
			return nil, err
		}
		out = append(out, n)
	}
	if err := rows.Err(); err != nil || len(out) == 0 {
		return out, err
	}
	return out, ib.loadReplies(out)
}

// loadReplies fills Replies for ns.
func (ib *Inbox) loadReplies(ns []Note) error {
	ids := make([]any, len(ns))
	for i, n := range ns {
		ids[i] = n.ID
	}
	rows, err := ib.conn.QueryContext(ctx, "SELECT note_id, text, replied_at FROM note_replies WHERE note_id IN (?"+
		strings.Repeat(", ?", len(ns)-1)+") ORDER BY id", ids...)
	if err != nil {
		return err
	}
	defer rows.Close()
	at := make(map[int64]int, len(ns))
	for i, n := range ns {
		at[n.ID] = i
	}
	for rows.Next() {
		var id int64
		var r NoteReply
		if err := rows.Scan(&id, &r.Text, &r.RepliedAt); err != nil {
			return err
		}
		if i, ok := at[id]; ok {
			ns[i].Replies = append(ns[i].Replies, r)
		}
	}
	return rows.Err()
}

func (ib *Inbox) note(id int64) (Note, error) {
	ns, err := ib.selNotes("id = ?", id)
	if err != nil {
		return Note{}, err
	}
	if len(ns) == 0 {
		return Note{}, errf(2, "no note n%d", id)
	}
	return ns[0], nil
}

func (ib *Inbox) Note(id int64) (Note, error) {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	n, err := ib.note(id)
	return n, dbErr(err)
}

// Notes is what the panel shows, newest first: unread, read within
// VisibleFor, or with a reply in flight or failed; all adds every note kept.
func (ib *Inbox) Notes(all bool) ([]Note, error) {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	if all {
		ns, err := ib.selNotes("1")
		return ns, dbErr(err)
	}
	ns, err := ib.selNotes(visibleNotes, Stamp(Now().Add(-VisibleFor)))
	return ns, dbErr(err)
}

func readStamp(read bool) string {
	if read {
		return stamp()
	}
	return ""
}

// MarkNotes sets ids read or unread; an unknown id changes nothing.
func (ib *Inbox) MarkNotes(ids []int64, read bool) error {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	return ib.immediate(func() error {
		for _, id := range ids {
			if _, err := ib.note(id); err != nil {
				return err
			}
		}
		for _, id := range ids {
			// A note already in the wanted state keeps its read time.
			if err := ib.exec("UPDATE notes SET read_at = ? WHERE id = ? AND (read_at = '') = ?",
				readStamp(read), id, bit(read)); err != nil {
				return err
			}
		}
		return nil
	})
}

// MarkAllNotes marks every unread note read, or every visible read note unread.
func (ib *Inbox) MarkAllNotes(read bool) error {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	if read {
		return dbErr(ib.exec("UPDATE notes SET read_at = ? WHERE read_at = ''", stamp()))
	}
	return dbErr(ib.exec("UPDATE notes SET read_at = '' WHERE read_at != '' AND read_at >= ?",
		Stamp(Now().Add(-VisibleFor))))
}

// Refile moves note id into task's thread (#860 or 860); "-" or "" clears its task.
func (ib *Inbox) Refile(id int64, task string) (Note, error) {
	task = strings.TrimPrefix(task, "#")
	if task == "-" {
		task = ""
	}
	if task != "" && !digits(task) {
		return Note{}, errf(2, "bad task %s: digits, or - to clear", pyfmt.Repr(task))
	}
	ib.mu.Lock()
	defer ib.mu.Unlock()
	var n Note
	err := ib.immediate(func() error {
		var err error
		if n, err = ib.note(id); err != nil {
			return err
		}
		n.Task = task
		return ib.exec("UPDATE notes SET task = ? WHERE id = ?", task, id)
	})
	return n, err
}

// ReplyHeader starts a reply's message.
func ReplyHeader(n Note) string {
	about := n.Title
	if n.Task != "" {
		about = "#" + n.Task + " " + n.Title
	}
	reply := "Reply"
	if len(n.Replies) > 1 {
		reply += " " + strconv.Itoa(len(n.Replies))
	}
	return "[zen-inbox] " + reply + " to your note " + n.Label() + " (" + about + "):"
}

// ReplyMessage is the header then the text, cut at a UTF-8 boundary to fit
// the send limit. A reply delivered lateAfter or more after it was written
// says so on the header line.
func ReplyMessage(n Note, text string) string { return replyMessage(n, text, 0) }

// replyMessage leaves reserve bytes of the send limit to a caller's prefix.
func replyMessage(n Note, text string, reserve int) string {
	head := ReplyHeader(n)
	if age, late := writtenAgo(n.RepliedAt); late {
		head += " (written " + age + " ago)"
	}
	msg := head + "\n" + text
	if budget := SendLimit() - SendMargin - reserve; len(msg) > budget {
		msg = strings.ToValidUTF8(msg[:budget], "")
	}
	return msg
}

// claimReply appends text as id's next reply and moves it to sending.
func (ib *Inbox) claimReply(id int64, text string) (Note, error) {
	if pyfmt.Blank(text) {
		return Note{}, errf(2, "a reply must not be empty")
	}
	ib.mu.Lock()
	defer ib.mu.Unlock()
	var n Note
	err := ib.immediate(func() error {
		var err error
		if n, err = ib.note(id); err != nil {
			return err
		}
		if n.Delivery == "waiting" {
			return errf(1, "%s has a reply waiting for %s; it is sent when %s is back", n.Label(), n.SessionName, n.SessionName)
		}
		if !n.CanReply() {
			return errf(1, "%s has a reply %s; retry it first (zen-inbox retry %s)", n.Label(), n.Delivery, n.SessionID)
		}
		n.Reply, n.RepliedAt, n.Delivery = text, stamp(), "sending"
		n.ClaimedAt, n.MessageID, n.DeliveryError = n.RepliedAt, "", ""
		if err := ib.exec("UPDATE notes SET reply = ?, replied_at = ?, claimed_at = ?, delivery = 'sending',"+
			" message_id = '', delivery_error = '' WHERE id = ?", n.Reply, n.RepliedAt, n.ClaimedAt, id); err != nil {
			return err
		}
		if err := ib.exec("INSERT INTO note_replies (note_id, text, replied_at) VALUES (?, ?, ?)",
			id, text, n.RepliedAt); err != nil {
			return err
		}
		n.Replies = append(n.Replies, NoteReply{text, n.RepliedAt})
		return nil
	})
	return n, err
}

// NoteDelivery is the outcome of one reply send.
type NoteDelivery struct {
	Note     Note
	OK       bool
	Error    string
	Followup string
	// Waiting marks a reply kept for a sender that is down; a pass sends it.
	Waiting bool
}

// Describe is the one-line outcome of a reply send.
func (d NoteDelivery) Describe() string {
	if d.OK {
		return "reply " + d.Note.Label() + " sent to " + d.Note.SessionName
	}
	if d.Waiting && IsDeferred(d.Error) {
		return "reply " + d.Note.Label() + " " + d.Error + "; the panel sends it by itself"
	}
	if d.Waiting {
		return "reply " + d.Note.Label() + " waiting: " + d.Error + "; the panel sends it when " + d.Note.SessionName + " is back"
	}
	return "reply " + d.Note.Label() + " failed: " + d.Error + "; zen-inbox retry " + d.Note.SessionID
}

// replyTarget is the one live session with the note sender's name, else the
// stored id while that session is live; with none live the sender is down.
func replyTarget(sessions am.Sessions, n Note) target {
	if sessions == nil {
		return target{id: n.SessionID}
	}
	live := am.LiveNamed(sessions, n.SessionName)
	switch {
	case len(live) == 1:
		return target{id: live[0]}
	case am.Live(am.Find(sessions, n.SessionID)):
		return target{id: n.SessionID}
	case len(live) == 0:
		return target{reason: "no live session named " + n.SessionName, down: true}
	}
	return target{reason: fmt.Sprintf("%d live sessions named %s: %s", len(live), n.SessionName, strings.Join(live, ", "))}
}

// accepted reports whether agent-manager still holds an earlier send of n, so
// a retry after a failed write does not send the reply twice.
func (ib *Inbox) accepted(n Note) bool {
	if n.MessageID == "" {
		return false
	}
	status, errText := ib.AM.MessageStatus(n.MessageID)
	return errText == "" && status != "" && status != "dropped"
}

func (ib *Inbox) markReply(n Note, state, mid, errText string) (Note, error) {
	read := n.ReadAt
	if state == "sent" && read == "" {
		read = stamp()
	}
	ib.mu.Lock()
	defer ib.mu.Unlock()
	err := ib.immediate(func() error {
		return ib.exec("UPDATE notes SET delivery = ?, message_id = ?, delivery_error = ?, read_at = ?"+
			" WHERE id = ?", state, mid, errText, read, n.ID)
	})
	n.Delivery, n.MessageID, n.DeliveryError, n.ReadAt = state, mid, errText, read
	return n, err
}

// sendReply sends a claimed reply; success also marks the note read. The
// message id is stored before the note is marked sent.
func (ib *Inbox) sendReply(n Note) (NoteDelivery, error) {
	if ib.accepted(n) {
		n, err := ib.markReply(n, "sent", n.MessageID, "")
		return NoteDelivery{Note: n, OK: err == nil}, err
	}
	return ib.sendReplyTo(n, replyTarget(ib.AM.Sessions(), n))
}

// sendReplyTo sends a claimed reply to t: sent, waiting when there is no
// target and the sender is down, else failed.
func (ib *Inbox) sendReplyTo(n Note, t target) (NoteDelivery, error) {
	if t.id == "" {
		state := "failed"
		if t.down {
			state = "waiting"
		}
		n, err := ib.markReply(n, state, "", t.reason)
		return NoteDelivery{Note: n, Error: t.reason, Waiting: t.down}, err
	}
	reply := ReplyMessage(n, n.Reply)
	ok, mid, errText, deferred, err := ib.attempt(t.id, outgoing{name: n.SessionName, body: reply, key: "reply:" + n.Label()}, func() (bool, string, string) {
		return ib.AM.Send(t.id, reply)
	})
	if err != nil {
		return NoteDelivery{}, err
	}
	if deferred {
		n, err := ib.markReply(n, "waiting", "", errText)
		return NoteDelivery{Note: n, Error: errText, Waiting: true}, err
	}
	if !ok {
		// The target may have gone down since it was resolved.
		if again := replyTarget(ib.AM.Sessions(), n); again.id == "" {
			return ib.sendReplyTo(n, again)
		}
		n, err := ib.markReply(n, "failed", "", errText)
		return NoteDelivery{Note: n, Error: errText}, err
	}
	if mid != "" {
		ib.mu.Lock()
		err := ib.immediate(func() error {
			return ib.exec("UPDATE notes SET message_id = ? WHERE id = ?", mid, n.ID)
		})
		ib.mu.Unlock()
		if err != nil {
			return NoteDelivery{}, err
		}
	}
	n, err = ib.markReply(n, "sent", mid, "")
	if err != nil {
		return NoteDelivery{}, err
	}
	return NoteDelivery{Note: n, OK: true, Followup: ib.AM.Followup(t.id)}, nil
}

// Reply sends text as id's next reply to the note's sender.
func (ib *Inbox) Reply(id int64, text string) (NoteDelivery, error) {
	n, err := ib.claimReply(id, text)
	if err != nil {
		return NoteDelivery{}, err
	}
	return ib.sendReply(n)
}

// FailedNotes is every reply waiting for a retry, oldest first.
func (ib *Inbox) FailedNotes() ([]Note, error) {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	ns, err := ib.selNotes(failedNotes, staleCutoff())
	for i, j := 0, len(ns)-1; i < j; i, j = i+1, j-1 {
		ns[i], ns[j] = ns[j], ns[i]
	}
	return ns, dbErr(err)
}

// WaitingNotes is every reply kept for a sender that is down, oldest first.
func (ib *Inbox) WaitingNotes() ([]Note, error) {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	ns, err := ib.selNotes("delivery = 'waiting'")
	slices.SortStableFunc(ns, func(a, b Note) int {
		return cmp.Or(cmp.Compare(a.RepliedAt, b.RepliedAt), cmp.Compare(a.ID, b.ID))
	})
	return ns, dbErr(err)
}

// RetryNote claims one failed or waiting reply again and resends it.
func (ib *Inbox) RetryNote(id int64) (NoteDelivery, error) {
	ns, err := ib.claimRetries("id = ?", id)
	if err != nil {
		return NoteDelivery{}, err
	}
	if len(ns) == 0 {
		return NoteDelivery{}, errf(1, "no failed reply for n%d", id)
	}
	return ib.sendReply(ns[0])
}

// RetryNotes resends a session's failed and waiting replies, one message each.
func (ib *Inbox) RetryNotes(session string) ([]NoteDelivery, error) {
	ns, err := ib.claimRetries("(session_id = ? OR session_name = ?)", session, session)
	if err != nil {
		return nil, err
	}
	out := make([]NoteDelivery, 0, len(ns))
	for i := len(ns) - 1; i >= 0; i-- {
		res, err := ib.sendReply(ns[i])
		if err != nil {
			return out, err
		}
		out = append(out, res)
	}
	return out, nil
}

// claimNoteIDs moves the given notes to sending; callers hold the lock inside a transaction.
func (ib *Inbox) claimNoteIDs(ns []Note) error {
	now := stamp()
	for _, n := range ns {
		if err := ib.exec("UPDATE notes SET delivery = 'sending', claimed_at = ? WHERE id = ?", now, n.ID); err != nil {
			return err
		}
	}
	return nil
}

// claimRetries claims the failed and waiting replies matching where.
func (ib *Inbox) claimRetries(where string, args ...any) ([]Note, error) {
	return ib.claimNotes(where+" AND ("+failedNotes+" OR delivery = 'waiting')", append(args, staleCutoff())...)
}

// claimNotes moves the replies matching where to sending in one transaction.
func (ib *Inbox) claimNotes(where string, args ...any) ([]Note, error) {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	var ns []Note
	err := ib.immediate(func() error {
		var err error
		if ns, err = ib.selNotes(where, args...); err != nil {
			return err
		}
		now := stamp()
		for i := range ns {
			ns[i].Delivery, ns[i].ClaimedAt = "sending", now
			if err := ib.exec("UPDATE notes SET delivery = 'sending', claimed_at = ? WHERE id = ?",
				now, ns[i].ID); err != nil {
				return err
			}
		}
		return nil
	})
	return ns, err
}

// Unread counts unread notes.
func Unread(ns []Note) int {
	n := 0
	for _, x := range ns {
		if x.Unread() {
			n++
		}
	}
	return n
}

// String is the CLI's one-line listing of a note.
func (n Note) String() string {
	state := "read"
	if n.Unread() {
		state = "unread"
	}
	if n.Delivery != "none" {
		state += "/reply " + n.Delivery
	}
	task := ""
	if n.Task != "" {
		task = "#" + n.Task
	}
	return fmt.Sprintf("%s\t%s\t%s\t%s\t%s", n.Label(), state, n.SessionName, task, n.Title)
}
