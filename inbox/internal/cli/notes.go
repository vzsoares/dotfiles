package cli

import (
	"io"
	"os"
	"time"

	"github.com/spf13/cobra"

	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
	"github.com/vzsoares/dotfiles/inbox/internal/pyfmt"
)

// readBody is a --body value, read from stdin when it is "-"; one byte past
// BodyMax is kept so the store reports an oversized body.
func readBody(v string) (string, error) {
	if v != "-" {
		return v, nil
	}
	raw, err := io.ReadAll(io.LimitReader(os.Stdin, inbox.BodyMax+1))
	if err != nil {
		return "", usageErr("--body -: " + err.Error())
	}
	return string(raw), nil
}

func (a *App) note() *cobra.Command {
	var in inbox.NoteInput
	var session string
	cmd := &cobra.Command{
		Use:   `note [TASK] --title "<one line>" [--body TEXT | --body -]`,
		Short: "Leave a note for the user in the panel (chief, or a session with a grant); print its ID.",
		Args:  cobra.MaximumNArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			if len(args) == 1 {
				in.Task = args[0]
			}
			if me := caller(); me != "" && session != "" && session != me {
				return &inbox.Error{Msg: "--session must be your own session id", Code: 1}
			}
			in.SessionID = session
			if in.SessionID == "" {
				in.SessionID = caller()
			}
			if in.SessionID == "" {
				return noSession()
			}
			var err error
			if in.Body, err = readBody(in.Body); err != nil {
				return err
			}
			ib, err := a.open()
			if err != nil {
				return err
			}
			defer ib.Close()
			in.Name = a.sessionName(in.SessionID)
			n, err := ib.AddNote(in)
			if err != nil {
				return err
			}
			a.resolveLater(ib, n.Task)
			a.out(n.Label())
			return nil
		},
	}
	f := cmd.Flags()
	f.StringVar(&in.Title, "title", "", "one line, at most 120 characters")
	f.StringVar(&in.Body, "body", "", "markdown body, or - to read stdin")
	f.StringVar(&session, "session", "", "sending session id")
	f.StringArrayVar(&in.Attach, "attach", nil, attachHelp)
	return cmd
}

func (a *App) notes() *cobra.Command {
	var all, asJSON bool
	cmd := &cobra.Command{
		Use:   "notes [--all] [--json]",
		Short: "Notes the panel shows, newest first.",
		Args:  cobra.NoArgs,
		RunE: func(_ *cobra.Command, _ []string) error {
			ib, err := a.open()
			if err != nil {
				return err
			}
			defer ib.Close()
			ns, err := ib.Notes(all)
			if err != nil {
				return err
			}
			if asJSON {
				objs := make([]pyfmt.Object, len(ns))
				for i, n := range ns {
					objs[i] = n.JSON()
				}
				a.out(pyfmt.Dumps(objs))
				return nil
			}
			for _, n := range ns {
				a.out(n.String())
			}
			return nil
		},
	}
	cmd.Flags().BoolVar(&all, "all", false, "include hidden read notes")
	cmd.Flags().BoolVar(&asJSON, "json", false, "print notes as JSON")
	return cmd
}

func (a *App) read() *cobra.Command {
	var all, unread bool
	cmd := &cobra.Command{
		Use:   "read (ID... | --all) [--unread]",
		Short: "Mark notes read, or unread with --unread.",
		RunE: func(_ *cobra.Command, args []string) error {
			if all == (len(args) > 0) {
				return usageErr("give note IDs or --all")
			}
			var ids []int64
			for _, s := range args {
				id, err := inbox.ParseNoteID(s)
				if err != nil {
					return err
				}
				ids = append(ids, id)
			}
			ib, err := a.open()
			if err != nil {
				return err
			}
			defer ib.Close()
			if all {
				return ib.MarkAllNotes(!unread)
			}
			return ib.MarkNotes(ids, !unread)
		},
	}
	cmd.Flags().BoolVar(&all, "all", false, "every visible note")
	cmd.Flags().BoolVar(&unread, "unread", false, "mark unread instead")
	return cmd
}

func (a *App) refile() *cobra.Command {
	return &cobra.Command{
		Use:   "refile <note ID> <TASK|->",
		Short: "Move a note into TASK's thread; - clears its task.",
		Args:  cobra.ExactArgs(2),
		RunE: func(_ *cobra.Command, args []string) error {
			id, err := inbox.ParseNoteID(args[0])
			if err != nil {
				return err
			}
			ib, err := a.open()
			if err != nil {
				return err
			}
			defer ib.Close()
			n, err := ib.Refile(id, args[1])
			if err != nil {
				return err
			}
			to := "no task"
			if n.Task != "" {
				to = "#" + n.Task
			}
			a.out(n.Label() + " → " + to)
			return nil
		},
	}
}

func (a *App) noteGrant() *cobra.Command {
	var in inbox.GrantInput
	var expires string
	cmd := &cobra.Command{
		Use:   "note-grant <session id> [--task TASK] [--expires DUR]",
		Short: "Let one session post one note (chief or a caller with no session); print the grant ID.",
		Args:  cobra.ExactArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			ttl, err := time.ParseDuration(expires)
			if err != nil {
				return usageErr("--expires: " + err.Error())
			}
			in.SessionID, in.TTL, in.IssuedBy = args[0], ttl, "user"
			if me := caller(); me != "" {
				if in.IssuedBy = a.sessionName(me); in.IssuedBy != inbox.NoteSender {
					return &inbox.Error{Msg: "only chief or a caller with no session may issue a note grant", Code: 1}
				}
			}
			ib, err := a.open()
			if err != nil {
				return err
			}
			defer ib.Close()
			g, err := ib.IssueGrant(in)
			if err != nil {
				return err
			}
			a.out(g.Label())
			return nil
		},
	}
	f := cmd.Flags()
	f.StringVar(&in.Task, "task", "", "only a note on this task")
	f.StringVar(&expires, "expires", inbox.GrantTTL.String(), "lifetime, like 90m or 6h")
	return cmd
}
