//! Messages to chief, their delivery status, and the pass that sends what
//! waited for a session that is back.

use std::collections::HashMap;
use std::sync::PoisonError;

use zen_inbox::am::{self, CHIEF_NAME};
use zen_inbox::client::{Client, remote};
use zen_inbox::delivery::{check, log_status_drop};
use zen_inbox::pass::Outcome;
use zen_inbox::send::is_deferred;
use zen_inbox::store::{Inbox, age, parse_stamp};

use super::list::{Group, Target, WaitRow};
use super::notes::screen_line;
use super::{App, CHIEF_POLL_EVERY, FLASH, Msg, Screen, Snap, since};
use crate::input::fit;
use crate::textbox::TextBox;
use crate::view::{LOST, Now, plural};

pub(super) const HINT: &str = "message to chief";
pub(super) const BRING_BACK: &str = "B brings chief back";
/// Seconds the header says chief is starting before it offers B again.
const STARTING: i64 = 60;
/// Shown when agent-manager cannot report the message.
const UNKNOWN: &str = "sent";
/// The statuses that end a message's life.
const FINAL: &[&str] = &["delivered", "dropped", "answered", UNKNOWN, LOST];
/// The final statuses, and those of a chat the pass still has to send.
pub(super) const CHAT_DONE: &[&str] = &[
    "delivered",
    "dropped",
    "answered",
    UNKNOWN,
    LOST,
    "failed",
    "waiting",
    "sending",
];
/// How many empty status polls in a row end tracking.
const MAX_MISSES: u32 = 3;
/// How long a target may be down before the panel says so in red and with a banner.
const LOUD_SECS: i64 = 15 * 60;

/// The last message sent to chief and where it stands.
#[derive(Debug)]
pub(super) struct ChiefMsg {
    pub id: String,
    pub status: String,
    /// The stored chat the status is mirrored into.
    chat: i64,
    pub checking: bool,
    pub checked_at: Option<Now>,
    misses: u32,
    /// When the status turned final.
    pub done_at: Option<Now>,
}

#[derive(Debug)]
pub(crate) struct ChiefSent {
    id: String,
    chat: i64,
    error: String,
    /// Chief is down and the chat is kept for the pass.
    waiting: bool,
    snap: Snap,
}

#[derive(Debug)]
pub(crate) struct PassDone {
    outcomes: Vec<Outcome>,
    error: String,
    /// Read only when the pass sent or failed something.
    snap: Option<Snap>,
}

/// What the panel shows for a message to chief: a dropped one, or a poll that
/// failed, is first checked against agent-manager's state.db and chief's
/// transcript. A drop it cannot check is logged with the chat's text.
fn settle(ib: &Inbox, id: &str, chat: i64, status: String, error: String) -> (String, String) {
    if status != "dropped" && error.is_empty() && !status.is_empty() {
        return (status, error);
    }
    let Ok(Ok(c)) = check(ib, id) else {
        return (status, error);
    };
    match c.status.as_str() {
        "delivered" | "false drop" => return ("delivered".into(), String::new()),
        "lost" => return (LOST.into(), String::new()),
        s if s.starts_with("held: ") => return (c.status, String::new()),
        _ => {}
    }
    if status == "dropped"
        && chat != 0
        && c.entry.is_none()
        && let Ok(ct) = ib.chat(chat)
    {
        let why = if c.why.is_empty() {
            c.status
        } else {
            format!("unavailable: {}", c.why)
        };
        let _ = log_status_drop(ib, id, CHIEF_NAME, &ct.text, &why);
    }
    (status, error)
}

/// Mirrors agent-manager's status into every unfinished chat but `skip`.
fn poll_chats(ib: &Inbox, client: &dyn Client, skip: i64, misses: &mut HashMap<i64, u32>) {
    for c in ib.pending_chats(CHAT_DONE).unwrap_or_default() {
        if c.id == skip || c.message_id.is_empty() {
            continue;
        }
        let (status, error) = client.chief_status(&c.message_id);
        let (status, error) = settle(ib, &c.message_id, c.id, status, error);
        if !error.is_empty() || status.is_empty() {
            let n = misses.entry(c.id).or_default();
            *n += 1;
            if *n >= MAX_MISSES {
                misses.remove(&c.id);
                let _ = ib.update_chat(c.id, "", UNKNOWN, "");
            }
            continue;
        }
        misses.remove(&c.id);
        if status != c.status {
            let _ = ib.update_chat(c.id, "", &status, "");
        }
    }
}

/// What a pass did: each failure's text, then the targets it delivered to
/// with the counts; false when a send failed or none was made.
fn pass_flash(outcomes: &[Outcome]) -> (String, bool) {
    let mut parts: Vec<String> = outcomes
        .iter()
        .filter(|o| o.failed)
        .map(|o| screen_line(&o.text))
        .collect();
    let sent: Vec<String> = outcomes
        .iter()
        .filter(|o| o.sent)
        .map(|o| {
            let noun = if o.count == 1 { o.noun.0 } else { o.noun.1 };
            format!("{}: {} {noun}", o.name, o.count)
        })
        .collect();
    let ok = parts.is_empty() && !sent.is_empty();
    if !sent.is_empty() {
        parts.push(format!("sent to {}", sent.join(" · ")));
    }
    (parts.join("; "), ok)
}

impl App {
    /// Opens the box bound to a task ("" for none), with what was typed there.
    pub(super) fn open_chief(&mut self, task: String, from: Screen) {
        self.scr = Screen::Chief;
        let root = zen_inbox::attach::root(&self.home);
        self.chief_box.open(&task, || TextBox::new(HINT, root));
        self.chief_from = from;
        self.hush();
    }

    pub(super) fn leave_chief(&mut self, flash: &str, ok: bool) {
        if self.chief_from == Screen::Thread {
            self.back_to_thread(flash.to_owned());
            self.flash.ok = ok;
            return;
        }
        self.scr = Screen::List;
        self.say(flash, ok);
    }

    /// Stores the message and sends it, over the cap as a pointer to a file.
    pub(super) fn send_chief(&mut self) {
        if self.chief_box.now.is_blank() {
            return;
        }
        self.busy = "Sending to chief…".into();
        let (text, task, w) = (
            self.chief_box.now.value(),
            self.chief_box.at.clone(),
            self.watch(),
        );
        self.cmd(move |c| {
            let send = || {
                let ib = c.inbox().map_err(|e| e.msg)?;
                let budget = ib.chat_budget(&task).map_err(|e| e.msg)?;
                let body = fit(&text, budget, &c.cache)
                    .map_err(|e| format!("could not save the long message: {e}"))?;
                ib.send_chat(&task, &body).map_err(|e| e.msg)
            };
            let (chat, error) = match send() {
                Ok(chat) => {
                    let e = chat.error.clone();
                    (chat, e)
                }
                Err(e) => (zen_inbox::notes::Chat::default(), e),
            };
            Some(Msg::ChiefSent(ChiefSent {
                waiting: chat.status == "waiting",
                id: chat.message_id,
                chat: chat.id,
                error,
                snap: c.load(&w),
            }))
        });
    }

    pub(super) fn on_chief_sent(&mut self, m: ChiefSent) {
        self.busy.clear();
        self.take(m.snap);
        if m.waiting {
            self.chief_box.now.keep();
            self.chief_box.now.reset();
            let flash = if self.chief_stopped() {
                "message kept: chief has stopped. B brings chief back, and then it is sent".into()
            } else if is_deferred(&m.error) {
                format!("queued for chief: {}", m.error)
            } else {
                "queued for chief: sent when chief is back".into()
            };
            self.leave_chief(&flash, true);
            return;
        }
        if m.id.is_empty() {
            let why = if m.error.is_empty() {
                "zen-chief gave no message id".into()
            } else {
                m.error
            };
            self.say(why, false);
            return;
        }
        self.chief_box.now.keep();
        self.chief_box.now.reset();
        let flash = if m.error.is_empty() {
            format!("message {} queued for chief", m.id)
        } else {
            m.error.clone()
        };
        self.chief = Some(ChiefMsg {
            id: m.id,
            status: "queued".into(),
            chat: m.chat,
            checking: false,
            checked_at: None,
            misses: 0,
            done_at: None,
        });
        self.leave_chief(&flash, m.error.is_empty());
        self.tick_chief(self.now());
    }

    /// Asks for the tracked message's status, and drops a final one after a while.
    pub(super) fn tick_chief(&mut self, now: Now) {
        let Some(c) = &mut self.chief else {
            return;
        };
        if c.done_at.is_some() {
            if since(c.done_at, now) >= FLASH {
                self.chief = None;
            }
            return;
        }
        if c.checking || since(c.checked_at, now) < CHIEF_POLL_EVERY {
            return;
        }
        c.checking = true;
        let (id, chat) = (c.id.clone(), c.chat);
        self.cmd(move |c| {
            let (status, error) = c.client.chief_status(&id);
            let (status, error) = match c.inbox() {
                Ok(ib) => settle(&ib, &id, chat, status, error),
                Err(_) => (status, error),
            };
            Some(Msg::ChiefStatus { id, status, error })
        });
    }

    /// Tracks the status and mirrors a change into the stored chat.
    pub(super) fn on_chief_status(&mut self, id: &str, status: String, error: &str) {
        let now = self.now();
        let Some(c) = self.chief.as_mut().filter(|c| c.id == id) else {
            return;
        };
        c.checking = false;
        c.checked_at = Some(now);
        let was = c.status.clone();
        if error.is_empty() && !status.is_empty() {
            c.misses = 0;
            c.status = status;
        } else {
            c.misses += 1;
            if c.misses >= MAX_MISSES {
                c.status = UNKNOWN.into();
            }
        }
        if FINAL.contains(&c.status.as_str()) {
            c.done_at = Some(now);
        }
        if c.status == was || c.chat == 0 {
            return;
        }
        let (chat, status) = (c.chat, c.status.clone());
        let w = self.watch();
        self.cmd(move |c| {
            let done = c
                .inbox()
                .and_then(|ib| ib.update_chat(chat, "", &status, ""));
            Some(Msg::Notes {
                error: done
                    .err()
                    .map(|e| format!("chat status not recorded: {}", e.msg))
                    .unwrap_or_default(),
                snap: c.load(&w),
            })
        });
    }

    /// Sends what waits for a session that is back, then asks for the status
    /// of every unfinished chat but the header's.
    pub(super) fn run_pass(&mut self) {
        if self.passing {
            return;
        }
        self.passing = true;
        self.pass_at = Some(self.now());
        let skip = self.chief.as_ref().map_or(0, |c| c.chat);
        let (misses, w) = (std::sync::Arc::clone(&self.chat_misses), self.watch());
        self.cmd(move |c| {
            let (outcomes, done) = match c.inbox() {
                Err(e) => (Vec::new(), Err(e)),
                Ok(ib) => {
                    let r = ib.pass();
                    let mut m = misses.lock().unwrap_or_else(PoisonError::into_inner);
                    poll_chats(&ib, &*c.client, skip, &mut m);
                    r
                }
            };
            // Read after the polls, which can take seconds: an earlier read
            // would roll the panel back over what changed meanwhile.
            let moved = outcomes.iter().any(|o| o.sent || o.failed);
            Some(Msg::ChiefPass(PassDone {
                outcomes,
                error: done.err().map(|e| e.msg).unwrap_or_default(),
                snap: moved.then(|| c.load(&w)),
            }))
        });
    }

    pub(super) fn on_chief_pass(&mut self, m: PassDone) {
        self.passing = false;
        if let Some(snap) = m.snap.filter(|_| self.busy.is_empty()) {
            self.take(snap);
        }
        let (flash, ok) = pass_flash(&m.outcomes);
        let failed = m.outcomes.iter().any(|o| o.failed);
        // A message that waits in Delivery fails under the user's eyes there.
        let told = match self.scr {
            Screen::List => true,
            Screen::Delivery | Screen::DeliveryEntry => failed,
            _ => false,
        };
        if !told {
            return;
        }
        if !m.error.is_empty() {
            self.say(m.error, false);
        } else if !flash.is_empty() {
            self.say(flash, ok);
        }
    }

    /// Runs a pass on a key press and reports every line of it.
    pub(super) fn pass_now(&mut self) {
        self.busy = "Sending what waits…".into();
        let w = self.watch();
        self.cmd(move |c| {
            let (outcomes, done) = match c.inbox() {
                Err(e) => (Vec::new(), Err(e)),
                Ok(ib) => ib.pass(),
            };
            let lines: Vec<String> = outcomes.iter().map(|o| screen_line(&o.text)).collect();
            let ok = done.is_ok() && pass_flash(&outcomes).1;
            let flash = match done {
                Err(e) => e.msg,
                Ok(()) if lines.is_empty() => "nothing waiting".into(),
                Ok(()) => lines.join("; "),
            };
            Some(Msg::Retried {
                flash,
                ok,
                snap: c.load(&w),
            })
        });
    }

    /// Whether the last list of sessions has no live chief.
    pub(super) fn chief_gone(&self) -> bool {
        self.sessions.is_some() && am::live_named(&self.sessions, CHIEF_NAME).is_empty()
    }

    /// What waits that B would start a stopped chief for.
    fn for_stopped_chief(&self) -> Vec<WaitRow> {
        // A chief not listed is down, whatever held the send back before.
        let gone = !self.fetch_failed && self.chief_gone();
        let mut rows = self.wait_rows();
        rows.retain(|r| {
            (r.name == CHIEF_NAME || self.asker_is_chief(r))
                && !self.renamed(&r.target)
                && (gone || (!r.behind && (r.exited || self.chief_gone())))
        });
        rows
    }

    /// Whether an answer's asker is live under another name: it goes there.
    fn renamed(&self, to: &Target) -> bool {
        let Target::Answers(sid) = to else {
            return false;
        };
        let session = am::find(&self.sessions, sid);
        am::live(session) && session.is_some_and(|s| zen_am::field(s, "name") != CHIEF_NAME)
    }

    /// Whether a row written under another name goes to the session that is
    /// chief now.
    fn asker_is_chief(&self, r: &WaitRow) -> bool {
        let (sid, answer) = match &r.target {
            Target::Answers(sid) => (Some(sid.as_str()), true),
            Target::Reply(id) => {
                let mut notes = self.snap.waiting_notes.iter();
                let note = notes.find(|n| n.id == *id);
                (note.map(|n| n.session_id.as_str()), false)
            }
            _ => (None, false),
        };
        let session = sid.and_then(|sid| am::find(&self.sessions, sid));
        // A reply goes by name first, an answer to its asker while that is live.
        session.is_some_and(|s| zen_am::field(s, "name") == CHIEF_NAME)
            && (answer && am::live(session) || am::live_named(&self.sessions, &r.name).is_empty())
    }

    /// Whether something waits for a chief whose agent ended.
    pub(super) fn chief_stopped(&self) -> bool {
        !self.for_stopped_chief().is_empty()
    }

    /// Whether the row under the cursor, `to`, waits for a stopped chief.
    pub(super) fn waits_on_stopped_chief(&self, to: &Target) -> bool {
        // A failed row shares its target with the waiting one, and needs a retry.
        let rows = self.list_rows();
        let waiting = rows
            .get(self.cursor)
            .is_some_and(|r| r.group == Group::Waiting);
        waiting && self.for_stopped_chief().iter().any(|r| r.target == *to)
    }

    /// Starts chief's ended agent again; only a key press gets here.
    pub(super) fn bring_chief_back(&mut self) {
        if !self.chief_stopped() {
            self.say_of_chief(
                format!("{BRING_BACK} when chief has stopped and something waits for it"),
                false,
            );
            return;
        }
        self.busy = "Bringing chief back…".into();
        self.cmd(|c| {
            let done = c.inbox().map_err(|e| e.msg);
            Some(Msg::ChiefBack(done.and_then(|ib| ib.bring_chief_back())))
        });
    }

    /// A thread and a note show their line in the banner.
    fn say_of_chief(&mut self, text: String, ok: bool) {
        if matches!(self.scr, Screen::Thread | Screen::Note) {
            self.say_here(text, ok);
        } else {
            self.say(text, ok);
        }
    }

    /// Whether chief was started a moment ago and may still be coming up.
    pub(super) fn chief_starting(&self) -> bool {
        let at = self.chief_started;
        at.is_some() && since(at, self.now()) < STARTING
    }

    pub(super) fn on_chief_back(&mut self, done: Result<String, String>) {
        self.busy.clear();
        let ok = done.is_ok();
        self.chief_started = ok.then(|| self.now());
        self.say_of_chief(done.unwrap_or_else(|why| why), ok);
        if ok {
            self.run_pass();
        }
    }

    /// Sends every message that waits for chief, oldest first.
    pub(super) fn send_chats_now(&mut self) {
        self.busy = "Sending what waits for chief…".into();
        let w = self.watch();
        self.cmd(move |c| {
            let done = c.inbox().and_then(|ib| ib.pass_chats());
            let (flash, ok) = match done {
                Err(e) => (e.msg, false),
                Ok((0, why)) if why.is_empty() => ("nothing waits for chief".into(), false),
                Ok((0, why)) => (screen_line(&why), false),
                Ok((n, why)) => {
                    let sent = format!("sent {} to chief", plural(n, "message"));
                    if why.is_empty() {
                        (sent, true)
                    } else {
                        (format!("{sent}; {}", screen_line(&why)), false)
                    }
                }
            };
            Some(Msg::Retried {
                flash,
                ok,
                snap: c.load(&w),
            })
        });
    }

    /// Whether a stamp is old enough to be loud about.
    pub(super) fn waited_long(&self, stamp: &str) -> bool {
        parse_stamp(stamp).is_some_and(|t| (self.now() - t).num_seconds() >= LOUD_SECS)
    }

    /// Posts one banner per target per outage once its oldest item waited long.
    pub(super) fn nag(&mut self) {
        // Each down target with how much waits for it and since when.
        let mut down: Vec<(String, usize, String)> = Vec::new();
        for r in self.wait_rows().into_iter().filter(|r| !r.behind) {
            match down.iter_mut().find(|(name, ..)| *name == r.name) {
                Some((_, n, oldest)) => {
                    *n += r.n;
                    *oldest = r.oldest.min(std::mem::take(oldest));
                }
                None => down.push((r.name, r.n, r.oldest)),
            }
        }
        self.nagged.retain(|name| down.iter().any(|d| d.0 == *name));
        for (name, n, oldest) in down {
            if !self.waited_long(&oldest) || !self.nagged.insert(name.clone()) || remote() {
                continue;
            }
            let title = format!("zen-inbox · {name} still down");
            let body = format!("{n} queued · oldest {}", age(&oldest, self.now()));
            self.cmd(move |c| {
                c.client.notify(&title, &body);
                None
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(count: usize, sent: bool, failed: bool) -> Outcome {
        Outcome {
            noun: ("reply", "replies"),
            name: "chief".into(),
            count,
            sent,
            failed,
            text: "it broke".into(),
        }
    }

    #[test]
    fn a_pass_names_failures_first_then_targets() {
        assert_eq!(pass_flash(&[]), (String::new(), false));
        assert_eq!(
            pass_flash(&[outcome(1, false, false)]),
            (String::new(), false)
        );
        assert_eq!(
            pass_flash(&[outcome(1, true, false), outcome(2, true, false)]),
            ("sent to chief: 1 reply · chief: 2 replies".into(), true)
        );
        assert_eq!(
            pass_flash(&[outcome(1, true, false), outcome(1, false, true)]),
            ("it broke; sent to chief: 1 reply".into(), false)
        );
    }
}
