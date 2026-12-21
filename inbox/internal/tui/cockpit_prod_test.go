package tui

import (
	"strings"
	"testing"

	tea "github.com/charmbracelet/bubbletea"
	"github.com/vzsoares/dotfiles/inbox/internal/am"

	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
)

type access struct {
	name    string
	current func() (bool, string)
	verify  func() (am.CockpitVerification, string)
	open    bool
}

func fixed(ok bool, why string) func() (bool, string) {
	return func() (bool, string) { return ok, why }
}

func verified(ok bool, why string) func() (am.CockpitVerification, string) {
	return func() (am.CockpitVerification, string) {
		if ok {
			return am.CockpitVerified, why
		}
		return am.CockpitRefused, why
	}
}

// accessCases are the four watcher states a prod ask can meet, as guard.Current
// and the verified-cockpit check report them.
var accessCases = []access{
	{"verified cockpit", fixed(false, "AGENT_MANAGER_SESSION_ID is set"), verified(true, ""), true},
	{"agent session", fixed(false, "CLAUDECODE is set"), verified(false, "CLAUDECODE is set"), false},
	{"env unset, unverified", fixed(false, "inside claude (pid 40)"), verified(false, "missing cockpit session ID"), false},
	{"env set, unverified", fixed(false, "AGENT_MANAGER_SESSION_ID is set"), verified(false, "wrong pane"), false},
}

func TestOpenToUser(t *testing.T) {
	for _, tc := range accessCases {
		ok, reason, via := openToUser(tc.current, tc.verify)
		if ok != tc.open || via != tc.open || (!ok && reason == "") {
			t.Fatalf("%s: %v %q %v", tc.name, ok, reason, via)
		}
	}
	if ok, _, via := openToUser(fixed(true, ""), verified(false, "")); !ok || via {
		t.Fatal("a plain terminal needs no verification")
	}
	if _, reason, _ := openToUser(fixed(false, "first"), verified(false, "second")); reason != "first; second" {
		t.Fatal(reason)
	}
	if ok, reason, via := openToUser(fixed(false, "session marker"), func() (am.CockpitVerification, string) { return am.CockpitUnknown, "timeout" }); ok || via || reason != "session marker; timeout" {
		t.Fatal(ok, reason, via)
	}
}

func (d *drv) setAccess(tc access) {
	ok, reason, via := openToUser(tc.current, tc.verify)
	d.m.ib.User.Store(ok)
	d.m.prodBlock, d.m.cockpit, d.m.verifyYoloCockpit = reason, via, tc.verify
}

func prodKinds() []inbox.ProdAction {
	return []inbox.ProdAction{
		runWant(),
		{Action: "push", Repo: "dotfiles", Branch: "master", Sha: prodSha},
		{Action: "tag", Repo: "dotfiles", Branch: "master", Sha: prodSha},
		{Action: inbox.ReleaseAction, Repo: "dotfiles", Branch: "prod", Sha: prodSha},
		{Action: "deploy", Repo: "dotfiles", Branch: "prod", Sha: prodSha},
	}
}

func TestProdAsksUnlockOnlyInVerifiedCockpit(t *testing.T) {
	for _, want := range prodKinds() {
		for _, tc := range accessCases {
			t.Run(want.Action+"/"+tc.name, func(t *testing.T) {
				d := newDrvWith(t, 92, 29, nil)
				d.setAccess(tc)
				dec, err := d.other.AskProd(inbox.AskInput{Task: "1326", SessionID: "s1", Name: "orchestrator"}, want)
				if err != nil {
					t.Fatal(err)
				}
				d.openWalk()
				d.keys("a")
				if tc.open {
					if d.m.scr != scConfirm {
						t.Fatal(d.view())
					}
					d.keys("y")
					if d.m.scr != scReview {
						t.Fatal(d.view())
					}
					return
				}
				if d.m.scr != scWalk || len(d.m.p.staged) != 0 || !strings.Contains(d.text(), "prod approvals only") {
					t.Fatal(d.view())
				}
				if got := d.get(dec.ID); got.Status != "open" {
					t.Fatal(got.Status)
				}
			})
		}
	}
}

// One session holding a run ask and a push ask: the cockpit answers each
// with its option key and the typed confirm.
func TestTwoProdAsksOneSessionAnswerFromThread(t *testing.T) {
	for _, sz := range sizes {
		d := newDrvWith(t, sz[0], sz[1], nil)
		d.setAccess(accessCases[0])
		in := inbox.AskInput{Task: "1231", SessionID: "s1", Name: "orchestrator"}
		run, err := d.other.AskProd(in, runWant())
		if err != nil {
			t.Fatal(err)
		}
		push, err := d.other.AskProd(in, prodKinds()[1])
		if err != nil {
			t.Fatal(err)
		}
		d.poll()
		d.keys("enter", "enter")
		if d.m.scr != scWalk || d.m.p.cur != run.ID {
			t.Fatalf("%v: not walking the run ask: screen %d\n%s", sz, d.m.scr, d.view())
		}
		d.keys("a", "y")
		if d.m.scr != scWalk || d.m.p.cur != push.ID {
			t.Fatalf("%v: run not confirmed: screen %d\n%s", sz, d.m.scr, d.view())
		}
		d.keys("enter")
		if d.m.scr != scConfirm {
			t.Fatalf("%v: enter on Approve did not confirm:\n%s", sz, d.view())
		}
		d.keys("y")
		if d.m.scr != scReview {
			t.Fatalf("%v: push not confirmed: screen %d\n%s", sz, d.m.scr, d.view())
		}
		d.keys("enter")
		for _, id := range []string{run.ID, push.ID} {
			if dec := d.get(id); dec.Status != "answered" || dec.AnswerOption != "a" {
				t.Fatalf("%v: %+v", sz, dec)
			}
		}
	}
}

func TestCockpitVerifiedAgainAtConfirm(t *testing.T) {
	d := newDrvWith(t, 92, 29, nil)
	verified := true
	tc := accessCases[0]
	tc.verify = func() (am.CockpitVerification, string) {
		if verified {
			return am.CockpitVerified, ""
		}
		return am.CockpitRefused, "wrong pane"
	}
	d.setAccess(tc)
	dec, err := d.other.AskProd(inbox.AskInput{Task: "1326", SessionID: "s1", Name: "orchestrator"}, prodKinds()[1])
	if err != nil {
		t.Fatal(err)
	}
	d.openWalk()
	d.keys("a")
	if d.m.scr != scConfirm {
		t.Fatal(d.view())
	}
	verified = false
	d.keys("y")
	if d.m.ib.User.Load() || len(d.m.p.staged) != 0 || !strings.Contains(d.m.flash, "no longer verified: wrong pane") {
		t.Fatal(d.m.flash, d.m.ib.User.Load())
	}
	if got := d.get(dec.ID); got.Status != "open" {
		t.Fatal(got.Status)
	}
	d.keys("a")
	if d.m.scr == scConfirm {
		t.Fatal("locked after the failed re-check")
	}
}

func TestYoloFromCockpitVerifiesEveryTime(t *testing.T) {
	d, _ := cfgDrv(t, "idle", 92, 29)
	calls := 0
	tc := accessCases[0]
	tc.verify = func() (am.CockpitVerification, string) { calls++; return am.CockpitVerified, "" }
	d.setAccess(tc)
	calls = 0
	d.rawKeys("S", "y", "down", "enter", "y")
	if calls != 3 || len(d.am.switches) != 1 {
		t.Fatal(calls, d.am.switches)
	}
}

func TestStagedApprovalNotSentAfterCockpitLost(t *testing.T) {
	d := newDrvWith(t, 92, 29, nil)
	verified := true
	tc := accessCases[0]
	tc.verify = func() (am.CockpitVerification, string) {
		if verified {
			return am.CockpitVerified, ""
		}
		return am.CockpitRefused, "wrong pane"
	}
	d.setAccess(tc)
	in := inbox.AskInput{Task: "1326", SessionID: "s1", Name: "orchestrator"}
	push, err := d.other.AskProd(in, prodKinds()[1])
	if err != nil {
		t.Fatal(err)
	}
	d.openWalk()
	d.keys("a", "y")
	if d.m.scr != scReview || len(d.m.p.staged) != 1 {
		t.Fatal(d.view())
	}
	verified = false
	d.keys("enter")
	if got := d.get(push.ID); got.Status != "open" || len(d.m.p.staged) != 0 || d.m.ib.User.Load() {
		t.Fatal(got.Status, d.m.flash)
	}
	if !strings.Contains(d.m.flash, "no longer verified") {
		t.Fatal(d.m.flash)
	}
}

func TestMarkRanNeedsFreshVerification(t *testing.T) {
	d := newDrvWith(t, 92, 29, nil)
	verified := true
	tc := accessCases[0]
	tc.verify = func() (am.CockpitVerification, string) {
		if verified {
			return am.CockpitVerified, ""
		}
		return am.CockpitRefused, "wrong pane"
	}
	d.setAccess(tc)
	verified = false
	d.m.ranAsk = "d1"
	d.send(tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune("y")})
	if d.m.ib.User.Load() || !strings.Contains(d.m.copied, "no longer verified") {
		t.Fatal(d.m.copied)
	}
}

func holdVerification(t *testing.T, d *drv, key string, calls *int) tea.Cmd {
	t.Helper()
	before := *calls
	msg := tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune(key)}
	if k, ok := special[key]; ok {
		msg = tea.KeyMsg{Type: k}
	}
	_, cmd := d.m.Update(msg)
	if cmd == nil || *calls != before || !strings.Contains(d.view(), "Verifying cockpit") {
		t.Fatalf("verification did not start asynchronously: calls %d, screen %s", *calls, d.view())
	}
	_, ignored := d.m.Update(msg)
	if ignored != nil || *calls != before || d.m.busy != "Verifying cockpit…" {
		t.Fatal("second key was not ignored")
	}
	return cmd
}

func TestAsyncCockpitConfirmAndSend(t *testing.T) {
	d := newDrv(t, 92, 29)
	d.setAccess(accessCases[0])
	calls := 0
	outcome := am.CockpitVerified
	d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
		calls++
		return outcome, "timeout"
	}
	id := d.askManual(manualBody)
	d.openWalk()
	d.keys("a")
	cmd := holdVerification(t, d, "y", &calls)
	if len(d.m.p.staged) != 0 {
		t.Fatal("staged before check")
	}
	d.run(cmd)
	if calls != 1 || len(d.m.p.staged) != 1 || d.m.scr != scReview {
		t.Fatal(calls, d.view())
	}
	outcome = am.CockpitUnknown
	cmd = holdVerification(t, d, "enter", &calls)
	if d.get(id).Status != "open" || len(d.am.sends) != 0 {
		t.Fatal("recorded before check")
	}
	d.run(cmd)
	if !d.m.ib.User.Load() || !d.m.cockpit || len(d.m.p.staged) != 1 ||
		d.get(id).Status != "open" || len(d.am.sends) != 0 ||
		d.m.flash != "cockpit check failed: timeout; try again" || !strings.Contains(d.text(), d.m.flash) {
		t.Fatal(d.view())
	}
	outcome = am.CockpitVerified
	d.run(holdVerification(t, d, "enter", &calls))
	if calls != 3 || d.get(id).Status != "answered" || len(d.am.sends) != 1 {
		t.Fatal(calls, d.view())
	}
}

func TestAsyncCockpitConfirmRefusalAndUnknown(t *testing.T) {
	for _, outcome := range []am.CockpitVerification{am.CockpitRefused, am.CockpitUnknown} {
		d := newDrv(t, 92, 29)
		d.setAccess(accessCases[0])
		calls := 0
		d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
			calls++
			return outcome, "wrong pane"
		}
		d.askManual(manualBody)
		d.openWalk()
		d.keys("a")
		cmd := holdVerification(t, d, "y", &calls)
		d.run(cmd)
		if len(d.m.p.staged) != 0 || calls != 1 || d.m.ib.User.Load() != (outcome == am.CockpitUnknown) {
			t.Fatal(d.view())
		}
		d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
			calls++
			return am.CockpitVerified, ""
		}
		d.keys("a", "y")
		if outcome == am.CockpitUnknown {
			if calls != 2 || len(d.m.p.staged) != 1 {
				t.Fatal(d.view())
			}
		} else if calls != 1 || len(d.m.p.staged) != 0 || d.m.ib.User.Load() {
			t.Fatal("refusal did not stay locked", d.view())
		}
	}
}

func TestAsyncCockpitConfirmStateChanges(t *testing.T) {
	for _, change := range []string{"amend", "withdraw", "session gone", "pass gone"} {
		t.Run(change, func(t *testing.T) {
			d := newDrv(t, 92, 29)
			d.setAccess(accessCases[0])
			calls := 0
			d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
				calls++
				return am.CockpitVerified, ""
			}
			id := d.askManual(manualBody)
			d.openWalk()
			d.keys("a")
			cmd := holdVerification(t, d, "y", &calls)
			switch change {
			case "amend":
				if _, err := d.other.Amend(id, "s1", false, inbox.AmendInput{Body: ptr("Run a different step.")}); err != nil {
					t.Fatal(err)
				}
			case "withdraw":
				if _, err := d.other.Withdraw(id, "s1", false); err != nil {
					t.Fatal(err)
				}
			case "session gone":
				d.am.sessions = nil
				d.m.sessionsAt = d.m.now().Add(-SessionsEvery)
			case "pass gone":
				d.m.toList("")
			}
			d.pollKeep()
			d.run(cmd)
			if calls != 1 || len(d.m.stagedPicks()) != 0 {
				t.Fatal(d.view())
			}
			if change == "amend" && !strings.Contains(d.text(), "changed: read it again before confirming") {
				t.Fatal(d.view())
			}
		})
	}
}

func TestAsyncCockpitMarkRan(t *testing.T) {
	for _, outcome := range []am.CockpitVerification{am.CockpitVerified, am.CockpitRefused, am.CockpitUnknown} {
		d := newDrv(t, 92, 29)
		d.setAccess(accessCases[0])
		calls := 0
		d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
			calls++
			return outcome, "wrong pane"
		}
		dec := d.askBody()
		d.copies()
		d.openWalk()
		d.keys("y", "1")
		cmd := holdVerification(t, d, "y", &calls)
		if d.get(dec.ID).UserRan() {
			t.Fatal("recorded before verification")
		}
		d.run(cmd)
		if calls != 1 || d.get(dec.ID).UserRan() != (outcome == am.CockpitVerified) ||
			d.m.ib.User.Load() != (outcome != am.CockpitRefused) {
			t.Fatal(d.view())
		}
		if outcome == am.CockpitUnknown {
			d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
				calls++
				return am.CockpitVerified, ""
			}
			d.keys("y")
			if calls != 1 || d.get(dec.ID).UserRan() {
				t.Fatal("starting a new copy recorded a run", d.view())
			}
			d.keys("1", "y")
			if calls != 2 || !d.get(dec.ID).UserRan() {
				t.Fatal(d.view())
			}
		}
	}
}

func TestUserRevokedWhileCommandReads(t *testing.T) {
	d := newDrv(t, 92, 29)
	d.setAccess(accessCases[0])
	dec := d.askBody()
	started := make(chan struct{})
	finished := make(chan struct{})
	ib := d.ib
	cmd := func() tea.Msg {
		close(started)
		defer close(finished)
		_ = ib.MarkRan(dec.ID, dec.Rev)
		return nil
	}
	go cmd()
	<-started
	d.m.rejectCockpit(cockpitCheck{am.CockpitRefused, "wrong pane"})
	<-finished
	if err := ib.MarkRan(dec.ID, dec.Rev); err == nil {
		t.Fatal("revocation did not block mark-ran")
	}
}

func TestAsyncMarkRanAmendedWhileVerifying(t *testing.T) {
	d := newDrv(t, 92, 29)
	d.setAccess(accessCases[0])
	calls := 0
	d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
		calls++
		return am.CockpitVerified, ""
	}
	dec := d.askBody()
	d.copies()
	d.openWalk()
	d.keys("y", "1")
	cmd := holdVerification(t, d, "y", &calls)
	if _, err := d.other.Amend(dec.ID, "s1", false, inbox.AmendInput{Body: ptr("Run something else.")}); err != nil {
		t.Fatal(err)
	}
	d.pollKeep()
	d.run(cmd)
	if calls != 1 || d.get(dec.ID).UserRan() || !strings.Contains(d.text(), "changed: read it again before confirming") {
		t.Fatal(d.view())
	}
}
