package tui

import (
	"testing"
	"time"
)

func TestIdlePollReusesSnapshotUntilTheDBChanges(t *testing.T) {
	d := newDrv(t, 100, 30)
	clock := time.Now()
	d.m.now = func() time.Time { return clock }
	d.pollKeep()
	d.view()
	first := d.m.snap.readAt

	clock = clock.Add(PollEvery)
	d.pollKeep()
	if !d.m.snap.readAt.Equal(first) {
		t.Fatal("an unchanged db was reread")
	}
	if !d.m.still {
		t.Fatal("an idle poll rebuilt the layout")
	}

	d.ask("7", "s1", "fresh ask?", "yes", "no")
	clock = clock.Add(PollEvery)
	d.pollKeep()
	if d.m.snap.readAt.Equal(first) || len(d.m.snap.open) != 1 {
		t.Fatal("a committed ask was not picked up")
	}
	if d.m.still {
		t.Fatal("a changed db reused the layout")
	}
	second := d.m.snap.readAt

	clock = clock.Add(RereadEvery)
	d.pollKeep()
	if d.m.snap.readAt.Equal(second) {
		t.Fatal("snapshot never expires")
	}
}
