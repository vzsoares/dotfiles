//! Note replies, chats to chief and the delivery pass.

use std::collections::HashSet;

use zen_flowdb::rusqlite::{OptionalExtension, params};

use super::am::{self, CHIEF_NAME, Sessions};
use super::delivery::{self, Turn};
use super::notes::{Chat, Note};
use super::send::{
    Delivery, GAVE_UP, Outgoing, SEND_MARGIN, Target, answer_target, cut_utf8, is_deferred,
};
use super::store::{Decision, Inbox, Result, age, now, parse_stamp, stale_cutoff, stamp};
use super::text::rstrip;

/// A failed reply, or a claim older than the stale cutoff `?{n}`.
pub(crate) fn failed_notes(n: usize) -> String {
    format!(
        "(delivery = 'failed' OR (delivery = 'sending' AND max(claimed_at, replied_at) < ?{n}))"
    )
}

pub const QUEUED_BEHIND: &str = "queued behind ";
/// Why a chat waits its turn.
pub(crate) const BEHIND_ANOTHER: &str = "queued behind an earlier message to chief";
pub(crate) const CHAT_CLAIMABLE: &str =
    "(status = 'waiting' OR (status = 'sending' AND claimed_at < ?1))";
const LATE_AFTER_SECS: i64 = 10 * 60;

/// The stamp's age once it is ten minutes old or more.
fn written_ago(stamp: &str) -> Option<String> {
    let t = parse_stamp(stamp)?;
    let at = now();
    ((at - t).num_milliseconds() >= LATE_AFTER_SECS * 1000).then(|| age(stamp, at))
}

pub fn reply_header(n: &Note) -> String {
    let about = if n.task.is_empty() {
        n.title.clone()
    } else {
        format!("#{} {}", n.task, n.title)
    };
    let reply = match n.replies.len() {
        k if k > 1 => format!("Reply {k}"),
        _ => "Reply".into(),
    };
    format!("[zen-inbox] {reply} to your note {} ({about}):", n.label())
}

pub(crate) fn reply_message(n: &Note, limit: i64) -> String {
    let mut head = reply_header(n);
    if let Some(ago) = written_ago(&n.replied_at) {
        head += &format!(" (written {ago} ago)");
    }
    let msg = format!("{head}\n{}", n.reply);
    cut_utf8(&msg, limit - SEND_MARGIN).to_owned()
}

/// What chief receives; a late one says so, and that chief was down when it waited.
pub fn chat_message(task: &str, title: &str, text: &str, written: &str, waited: bool) -> String {
    let mut text = text.to_owned();
    if let Some(ago) = written_ago(written) {
        let mut note = format!("(written {ago} ago");
        if waited {
            note += ", queued while chief was down";
        }
        text = format!("{note}) {text}");
    }
    if task.is_empty() {
        return text;
    }
    format!("[{}] {text}", rstrip(&format!("#{task} {title}")))
}

/// The outcome of one reply send.
#[derive(Clone, Debug)]
pub struct NoteDelivery {
    pub note: Note,
    pub ok: bool,
    pub error: String,
    pub waiting: bool,
    pub followup: String,
}

impl NoteDelivery {
    pub fn describe(&self) -> String {
        let (label, name) = (self.note.label(), &self.note.session_name);
        if self.ok {
            format!("reply {label} sent to {name}")
        } else if self.waiting && is_deferred(&self.error) {
            format!("reply {label} {}; the panel sends it by itself", self.error)
        } else if self.waiting {
            format!(
                "reply {label} waiting: {}; the panel sends it when {name} is back",
                self.error
            )
        } else {
            format!(
                "reply {label} failed: {}; zen-inbox retry {}",
                self.error, self.note.session_id
            )
        }
    }
}

/// The one live session with the note sender's name, else the stored id while
/// live; none live means the sender is down.
fn reply_target(sessions: &Sessions, n: &Note) -> Target {
    if sessions.is_none() {
        return Target::to(&n.session_id);
    }
    let live = am::live_named(sessions, &n.session_name);
    if live.len() == 1 {
        Target::to(&live[0])
    } else if am::live(am::find(sessions, &n.session_id)) {
        Target::to(&n.session_id)
    } else if live.is_empty() {
        Target::none(format!("no live session named {}", n.session_name), true)
    } else {
        Target::none(
            format!(
                "{} live sessions named {}: {}",
                live.len(),
                n.session_name,
                live.join(", ")
            ),
            false,
        )
    }
}

/// One line of a pass: what was sent to a target, left waiting for it, or failed.
#[derive(Clone, Debug)]
pub struct Outcome {
    /// The noun of what the line covers, singular and plural.
    pub noun: (&'static str, &'static str),
    pub name: String,
    pub count: usize,
    pub sent: bool,
    pub failed: bool,
    pub text: String,
}

const ANSWERS: (&str, &str) = ("answer", "answers");
const REPLIES: (&str, &str) = ("reply", "replies");
const MESSAGES: (&str, &str) = ("message", "messages");

struct PassRun {
    sessions: Sessions,
    sent: HashSet<String>,
}

pub fn group_by_session(ds: Vec<Decision>) -> Vec<(String, Vec<Decision>)> {
    let mut out: Vec<(String, Vec<Decision>)> = Vec::new();
    for d in ds {
        match out.iter_mut().find(|(sid, _)| *sid == d.session_id) {
            Some((_, b)) => b.push(d),
            None => out.push((d.session_id.clone(), vec![d])),
        }
    }
    out
}

impl Inbox {
    pub(crate) fn sel_notes(
        &self,
        cond: &str,
        p: impl zen_flowdb::rusqlite::Params,
    ) -> Result<Vec<Note>> {
        self.notes_any(&format!("deleted_at = '' AND ({cond})"), p)
    }

    /// Moves the replies matching `cond` to sending in one transaction.
    pub(crate) fn claim_notes(
        &self,
        cond: &str,
        p: impl zen_flowdb::rusqlite::Params,
    ) -> Result<Vec<Note>> {
        self.immediate(|ib| {
            let mut ns = ib.sel_notes(cond, p)?;
            let now = stamp();
            for n in &mut ns {
                n.delivery = "sending".into();
                n.claimed_at = now.clone();
                ib.exec(
                    "UPDATE notes SET delivery = 'sending', claimed_at = ?1 WHERE id = ?2",
                    params![now, n.id],
                )?;
            }
            Ok(ns)
        })
    }

    /// A session's failed and waiting replies, oldest first.
    pub(crate) fn retry_note_rows(&self, session: &str) -> Result<Vec<Note>> {
        let mut ns = self.sel_notes(
            &format!(
                "(session_id = ?1 OR session_name = ?1) AND ({} OR delivery = 'waiting')",
                failed_notes(2)
            ),
            params![session, stale_cutoff()],
        )?;
        ns.reverse();
        Ok(ns)
    }

    /// Moves `ns` to sending.
    pub(crate) fn claim_note_ids(&self, ns: &[Note]) -> Result<()> {
        let now = stamp();
        for n in ns {
            self.exec(
                "UPDATE notes SET delivery = 'sending', claimed_at = ?1 WHERE id = ?2",
                params![now, n.id],
            )?;
        }
        Ok(())
    }

    /// Resends a session's failed and waiting replies, oldest first.
    /// The sends made before an error are kept.
    pub fn retry_notes(&self, session: &str) -> (Vec<NoteDelivery>, Result<()>) {
        let mut out = Vec::new();
        let claimed = self.claim_notes(
            &format!(
                "(session_id = ?1 OR session_name = ?1) AND ({} OR delivery = 'waiting')",
                failed_notes(2)
            ),
            params![session, stale_cutoff()],
        );
        let ns = match claimed {
            Ok(ns) => ns,
            Err(e) => return (out, Err(e)),
        };
        for n in ns.into_iter().rev() {
            match self.send_reply(n) {
                Ok(r) => out.push(r),
                Err(e) => return (out, Err(e)),
            }
        }
        (out, Ok(()))
    }

    /// Whether agent-manager still holds an earlier send of the reply.
    fn accepted(&self, n: &Note) -> bool {
        if n.message_id.is_empty() {
            return false;
        }
        let (status, e) = self.am.message_status(&n.message_id);
        e.is_empty() && !status.is_empty() && status != "dropped"
    }

    pub(crate) fn mark_reply(
        &self,
        mut n: Note,
        state: &str,
        mid: &str,
        error: &str,
    ) -> Result<Note> {
        if state == "sent" && n.read_at.is_empty() {
            n.read_at = stamp();
        }
        self.immediate(|ib| {
            ib.exec(
                "UPDATE notes SET delivery = ?1, message_id = ?2, delivery_error = ?3, read_at = ?4 \
                 WHERE id = ?5",
                params![state, mid, error, n.read_at, n.id],
            )
        })?;
        n.delivery = state.into();
        n.message_id = mid.into();
        n.delivery_error = error.into();
        Ok(n)
    }

    pub(crate) fn send_reply(&self, n: Note) -> Result<NoteDelivery> {
        if self.accepted(&n) {
            let mid = n.message_id.clone();
            let note = self.mark_reply(n, "sent", &mid, "")?;
            return Ok(NoteDelivery {
                note,
                ok: true,
                error: String::new(),
                waiting: false,
                followup: String::new(),
            });
        }
        let t = reply_target(&self.am.sessions(), &n);
        self.send_reply_to(n, t)
    }

    /// Sends a claimed reply to `t`: sent, waiting when there is no target and
    /// the sender is down, else failed.
    fn send_reply_to(&self, n: Note, t: Target) -> Result<NoteDelivery> {
        let fail = |ib: &Inbox, n: Note, state: &str, error: String, waiting: bool| {
            let note = ib.mark_reply(n, state, "", &error)?;
            Ok(NoteDelivery {
                note,
                ok: false,
                error,
                waiting,
                followup: String::new(),
            })
        };
        if t.id.is_empty() {
            let state = if t.down { "waiting" } else { "failed" };
            return fail(self, n, state, t.reason, t.down);
        }
        let reply = reply_message(&n, self.send_limit());
        let msg = Outgoing {
            name: &n.session_name,
            body: &reply,
            key: format!("reply:{}", n.label()),
        };
        let (ok, mid, error, deferred) =
            self.attempt(&t.id, &msg, || self.am.send(&t.id, &reply))?;
        if deferred {
            return fail(self, n, "waiting", error, true);
        }
        if !ok {
            let again = reply_target(&self.am.sessions(), &n);
            if again.id.is_empty() {
                return self.send_reply_to(n, again);
            }
            return fail(self, n, "failed", error, false);
        }
        if !mid.is_empty() {
            self.immediate(|ib| {
                ib.exec(
                    "UPDATE notes SET message_id = ?1 WHERE id = ?2",
                    params![mid, n.id],
                )
            })?;
        }
        let note = self.mark_reply(n, "sent", &mid, "")?;
        let followup = self.am.followup(&t.id);
        Ok(NoteDelivery {
            note,
            ok: true,
            error: String::new(),
            waiting: false,
            followup,
        })
    }

    pub fn task_title(&self, task: &str) -> Result<String> {
        Ok(self
            .conn
            .query_row(
                "SELECT title FROM decision_briefs WHERE task = ?1 AND title != '' \
                 ORDER BY updated_at DESC LIMIT 1",
                [task],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default())
    }

    pub fn update_chat(&self, id: i64, mid: &str, status: &str, error: &str) -> Result<()> {
        self.immediate(|ib| {
            ib.exec(
                "UPDATE chats SET message_id = CASE WHEN ?1 = '' THEN message_id ELSE ?1 END, \
                 status = ?2, error = ?3 WHERE id = ?4",
                params![mid, status, error, id],
            )
        })?;
        Ok(())
    }

    /// Takes the oldest claimable chat for a send, with whether chief being
    /// down kept it waiting. None while another process sends one: a later
    /// chat would overtake it.
    fn claim_chat(&self) -> Result<Option<(Chat, bool)>> {
        self.immediate(|ib| {
            if ib.chief_turn()? != Turn::Chat {
                return Ok(None);
            }
            let cs = ib.chats_any(
                &format!("deleted_at = '' AND ({CHAT_CLAIMABLE})"),
                [stale_cutoff()],
            )?;
            let Some(mut c) = cs.into_iter().next() else {
                return Ok(None);
            };
            let waited = c.status == "waiting"
                && !c.error.starts_with(QUEUED_BEHIND)
                && !is_deferred(&c.error);
            c.status = "sending".into();
            c.claimed_at = stamp();
            ib.exec(
                "UPDATE chats SET status = 'sending', claimed_at = ?1 WHERE id = ?2",
                params![c.claimed_at, c.id],
            )?;
            Ok(Some((c, waited)))
        })
    }

    /// Sends a claimed chat through zen-chief and records the outcome.
    pub(crate) fn deliver_chat(&self, mut c: Chat, waited: bool) -> Result<Chat> {
        let title = match self.task_title(&c.task) {
            Ok(t) => t,
            Err(e) => {
                let _ = self.update_chat(c.id, "", "failed", &e.msg);
                return Err(e);
            }
        };
        let key = am::live_named(&self.am.sessions(), CHIEF_NAME)
            .into_iter()
            .next()
            .unwrap_or_else(|| CHIEF_NAME.into());
        let text = chat_message(&c.task, &title, &c.text, &c.sent_at, waited);
        let mut down = false;
        let msg = Outgoing {
            name: CHIEF_NAME,
            body: &text,
            key: format!("chat:{}", c.label()),
        };
        let attempt = self.attempt(&key, &msg, || {
            let (mid, e, d) = self.am.chief(&text);
            down = d;
            (e.is_empty(), mid, e)
        });
        let (_, id, error, deferred) = match attempt {
            Ok(a) => a,
            Err(e) => {
                let _ = self.update_chat(c.id, "", "failed", &e.msg);
                return Err(e);
            }
        };
        c.message_id = id.clone();
        c.error = error.clone();
        c.status = if error.is_empty() {
            "queued"
        } else if down || deferred {
            "waiting"
        } else {
            "failed"
        }
        .into();
        let saved = self.update_chat(c.id, &id, &c.status, &error);
        if !error.is_empty() {
            saved?;
        }
        // Chief has the message: a failed update must not get it typed again.
        if error.is_empty() {
            let _ = self.close_refusals("chat:");
            return Ok(c);
        }
        if c.status == "failed" && !error.starts_with(GAVE_UP) {
            let target = if key == CHIEF_NAME { "" } else { key.as_str() };
            self.note_refusal(
                &format!("chat:{}", c.label()),
                target,
                CHIEF_NAME,
                &text,
                &error,
            )?;
        }
        Ok(c)
    }

    /// Why `t` gets nothing this pass; "" when it may be sent to.
    fn hold_back(&self, p: &PassRun, t: &Target) -> String {
        if p.sessions.is_none() {
            return "agent-manager could not list sessions".into();
        }
        if t.id.is_empty() {
            return if t.down {
                t.reason.clone()
            } else {
                String::new()
            };
        }
        if t.id == self.self_id {
            return "the target is your own session".into();
        }
        if p.sent.contains(&t.id) {
            return "one message per session per pass".into();
        }
        self.send_hold(&t.id).unwrap_or_else(|e| e.msg)
    }

    /// Sends what waits for a session that is live again: answers, one
    /// message per session, then note replies oldest first, then the oldest
    /// chat; one message per target. With nothing waiting it runs nothing.
    pub fn pass(&self) -> (Vec<Outcome>, Result<()>) {
        let mut out = Vec::new();
        let r = self.pass_into(&mut out);
        (out, r)
    }

    fn pass_into(&self, out: &mut Vec<Outcome>) -> Result<()> {
        if self.blocked_due()? {
            self.immediate(Inbox::open_ready)?;
            out.extend(self.tell_waiting().into_iter().map(|t| Outcome {
                noun: MESSAGES,
                name: String::new(),
                count: 1,
                sent: false,
                failed: t.failed,
                text: t.text,
            }));
        }
        let answers = group_by_session(self.select("delivery = 'waiting'", [])?);
        let mut notes = self.sel_notes("delivery = 'waiting'", [])?;
        notes.sort_by(|a, b| a.replied_at.cmp(&b.replied_at).then(a.id.cmp(&b.id)));
        let chats = self.chats_any(
            &format!("deleted_at = '' AND ({CHAT_CLAIMABLE})"),
            [stale_cutoff()],
        )?;
        let for_chief = chats.len() + delivery::for_chief(self)?.len();
        if answers.is_empty() && notes.is_empty() && for_chief == 0 {
            return Ok(());
        }
        let mut p = PassRun {
            sessions: self.am.sessions(),
            sent: HashSet::new(),
        };
        for (sid, b) in &answers {
            if let Some(o) = self.pass_answers(&mut p, sid, b)? {
                out.push(o);
            }
        }
        for n in notes {
            if let Some(o) = self.pass_reply(&mut p, n)? {
                out.push(o);
            }
        }
        if for_chief > 0
            && let Some(o) = self.pass_chat(&mut p, for_chief)?
        {
            out.push(o);
        }
        Ok(())
    }

    fn pass_answers(&self, p: &mut PassRun, sid: &str, b: &[Decision]) -> Result<Option<Outcome>> {
        let name = b[0].session_name.clone();
        let t = answer_target(&p.sessions, sid, &name);
        let why = self.hold_back(p, &t);
        if !why.is_empty() {
            let ids: Vec<&str> = b.iter().map(|d| d.id.as_str()).collect();
            return Ok(Some(Outcome {
                noun: ANSWERS,
                name: name.clone(),
                count: b.len(),
                sent: false,
                failed: false,
                text: format!("waiting {} for {name}: {why}", ids.join(", ")),
            }));
        }
        let batch = self.immediate(|ib| {
            let batch = ib.select("session_id = ?1 AND delivery = 'waiting'", [sid])?;
            let todo: Vec<String> = batch.iter().map(|d| d.id.clone()).collect();
            ib.claim(&todo)?;
            Ok(batch)
        })?;
        if batch.is_empty() {
            return Ok(None);
        }
        p.sent.insert(t.id.clone());
        let open = self.left_open(sid, &batch)?;
        let res: Delivery = self.send(t, sid, &batch, &open)?;
        Ok(Some(Outcome {
            noun: ANSWERS,
            name: name.clone(),
            count: batch.len(),
            sent: res.ok,
            failed: !res.ok && !res.waiting,
            text: self.describe(Some(&res), sid, "", &name)?,
        }))
    }

    fn pass_reply(&self, p: &mut PassRun, n: Note) -> Result<Option<Outcome>> {
        let t = reply_target(&p.sessions, &n);
        let why = self.hold_back(p, &t);
        if !why.is_empty() {
            return Ok(Some(Outcome {
                noun: REPLIES,
                name: n.session_name.clone(),
                count: 1,
                sent: false,
                failed: false,
                text: format!("waiting reply {} for {}: {why}", n.label(), n.session_name),
            }));
        }
        // Not while another process sends an earlier reply to the same session.
        let ns = self.claim_notes(
            "id = ?1 AND delivery = 'waiting' AND NOT EXISTS (SELECT 1 FROM notes o \
             WHERE o.session_id = notes.session_id AND o.deleted_at = '' \
             AND o.delivery = 'sending' AND max(o.claimed_at, o.replied_at) >= ?2)",
            params![n.id, stale_cutoff()],
        )?;
        let Some(claimed) = ns.into_iter().next() else {
            return Ok(None);
        };
        p.sent.insert(t.id.clone());
        let res = self.send_reply_to(claimed, t)?;
        Ok(Some(Outcome {
            noun: REPLIES,
            name: res.note.session_name.clone(),
            count: 1,
            sent: res.ok,
            failed: !res.ok && !res.waiting,
            text: res.describe(),
        }))
    }

    /// Sends what waits for chief, oldest first, until one stays: how
    /// many left, and why the rest did not.
    pub fn pass_chats(&self) -> Result<(usize, String)> {
        let sessions = self.am.sessions();
        let mut sent = 0;
        loop {
            let left = self.waiting_chats()?.len() + delivery::for_chief(self)?.len();
            if left == 0 {
                return Ok((sent, String::new()));
            }
            let mut p = PassRun {
                sessions: sessions.clone(),
                sent: HashSet::new(),
            };
            match self.pass_chat(&mut p, left)? {
                None => return Ok((sent, "they are being sent now".into())),
                Some(o) if o.sent => sent += 1,
                Some(o) => return Ok((sent, o.text)),
            }
        }
    }

    /// Sends the oldest chat or kept entry while a live session is named chief.
    fn pass_chat(&self, p: &mut PassRun, count: usize) -> Result<Option<Outcome>> {
        let t = match am::live_named(&p.sessions, CHIEF_NAME).into_iter().next() {
            Some(id) => Target::to(&id),
            None => Target::none(format!("no live session named {CHIEF_NAME}"), true),
        };
        let why = self.hold_back(p, &t);
        let line = |count, sent, failed, text| {
            Some(Outcome {
                noun: MESSAGES,
                name: CHIEF_NAME.into(),
                count,
                sent,
                failed,
                text,
            })
        };
        if !why.is_empty() {
            let text = format!("waiting {count} message(s) for {CHIEF_NAME}: {why}");
            return Ok(line(count, false, false, text));
        }
        if let Turn::Entry(id) = self.chief_turn()? {
            p.sent.insert(t.id.clone());
            let (sent, failed, text) = delivery::send_kept(self, id)?;
            return Ok(line(1, sent, failed, text));
        }
        let Some((c, waited)) = self.claim_chat()? else {
            return Ok(None);
        };
        p.sent.insert(t.id.clone());
        let c = self.deliver_chat(c, waited)?;
        let label = format!("message {}", c.label());
        Ok(match c.status.as_str() {
            "waiting" => {
                let text = format!("waiting {label} for {CHIEF_NAME}: {}", c.error);
                line(1, false, false, text)
            }
            "failed" => {
                let text = format!("{label} to {CHIEF_NAME} failed: {}", c.error);
                line(1, false, true, text)
            }
            _ => line(1, true, false, format!("{label} sent to {CHIEF_NAME}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_and_reply_text() {
        assert_eq!(chat_message("", "", "hi", "", false), "hi");
        assert_eq!(chat_message("7", "", "hi", "", false), "[#7] hi");
        assert_eq!(chat_message("7", "Port", "hi", "", true), "[#7 Port] hi");
        let n = Note {
            id: 3,
            task: "7".into(),
            title: "T".into(),
            replies: vec![("a".into(), String::new()), ("b".into(), String::new())],
            ..Note::default()
        };
        assert_eq!(
            reply_header(&n),
            "[zen-inbox] Reply 2 to your note n3 (#7 T):"
        );
    }
}
