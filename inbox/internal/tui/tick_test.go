package tui

import (
	"sync"
	"testing"
	"time"

	tea "github.com/charmbracelet/bubbletea"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
)

type countAM struct {
	*fakeAM
	mu    sync.Mutex
	calls int
}

func (c *countAM) Sessions() am.Sessions {
	c.mu.Lock()
	c.calls++
	c.mu.Unlock()
	return c.fakeAM.Sessions()
}

func (c *countAM) n() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.calls
}

// tickDrv counts scheduled ticks: pending goes up on each after and down on
// each delivered tickMsg.
func tickDrv(t *testing.T) (*drv, *countAM, *int, *time.Time) {
	t.Helper()
	pending := new(int)
	clock := new(time.Time)
	*clock = time.Now()
	var counter *countAM
	d := newDrvWith(t, 100, 30, func(d *drv) {
		counter = &countAM{fakeAM: d.am}
		d.m.am = counter
		d.m.now = func() time.Time { return *clock }
		d.m.after = func(time.Duration, tea.Msg) tea.Cmd {
			*pending++
			return nil
		}
	})
	return d, counter, pending, clock
}

func (d *drv) tick(pending *int) {
	*pending--
	d.send(tickMsg{})
}

func TestLoadsFromOtherPathsKeepOneTickChain(t *testing.T) {
	d, _, pending, clock := tickDrv(t)
	if *pending != 1 {
		t.Fatalf("after Init pending ticks = %d, want 1", *pending)
	}
	for range 5 {
		d.run(d.m.loadCmd(false))
		d.send(projectsMsg{})
		d.run(d.m.loadCmd(true))
		if *pending != 1 {
			t.Fatalf("non-tick loads left %d pending ticks, want 1", *pending)
		}
		*clock = clock.Add(PollEvery)
		d.tick(pending)
		if *pending != 1 {
			t.Fatalf("tick left %d pending ticks, want 1", *pending)
		}
	}
}

func TestTickDoesNotOverlapAnInFlightRefresh(t *testing.T) {
	d, counter, pending, clock := tickDrv(t)
	base := counter.n()
	*clock = clock.Add(SessionsEvery)

	*pending--
	_, first := d.m.Update(tickMsg{})
	d.run(d.m.loadCmd(false))
	*pending--
	_, second := d.m.Update(tickMsg{})
	d.run(second)
	d.run(first)
	if got := counter.n() - base; got != 1 {
		t.Fatalf("overlapping ticks made %d Sessions() calls, want 1", got)
	}
	if *pending != 1 {
		t.Fatalf("pending ticks = %d, want 1", *pending)
	}

	*clock = clock.Add(PollEvery)
	d.tick(pending)
	if got := counter.n() - base; got != 1 {
		t.Fatalf("a tick before SessionsEvery refreshed: %d calls", got)
	}

	*clock = clock.Add(SessionsEvery)
	d.tick(pending)
	if got := counter.n() - base; got != 2 {
		t.Fatalf("refresh after SessionsEvery: %d calls, want 2", got)
	}
}
