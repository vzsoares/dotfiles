package tui

import (
	"strings"
	"testing"

	"github.com/vzsoares/dotfiles/inbox/internal/inbox"
)

type access struct {
	name            string
	current, verify func() (bool, string)
	open            bool
}

func fixed(ok bool, why string) func() (bool, string) {
	return func() (bool, string) { return ok, why }
}

// accessCases are the four watcher states a prod ask can meet, as guard.Current
// and the verified-cockpit check report them.
var accessCases = []access{
	{"verified cockpit", fixed(false, "AGENT_MANAGER_SESSION_ID is set"), fixed(true, ""), true},
	{"agent session", fixed(false, "CLAUDECODE is set"), fixed(false, "CLAUDECODE is set"), false},
	{"env unset, unverified", fixed(false, "inside claude (pid 40)"), fixed(false, "missing cockpit session ID"), false},
	{"env set, unverified", fixed(false, "AGENT_MANAGER_SESSION_ID is set"), fixed(false, "wrong pane"), false},
}

func TestOpenToUser(t *testing.T) {
	for _, tc := range accessCases {
		ok, reason, via := openToUser(tc.current, tc.verify)
		if ok != tc.open || via != tc.open || (!ok && reason == "") {
			t.Fatalf("%s: %v %q %v", tc.name, ok, reason, via)
		}
	}
	if ok, _, via := openToUser(fixed(true, ""), fixed(false, "")); !ok || via {
		t.Fatal("a plain terminal needs no verification")
	}
	if _, reason, _ := openToUser(fixed(false, "first"), fixed(false, "second")); reason != "first; second" {
		t.Fatal(reason)
	}
}

func (d *drv) setAccess(tc access) {
	ok, reason, via := openToUser(tc.current, tc.verify)
	d.m.ib.User, d.m.prodBlock, d.m.cockpit, d.m.verifyYoloCockpit = ok, reason, via, tc.verify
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
	tc.verify = func() (bool, string) { return verified, "wrong pane" }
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
	if d.m.ib.User || len(d.m.p.staged) != 0 || !strings.Contains(d.m.flash, "no longer verified: wrong pane") {
		t.Fatal(d.m.flash, d.m.ib.User)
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
	tc.verify = func() (bool, string) { calls++; return true, "" }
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
	tc.verify = func() (bool, string) { return verified, "wrong pane" }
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
	if got := d.get(push.ID); got.Status != "open" || len(d.m.p.staged) != 0 || d.m.ib.User {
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
	tc.verify = func() (bool, string) { return verified, "wrong pane" }
	d.setAccess(tc)
	verified = false
	d.m.ranAsk = "d1"
	if !d.m.keyYank("y") || d.m.ib.User || !strings.Contains(d.m.copied, "no longer verified") {
		t.Fatal(d.m.copied)
	}
}
