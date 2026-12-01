package inbox

import (
	"database/sql"
	"errors"
	"fmt"
	"regexp"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/vzsoares/dotfiles/inbox/internal/pyfmt"
)

// schemaV6 binds a prod run to its exact command. A v5 reader names its
// columns and needs a sha, so it never matches a run.
const schemaV6 = `
ALTER TABLE prod_actions ADD COLUMN cmd TEXT NOT NULL DEFAULT '';
`

// schemaV8 records the one push a used release approval lets through. Rows
// used before it count as pushed, so no old approval becomes pending. A v7
// reader still works on it but never sets or reads the pushed fields.
const schemaV8 = `
ALTER TABLE prod_actions ADD COLUMN pushed_sha TEXT NOT NULL DEFAULT '';
ALTER TABLE prod_actions ADD COLUMN pushed_at TEXT NOT NULL DEFAULT '';
ALTER TABLE prod_actions ADD COLUMN pushed_by TEXT NOT NULL DEFAULT '';
UPDATE prod_actions SET pushed_at = used_at, pushed_by = 'schema v8' WHERE used_at != '';
`

// ProdAction is what a prod-action ask approves. Release tools match on
// these fields, never on the question text. A run binds Repo and Cmd only.
type ProdAction struct {
	Action, Repo, Branch, Sha, Cmd string
	UsedAt, UsedBy                 string
	PushedSha, PushedAt, PushedBy  string
}

// ReleaseAction is the prod action zen-release consumes before its push.
const ReleaseAction = "release"

// RunAction is the prod action for a script or migration run.
const RunAction = "run"

// ProdOptions are a prod-action ask's options; only a pick of "Approve" counts.
var ProdOptions = []string{"Approve", "Hold"}

var (
	shaRE    = regexp.MustCompile(`^[0-9a-f]{40}$`)
	actionRE = regexp.MustCompile(`^[a-z][a-z0-9-]*$`)
)

// CheckProd validates the bound fields; every failure is a usage error.
func CheckProd(p ProdAction) error {
	if p.Action == RunAction {
		return checkRun(p)
	}
	if p.Cmd != "" {
		return errf(2, "--cmd needs --prod run")
	}
	if err := CheckTarget(p); err != nil {
		return err
	}
	if p.Sha == "" {
		return errf(2, "--sha is required")
	}
	if !shaRE.MatchString(p.Sha) {
		return errf(2, "--sha must be 40 lowercase hex characters, got %s", pyfmt.Repr(p.Sha))
	}
	return nil
}

// checkRun refuses a command the panel could not show as it runs: the user
// approves exactly what the confirm screen prints.
func checkRun(p ProdAction) error {
	switch {
	case pyfmt.Blank(p.Repo) || pyfmt.Blank(p.Cmd):
		return errf(2, "--prod run needs --repo and --cmd")
	case p.Branch != "" || p.Sha != "":
		return errf(2, "--prod run binds --cmd, not --branch or --sha")
	case !printable(p.Repo) || !printable(p.Cmd):
		return errf(2, "--repo and --cmd must be one line of printable UTF-8")
	}
	return nil
}

// printable rejects line and paragraph separators and every space but ASCII
// space, which the confirm screen would break on or show as a plain space.
func printable(s string) bool {
	return utf8.ValidString(s) && !strings.ContainsFunc(s, func(r rune) bool { return !unicode.IsPrint(r) })
}

// CheckTarget validates action, repo and branch.
func CheckTarget(p ProdAction) error {
	switch {
	case !actionRE.MatchString(p.Action):
		return errf(2, "bad prod action %s: lowercase letters, digits or -", pyfmt.Repr(p.Action))
	case pyfmt.Blank(p.Repo) || pyfmt.Blank(p.Branch):
		return errf(2, "--repo and --branch are required")
	}
	return nil
}

// ProdQuestion is the question a prod-action ask shows.
func ProdQuestion(p ProdAction) string {
	if p.Action == RunAction {
		return fmt.Sprintf("run in %s: %s?", p.Repo, p.Cmd)
	}
	return fmt.Sprintf("%s %s %s@%s?", p.Action, p.Repo, p.Branch, p.Sha[:12])
}

// AskProd records a prod-action ask with its standard question and options.
func (ib *Inbox) AskProd(in AskInput, p ProdAction) (Decision, error) {
	if err := CheckProd(p); err != nil {
		return Decision{}, err
	}
	in.Question, in.Options, in.Rec, in.Gate, in.Prod = ProdQuestion(p), ProdOptions, "a", false, &p
	return ib.Ask(in)
}

func (ib *Inbox) insertProd(id string, p ProdAction) error {
	return ib.exec("INSERT INTO prod_actions (decision_id, action, repo, branch, sha, cmd) VALUES (?, ?, ?, ?, ?, ?)",
		id, p.Action, p.Repo, p.Branch, p.Sha, p.Cmd)
}

func (ib *Inbox) prodAction(id string) (ProdAction, bool, error) {
	var p ProdAction
	err := ib.conn.QueryRowContext(ctx, "SELECT action, repo, branch, sha, cmd, used_at, used_by,"+
		" pushed_sha, pushed_at, pushed_by FROM prod_actions WHERE decision_id = ?", id).
		Scan(&p.Action, &p.Repo, &p.Branch, &p.Sha, &p.Cmd, &p.UsedAt, &p.UsedBy, &p.PushedSha, &p.PushedAt, &p.PushedBy)
	if errors.Is(err, sql.ErrNoRows) {
		return p, false, nil
	}
	return p, err == nil, err
}

// approvalError explains why an approval does not cover the requested action.
func approvalError(d Decision, p, want ProdAction) string {
	if reason := approveError(d); reason != "" {
		return reason
	}
	if p.UsedAt != "" {
		return fmt.Sprintf("already used by %s at %s", p.UsedBy, p.UsedAt)
	}
	return mismatch(p, want)
}

func approveError(d Decision) string {
	switch {
	case d.Status == "open":
		return "not answered"
	case d.Status != "answered":
		return d.Status
	case d.AnswerKind == "talk":
		return "resolved in talk, not Approve"
	case d.AnswerKind == AnswerNote:
		return "closed by note, not Approve"
	case d.AnswerKind != "pick":
		return "answered with free text, not Approve"
	case d.OptionText(d.AnswerOption) != "Approve":
		return "answered " + d.OptionText(d.AnswerOption)
	}
	return ""
}

// mismatch compares the bound fields; an empty want.Sha matches any sha.
func mismatch(p, want ProdAction) string {
	switch {
	case p.Action != want.Action:
		return fmt.Sprintf("action mismatch: approved %s, requested %s", p.Action, want.Action)
	case p.Repo != want.Repo:
		return fmt.Sprintf("repo mismatch: approved %s, requested %s", p.Repo, want.Repo)
	case p.Cmd != want.Cmd:
		return fmt.Sprintf("command mismatch: approved %s, requested %s", pyfmt.Repr(p.Cmd), pyfmt.Repr(want.Cmd))
	case p.Branch != want.Branch:
		return fmt.Sprintf("branch mismatch: approved %s, releasing %s", p.Branch, want.Branch)
	case want.Sha != "" && p.Sha != want.Sha:
		return fmt.Sprintf("sha mismatch: approved %s, releasing %s", p.Sha, want.Sha)
	}
	return ""
}

// Approval checks that id approves want and, when by is set, marks it used in
// the same BEGIN IMMEDIATE transaction, so one approval is consumed once.
// A rejection is an *Error with code 1.
func (ib *Inbox) Approval(id string, want ProdAction, by string) (ProdAction, error) {
	if err := CheckProd(want); err != nil {
		return ProdAction{}, err
	}
	ib.mu.Lock()
	defer ib.mu.Unlock()
	var p ProdAction
	err := ib.immediate(func() error {
		d, err := ib.get(id)
		var ie *Error
		if errors.As(err, &ie) {
			return errf(1, "approval %s: unknown id", id)
		} else if err != nil {
			return err
		}
		if d.Prod == nil {
			return errf(1, "approval %s: not a prod-action ask", id)
		}
		p = *d.Prod
		if reason := approvalError(d, p, want); reason != "" {
			return errf(1, "approval %s: %s", id, reason)
		}
		if by == "" {
			return nil
		}
		return ib.consume(id, &p, by)
	})
	return p, err
}

func (ib *Inbox) consume(id string, p *ProdAction, by string) error {
	p.UsedAt, p.UsedBy = stamp(), by
	res, err := ib.conn.ExecContext(ctx, "UPDATE prod_actions SET used_at = ?, used_by = ?"+
		" WHERE decision_id = ? AND used_at = ''", p.UsedAt, p.UsedBy, id)
	if err != nil {
		return err
	}
	if n, err := res.RowsAffected(); err != nil || n != 1 {
		return errf(1, "approval %s: already used", id)
	}
	return nil
}

// ApprovalMatch finds the oldest approved, unused ask bound to exactly want
// and, when by is set, consumes it in the same BEGIN IMMEDIATE transaction.
func (ib *Inbox) ApprovalMatch(want ProdAction, by string) (string, ProdAction, error) {
	if err := CheckProd(want); err != nil {
		return "", ProdAction{}, err
	}
	ib.mu.Lock()
	defer ib.mu.Unlock()
	var id string
	var p ProdAction
	err := ib.immediate(func() error {
		err := ib.conn.QueryRowContext(ctx, "SELECT d.id FROM decisions d"+
			" JOIN prod_actions a ON a.decision_id = d.id"+
			" JOIN decision_options o ON o.decision_id = d.id AND o.letter = d.answer_option"+
			" WHERE a.action = ? AND a.repo = ? AND a.branch = ? AND a.sha = ? AND a.cmd = ? AND a.used_at = ''"+
			" AND d.status = 'answered' AND d.answer_kind = 'pick' AND o.text = 'Approve'"+
			" ORDER BY d.created_at, d.rowid LIMIT 1",
			want.Action, want.Repo, want.Branch, want.Sha, want.Cmd).Scan(&id)
		if errors.Is(err, sql.ErrNoRows) {
			return errf(1, "no approved unused ask for %s", strings.TrimSuffix(ProdQuestion(want), "?"))
		} else if err != nil {
			return err
		}
		p = want
		if by == "" {
			return nil
		}
		return ib.consume(id, &p, by)
	})
	return id, p, err
}

// Pending is a used release approval whose push has not landed yet.
type Pending struct{ ID, Sha string }

// ReleasesPending lists the used, unpushed release approvals for repo and
// branch, oldest first. It never writes.
func (ib *Inbox) ReleasesPending(repo, branch string) ([]Pending, error) {
	if err := CheckTarget(ProdAction{Action: ReleaseAction, Repo: repo, Branch: branch}); err != nil {
		return nil, err
	}
	ib.mu.Lock()
	defer ib.mu.Unlock()
	rows, err := ib.conn.QueryContext(ctx, "SELECT d.id, a.sha FROM decisions d"+
		" JOIN prod_actions a ON a.decision_id = d.id"+
		" JOIN decision_options o ON o.decision_id = d.id AND o.letter = d.answer_option"+
		" WHERE a.action = ? AND a.repo = ? AND a.branch = ? AND a.used_at != '' AND a.pushed_at = ''"+
		" AND d.status = 'answered' AND d.answer_kind = 'pick' AND o.text = 'Approve'"+
		" ORDER BY d.created_at, d.rowid", ReleaseAction, repo, branch)
	if err != nil {
		return nil, dbErr(err)
	}
	defer rows.Close()
	var out []Pending
	for rows.Next() {
		var p Pending
		if err := rows.Scan(&p.ID, &p.Sha); err != nil {
			return nil, dbErr(err)
		}
		out = append(out, p)
	}
	if err := rows.Err(); err != nil {
		return nil, dbErr(err)
	}
	return out, nil
}

// OpenFor is how long after its answer an approved prod action counts as open.
const OpenFor = 12 * time.Hour

// OpenApproval is an approved prod action still to run: State is "approved"
// (unused) or "used" (a release consumed and not yet pushed).
type OpenApproval struct {
	ID, State, AnsweredAt string
	ProdAction
}

// Line is `<id> <state> <the ask's question without its ?>`.
func (o OpenApproval) Line() string {
	return o.ID + " " + o.State + " " + strings.TrimSuffix(ProdQuestion(o.ProdAction), "?")
}

// JSON is the --json shape; key order is part of the output.
func (o OpenApproval) JSON() pyfmt.Object {
	return pyfmt.Object{
		{Key: "id", Value: o.ID},
		{Key: "state", Value: o.State},
		{Key: "action", Value: o.Action},
		{Key: "repo", Value: o.Repo},
		{Key: "branch", Value: o.Branch},
		{Key: "sha", Value: o.Sha},
		{Key: "cmd", Value: o.Cmd},
		{Key: "answered_at", Value: o.AnsweredAt},
	}
}

// ApprovalsOpen lists the prod asks answered Approve within OpenFor that are
// unused, or a used release not yet pushed, oldest first. It never writes.
func (ib *Inbox) ApprovalsOpen() ([]OpenApproval, error) {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	rows, err := ib.conn.QueryContext(ctx, "SELECT d.id, d.answered_at, a.action, a.repo, a.branch, a.sha, a.cmd, a.used_at"+
		" FROM decisions d"+
		" JOIN prod_actions a ON a.decision_id = d.id"+
		" JOIN decision_options o ON o.decision_id = d.id AND o.letter = d.answer_option"+
		" WHERE d.status = 'answered' AND d.answer_kind = 'pick' AND o.text = 'Approve'"+
		" AND d.answered_at >= ?"+
		" AND (a.used_at = '' OR (a.action = ? AND a.pushed_at = ''))"+
		" ORDER BY d.created_at, d.rowid", Stamp(Now().Add(-OpenFor)), ReleaseAction)
	if err != nil {
		return nil, dbErr(err)
	}
	defer rows.Close()
	var out []OpenApproval
	for rows.Next() {
		o := OpenApproval{State: "approved"}
		if err := rows.Scan(&o.ID, &o.AnsweredAt, &o.Action, &o.Repo, &o.Branch, &o.Sha, &o.Cmd, &o.UsedAt); err != nil {
			return nil, dbErr(err)
		}
		if o.UsedAt != "" {
			o.State = "used"
		}
		out = append(out, o)
	}
	if err := rows.Err(); err != nil {
		return nil, dbErr(err)
	}
	return out, nil
}

// ReleasePush records sha as the one push the used release approval id lets
// through, in one BEGIN IMMEDIATE, so a second push on it is refused. The
// caller verifies sha's content against the approved sha.
func (ib *Inbox) ReleasePush(id, repo, branch, sha, by string) (ProdAction, error) {
	want := ProdAction{Action: ReleaseAction, Repo: repo, Branch: branch, Sha: sha}
	if err := CheckProd(want); err != nil {
		return ProdAction{}, err
	}
	want.Sha = ""
	ib.mu.Lock()
	defer ib.mu.Unlock()
	var p ProdAction
	err := ib.immediate(func() error {
		d, err := ib.get(id)
		var ie *Error
		if errors.As(err, &ie) {
			return errf(1, "approval %s: unknown id", id)
		} else if err != nil {
			return err
		}
		if d.Prod == nil {
			return errf(1, "approval %s: not a prod-action ask", id)
		}
		p = *d.Prod
		reason := approveError(d)
		switch {
		case reason != "":
		case p.UsedAt == "":
			reason = "not used by zen-release"
		case p.PushedAt != "":
			reason = fmt.Sprintf("already pushed by %s at %s", p.PushedBy, p.PushedAt)
		default:
			reason = mismatch(p, want)
		}
		if reason != "" {
			return errf(1, "approval %s: %s", id, reason)
		}
		p.PushedSha, p.PushedAt, p.PushedBy = sha, stamp(), by
		res, err := ib.conn.ExecContext(ctx, "UPDATE prod_actions SET pushed_sha = ?, pushed_at = ?, pushed_by = ?"+
			" WHERE decision_id = ? AND used_at != '' AND pushed_at = ''", p.PushedSha, p.PushedAt, p.PushedBy, id)
		if err != nil {
			return err
		}
		if n, err := res.RowsAffected(); err != nil || n != 1 {
			return errf(1, "approval %s: already pushed", id)
		}
		return nil
	})
	return p, err
}
