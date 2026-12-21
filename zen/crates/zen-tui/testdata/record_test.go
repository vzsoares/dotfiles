// Records the Go panel's frames for the Rust port. It is not part of a Go
// module: record.sh overlays it onto inbox/internal/tui.
package tui

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"
	"github.com/muesli/termenv"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
)

func TestRecordFrames(t *testing.T) {
	dir := os.Getenv("ZEN_FRAMES")
	read := func(name string, v any) {
		raw, err := os.ReadFile(filepath.Join(dir, name))
		if err == nil {
			err = json.Unmarshal(raw, v)
		}
		if err != nil {
			t.Fatal(err)
		}
	}
	var cases []struct {
		Name, Seed, Start string
		User              bool
		Sizes             [][2]int
		Keys              []string
	}
	read("scenarios.json", &cases)
	lipgloss.SetColorProfile(termenv.ANSI256)
	lipgloss.SetHasDarkBackground(true)
	for _, c := range cases {
		for _, sz := range c.Sizes {
			var out strings.Builder
			var world struct {
				Sessions am.Sessions
				am.SwitchOptions
			}
			read("sessions.json", &world)
			d := newDrvWith(t, sz[0], sz[1], func(d *drv) {
				d.am.sessions, d.am.options, d.am.chiefStatus = world.Sessions, world.SwitchOptions, "delivered"
				t.Setenv(am.StateEnv, "/nonexistent/state.db")
				d.ib.User.Store(c.User)
				d.m.prodBlock = "CLAUDECODE is set"
				d.m.clip = func(string) {}
				if c.Seed == "" {
					return
				}
				raw, err := os.ReadFile(filepath.Join(dir, c.Seed+".sql"))
				if err != nil {
					t.Fatal(err)
				}
				for _, stmt := range strings.Split(string(raw), ";\n") {
					if strings.TrimSpace(stmt) == "" {
						continue
					}
					if err := d.other.Exec(stmt); err != nil {
						t.Fatalf("%s: %v", stmt, err)
					}
				}
			})
			frame := func(key string) { fmt.Fprintf(&out, "=== %s\n%s\n", key, d.view()) }
			frame("start")
			if c.Start != "" {
				for i, it := range d.m.listItems() {
					label := it.label
					if (c.Start == "loose" && strings.HasPrefix(label, "Swept")) || strings.Contains(label, "#"+c.Start+" ") {
						d.m.cursor = i
						break
					}
				}
				if c.Start != "843" && c.Start != "loose" {
					d.rawKeys("enter")
				}
				frame("open " + c.Start)
			}
			for _, k := range c.Keys {
				if text, ok := strings.CutPrefix(k, "type:"); ok {
					for _, r := range text {
						d.send(tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune{r}})
					}
				} else if k == "space" {
					d.rawKeys(" ")
				} else {
					d.rawKeys(k)
				}
				// The Go panel shows its own writes on its next poll.
				d.pollKeep()
				frame(k)
			}
			path := filepath.Join(dir, "frames", fmt.Sprintf("%s-%dx%d.ansi", c.Name, sz[0], sz[1]))
			if err := os.WriteFile(path, []byte(out.String()), 0o644); err != nil {
				t.Fatal(err)
			}
		}
	}
}
