package tui

import (
	"os"
	"testing"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
)

// TestMain keeps tests off the real agent-manager's `limits`.
func TestMain(m *testing.M) {
	inbox.SendLimit = func() int { return am.LegacyMaxMessage }
	os.Exit(m.Run())
}
