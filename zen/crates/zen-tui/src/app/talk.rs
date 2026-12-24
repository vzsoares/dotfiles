//! Talk: the agent's pane in a tmux popup, then which decisions it settled.

use zen_inbox::store::Decision;
use zen_inbox::text::clip;

use super::notes::screen_line;
use super::pass::NOTE_HINT;
use super::{App, Msg, Screen, Snap};

/// Why the popup did not open, the agent's tmux name replaced by its own.
pub(super) fn popup_failed(name: &str, sid: &str, error: &str, chief_key: bool) -> String {
    let target = format!("am_{sid}");
    if error == format!("agent session {target} is not running") {
        let next = if chief_key {
            "; c to message chief"
        } else {
            ""
        };
        return format!("talk popup failed: {name} is not running{next}");
    }
    let error = error.replace(&target, name);
    let or = if chief_key {
        ", or c to message chief"
    } else {
        ""
    };
    format!("talk popup failed: {error}; open {name} in agent-manager{or}")
}

/// How a talk ended.
#[derive(Debug)]
pub(crate) struct Talked {
    /// Why the popup could not open; the settle pick is skipped.
    error: String,
    /// Why the agent got no message; the popup still opened.
    told: String,
    open: Vec<Decision>,
    snap: Snap,
}

/// Tells the agent which decisions the user is about to talk about.
fn message(picked: &[Decision]) -> String {
    let mut out = format!(
        "zen-inbox: the user is opening a talk with you about {} open decision(s). Nothing is answered yet:",
        picked.len()
    );
    for d in picked {
        let q = d.question.split_whitespace().collect::<Vec<_>>().join(" ");
        out += &format!("\n- {}: {}", d.id, clip(&q, 200));
    }
    out
}

impl App {
    /// Opens the pick of decisions to talk about.
    pub(super) fn start_talk(&mut self, from: Screen) {
        if self.round_open().is_empty() {
            self.show_list("nothing open");
            return;
        }
        self.talk_from = from;
        self.talk_cursor = self.cursor;
        self.marked.clear();
        self.scr = Screen::TalkWho;
        self.cursor = 0;
    }

    fn toggle_mark(&mut self, id: Option<String>) {
        if let Some(id) = id
            && !self.marked.remove(&id)
        {
            self.marked.insert(id);
        }
    }

    fn chosen(&self, from: &[Decision]) -> Vec<Decision> {
        let marked = from.iter().filter(|d| self.marked.contains(&d.id));
        marked.cloned().collect()
    }

    pub(super) fn key_talk_who(&mut self, k: &str) {
        match k {
            "space" => {
                let id = self.round_open().get(self.cursor).map(|d| d.id.clone());
                self.toggle_mark(id);
            }
            "enter" => self.talk(),
            "esc" => {
                let cur = self.p.as_ref().map(|p| p.cur.clone());
                match cur.filter(|_| self.talk_from == Screen::Walk) {
                    Some(id) if self.p.as_ref().is_some_and(|p| p.gone.contains(&id)) => {
                        self.advance();
                    }
                    Some(id) => {
                        let at = self.walk_scroll;
                        self.show(&id);
                        self.walk_scroll = at;
                    }
                    None => {
                        self.scr = self.talk_from;
                        self.cursor = self.talk_cursor;
                    }
                }
            }
            _ => {}
        }
    }

    /// Checks the popup can open, tells the agent about the marked decisions
    /// (all when none is), then opens the popup on its pane.
    fn talk(&mut self) {
        let open = self.round_open();
        let picked = match self.chosen(&open) {
            p if p.is_empty() => open,
            p => p,
        };
        let text = message(&picked);
        self.busy = format!("Talking to {}…", self.sname);
        let (sid, w) = (self.sid.clone(), self.watch());
        let task = self.p.as_ref().and_then(|p| p.task.clone());
        self.cmd(move |c| {
            let mut told = String::new();
            let shown = c.client.can_popup(&sid).and_then(|()| {
                told = c.client.send(&sid, &text).2;
                c.client.popup(&sid)
            });
            let mut open = match &shown {
                Ok(()) => c.read(|ib| ib.session_open(&sid)).unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            if let Some(task) = &task {
                open.retain(|d| d.task == *task);
            }
            Some(Msg::Talked(Talked {
                error: shown.err().unwrap_or_default(),
                told,
                open,
                snap: c.load(&w),
            }))
        });
    }

    pub(super) fn on_talked(&mut self, m: Talked) {
        self.busy.clear();
        self.take(m.snap);
        let from = self.notes_len();
        self.talk_told = if m.told.is_empty() {
            String::new()
        } else {
            format!("agent not told: {}", m.told)
        };
        let open: Vec<Decision> = m.open.into_iter().filter(|d| !self.locked(d)).collect();
        if !m.error.is_empty() {
            // c is an answer letter on a question and nothing in Review all.
            let chief_key = !matches!(self.talk_from, Screen::Walk | Screen::All);
            let flash = popup_failed(&self.sname, &self.sid, &m.error, chief_key);
            self.finish_talk(&[], flash);
        } else if open.is_empty() {
            self.finish_talk(&[], "nothing open".into());
        } else {
            self.talk_open = open;
            self.marked.clear();
            self.scr = Screen::TalkPick;
            self.cursor = 0;
        }
        self.follow();
        self.one_note(from);
    }

    pub(super) fn key_talk_pick(&mut self, k: &str) {
        match k {
            "space" => {
                let id = self.talk_open.get(self.cursor).map(|d| d.id.clone());
                self.toggle_mark(id);
            }
            "enter" if !self.chosen(&self.talk_open).is_empty() => {
                self.ti.placeholder = NOTE_HINT;
                self.ti.reset();
                self.scr = Screen::TalkNote;
            }
            "enter" | "esc" => self.finish_talk(&[], "all left open".into()),
            _ => {}
        }
    }

    /// Closes the marked decisions as settled in talk.
    pub(super) fn resolve(&mut self, note: String) {
        self.busy = "Resolving…".into();
        let picked = self.chosen(&self.talk_open);
        let (sid, name, w) = (self.sid.clone(), self.sname.clone(), self.watch());
        self.cmd(move |c| {
            let (mut ids, mut parts, mut errors) = (Vec::new(), Vec::new(), Vec::new());
            match c.inbox() {
                Err(e) => errors.push(e.msg),
                Ok(ib) => {
                    let mut sent = None;
                    let mut task = "";
                    for d in &picked {
                        match ib.resolve(&d.id, &note) {
                            Ok(res) => {
                                ids.push(d.id.clone());
                                task = &d.task;
                                sent = res.or(sent);
                            }
                            Err(e) => errors.push(e.msg),
                        }
                    }
                    if !ids.is_empty() {
                        errors.extend(ib.tell_waiting().iter().map(|t| screen_line(&t.text)));
                        parts.push(format!("resolved {}", ids.join(", ")));
                    }
                    if sent.is_some()
                        && let Ok(line) = ib.describe(sent.as_ref(), &sid, task, &name)
                    {
                        parts.push(line);
                    }
                }
            }
            parts.append(&mut errors);
            Some(Msg::Resolved {
                ids,
                flash: parts.join("; "),
                snap: c.load(&w),
            })
        });
    }

    /// Goes back to where the talk started.
    pub(super) fn finish_talk(&mut self, resolved: &[String], flash: String) {
        self.talk_open.clear();
        let told = std::mem::take(&mut self.talk_told);
        let flash = [told, flash]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        if self.talk_from == Screen::All {
            let n = self.round_open().len();
            if n > 0 {
                self.scr = Screen::All;
                self.p = None;
                self.cursor = self.talk_cursor.min(n - 1);
                self.copied.clone_from(&flash);
                self.say(flash, false);
                return;
            }
        }
        let Some(p) = self.p.as_mut().filter(|_| self.talk_from == Screen::Walk) else {
            self.show_list(flash);
            return;
        };
        for id in resolved {
            p.staged.remove(id);
            p.gone.insert(id.clone());
            self.drafts.remove(id);
        }
        if !flash.is_empty() {
            p.notes.push(flash);
        }
        let cur = p.cur.clone();
        if p.gone.contains(&cur) {
            let before = self.on_screen();
            self.advance();
            self.unasked(before);
        } else {
            // Shown anew: it may have been amended during the talk.
            let at = self.walk_scroll;
            self.show(&cur);
            self.walk_scroll = at;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_is_told_what_the_talk_is_about() {
        let d = Decision {
            id: "7.1".into(),
            question: format!("Which\n  way? {}", "x".repeat(300)),
            ..Decision::default()
        };
        let m = message(&[d]);
        assert!(m.starts_with("zen-inbox: the user is opening a talk with you about 1 open"));
        let line = m.lines().nth(1).unwrap_or_default();
        assert!(line.starts_with("- 7.1: Which way? xxx") && line.ends_with('…'));
    }
}
