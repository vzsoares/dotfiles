//! The session picker: moving a session to another account or provider, and
//! changing its YOLO, model or effort once it is idle.

use std::collections::{HashMap, HashSet};

use chrono::Duration;
use serde_json::Value;
use zen_am::{Session, field};
use zen_core::py;
use zen_inbox::am::{self, Sessions};
use zen_inbox::client::{Cockpit, Setting, busy};

use super::layout::{Item, item};
use super::{App, Msg, Screen, Then};
use crate::view::Now;

/// The wait after each busy refusal doubles from the first up to the last.
const RETRY_FIRST: i64 = 5;
const RETRY_MAX: i64 = 60;

/// One setting waiting for its session to go idle, bound to the conversation
/// the screen showed: Nanduti refuses the restart if it changed since.
#[derive(Clone, Debug)]
struct Pending {
    set: Setting,
    conversation: String,
    name: String,
    refusals: u32,
    next: Option<Now>,
}

#[derive(Debug, Default)]
pub(super) struct Agents {
    /// The session being changed, as its screen showed it.
    pub target: Session,
    pub choices: Vec<String>,
    /// Both live in memory only.
    pending: HashMap<String, Pending>,
    applying: HashSet<String>,
}

impl Agents {
    /// When a refused change may be tried again.
    pub(super) fn retries(&self) -> Vec<Now> {
        self.pending.values().filter_map(|p| p.next).collect()
    }
}

/// What a switch screen needs before it opens.
#[derive(Debug)]
pub(crate) enum Choices {
    Error(String),
    Menu(Screen, Vec<String>),
    /// The model box, filled with the current model.
    Model(String),
}

#[derive(Debug)]
pub(crate) struct Configured {
    id: String,
    end: End,
    sessions: Sessions,
}

#[derive(Debug)]
enum End {
    Done(String),
    Failed(String),
    /// Nanduti refused because the session is busy.
    Busy,
    /// The cockpit check before a YOLO change did not pass.
    Rejected((Cockpit, String)),
}

fn setting_text(s: &Setting) -> String {
    match (s.kind, s.value.as_str()) {
        ("yolo", "true") => "YOLO on".into(),
        ("yolo", _) => "YOLO off".into(),
        (kind, v) => format!("{kind} {v}"),
    }
}

fn done_text(name: &str, s: &Setting) -> String {
    match (s.kind, s.value.as_str()) {
        ("yolo", "true") => format!("YOLO enabled for {name}"),
        ("yolo", _) => format!("YOLO disabled for {name}"),
        (kind, v) => format!("{name}: {kind} set to {v}"),
    }
}

/// Whether the session row reports the setting.
fn holds(row: &Session, s: &Setting) -> bool {
    match s.kind {
        "yolo" => row.get("yolo").and_then(Value::as_bool) == Some(s.value == "true"),
        kind => field(row, kind) == s.value,
    }
}

fn idle(s: Option<&Session>) -> bool {
    matches!(am::status(s).as_str(), "idle" | "finished")
}

fn running(s: &Session) -> bool {
    s.get("running").and_then(Value::as_bool) == Some(true)
}

impl App {
    fn session(&self, id: &str) -> Option<&Session> {
        am::find(&self.sessions, id)
    }

    /// Every session that is not archived, chief and orchestrator first.
    pub(super) fn agent_items(&self) -> Vec<Item> {
        let mut list: Vec<&Session> = self
            .sessions
            .iter()
            .flatten()
            .filter(|s| !field(s, "id").is_empty() && !py::truthy(s.get("archived")))
            .collect();
        list.sort_by_key(|s| {
            let name = field(s, "name");
            let first = ["chief", "orchestrator"].iter().position(|n| *n == name);
            (first.unwrap_or(2), name.to_owned())
        });
        list.into_iter()
            .map(|s| {
                let id = field(s, "id");
                let name = match field(s, "name") {
                    "" => id,
                    n => n,
                };
                let mut label = format!("{name} · {} · {}", field(s, "tool"), am::status(Some(s)));
                let profile = field(s, "environment");
                if !profile.is_empty() {
                    label += &format!(" · {profile}");
                }
                if self.agents.applying.contains(id) {
                    label += " · restarting…";
                } else if let Some(p) = self.agents.pending.get(id) {
                    label += &format!(" · {} · waits for idle", setting_text(&p.set));
                }
                item(label, id)
            })
            .collect()
    }

    pub(super) fn key_agents(&mut self, k: &str) {
        if k == "esc" || k == "backspace" {
            self.scr = Screen::List;
            self.cursor = 0;
            return;
        }
        let items = self.agent_items();
        let Some(id) = items.get(self.cursor).map(|it| it.value.clone()) else {
            return;
        };
        let want = match k {
            "y" => Screen::Yolo,
            "m" => Screen::Model,
            "e" => Screen::Effort,
            "enter" | "a" => Screen::SwitchProfiles,
            "p" => Screen::SwitchTools,
            "x" => return self.cancel_pending(&id),
            _ => return,
        };
        self.load_choices(&id, want);
    }

    fn cancel_pending(&mut self, id: &str) {
        let name = self.session(id).map_or("", |s| field(s, "name")).to_owned();
        if self.agents.applying.contains(id) {
            self.say(format!("{name} is already restarting"), false);
        } else if let Some(p) = self.agents.pending.remove(id) {
            let what = setting_text(&p.set);
            self.say(format!("cancelled {what} for {name}"), true);
        }
    }

    /// Loads what a switch screen offers for the session.
    pub(super) fn load_choices(&mut self, id: &str, want: Screen) {
        let Some(target) = self.session(id).cloned() else {
            return;
        };
        if !matches!(want, Screen::SwitchProfiles | Screen::SwitchTools) {
            self.open_configure(target, want);
            return;
        }
        self.agents.target = target.clone();
        self.busy = "Loading switch options…".into();
        self.cmd(move |c| {
            Some(Msg::Choices(match c.client.options() {
                Err(e) => Choices::Error(e),
                Ok(o) => {
                    let (all, current) = if want == Screen::SwitchProfiles {
                        (o.profiles, field(&target, "environment"))
                    } else {
                        let tools = o.tools.into_iter().map(|t| t.name).collect();
                        (tools, field(&target, "tool"))
                    };
                    let others = all.into_iter().filter(|c| c != current);
                    Choices::Menu(want, others.collect())
                }
            }))
        });
    }

    fn open_configure(&mut self, target: Session, want: Screen) {
        let (id, conversation) = (
            field(&target, "id").to_owned(),
            field(&target, "agent_session_id").to_owned(),
        );
        let why = if !running(&target) {
            "not running; start it before changing settings"
        } else if conversation.trim().is_empty() {
            "has no conversation to resume"
        } else if self.agents.applying.contains(&id) {
            "restart in progress"
        } else if want == Screen::Yolo {
            self.allow_yolo(Then::OpenYolo { id, conversation });
            return;
        } else {
            self.load_configure(target, want);
            return;
        };
        self.say(format!("{}: {why}", field(&target, "name")), false);
    }

    /// Only the user changes YOLO: a plain terminal, or the cockpit verified
    /// again now.
    fn allow_yolo(&mut self, then: Then) {
        if self.is_user() && !self.cockpit {
            self.go(then);
        } else {
            self.check_yolo(then);
        }
    }

    fn check_yolo(&mut self, then: Then) {
        self.busy = "Verifying cockpit…".into();
        let cockpit = self.cockpit;
        self.cmd(move |c| {
            Some(Msg::Verified {
                check: (c.verify)(&*c.client),
                cockpit,
                then,
            })
        });
    }

    /// The live session, while it still runs the conversation the screen showed.
    fn same_conversation(&self, id: &str, conversation: &str) -> Option<&Session> {
        self.session(id)
            .filter(|s| am::live(Some(s)) && field(s, "agent_session_id") == conversation)
    }

    pub(super) fn open_yolo(&mut self, id: &str, conversation: &str) {
        if self.agents.applying.contains(id) {
            return;
        }
        if let Some(row) = self.same_conversation(id, conversation).cloned() {
            self.load_configure(row, Screen::Yolo);
        }
    }

    fn load_configure(&mut self, target: Session, want: Screen) {
        self.agents.target = target.clone();
        self.busy = "Loading options…".into();
        self.cmd(move |c| {
            let tool = field(&target, "tool");
            let options = match c.client.options() {
                Ok(o) => o,
                Err(e) => return Some(Msg::Choices(Choices::Error(e))),
            };
            let opt = options.tools.into_iter().find(|t| t.name == tool);
            let opt = opt.unwrap_or_default();
            let no = |what: &str| Choices::Error(format!("{what} is unavailable for {tool}"));
            let on = target.get("yolo").and_then(Value::as_bool);
            Some(Msg::Choices(match want {
                Screen::Yolo if !opt.yolo => no("YOLO"),
                Screen::Yolo => match on {
                    None => Choices::Error(
                        "YOLO state unavailable. Update agent-manager and its daemon.".into(),
                    ),
                    Some(on) => {
                        let act = if on { "Disable" } else { "Enable" };
                        let act = format!("{act} YOLO and restart");
                        Choices::Menu(want, vec!["Cancel".into(), act])
                    }
                },
                Screen::Model if !opt.model => no("model"),
                Screen::Model => Choices::Model(field(&target, "model").into()),
                _ if opt.effort.is_empty() => no("effort"),
                _ => {
                    let now = field(&target, "effort");
                    let others = opt.effort.into_iter().filter(|e| e != now);
                    Choices::Menu(want, others.collect())
                }
            }))
        });
    }

    pub(super) fn on_choices(&mut self, c: Choices) {
        self.busy.clear();
        let error = match c {
            Choices::Error(e) => e,
            Choices::Menu(_, v) if v.is_empty() => "no other options are configured".into(),
            Choices::Menu(scr, v) => {
                self.agents.choices = v;
                self.scr = scr;
                self.cursor = 0;
                return;
            }
            Choices::Model(current) => {
                self.ti.placeholder = "model";
                self.ti.set(&current);
                self.scr = Screen::Model;
                self.cursor = 0;
                return;
            }
        };
        self.scr = Screen::Agents;
        self.say(error, false);
    }

    fn show_agents(&mut self) {
        self.scr = Screen::Agents;
        self.cursor = 0;
    }

    pub(super) fn key_choices(&mut self, k: &str) {
        if k == "esc" || k == "backspace" {
            self.show_agents();
            return;
        }
        let picked = self.agents.choices.get(self.cursor).cloned();
        let Some(choice) = picked.filter(|_| k == "enter") else {
            return;
        };
        let yolo = |v: &str| Setting {
            kind: "yolo",
            value: v.into(),
        };
        match self.scr {
            Screen::Effort => self.request(Setting {
                kind: "effort",
                value: choice,
            }),
            Screen::Yolo if self.cursor == 0 => self.show_agents(),
            Screen::Yolo if holds(&self.agents.target, &yolo("true")) => {
                self.request(yolo("false"));
            }
            Screen::Yolo => {
                self.scr = Screen::YoloConfirm;
                self.cursor = 0;
            }
            Screen::SwitchProfiles => self.switch(String::new(), choice),
            _ => self.switch(choice, String::new()),
        }
    }

    pub(super) fn key_yolo_confirm(&mut self, k: &str) {
        if k == "y" {
            self.request(Setting {
                kind: "yolo",
                value: "true".into(),
            });
        } else {
            self.show_agents();
        }
    }

    pub(super) fn submit_model(&mut self) {
        let v = self.ti.value().trim().to_owned();
        if v.is_empty() || v == field(&self.agents.target, "model") {
            self.show_agents();
            self.say("model unchanged", true);
        } else if v.contains(char::is_whitespace) {
            self.say("a model name has no spaces", false);
        } else {
            self.request(Setting {
                kind: "model",
                value: v,
            });
        }
    }

    fn switch(&mut self, tool: String, profile: String) {
        let id = field(&self.agents.target, "id").to_owned();
        let name = field(&self.agents.target, "name").to_owned();
        self.busy = format!("Switching {name}…");
        self.cmd(move |c| {
            let (flash, ok) = match c.client.switch(&id, &tool, &profile) {
                Err(e) => (e, false),
                Ok(()) if tool.is_empty() => {
                    (format!("switched {name} to profile {profile}"), true)
                }
                Ok(()) => (
                    format!("switched {name} to {tool} with a fresh conversation"),
                    true,
                ),
            };
            Some(Msg::Switched {
                flash,
                ok,
                sessions: c.client.sessions(),
            })
        });
    }

    // ----------------------------------------------------------- settings --

    /// Queues a change for the session on screen: applied now when it is
    /// idle, else once it is. The YOLO guard runs now and again then.
    fn request(&mut self, set: Setting) {
        self.show_agents();
        let get = |k: &str| field(&self.agents.target, k).to_owned();
        let (id, name, conversation) = (get("id"), get("name"), get("agent_session_id"));
        if set.kind == "yolo" {
            self.allow_yolo(Then::QueueYolo {
                id,
                name,
                conversation,
                set,
            });
        } else {
            self.queue_change(id, name, conversation, set);
        }
    }

    pub(super) fn queue_yolo(&mut self, id: String, name: String, conv: String, set: Setting) {
        if self.same_conversation(&id, &conv).is_some() {
            self.queue_change(id, name, conv, set);
        }
    }

    fn queue_change(&mut self, id: String, name: String, conversation: String, set: Setting) {
        if self.agents.applying.contains(&id) {
            self.say(format!("{name}: restart in progress"), false);
            return;
        }
        if !idle(self.session(&id)) {
            let what = setting_text(&set);
            self.say(
                format!("{what} for {name} waits for idle (x cancels)"),
                true,
            );
        }
        let p = Pending {
            set,
            conversation,
            name,
            refusals: 0,
            next: None,
        };
        self.agents.pending.insert(id, p);
        self.apply_due();
    }

    /// Starts every pending change whose session is idle and drops those
    /// whose session is gone.
    pub(super) fn apply_due(&mut self) {
        if self.agents.pending.is_empty() {
            return;
        }
        let now = self.now();
        let mut ids: Vec<String> = self.agents.pending.keys().cloned().collect();
        ids.retain(|id| !self.agents.applying.contains(id));
        for id in ids {
            let live = am::live(self.session(&id));
            let ready = idle(self.session(&id));
            if !live {
                if let Some(p) = self.agents.pending.remove(&id) {
                    let what = setting_text(&p.set);
                    self.say(format!("{what} dropped: {} is not running", p.name), false);
                }
                continue;
            }
            let Some(p) = self.agents.pending.get(&id).cloned() else {
                continue;
            };
            if ready && p.next.is_none_or(|t| now >= t) {
                self.apply_change(id, p);
            }
        }
    }

    fn apply_change(&mut self, id: String, p: Pending) {
        self.agents.applying.insert(id.clone());
        let guarded = p.set.kind == "yolo" && (!self.is_user() || self.cockpit);
        self.cmd(move |c| {
            let end = |end: End, sessions: Sessions| {
                Some(Msg::Configured(Configured {
                    id: id.clone(),
                    end,
                    sessions,
                }))
            };
            if guarded {
                let check = (c.verify)(&*c.client);
                if check.0 != Cockpit::Verified {
                    return end(End::Rejected(check), c.client.sessions());
                }
            }
            let resumed = match c.client.configure(&id, &p.conversation, &p.set) {
                Ok(conversation) => conversation,
                Err(e) if busy(&e) => return end(End::Busy, c.client.sessions()),
                Err(e) => return end(End::Failed(e), c.client.sessions()),
            };
            let sessions = c.client.sessions();
            let kept = am::find(&sessions, &id).is_some_and(|row| {
                running(row) && field(row, "agent_session_id") == resumed && holds(row, &p.set)
            });
            let outcome = if kept {
                End::Done(done_text(&p.name, &p.set))
            } else {
                End::Failed(format!(
                    "Could not verify {} change for {}",
                    p.set.kind, p.name
                ))
            };
            end(outcome, sessions)
        });
    }

    pub(super) fn on_configured(&mut self, c: Configured) {
        self.agents.applying.remove(&c.id);
        self.set_sessions(c.sessions);
        let (text, ok) = match c.end {
            End::Busy => {
                let now = self.now();
                if let Some(p) = self.agents.pending.get_mut(&c.id) {
                    let wait = RETRY_FIRST << p.refusals.min(4);
                    p.next = Some(now + Duration::seconds(wait.min(RETRY_MAX)));
                    p.refusals += 1;
                }
                return;
            }
            End::Rejected(check) => {
                self.agents.pending.remove(&c.id);
                self.reject_cockpit(check);
                return;
            }
            End::Done(t) => (t, true),
            End::Failed(t) => (t, false),
        };
        self.agents.pending.remove(&c.id);
        self.say(text, ok);
    }
}
