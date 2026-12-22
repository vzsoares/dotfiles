package cli

import (
	"fmt"

	"github.com/spf13/cobra"

	"github.com/vzsoares/dotfiles/inbox/internal/pyfmt"
)

const attachHelp = "copy a file or folder in (png jpg jpeg gif webp svg mmd; 10 MiB each, 12 files, 25 MiB), repeatable"

func (a *App) attach() *cobra.Command {
	var force bool
	cmd := &cobra.Command{
		Use:   "attach ID PATH... [--force]",
		Short: "Copy files or folders onto an ask or note.",
		Args:  cobra.MinimumNArgs(2),
		RunE: func(_ *cobra.Command, args []string) error {
			ib, err := a.open()
			if err != nil {
				return err
			}
			defer ib.Close()
			added, err := ib.Attach(args[0], caller(), force, args[1:])
			if err != nil {
				return err
			}
			for _, x := range added {
				a.out(fmt.Sprintf("attached %s (%s, %d bytes)", x.Name, x.Kind, x.Bytes))
			}
			return nil
		},
	}
	cmd.Flags().BoolVar(&force, "force", false, "attach to another session's ask or note")
	return cmd
}

func (a *App) attachments() *cobra.Command {
	var asJSON bool
	cmd := &cobra.Command{
		Use:   "attachments ID [--json]",
		Short: "List an ask's or note's attachments, in attach order.",
		Args:  cobra.ExactArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			ib, err := a.open()
			if err != nil {
				return err
			}
			defer ib.Close()
			list, err := ib.Attachments(args[0])
			if err != nil {
				return err
			}
			if asJSON {
				objs := make([]pyfmt.Object, len(list))
				for i, x := range list {
					objs[i] = x.JSON()
				}
				a.out(pyfmt.Dumps(objs))
				return nil
			}
			for _, x := range list {
				if x.Missing() {
					a.out("missing: " + x.Name)
					continue
				}
				a.out(fmt.Sprintf("%s  %s  %d bytes  %s", x.Name, x.Kind, x.Bytes, x.Path))
			}
			return nil
		},
	}
	cmd.Flags().BoolVar(&asJSON, "json", false, "print as JSON")
	return cmd
}
