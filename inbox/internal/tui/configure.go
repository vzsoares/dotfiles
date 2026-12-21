package tui

import (
	"fmt"
	"strings"
	"time"

	tea "github.com/charmbracelet/bubbletea"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
)

// pendingChange is one setting waiting for its session to go idle. The
// conversation is the one the screen showed: Nanduti refuses the restart if
// it changed since.
type pendingChange struct {
	set          am.Setting
	conversation string
	name         string
	busyCount    int
	nextAttempt  time.Time
}

type configureDoneMsg struct {
	id, flash string
	ok, retry bool
	snap      snapshot
	check     *cockpitCheck
}

func (p pendingChange) text() string {
	switch p.set.Kind {
	case "yolo":
		if p.set.Value == "true" {
			return "YOLO on"
		}
		return "YOLO off"
	default:
		return p.set.Kind + " " + p.set.Value
	}
}

func (m *Model) pendingNote(id string) string {
	p, ok := m.pending[id]
	switch {
	case m.applying[id]:
		return " · restarting…"
	case ok:
		return " · " + p.text() + " · waits for idle"
	}
	return ""
}

func (m *Model) cancelPending(target am.Session) {
	id, _ := target["id"].(string)
	name, _ := target["name"].(string)
	p, ok := m.pending[id]
	switch {
	case m.applying[id]:
		m.flash, m.flashOK = name+" is already restarting", false
	case !ok:
		return
	default:
		delete(m.pending, id)
		m.flash, m.flashOK = "cancelled "+p.text()+" for "+name, true
	}
	m.flashAt = m.now()
}

func hasConversation(target am.Session) bool {
	id, _ := target["id"].(string)
	conversation, _ := target["agent_session_id"].(string)
	return id != "" && strings.TrimSpace(conversation) != ""
}

func (m *Model) allowYolo(next func() tea.Cmd) tea.Cmd {
	if m.ib.User.Load() && !m.cockpit {
		return next()
	}
	if m.verifyYoloCockpit != nil {
		return m.checkCockpit(true, next)
	}
	m.flash, m.flashOK, m.flashAt = "YOLO blocked: "+m.prodBlock, false, m.now()
	return nil
}

// openConfigure loads what the YOLO, model or effort screen needs.
func (m *Model) openConfigure(switcher am.Switcher, target am.Session, want screen) tea.Cmd {
	name, _ := target["name"].(string)
	fail := func(why string) tea.Cmd {
		m.flash, m.flashOK, m.flashAt = name+": "+why, false, m.now()
		return nil
	}
	switch {
	case target["running"] != true || target["archived"] == true:
		return fail("not running; start it before changing settings")
	case !hasConversation(target):
		return fail("has no conversation to resume")
	case m.applying[fmt.Sprint(target["id"])]:
		return fail("restart in progress")
	}
	if want == scYolo {
		id, _ := target["id"].(string)
		conversation := target["agent_session_id"]
		return m.allowYolo(func() tea.Cmd {
			row := am.Find(m.snap.sessions, id)
			if !am.Live(row) || row["agent_session_id"] != conversation || m.applying[id] {
				return nil
			}
			return m.loadConfigure(switcher, row, want)
		})
	}
	return m.loadConfigure(switcher, target, want)
}

func (m *Model) loadConfigure(switcher am.Switcher, target am.Session, want screen) tea.Cmd {
	tool, _ := target["tool"].(string)
	m.switchTarget = target
	m.busy = "Loading options…"
	return func() tea.Msg {
		options, errText := switcher.Options()
		if errText != "" {
			return switchChoicesMsg{err: errText}
		}
		var opt am.ToolOption
		for _, o := range options.Tools {
			if o.Name == tool {
				opt = o
			}
		}
		switch want {
		case scYolo:
			if !opt.Yolo {
				return switchChoicesMsg{err: "YOLO is unavailable for " + tool}
			}
			enabled, known := target["yolo"].(bool)
			if !known {
				return switchChoicesMsg{err: "YOLO state unavailable. Update agent-manager and its daemon."}
			}
			action := "Enable YOLO"
			if enabled {
				action = "Disable YOLO"
			}
			return switchChoicesMsg{screen: want, choices: []string{"Cancel", action + " and restart"}}
		case scModel:
			if !opt.Model {
				return switchChoicesMsg{err: "model is unavailable for " + tool}
			}
			current, _ := target["model"].(string)
			return switchChoicesMsg{screen: want, current: current}
		default:
			current, _ := target["effort"].(string)
			var choices []string
			for _, e := range opt.Effort {
				if e != current {
					choices = append(choices, e)
				}
			}
			if len(opt.Effort) == 0 {
				return switchChoicesMsg{err: "effort is unavailable for " + tool}
			}
			return switchChoicesMsg{screen: want, choices: choices}
		}
	}
}

// chooseSetting handles enter on the YOLO and effort screens.
func (m *Model) chooseSetting() tea.Cmd {
	if m.scr == scEffort {
		return m.request(am.Setting{Kind: "effort", Value: m.switchChoices[m.cursor]})
	}
	if m.cursor == 0 {
		m.scr, m.cursor = scAgents, 0
		return nil
	}
	if m.switchTarget["yolo"] == true {
		return m.request(am.Setting{Kind: "yolo", Value: "false"})
	}
	m.scr, m.cursor = scYoloConfirm, 0
	return nil
}

func (m *Model) keyYoloConfirm(k string) (tea.Model, tea.Cmd) {
	if k != "y" {
		m.scr, m.cursor = scAgents, 0
		return m, nil
	}
	return m, m.request(am.Setting{Kind: "yolo", Value: "true"})
}

func (m *Model) keyModel(msg tea.KeyMsg) (tea.Model, tea.Cmd) {
	submit, cancel, cmd := keyInput(&m.ti, msg)
	switch {
	case cancel:
		m.scr, m.cursor = scAgents, 0
	case submit:
		v := strings.TrimSpace(m.ti.Value())
		current, _ := m.switchTarget["model"].(string)
		switch {
		case v == "" || v == current:
			m.scr, m.cursor = scAgents, 0
			m.flash, m.flashOK, m.flashAt = "model unchanged", true, m.now()
		case strings.ContainsAny(v, " \t\r\n"):
			m.flash, m.flashOK, m.flashAt = "a model name has no spaces", false, m.now()
		default:
			return m, m.request(am.Setting{Kind: "model", Value: v})
		}
	default:
		return m, cmd
	}
	return m, nil
}

// request queues the change for the session being configured; it applies at
// once when the session is idle and otherwise waits. The YOLO guard runs now
// and again when the change applies.
func (m *Model) request(set am.Setting) tea.Cmd {
	m.scr, m.cursor = scAgents, 0
	id, _ := m.switchTarget["id"].(string)
	name, _ := m.switchTarget["name"].(string)
	conversation, _ := m.switchTarget["agent_session_id"].(string)
	queue := func() tea.Cmd {
		return m.queueChange(id, name, conversation, set)
	}
	if set.Kind == "yolo" {
		return m.allowYolo(func() tea.Cmd {
			row := am.Find(m.snap.sessions, id)
			if !am.Live(row) || row["agent_session_id"] != conversation {
				return nil
			}
			return queue()
		})
	}
	return queue()
}

func (m *Model) queueChange(id, name, conversation string, set am.Setting) tea.Cmd {
	if m.applying[id] {
		m.flash, m.flashOK, m.flashAt = name+": restart in progress", false, m.now()
		return nil
	}
	p := pendingChange{set: set, conversation: conversation, name: name}
	m.pending[id] = p
	if !idle(am.Find(m.snap.sessions, id)) {
		m.flash, m.flashOK, m.flashAt = p.text()+" for "+name+" waits for idle (x cancels)", true, m.now()
	}
	return m.applyDue()
}

func idle(s am.Session) bool {
	st := am.Status(s)
	return st == "idle" || st == "finished"
}

// applyDue starts every pending change whose session is idle and drops those
// whose session is gone.
func (m *Model) applyDue() tea.Cmd {
	var cmds []tea.Cmd
	for id, p := range m.pending {
		if m.applying[id] {
			continue
		}
		row := am.Find(m.snap.sessions, id)
		switch {
		case !am.Live(row):
			delete(m.pending, id)
			m.flash, m.flashOK, m.flashAt = p.text()+" dropped: "+p.name+" is not running", false, m.now()
		case idle(row) && !m.now().Before(p.nextAttempt):
			cmds = append(cmds, m.applyCmd(id, p))
		}
	}
	return tea.Batch(cmds...)
}

func (m *Model) applyCmd(id string, p pendingChange) tea.Cmd {
	switcher, ok := m.am.(am.Switcher)
	if !ok {
		delete(m.pending, id)
		return nil
	}
	m.applying[id] = true
	ib, client, w := m.ib, m.am, m.watched()
	cockpit, blocked, verify := m.cockpit, m.prodBlock, m.verifyYoloCockpit
	return func() tea.Msg {
		reload := func() snapshot { return load(ib, client, w, nil, true) }
		if p.set.Kind == "yolo" && (!ib.User.Load() || cockpit) {
			if verify == nil {
				return configureDoneMsg{id: id, flash: "YOLO blocked: " + blocked, snap: reload()}
			}
			outcome, why := verify()
			if outcome != am.CockpitVerified {
				return configureDoneMsg{id: id, check: &cockpitCheck{outcome, why}, snap: reload()}
			}
		}
		resumed, errText := switcher.Configure(id, p.conversation, p.set)
		if errText != "" {
			return configureDoneMsg{id: id, flash: errText, retry: am.Busy(errText), snap: reload()}
		}
		snap := reload()
		row := am.Find(snap.sessions, id)
		if row["id"] != id || row["running"] != true || row["agent_session_id"] != resumed || !holds(row, p.set) {
			return configureDoneMsg{id: id, flash: "Could not verify " + p.set.Kind + " change for " + p.name, snap: snap}
		}
		return configureDoneMsg{id: id, flash: p.done(), ok: true, snap: snap}
	}
}

// holds is whether the session row reports the setting.
func holds(row am.Session, set am.Setting) bool {
	if set.Kind == "yolo" {
		return row["yolo"] == (set.Value == "true")
	}
	return row[set.Kind] == set.Value
}

func (p pendingChange) done() string {
	switch p.set.Kind {
	case "yolo":
		if p.set.Value == "true" {
			return "YOLO enabled for " + p.name
		}
		return "YOLO disabled for " + p.name
	default:
		return p.name + ": " + p.set.Kind + " set to " + p.set.Value
	}
}

// onConfigured ends a restart. Busy refusals back off up to a minute.
func (m *Model) onConfigured(msg configureDoneMsg) tea.Cmd {
	delete(m.applying, msg.id)
	if msg.snap.err == nil {
		m.snap = msg.snap
	}
	if msg.retry {
		p := m.pending[msg.id]
		p.nextAttempt = m.now().Add(min(60*time.Second, 5*time.Second<<p.busyCount))
		p.busyCount = min(p.busyCount+1, 4)
		m.pending[msg.id] = p
		return nil
	}
	delete(m.pending, msg.id)
	if msg.check != nil {
		m.rejectCockpit(*msg.check)
		return nil
	}
	m.flash, m.flashOK, m.flashAt = msg.flash, msg.ok, m.now()
	return nil
}
