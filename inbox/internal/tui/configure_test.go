package tui

import (
	"fmt"
	"strings"
	"testing"
	"time"

	tea "github.com/charmbracelet/bubbletea"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
)

func (f *fakeAM) Configure(id, conversation string, s am.Setting) (string, string) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.switches = append(f.switches, [3]string{id, conversation, s.Kind + "=" + s.Value})
	if f.busy > 0 {
		f.busy--
		return "", "agent-manager switch: session " + id + " is busy: working; try again once it is idle"
	}
	if f.fail != "" {
		return "", f.fail
	}
	row := am.Find(f.sessions, id)
	if f.noWrite {
		return conversation, ""
	}
	if s.Kind == "yolo" {
		row["yolo"] = s.Value == "true"
	} else {
		row[s.Kind] = s.Value
	}
	return conversation, ""
}

// cfgDrv is a user's panel over one codex session in the given status.
func cfgDrv(t *testing.T, status string, w, h int) (*drv, am.Session) {
	t.Helper()
	d := newDrv(t, w, h)
	d.m.ib.User.Store(true)
	row := am.Session{"id": "s1", "name": "chief", "tool": "codex", "running": true, "status": status,
		"agent_session_id": "c1", "yolo": false, "model": "gpt-5", "effort": "medium"}
	d.am.sessions = am.Sessions{row}
	d.m.snap.sessions = d.am.sessions
	d.am.options = am.SwitchOptions{Tools: []am.ToolOption{{Name: "codex", Yolo: true, Model: true, Effort: []string{"low", "medium", "high"}}}}
	return d, row
}

func (d *drv) typeText(s string) {
	d.send(tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune(s)})
}

func TestYoloScreens(t *testing.T) {
	d, row := cfgDrv(t, "idle", 92, 29)
	d.rawKeys("S", "y")
	if d.m.scr != scYolo || !strings.Contains(d.view(), "Enable YOLO") || d.m.cursor != 0 {
		t.Fatal(d.view())
	}
	golden(t, "yolo-screen-92x29", d.view())
	d.rawKeys("enter")
	if len(d.am.switches) != 0 || d.m.scr != scAgents {
		t.Fatal("Cancel is the default and returns to the picker")
	}
	d.rawKeys("y", "down", "enter")
	if d.m.scr != scYoloConfirm || len(d.am.switches) != 0 {
		t.Fatal(d.view())
	}
	golden(t, "yolo-confirm-92x29", d.view())
	d.rawKeys("enter")
	if d.m.scr != scAgents || len(d.am.switches) != 0 {
		t.Fatal("enable needs a typed y")
	}
	d.rawKeys("y", "down", "enter", "y")
	if len(d.am.switches) != 1 || d.am.switches[0] != [3]string{"s1", "c1", "yolo=true"} || row["yolo"] != true || !d.m.flashOK {
		t.Fatal(d.view(), d.am.switches)
	}
	// disabling needs only enter
	d.rawKeys("y", "down", "enter")
	if len(d.am.switches) != 2 || row["yolo"] != false || d.m.flash != "YOLO disabled for chief" {
		t.Fatal(d.view(), d.am.switches)
	}
}

func TestModelScreen(t *testing.T) {
	d, row := cfgDrv(t, "idle", 92, 29)
	d.rawKeys("S", "m")
	if d.m.scr != scModel || !strings.Contains(d.m.ti.Value(), "gpt-5") {
		t.Fatal(d.view())
	}
	golden(t, "model-screen-92x29", d.view())
	d.rawKeys("ctrl+d")
	if len(d.am.switches) != 0 || d.m.flash != "model unchanged" {
		t.Fatal("unchanged model keeps the session")
	}
	d.rawKeys("m")
	for range "gpt-5" {
		d.rawKeys("backspace")
	}
	d.typeText("o3 x")
	d.rawKeys("ctrl+d")
	if d.m.scr != scModel || len(d.am.switches) != 0 {
		t.Fatal("spaces are refused", d.view())
	}
	for range "o3 x" {
		d.rawKeys("backspace")
	}
	d.typeText("o3")
	d.rawKeys("ctrl+d")
	if len(d.am.switches) != 1 || d.am.switches[0] != [3]string{"s1", "c1", "model=o3"} || row["model"] != "o3" || !d.m.flashOK {
		t.Fatal(d.view(), d.am.switches)
	}
	d.rawKeys("m", "esc")
	if d.m.scr != scAgents || len(d.am.switches) != 1 {
		t.Fatal(d.view())
	}
}

func TestEffortScreen(t *testing.T) {
	d, row := cfgDrv(t, "idle", 92, 29)
	d.rawKeys("S", "e")
	v := d.view()
	if d.m.scr != scEffort || !strings.Contains(v, "low") || !strings.Contains(v, "high") || strings.Contains(v, "› medium") || d.m.switchChoices[0] == "medium" {
		t.Fatal(v)
	}
	golden(t, "effort-screen-92x29", v)
	d.rawKeys("down", "enter")
	if len(d.am.switches) != 1 || d.am.switches[0] != [3]string{"s1", "c1", "effort=high"} || row["effort"] != "high" {
		t.Fatal(d.view(), d.am.switches)
	}
	d.am.options.Tools[0].Effort = nil
	d.rawKeys("e")
	if d.m.scr != scAgents || d.m.flashOK || !strings.Contains(d.m.flash, "effort is unavailable for codex") {
		t.Fatal(d.m.flash)
	}
	d.am.options.Tools[0].Model = false
	d.rawKeys("m")
	if d.m.scr != scAgents || !strings.Contains(d.m.flash, "model is unavailable for codex") {
		t.Fatal(d.m.flash)
	}
}

func TestConfigureRefusals(t *testing.T) {
	for _, tc := range []struct {
		name, want string
		edit       func(am.Session)
		options    func(*am.SwitchOptions)
	}{
		{"stopped", "not running", func(r am.Session) { r["running"] = false }, nil},
		{"no conversation", "no conversation", func(r am.Session) { r["agent_session_id"] = "" }, nil},
		{"unsupported tool", "YOLO is unavailable for codex", nil, func(o *am.SwitchOptions) { o.Tools[0].Yolo = false }},
		{"unknown yolo", "Update agent-manager", func(r am.Session) { delete(r, "yolo") }, nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			d, row := cfgDrv(t, "idle", 92, 29)
			if tc.edit != nil {
				tc.edit(row)
			}
			if tc.options != nil {
				tc.options(&d.am.options)
			}
			d.rawKeys("S", "y")
			if d.m.scr != scAgents || d.m.flashOK || !strings.Contains(d.m.flash, tc.want) || len(d.am.switches) != 0 {
				t.Fatal(d.m.scr, d.m.flash)
			}
		})
	}
	t.Run("archived", func(t *testing.T) {
		d, row := cfgDrv(t, "idle", 92, 29)
		d.m.snap.sessions = d.am.sessions
		row["archived"] = true
		d.m.openConfigure(d.am, row, scEffort)
		if !strings.Contains(d.m.flash, "not running") {
			t.Fatal(d.m.flash)
		}
	})
}

func TestYoloGuard(t *testing.T) {
	d, _ := cfgDrv(t, "idle", 92, 29)
	d.m.ib.User.Store(false)
	d.m.prodBlock = "inside claude"
	d.rawKeys("S", "y")
	if d.m.scr != scAgents || d.m.flash != "YOLO blocked: inside claude" {
		t.Fatal(d.m.flash)
	}
	d.rawKeys("e")
	if d.m.scr != scEffort {
		t.Fatal("the guard does not apply to effort", d.view())
	}
	d.rawKeys("enter")
	if len(d.am.switches) != 1 {
		t.Fatal(d.am.switches)
	}
}

func TestYoloCockpitVerifiedAtOpenConfirmAndApply(t *testing.T) {
	d, _ := cfgDrv(t, "working", 92, 29)
	d.m.ib.User.Store(false)
	verified := true
	calls := 0
	d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
		calls++
		if verified {
			return am.CockpitVerified, ""
		}
		return am.CockpitRefused, "wrong pane"
	}
	d.rawKeys("S", "y", "down", "enter")
	if calls != 1 || d.m.scr != scYoloConfirm {
		t.Fatal(calls, d.view())
	}
	verified = false
	d.rawKeys("y")
	if len(d.am.switches) != 0 || len(d.m.pending) != 0 || d.m.flash != "cockpit no longer verified: wrong pane" {
		t.Fatal(d.view())
	}

	verified = true
	d.rawKeys("y", "down", "enter", "y")
	if len(d.m.pending) != 1 {
		t.Fatal("busy session waits")
	}
	verified = false
	d.m.snap.sessions[0]["status"] = "idle"
	d.poll()
	if len(d.am.switches) != 0 || len(d.m.pending) != 0 || !strings.Contains(d.m.flash, "cockpit no longer verified: wrong pane") || d.m.flashOK {
		t.Fatal("guard re-checked when applied", d.m.flash, d.m.pending)
	}
}

func TestPendingWaitsForIdle(t *testing.T) {
	d, row := cfgDrv(t, "working", 92, 29)
	d.rawKeys("S", "y", "down", "enter", "y")
	if len(d.am.switches) != 0 || len(d.m.pending) != 1 || !strings.Contains(d.view(), "YOLO on · waits for idle") {
		t.Fatal(d.view())
	}
	golden(t, "picker-pending-92x29", d.view())
	d.poll()
	if len(d.am.switches) != 0 {
		t.Fatal("still working")
	}
	row["status"] = "idle"
	d.poll()
	if len(d.am.switches) != 1 || d.am.switches[0] != [3]string{"s1", "c1", "yolo=true"} || len(d.m.pending) != 0 || !d.m.flashOK || row["yolo"] != true {
		t.Fatal(d.view(), d.am.switches)
	}
	d.poll()
	if len(d.am.switches) != 1 {
		t.Fatal("applied once")
	}
}

func TestPendingKeptOnBusyDroppedOnOtherErrors(t *testing.T) {
	d, row := cfgDrv(t, "idle", 92, 29)
	clock := d.m.now()
	d.m.now = func() time.Time { return clock }
	d.am.busy = 2
	d.rawKeys("S", "e", "down", "enter")
	if len(d.am.switches) != 1 || len(d.m.pending) != 1 {
		t.Fatal(d.view())
	}
	if strings.Contains(d.m.flash, "busy") {
		t.Fatal("busy is not an error flash", d.m.flash)
	}
	clock = clock.Add(5 * time.Second)
	d.poll()
	if len(d.am.switches) != 2 || len(d.m.pending) != 1 {
		t.Fatal("busy retried", d.am.switches)
	}
	d.am.fail = "refused: conversation changed"
	clock = clock.Add(10 * time.Second)
	d.poll()
	if len(d.am.switches) != 3 || len(d.m.pending) != 0 || d.m.flashOK || d.m.flash != "refused: conversation changed" {
		t.Fatal(d.m.flash, d.m.pending)
	}
	d.am.fail = ""
	d.poll()
	if len(d.am.switches) != 3 || row["effort"] != "medium" {
		t.Fatal("dropped change is not retried")
	}
}

func TestPendingReplacedCancelledAndDropped(t *testing.T) {
	d, _ := cfgDrv(t, "working", 92, 29)
	d.rawKeys("S", "e", "down", "enter")
	d.rawKeys("e", "enter")
	p := d.m.pending["s1"]
	if len(d.m.pending) != 1 || p.set != (am.Setting{Kind: "effort", Value: "low"}) {
		t.Fatal("a new confirm replaces", d.m.pending)
	}
	d.rawKeys("x")
	if len(d.m.pending) != 0 || !strings.Contains(d.m.flash, "cancelled effort low") || strings.Contains(d.view(), "waits for idle") {
		t.Fatal(d.view())
	}
	d.rawKeys("e", "enter")
	d.m.snap.sessions[0]["running"] = false
	d.poll()
	if len(d.m.pending) != 0 || !strings.Contains(d.m.flash, "dropped") || len(d.am.switches) != 0 {
		t.Fatal(d.m.flash)
	}
}

func TestPostSwitchMismatchFlashesFailure(t *testing.T) {
	d, row := cfgDrv(t, "idle", 92, 29)
	d.am.noWrite = true
	d.rawKeys("S", "e", "enter")
	if d.m.flashOK || d.m.flash != "Could not verify effort change for chief" || row["effort"] != "medium" {
		t.Fatal(d.m.flash)
	}
}

func TestStaleConversationIsRefusedNotPatched(t *testing.T) {
	d, row := cfgDrv(t, "working", 92, 29)
	d.rawKeys("S", "e", "enter")
	row["agent_session_id"] = "c2"
	d.am.fail = "session s1 runs conversation c2, not c1"
	row["status"] = "idle"
	d.poll()
	if d.am.switches[0] != [3]string{"s1", "c1", "effort=low"} || len(d.m.pending) != 0 || d.m.flashOK {
		t.Fatal(d.am.switches, d.m.flash)
	}
}

func TestAgentPickerKeysFooter(t *testing.T) {
	d, _ := cfgDrv(t, "idle", 92, 29)
	d.rawKeys("S")
	v := d.view()
	for _, k := range []string{"YOLO", "model", "effort"} {
		if !strings.Contains(v, k) {
			t.Fatal(fmt.Sprintf("%s missing:\n%s", k, v))
		}
	}
}

func TestAsyncYoloVerification(t *testing.T) {
	for _, phase := range []string{"open", "confirm"} {
		for _, outcome := range []am.CockpitVerification{am.CockpitVerified, am.CockpitRefused, am.CockpitUnknown} {
			t.Run(phase+fmt.Sprint(outcome), func(t *testing.T) {
				d, _ := cfgDrv(t, "idle", 92, 29)
				d.setAccess(accessCases[0])
				calls := 0
				d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
					calls++
					return am.CockpitVerified, ""
				}
				d.rawKeys("S")
				key := "y"
				if phase == "confirm" {
					d.rawKeys("y", "down", "enter")
				}
				d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
					calls++
					return outcome, "wrong pane"
				}
				before := calls
				cmd := holdVerification(t, d, key, &calls)
				if len(d.m.pending) != 0 || len(d.am.switches) != 0 {
					t.Fatal("changed before verification")
				}
				d.run(cmd)
				wantCalls := before + 1
				wantScreen := scAgents
				wantSwitches := 0
				if outcome == am.CockpitVerified {
					if phase == "open" {
						wantScreen = scYolo
					} else {
						wantCalls++
						wantSwitches++
					}
				}
				if calls != wantCalls || d.m.scr != wantScreen || len(d.am.switches) != wantSwitches ||
					d.m.ib.User.Load() != (outcome != am.CockpitRefused) {
					t.Fatal(calls, d.view())
				}
			})
		}
	}
}

func TestAsyncYoloSessionGoneWhileVerifying(t *testing.T) {
	for _, phase := range []string{"open", "confirm"} {
		t.Run(phase, func(t *testing.T) {
			d, _ := cfgDrv(t, "idle", 92, 29)
			d.setAccess(accessCases[0])
			calls := 0
			d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
				calls++
				return am.CockpitVerified, ""
			}
			d.rawKeys("S")
			if phase == "confirm" {
				d.rawKeys("y", "down", "enter")
			}
			cmd := holdVerification(t, d, "y", &calls)
			d.am.sessions = nil
			d.m.sessionsAt = d.m.now().Add(-SessionsEvery)
			d.pollKeep()
			d.run(cmd)
			if d.m.scr != scAgents || len(d.m.pending) != 0 || len(d.am.switches) != 0 {
				t.Fatal(d.view())
			}
		})
	}
}

func TestPendingYoloUnknownAtApply(t *testing.T) {
	d, row := cfgDrv(t, "working", 92, 29)
	d.setAccess(accessCases[0])
	d.rawKeys("S", "y", "down", "enter", "y")
	if len(d.m.pending) != 1 {
		t.Fatal(d.view())
	}
	d.m.verifyYoloCockpit = func() (am.CockpitVerification, string) {
		return am.CockpitUnknown, "timeout"
	}
	row["status"] = "idle"
	d.poll()
	if len(d.m.pending) != 0 || len(d.am.switches) != 0 || !d.m.ib.User.Load() || !d.m.cockpit ||
		d.m.flash != "cockpit check failed: timeout; try again" {
		t.Fatal(d.view())
	}
}

func TestBusyBackoffAndReset(t *testing.T) {
	d, _ := cfgDrv(t, "idle", 92, 29)
	clock := d.m.now()
	d.m.now = func() time.Time { return clock }
	d.am.busy = 20
	d.rawKeys("S", "e", "enter")
	if len(d.am.switches) != 1 {
		t.Fatal(d.am.switches)
	}
	for i, seconds := range []int{5, 10, 20, 40, 60, 60} {
		delay := time.Duration(seconds) * time.Second
		clock = clock.Add(delay - time.Millisecond)
		d.poll()
		if len(d.am.switches) != i+1 || !strings.Contains(d.view(), "waits for idle") {
			t.Fatal("retried early", d.am.switches, d.view())
		}
		clock = clock.Add(time.Millisecond)
		d.poll()
		if len(d.am.switches) != i+2 || len(d.m.pending) != 1 || strings.Contains(d.m.flash, "busy") {
			t.Fatal("did not retry at deadline", d.am.switches, d.view())
		}
	}
	for _, cancel := range []bool{false, true} {
		before := len(d.am.switches)
		if cancel {
			d.rawKeys("x")
			if len(d.m.pending) != 0 {
				t.Fatal("cancel did not drop pending")
			}
		}
		d.rawKeys("e", "enter")
		if len(d.am.switches) != before+1 {
			t.Fatal("request did not reset backoff", d.am.switches)
		}
		if p := d.m.pending["s1"]; p.busyCount != 1 || !p.nextAttempt.Equal(clock.Add(5*time.Second)) {
			t.Fatal(p)
		}
	}
}
