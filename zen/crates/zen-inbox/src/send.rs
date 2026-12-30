//! Closing a decision and delivering answers: the message, its packing under
//! agent-manager's cap, pacing and retry, and the refusal log.

use chrono::{DateTime, Utc};
use zen_flowdb::rusqlite::{OptionalExtension, params};

use super::am::{self, Sessions};
use super::approval;
use super::delivery::{NOT_KEPT, REFUSED};
use super::notes::Note;
use super::pass::reply_message;
use super::store::{
    ANSWER_NOTE, Decision, Inbox, KIND_AGENT_RUNS, Result, amended_err, answer_line, compare_id,
    err, now, parse_stamp, sort_by_id, stale_cutoff, stamp, stamp_of,
};
use super::text::{blank, clip, repr};

/// Room kept under the send limit.
pub const SEND_MARGIN: i64 = 200;
const HEADER: &str = "[zen-inbox] Answers to your decisions:";
const LEFT_OPEN: &str = "Left open: ";
const NOTE_WIDTHS: [usize; 6] = [2000, 1000, 500, 200, 100, 40];
/// Sends to one target per minute, one under agent-manager's five.
const PACE_WINDOW_SECS: i64 = 60;
const PACE_MAX: i64 = 4;
const RETRY_GIVE_UP_SECS: i64 = 30 * 60;
/// Starts the error of a send held back to be retried.
pub const DEFERRED: &str = "retrying";
/// Starts the error of a send whose retries ran out.
pub const GAVE_UP: &str = "gave up after";
const SOURCE_SEND: &str = "zen_inbox_send";
const KIND_REFUSED: &str = "refused";

pub fn is_deferred(e: &str) -> bool {
    e.starts_with(DEFERRED)
}

/// The outcome of one send.
#[derive(Clone, Debug, Default)]
pub struct Delivery {
    pub session_id: String,
    pub ids: Vec<String>,
    pub ok: bool,
    pub message_id: String,
    pub error: String,
    /// Set when the answers were handed back to print, not sent.
    pub message: String,
    pub followup: String,
    pub target: String,
    /// Kept for a session that is down; a pass sends them.
    pub waiting: bool,
    /// The open asks a send went ahead of.
    pub left_open: Vec<String>,
}

/// Where a delivery goes: a session id, or none with the reason; `down`
/// means it can come back, so the delivery waits.
#[derive(Clone, Debug, Default)]
pub struct Target {
    pub id: String,
    pub reason: String,
    pub down: bool,
}

impl Target {
    pub fn to(id: &str) -> Target {
        Target {
            id: id.into(),
            ..Target::default()
        }
    }

    pub fn none(reason: String, down: bool) -> Target {
        Target {
            reason,
            down,
            ..Target::default()
        }
    }
}

/// A message about to go out, for its refusal entry; `key` names it across
/// attempts whose bodies can differ.
pub struct Outgoing<'a> {
    pub name: &'a str,
    pub body: &'a str,
    pub key: String,
}

/// One attempt's result: `(ok, message id, error, deferred)`.
pub type Attempt = (bool, String, String, bool);

fn ids(ds: &[Decision]) -> Vec<String> {
    ds.iter().map(|d| d.id.clone()).collect()
}

fn not_prod(col: &str) -> String {
    format!("NOT EXISTS (SELECT 1 FROM prod_actions p WHERE p.decision_id = {col})")
}

/// A held answer with no open non-prod ask of its session and task to wait for.
/// One filed `--after` a step whose answer is itself held here does not count:
/// that answer opened it, so what was answered with it goes too.
fn free_sql() -> String {
    format!(
        "delivery = 'held' AND NOT EXISTS (SELECT 1 FROM decisions o \
         WHERE o.session_id = decisions.session_id AND o.task = decisions.task \
         AND o.status = 'open' AND {} \
         AND NOT EXISTS (SELECT 1 FROM decisions h WHERE h.id = o.after_id \
         AND h.session_id = decisions.session_id AND h.task = decisions.task \
         AND h.delivery = 'held'))",
        not_prod("o.id")
    )
}

/// Failed, crashed mid-send, or held with nothing to wait for; `?{n}` is the
/// stale cutoff.
pub fn undelivered_sql(n: usize) -> String {
    format!(
        "(delivery = 'failed' OR (delivery = 'sending' AND updated_at < ?{n}) OR ({}))",
        free_sql()
    )
}

fn clock(t: DateTime<Utc>) -> String {
    t.with_timezone(&chrono::Local)
        .format("%H:%M:%S")
        .to_string()
}

/// The wait after the nth refused attempt: 15 s, 30 s, then 60 s.
fn backoff(attempts: i64) -> i64 {
    match attempts {
        1 => 15,
        2 => 30,
        _ => 60,
    }
}

/// The asking session while it is live, else the one live session with its
/// name; an asker still listed and not archived is down.
pub fn answer_target(sessions: &Sessions, sid: &str, name: &str) -> Target {
    let asker = am::find(sessions, sid);
    if sessions.is_none() || am::live(asker) {
        return Target::to(sid);
    }
    let live = am::live_named(sessions, name);
    match live.len() {
        1 => Target::to(&live[0]),
        n if n > 1 => Target::none(
            format!("{n} live sessions named {name}: {}", live.join(", ")),
            false,
        ),
        _ if am::down(asker) => Target::none(format!("session {sid} is down"), true),
        _ => Target::none(am::gone_text(sid), false),
    }
}

pub fn followup_text(f: &str, sid: &str) -> String {
    match f {
        am::SUBMITTED => " (submitted a stuck paste)".into(),
        am::STILL_STUCK => format!(
            "; the paste is still stuck, attach: {}",
            am::attach_command(sid)
        ),
        _ => String::new(),
    }
}

/// Opens a message standing in for answers that did not reach their asker.
fn to_chief_header(name: &str, sid: &str, prod: bool) -> String {
    let mut h =
        format!("[zen-inbox] These answers were meant for {name} ({sid}), sent to you instead:");
    if prod {
        h += " (a prod approval below is a notice only; zen-inbox approval use consumes it)";
    }
    h
}

fn to_chief_reply_header(name: &str, sid: &str) -> String {
    format!("[zen-inbox] This reply was meant for {name} ({sid}), sent to you instead:")
}

fn left_open_line(open: &[String]) -> String {
    if open.is_empty() {
        String::new()
    } else {
        format!("{LEFT_OPEN}{}", open.join(", "))
    }
}

/// Each note on two or more answers, first seen first, with the ids that
/// carry it; the message prints it once after the answers.
fn shared_notes(ds: &[Decision]) -> Vec<(String, Vec<String>)> {
    let mut by_note: Vec<(String, Vec<String>)> = Vec::new();
    for d in ds.iter().filter(|d| !d.note.is_empty()) {
        match by_note.iter_mut().find(|(n, _)| *n == d.note) {
            Some((_, carriers)) => carriers.push(d.id.clone()),
            None => by_note.push((d.note.clone(), vec![d.id.clone()])),
        }
    }
    by_note.retain(|(_, c)| c.len() >= 2);
    by_note
}

/// Questions clipped to `width`, notes to `note_width`; None keeps them whole.
fn render_answers(
    answers: &[Decision],
    open: &[String],
    width: Option<usize>,
    note_width: Option<usize>,
) -> String {
    let mut ordered = answers.to_vec();
    sort_by_id(&mut ordered);
    let shared = shared_notes(&ordered);
    let cut = |n: &str| note_width.map_or_else(|| n.to_owned(), |w| clip(n, w));
    let mut lines = vec![HEADER.to_owned()];
    for d in &ordered {
        let mut d = d.clone();
        d.note = if shared.iter().any(|(n, _)| *n == d.note) {
            String::new()
        } else {
            cut(&d.note)
        };
        lines.push(answer_line(&d, width));
    }
    for (n, carriers) in &shared {
        let label = if carriers.len() < ordered.len() {
            format!("Note on {}: ", carriers.join(", "))
        } else {
            "Note: ".into()
        };
        lines.push(label + &cut(n));
    }
    if !open.is_empty() {
        lines.push(left_open_line(open));
    }
    lines.join("\n")
}

fn len_of(s: &str) -> i64 {
    i64::try_from(s.len()).unwrap_or(i64::MAX)
}

/// The longest prefix of `s` within `n` bytes that ends on a char boundary.
pub fn cut_utf8(s: &str, n: i64) -> &str {
    let mut cut = usize::try_from(n.max(0)).unwrap_or(0).min(s.len());
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    &s[..cut]
}

/// Clips questions, then notes, to stay under `limit`; truncates as a last resort.
pub fn build_message(answers: &[Decision], open: &[String], limit: i64) -> String {
    let budget = limit - SEND_MARGIN;
    let mut ordered = answers.to_vec();
    sort_by_id(&mut ordered);
    let mut msg = String::new();
    for width in [
        None,
        Some(200),
        Some(120),
        Some(80),
        Some(40),
        Some(20),
        Some(0),
    ] {
        msg = render_answers(&ordered, open, width, None);
        if len_of(&msg) <= budget {
            return msg;
        }
    }
    for nw in NOTE_WIDTHS {
        msg = render_answers(&ordered, open, Some(0), Some(nw));
        if len_of(&msg) <= budget {
            return msg;
        }
    }
    let ids: Vec<&str> = ordered.iter().map(|d| d.id.as_str()).collect();
    let mut tail = format!("\n… truncated; see zen-inbox show {}", ids.join(" "));
    if !open.is_empty() {
        tail += &format!("\n{}", left_open_line(open));
        msg = render_answers(
            &ordered,
            &[],
            Some(0),
            Some(NOTE_WIDTHS[NOTE_WIDTHS.len() - 1]),
        );
    }
    format!("{}{tail}", cut_utf8(&msg, budget - len_of(&tail)))
}

/// Answers in id order, in the fewest groups whose messages need no
/// clipping; one too big alone still goes by itself.
fn pack_answers(answers: &[Decision], limit: i64) -> Vec<Vec<Decision>> {
    let mut ordered = answers.to_vec();
    sort_by_id(&mut ordered);
    let mut groups: Vec<Vec<Decision>> = Vec::new();
    for d in ordered {
        if let Some(last) = groups.last_mut() {
            let mut g = last.clone();
            g.push(d.clone());
            if len_of(&render_answers(&g, &[], None, None)) <= limit - SEND_MARGIN {
                *last = g;
                continue;
            }
        }
        groups.push(vec![d]);
    }
    groups
}

struct CloseArgs<'a> {
    status: &'a str,
    kind: &'a str,
    option: &'a str,
    text: &'a str,
    note: &'a str,
    delivery: &'a str,
    caller: &'a str,
    owned: bool,
    /// Refuses the close when the ask is at another rev.
    rev: Option<i64>,
}

impl Inbox {
    pub fn send_limit(&self) -> i64 {
        i64::try_from(self.am.send_limit()).unwrap_or(i64::MAX)
    }

    /// The guarded open → closed transition; the row as it was before. A
    /// blocked ask can be withdrawn, never answered.
    fn close_one(&self, id: &str, a: CloseArgs) -> Result<Decision> {
        let now = stamp();
        self.immediate(|ib| {
            let d = if a.status == "withdrawn" {
                ib.live_owned(id, a.caller, !a.owned)?
            } else {
                ib.open_owned(id, a.caller, !a.owned)?
            };
            if a.rev.is_some_and(|r| r != d.rev) {
                return amended_err(id);
            }
            if a.status == "answered" && !ib.is_user() && d.prod.is_some() {
                return err(
                    1,
                    format!("{id} is a prod-action ask; answer it in the decisions panel"),
                );
            }
            if a.kind == ANSWER_NOTE && !d.note_closes() {
                return err(
                    1,
                    format!("{id} needs an explicit Approve or Done, not a note"),
                );
            }
            if a.kind == "pick" && d.option_text(a.option).is_empty() {
                return err(2, format!("{id} has no option {}", repr(a.option)));
            }
            if a.status == "answered"
                && a.kind == "pick"
                && d.option_text(a.option) == "Approve"
                && let Some(why) = d.prod.as_ref().and_then(approval::unshowable)
            {
                return err(
                    1,
                    format!("{id} cannot be approved: {why}. Pick Hold; it must be filed again"),
                );
            }
            let mut confirmed = if d.kind == KIND_AGENT_RUNS {
                d.confirmed_at.clone()
            } else {
                String::new()
            };
            if a.status == "answered" && a.kind == "pick" && d.manual_done(a.option) {
                if !ib.is_user() {
                    return err(
                        1,
                        format!("{id} is a manual-step ask; confirm Done in the decisions panel"),
                    );
                }
                confirmed = now.clone();
            }
            ib.exec("DELETE FROM decision_drafts WHERE decision_id = ?1", [id])?;
            ib.exec(
                "UPDATE decisions SET status = ?1, answer_kind = ?2, answer_option = ?3, \
                 answer_text = ?4, note = ?5, delivery = ?6, answered_at = ?7, confirmed_at = ?8, \
                 updated_at = ?9, rev = rev + 1 WHERE id = ?10 AND status IN ('open', 'blocked')",
                params![
                    a.status, a.kind, a.option, a.text, a.note, a.delivery, now, confirmed, now, id
                ],
            )?;
            if d.status == super::after::BLOCKED {
                ib.forget_hidden(id)?;
            }
            ib.open_ready()?;
            Ok(d)
        })
    }

    /// Closes a decision unanswered. The asking session withdrawing its own
    /// gets its held answers handed back, not sent to itself.
    pub fn withdraw(&self, id: &str, caller: &str, force: bool) -> Result<Option<Delivery>> {
        let d = self.close_one(
            id,
            CloseArgs {
                status: "withdrawn",
                kind: "",
                option: "",
                text: "",
                note: "",
                delivery: "none",
                caller,
                owned: !force,
                rev: None,
            },
        )?;
        self.flush(&d.session_id, &d.task, caller == d.session_id)
    }

    /// Records a pick or free text as held, then flushes the task.
    pub fn answer(
        &self,
        id: &str,
        letter: Option<&str>,
        text: Option<&str>,
        note: &str,
    ) -> Result<Option<Delivery>> {
        let d = self.record(id, letter, text, note, None)?;
        self.flush(&d.session_id, &d.task, false)
    }

    /// Stores an answer as held without sending it; `rev` refuses one to an
    /// ask that changed since it was read.
    pub fn record(
        &self,
        id: &str,
        letter: Option<&str>,
        text: Option<&str>,
        note: &str,
        rev: Option<i64>,
    ) -> Result<Decision> {
        if letter.is_none() == text.is_none() {
            return err(2, "give an option letter or --text, not both");
        }
        if text.is_some_and(blank) {
            return err(2, "--text must not be empty");
        }
        let kind = if letter.is_some() { "pick" } else { "text" };
        self.close_one(
            id,
            CloseArgs {
                status: "answered",
                kind,
                option: letter.unwrap_or_default(),
                text: text.unwrap_or_default(),
                note,
                delivery: "held",
                caller: "",
                owned: false,
                rev,
            },
        )
    }

    /// Closes an open ask without picking an option, held to go out with the note.
    pub fn close_by_note(&self, id: &str, note: &str, rev: Option<i64>) -> Result<Decision> {
        self.close_one(
            id,
            CloseArgs {
                status: "answered",
                kind: ANSWER_NOTE,
                option: "",
                text: "",
                note,
                delivery: "held",
                caller: "",
                owned: false,
                rev,
            },
        )
    }

    pub fn resolve(&self, id: &str, note: &str) -> Result<Option<Delivery>> {
        let d = self.close_one(
            id,
            CloseArgs {
                status: "answered",
                kind: "talk",
                option: "",
                text: "",
                note,
                delivery: "none",
                caller: "",
                owned: false,
                rev: None,
            },
        )?;
        self.flush(&d.session_id, &d.task, false)
    }

    pub fn claim(&self, ids: &[String]) -> Result<()> {
        let now = stamp();
        for id in ids {
            self.exec(
                "UPDATE decisions SET delivery = 'sending', updated_at = ?1, rev = rev + 1 WHERE id = ?2",
                params![now, id],
            )?;
        }
        Ok(())
    }

    /// The open non-prod asks of one session in one task, without those that
    /// one of the `answers` opened.
    fn open_ids(&self, sid: &str, task: &str, answers: &[&str]) -> Result<Vec<String>> {
        let mut ds = self.select(
            &format!(
                "session_id = ?1 AND task = ?2 AND status = 'open' AND {}",
                not_prod("decisions.id")
            ),
            [sid, task],
        )?;
        ds.retain(|o| !answers.contains(&o.after_id.as_str()));
        Ok(ids(&ds))
    }

    fn batch(&self, ids: &[String]) -> Result<Vec<Decision>> {
        ids.iter().map(|id| self.get(id)).collect()
    }

    /// The open non-prod asks in the tasks of `batch`.
    pub fn left_open(&self, sid: &str, batch: &[Decision]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for d in batch {
            if seen.contains(&d.task.as_str()) {
                continue;
            }
            seen.push(&d.task);
            let same = batch.iter().filter(|b| b.task == d.task);
            let answers: Vec<&str> = same.map(|b| b.id.as_str()).collect();
            out.extend(self.open_ids(sid, &d.task, &answers)?);
        }
        out.sort_by(|a, b| compare_id(a, b));
        Ok(out)
    }

    /// Sends a session's held answers for one task that no open ask holds.
    fn flush(&self, sid: &str, task: &str, own: bool) -> Result<Option<Delivery>> {
        let held = self.immediate(|ib| {
            let ds = ib.select(
                &format!("session_id = ?1 AND task = ?2 AND {}", free_sql()),
                [sid, task],
            )?;
            let held = ids(&ds);
            ib.claim(&held)?;
            Ok(held)
        })?;
        if held.is_empty() {
            return Ok(None);
        }
        if own {
            return self.hand_back(sid, &held, &[]).map(Some);
        }
        self.deliver(sid, &held).map(Some)
    }

    /// Sends a session's held answers, across tasks, together; a task with an
    /// open non-prod ask keeps its answers held unless `all` is set (a send
    /// with a note).
    pub fn flush_session(&self, sid: &str, all: bool) -> Result<Option<Delivery>> {
        let held = self.immediate(|ib| {
            let free = if all {
                "delivery = 'held'".to_owned()
            } else {
                free_sql()
            };
            let held = ids(&ib.select(&format!("session_id = ?1 AND {free}"), [sid])?);
            ib.claim(&held)?;
            Ok(held)
        })?;
        if held.is_empty() {
            return Ok(None);
        }
        self.deliver(sid, &held).map(Some)
    }

    /// Records that the user ran an --agent-runs ask's command; the asker
    /// reads it in the answer and skips its run.
    pub fn mark_ran(&self, id: &str, rev: i64) -> Result<()> {
        if !self.is_user() {
            return err(1, "only the decisions panel records that you ran it");
        }
        self.immediate(|ib| {
            let d = ib.open_owned(id, "", true)?;
            if d.rev != rev {
                return amended_err(id);
            }
            if d.kind != KIND_AGENT_RUNS {
                return err(2, format!("{id} is not an --agent-runs ask"));
            }
            ib.exec(
                "UPDATE decisions SET confirmed_at = ?1, updated_at = ?1 WHERE id = ?2 AND status = 'open'",
                params![stamp(), id],
            )?;
            Ok(())
        })
    }

    /// Sends claimed answers to the asker's target; the caller's own are handed back.
    fn deliver(&self, sid: &str, todo: &[String]) -> Result<Delivery> {
        let batch = self.batch(todo)?;
        let open = self.left_open(sid, &batch)?;
        if !self.self_id.is_empty() && sid == self.self_id {
            return self.hand_back(sid, todo, &open);
        }
        let t = answer_target(&self.am.sessions(), sid, &batch[0].session_name);
        if !self.self_id.is_empty() && t.id == self.self_id {
            return self.hand_back(sid, todo, &open);
        }
        self.send(t, sid, &batch, &open)
    }

    /// Marks claimed answers sent without agent-manager; the message is returned to print.
    fn hand_back(&self, sid: &str, todo: &[String], open: &[String]) -> Result<Delivery> {
        let batch = self.batch(todo)?;
        let message = build_message(&batch, open, self.send_limit());
        self.immediate(|ib| {
            let now = stamp();
            for id in todo {
                ib.exec(
                    "UPDATE decisions SET delivery = 'sent', message_id = '', delivery_error = '', \
                     updated_at = ?1, rev = rev + 1 WHERE id = ?2",
                    params![now, id],
                )?;
            }
            Ok(())
        })?;
        Ok(Delivery {
            session_id: sid.into(),
            ids: todo.to_vec(),
            ok: true,
            message,
            left_open: open.to_vec(),
            ..Delivery::default()
        })
    }

    /// Delivers claimed answers in the fewest messages that fit; a group held
    /// back or refused leaves every later group in the same state.
    pub fn send(
        &self,
        t: Target,
        sid: &str,
        batch: &[Decision],
        open: &[String],
    ) -> Result<Delivery> {
        let reserve = match left_open_line(open) {
            l if l.is_empty() => 0,
            l => len_of(&l) + 1,
        };
        let groups = pack_answers(batch, self.send_limit() - reserve);
        let mut res = Delivery {
            session_id: sid.into(),
            target: t.id.clone(),
            ids: ids(batch),
            ok: true,
            left_open: open.to_vec(),
            ..Delivery::default()
        };
        for (i, g) in groups.iter().enumerate() {
            let r = self.send_group(t.clone(), sid, g, open)?;
            res.message_id = r.message_id;
            res.followup = r.followup;
            if r.ok {
                continue;
            }
            res.ok = false;
            res.error = r.error.clone();
            res.waiting = r.waiting;
            res.message_id = String::new();
            res.ids = groups[i..].iter().flat_map(|g| ids(g)).collect();
            let state = if r.waiting { "waiting" } else { "failed" };
            for rest in &groups[i + 1..] {
                self.settle(rest, state, "", &r.error)?;
            }
            break;
        }
        Ok(res)
    }

    fn settle(&self, batch: &[Decision], state: &str, mid: &str, error: &str) -> Result<()> {
        self.immediate(|ib| {
            let now = stamp();
            for d in batch {
                ib.exec(
                    "UPDATE decisions SET delivery = ?1, message_id = ?2, delivery_error = ?3, \
                     updated_at = ?4, rev = rev + 1 WHERE id = ?5",
                    params![state, mid, error, now, d.id],
                )?;
            }
            Ok(())
        })
    }

    /// Sends one message: sent, waiting when the target is down or the send
    /// was deferred, else failed.
    fn send_group(
        &self,
        mut t: Target,
        sid: &str,
        batch: &[Decision],
        open: &[String],
    ) -> Result<Delivery> {
        let name = batch[0].session_name.as_str();
        let text = build_message(batch, open, self.send_limit());
        let (mut ok, mut mid, mut error, mut deferred) =
            (false, String::new(), t.reason.clone(), false);
        if !t.id.is_empty() {
            let msg = Outgoing {
                name,
                body: &text,
                key: format!("answers:{sid}:{}", batch[0].id),
            };
            let target = t.id.clone();
            (ok, mid, error, deferred) =
                self.attempt(&target, &msg, || self.am.send(&target, &text))?;
            if !ok && !deferred {
                let again = answer_target(&self.am.sessions(), sid, name);
                if again.id.is_empty() {
                    error = again.reason.clone();
                    t = again;
                }
            }
        }
        let state = if ok {
            "sent"
        } else if deferred || (t.id.is_empty() && t.down) {
            "waiting"
        } else {
            "failed"
        };
        self.settle(batch, state, &mid, &error)?;
        let prefix = format!("answers:{sid}:");
        match state {
            "sent" => self.close_refusals(&prefix)?,
            "failed" if !error.starts_with(GAVE_UP) => self.note_refusal(
                &format!("{prefix}{}", batch[0].id),
                &t.id,
                name,
                &text,
                &error,
            )?,
            _ => {}
        }
        let followup = if ok {
            self.am.followup(&t.id)
        } else {
            String::new()
        };
        Ok(Delivery {
            session_id: sid.into(),
            target: t.id,
            ids: ids(batch),
            ok,
            message_id: mid,
            error,
            waiting: state == "waiting",
            followup,
            ..Delivery::default()
        })
    }

    /// The rows a retry of `session` (id or name) resends, as `(sid, rows)`.
    fn retry_rows(&self, session: &str) -> Result<Option<(String, Vec<Decision>)>> {
        let rows = self.select(
            &format!(
                "(session_id = ?1 OR session_name = ?1) AND ({} OR delivery = 'waiting')",
                undelivered_sql(2)
            ),
            params![session, stale_cutoff()],
        )?;
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let sid = first.session_id.clone();
        let mine = rows.into_iter().filter(|d| d.session_id == sid).collect();
        Ok(Some((sid, mine)))
    }

    /// Resends a session's failed and waiting answers; None when there are none.
    pub fn retry(&self, session: &str) -> Result<Option<Delivery>> {
        let found = self.immediate(|ib| {
            let found = ib.retry_rows(session)?;
            if let Some((_, rows)) = &found {
                ib.claim(&ids(rows))?;
            }
            Ok(found)
        })?;
        match found {
            None => Ok(None),
            Some((sid, rows)) => self.deliver(&sid, &ids(&rows)).map(Some),
        }
    }

    /// Sends a session's failed and waiting answers and note replies to the one
    /// live chief; refuses, leaving the rows as they were, when chief is not
    /// exactly one.
    pub fn retry_to_chief(&self, session: &str) -> Result<Delivery> {
        let sessions = self.am.sessions();
        let (sid, name, batch, notes, chief) = self.immediate(|ib| {
            let rows = ib.retry_rows(session)?;
            let all = ib.retry_note_rows(session)?;
            let (sid, name) = match (&rows, all.first()) {
                (Some((sid, batch)), _) => (sid.clone(), batch[0].session_name.clone()),
                (None, Some(n)) => (n.session_id.clone(), n.session_name.clone()),
                (None, None) => return err(1, format!("no failed delivery for session {session}")),
            };
            let batch = rows.map(|(_, b)| b).unwrap_or_default();
            let notes: Vec<Note> = all.into_iter().filter(|n| n.session_id == sid).collect();
            if sessions.is_none() {
                return err(1, "agent-manager did not answer; cannot find chief");
            }
            let chief = am::live_named(&sessions, am::CHIEF_NAME);
            if chief.len() != 1 {
                return err(
                    1,
                    format!(
                        "need exactly one live session named {}, found {}",
                        am::CHIEF_NAME,
                        chief.len()
                    ),
                );
            }
            ib.claim(&ids(&batch))?;
            ib.claim_note_ids(&notes)?;
            Ok((sid, name, batch, notes, chief[0].clone()))
        })?;
        let release = |from: &[Decision], notes: &[Note]| {
            for d in from {
                let _ = self.settle(
                    std::slice::from_ref(d),
                    &d.delivery,
                    &d.message_id,
                    &d.delivery_error,
                );
            }
            for n in notes {
                let _ = self.mark_reply(n.clone(), &n.delivery, &n.message_id, &n.delivery_error);
            }
        };
        let header = to_chief_header(&name, &sid, batch.iter().any(|d| d.prod.is_some()));
        let mut res = Delivery {
            session_id: sid.clone(),
            target: chief.clone(),
            ids: ids(&batch),
            ok: true,
            ..Delivery::default()
        };
        let room = self.send_limit() - len_of(&header) - 1;
        let groups = pack_answers(&batch, room);
        for (i, g) in groups.iter().enumerate() {
            let text = format!("{header}\n{}", build_message(g, &[], room));
            let msg = Outgoing {
                name: am::CHIEF_NAME,
                body: &text,
                key: format!("tochief:{sid}:{}", g[0].id),
            };
            let sent = self
                .attempt(&chief, &msg, || self.am.send(&chief, &text))
                .and_then(|(ok, mid, e, _)| {
                    if !ok {
                        return err(3, format!("send to {} failed: {e}", am::CHIEF_NAME));
                    }
                    self.settle(g, "sent", &mid, "").map(|()| mid)
                });
            match sent {
                Ok(mid) => res.message_id = mid,
                Err(e) => {
                    release(&groups[i..].concat(), &notes);
                    return Err(e);
                }
            }
        }
        if !batch.is_empty() {
            self.close_refusals(&format!("answers:{sid}:"))?;
        }
        let head = to_chief_reply_header(&name, &sid);
        for (i, n) in notes.iter().enumerate() {
            let text = format!(
                "{head}\n{}",
                reply_message(n, self.send_limit() - len_of(&head) - 1)
            );
            let msg = Outgoing {
                name: am::CHIEF_NAME,
                body: &text,
                key: format!("tochief:{sid}:{}", n.label()),
            };
            let sent = self
                .attempt(&chief, &msg, || self.am.send(&chief, &text))
                .and_then(|(ok, mid, e, _)| {
                    if !ok {
                        return err(3, format!("send to {} failed: {e}", am::CHIEF_NAME));
                    }
                    self.mark_reply(n.clone(), "sent", &mid, "").map(|_| mid)
                });
            match sent {
                Ok(mid) => {
                    res.ids.push(n.label());
                    res.message_id = mid;
                }
                Err(e) => {
                    release(&[], &notes[i..]);
                    return Err(e);
                }
            }
        }
        Ok(res)
    }

    /// The one-line outcome of a close or a retry.
    pub fn describe(
        &self,
        res: Option<&Delivery>,
        sid: &str,
        task: &str,
        name: &str,
    ) -> Result<String> {
        let Some(res) = res else {
            let held = self.strings(
                "SELECT id FROM decisions WHERE session_id = ?1 AND task = ?2 \
                 AND delivery = 'held'",
                [sid, task],
            )?;
            let held: Vec<&str> = held.iter().map(String::as_str).collect();
            let waiting = self.open_ids(sid, task, &held)?;
            return Ok(if waiting.is_empty() {
                "nothing to send".into()
            } else {
                format!("held until {}", waiting.join(", "))
            });
        };
        let joined = res.ids.join(", ");
        Ok(if res.waiting && is_deferred(&res.error) {
            format!("{}; the panel sends {joined} by itself", res.error)
        } else if res.waiting {
            format!(
                "waiting: {}; the panel sends {joined} when the session is back",
                res.error
            )
        } else if res.ok && !res.message.is_empty() {
            format!("recorded {joined}; nothing sent to your own session")
        } else if res.ok {
            let name = if name.is_empty() { sid } else { name };
            format!("sent {joined} to {name}") + &followup_text(&res.followup, &res.target)
        } else {
            format!("delivery failed: {}; zen-inbox retry {sid}", res.error)
        })
    }

    // ------------------------------------------------------------ pacing --

    /// Why `target` gets no send now; "" when it may.
    pub fn send_hold(&self, target: &str) -> Result<String> {
        let at = now();
        let row: Option<(i64, String, String)> = self
            .conn
            .query_row(
                "SELECT attempts, next_at, error FROM send_retry WHERE target = ?1",
                [target],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((attempts, next, last)) = row
            && let Some(t) = parse_stamp(&next)
            && t > at
        {
            return Ok(format!(
                "{DEFERRED} (attempt {attempts}, next {}): {last}",
                clock(t)
            ));
        }
        if std::env::var("ZEN_INBOX_PACE").is_ok_and(|v| v == "off") {
            return Ok(String::new());
        }
        let (n, oldest): (i64, String) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(MIN(at), '') FROM send_log WHERE target = ?1 AND at > ?2",
            params![
                target,
                stamp_of(at - chrono::Duration::seconds(PACE_WINDOW_SECS))
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if n >= PACE_MAX
            && let Some(t) = parse_stamp(&oldest)
        {
            return Ok(format!(
                "{DEFERRED}: {n} sent in the last minute, next {}",
                clock(t + chrono::Duration::seconds(PACE_WINDOW_SECS))
            ));
        }
        Ok(String::new())
    }

    /// One send to `target` under pacing and retry. Deferred: held, refused as
    /// transient and to be retried, or its agent ended. A transient refusal
    /// opens a refused entry for the retry chain; the next success to target
    /// closes it. An ended agent leaves no entry, pace or chain: it is asked
    /// again on every pass until it is back.
    pub fn attempt(
        &self,
        target: &str,
        msg: &Outgoing,
        send: impl FnOnce() -> (bool, String, String),
    ) -> Result<Attempt> {
        let (hold, paced) = self.immediate(|ib| {
            let hold = ib.send_hold(target)?;
            if !hold.is_empty() {
                return Ok((hold, 0));
            }
            let window = stamp_of(now() - chrono::Duration::seconds(PACE_WINDOW_SECS));
            ib.exec("DELETE FROM send_log WHERE at < ?1", [window])?;
            ib.exec(
                "INSERT INTO send_log (target, at) VALUES (?1, ?2)",
                params![target, stamp()],
            )?;
            Ok((String::new(), ib.conn.last_insert_rowid()))
        })?;
        if !hold.is_empty() {
            return Ok((false, String::new(), hold, true));
        }
        let (ok, mid, error) = send();
        if !ok && am::exited(&error) {
            self.immediate(|ib| {
                ib.exec("DELETE FROM send_log WHERE rowid = ?1", [paced])?;
                ib.exec("DELETE FROM send_retry WHERE target = ?1", [target])
            })?;
            return Ok((false, String::new(), am::exited_text(msg.name), true));
        }
        if ok || !am::transient(&error) {
            self.immediate(|ib| {
                if ok {
                    let prefix = format!("retry:{target}:");
                    // A given-up message was never resent, so a later success leaves it open.
                    ib.resolve_refusals(
                        "AND substr(reason, 1, ?4) != ?5",
                        &prefix,
                        &[&GAVE_UP.len(), &GAVE_UP],
                    )?;
                }
                ib.exec("DELETE FROM send_retry WHERE target = ?1", [target])?;
                Ok(())
            })?;
            return Ok((ok, mid, error, false));
        }
        let raw = error.clone();
        self.immediate(|ib| {
            let at = now();
            let (mut attempts, mut first) = (1, stamp_of(at));
            let row: Option<(i64, String, String)> = ib
                .conn
                .query_row(
                    "SELECT attempts + 1, first_at, next_at FROM send_retry WHERE target = ?1",
                    [target],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((n, f, next)) = row {
                attempts = n;
                // A chain idle past the longest backoff is over; a refusal starts afresh.
                let idle = parse_stamp(&next)
                    .is_some_and(|t| (at - t).num_milliseconds() > 2 * backoff(3) * 1000);
                if idle {
                    attempts = 1;
                } else {
                    first = f;
                }
            }
            let key = format!("retry:{target}:{first}:{}", msg.key);
            if parse_stamp(&first)
                .is_some_and(|t| (at - t).num_milliseconds() >= RETRY_GIVE_UP_SECS * 1000)
            {
                let error = format!("{GAVE_UP} {attempts} attempts: {raw}");
                ib.log_refusal(&key, target, msg, &error)?;
                ib.exec("DELETE FROM send_retry WHERE target = ?1", [target])?;
                return Ok((false, String::new(), error, false));
            }
            ib.log_refusal(&key, target, msg, &format!("attempt {attempts}: {raw}"))?;
            let next = at + chrono::Duration::seconds(backoff(attempts));
            ib.exec(
                "INSERT INTO send_retry (target, attempts, first_at, next_at, error) \
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(target) DO UPDATE SET \
                 attempts = excluded.attempts, next_at = excluded.next_at, error = excluded.error",
                params![target, attempts, first, stamp_of(next), raw],
            )?;
            let error = format!(
                "{DEFERRED} (attempt {attempts}, next {}): {raw}",
                clock(next)
            );
            Ok((false, String::new(), error, true))
        })
    }

    // ------------------------------------------------------- refusal log --

    /// Records a refused send of zen-inbox's own; the caller holds the transaction.
    pub(crate) fn log_refusal(
        &self,
        source_id: &str,
        target: &str,
        msg: &Outgoing,
        reason: &str,
    ) -> Result<()> {
        let now = stamp();
        self.exec(
            "INSERT INTO delivery_log (kind, source, source_id, sender, recipient_id, recipient_name, \
             body, reason, sent_at, first_seen, last_seen, state, resolution, closed_at) \
             VALUES (?1, ?2, ?3, 'zen-inbox', ?4, ?5, ?6, ?7, ?8, ?8, ?8, 'open', '', '') \
             ON CONFLICT(source, source_id) DO UPDATE SET kind = excluded.kind, \
             reason = CASE WHEN delivery_log.resolution != '' AND excluded.state = 'open' \
             THEN delivery_log.reason ELSE excluded.reason END, last_seen = excluded.last_seen, \
             recipient_name = excluded.recipient_name, \
             body = CASE WHEN excluded.kind = 'false_drop' THEN '' WHEN excluded.body != '' \
             THEN excluded.body ELSE delivery_log.body END, state = excluded.state, \
             resolution = CASE WHEN excluded.state = 'open' THEN delivery_log.resolution \
             ELSE excluded.resolution END, closed_at = excluded.closed_at \
             WHERE delivery_log.state = 'open'",
            params![
                KIND_REFUSED,
                SOURCE_SEND,
                source_id,
                target,
                msg.name,
                msg.body,
                reason,
                now
            ],
        )?;
        Ok(())
    }

    /// Records a send of zen-inbox's own that ended failed.
    pub fn note_refusal(
        &self,
        source_id: &str,
        target: &str,
        name: &str,
        body: &str,
        reason: &str,
    ) -> Result<()> {
        let msg = Outgoing {
            name,
            body,
            key: String::new(),
        };
        self.immediate(|ib| ib.log_refusal(source_id, target, &msg, reason))
    }

    /// Closes the open refusals whose source id starts with `prefix` as retried.
    pub fn close_refusals(&self, prefix: &str) -> Result<()> {
        self.immediate(|ib| ib.resolve_refusals("", prefix, &[]))
    }

    /// Closes the open refusals of chats as retried, but for those kept for
    /// chief or refused by it since: their text has not left yet.
    pub(crate) fn close_chat_refusals(&self) -> Result<()> {
        self.immediate(|ib| {
            let left = format!("AND {NOT_KEPT} AND resolution != '{REFUSED}'");
            ib.resolve_refusals(&left, "chat:", &[])
        })
    }

    /// Closes what Delivery still says about the hidden ask `id`; the caller
    /// holds the transaction.
    pub(crate) fn forget_hidden(&self, id: &str) -> Result<()> {
        self.exec(
            &format!(
                "UPDATE delivery_log SET state = 'resolved', resolution = 'outdated', \
                 closed_at = ?1, last_seen = ?1 WHERE state = 'open' AND source = '{SOURCE_SEND}' \
                 AND substr(source_id, 1, length(?2)) = ?2"
            ),
            [&stamp(), &format!("after:{id}:")],
        )?;
        Ok(())
    }

    /// Resolves open send refusals under `prefix`; `extra` SQL uses ?4 onward.
    fn resolve_refusals(
        &self,
        extra: &str,
        prefix: &str,
        more: &[&dyn zen_flowdb::rusqlite::ToSql],
    ) -> Result<()> {
        let now = stamp();
        let len = prefix.len();
        let mut args: Vec<&dyn zen_flowdb::rusqlite::ToSql> = vec![&now, &len, &prefix];
        args.extend_from_slice(more);
        self.exec(
            &format!(
                "UPDATE delivery_log SET state = 'resolved', resolution = 'retried', \
                 closed_at = ?1, last_seen = ?1 WHERE state = 'open' AND source = '{SOURCE_SEND}' \
                 AND substr(source_id, 1, ?2) = ?3 {extra}"
            ),
            args.as_slice(),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(id: &str, q: &str, note: &str) -> Decision {
        Decision {
            id: id.into(),
            question: q.into(),
            answer_kind: "text".into(),
            answer_text: "ok".into(),
            note: note.into(),
            ..Decision::default()
        }
    }

    #[test]
    fn message_shares_notes_and_clips() {
        let ds = vec![
            answer("7.2", "Two?", "same"),
            answer("7.1", "One?", "same"),
            answer("7.3", "", ""),
        ];
        let msg = build_message(&ds, &["7.4".into()], 8000);
        assert_eq!(
            msg,
            "[zen-inbox] Answers to your decisions:\n7.1 One? → free text: ok\n\
             7.2 Two? → free text: ok\n7.3 → free text: ok\nNote on 7.1, 7.2: same\nLeft open: 7.4"
        );
        let long = vec![answer("7.1", &"q".repeat(500), &"n".repeat(3000))];
        let msg = build_message(&long, &[], 1000);
        assert!(msg.len() <= 800, "{}", msg.len());
        assert!(msg.contains("7.1 … → free text: ok"), "{msg}");
        let huge = vec![answer("7.1", "é", &"é".repeat(5000))];
        let msg = build_message(&huge, &["7.2".into()], 330);
        assert!(
            msg.ends_with("é\n… truncated; see zen-inbox show 7.1\nLeft open: 7.2"),
            "{msg}"
        );
        assert!(msg.len() <= 130, "{}", msg.len());
        let tight = build_message(&huge, &["7.2".into()], 230);
        assert_eq!(
            tight,
            "\n… truncated; see zen-inbox show 7.1\nLeft open: 7.2"
        );
    }

    #[test]
    fn packs_in_id_order() {
        let ds: Vec<Decision> = (1..=5)
            .rev()
            .map(|i| answer(&format!("7.{i}"), &"x".repeat(100), ""))
            .collect();
        let groups = pack_answers(&ds, 200 + 300);
        let got: Vec<Vec<String>> = groups.iter().map(|g| ids(g)).collect();
        assert_eq!(
            got,
            vec![vec!["7.1", "7.2"], vec!["7.3", "7.4"], vec!["7.5"]]
        );
        assert_eq!(cut_utf8("aé", 2), "a");
        assert_eq!(cut_utf8("aé", -3), "");
    }
}
