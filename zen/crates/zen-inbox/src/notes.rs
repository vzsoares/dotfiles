//! Notes from chief, one-use note grants, the chat list, delete and the
//! board's project tags.

use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};
use zen_flowdb::rusqlite::{self, OptionalExtension, Params, params};

use super::after::BLOCKED;
use super::ask::{BODY_MAX, check_task};
use super::attach::{self, StoredPaths, Usage};
use super::store::{
    Decision, Inbox, Result, digits, err, now, stale_cutoff, stamp, stamp_ago, stamp_of,
};
use super::text::{blank, repr};

pub const NOTE_SENDER: &str = "chief";
const NO_GRANT: &str = "notes come from chief; send chief a message instead (a routine session needs a grant from zen-report or chief)";
const TITLE_MAX: usize = 120;
const VISIBLE_FOR: Duration = Duration::from_secs(24 * 3600);
const KEEP_FOR: Duration = Duration::from_secs(30 * 24 * 3600);
const PROJECT_TTL: Duration = Duration::from_secs(24 * 3600);
const VISIBLE_NOTES: &str =
    "(read_at = '' OR read_at >= ?1 OR delivery IN ('sending', 'failed', 'waiting'))";
const NOTE_COLUMNS: &str = "id, task, session_id, session_name, title, body, created_at, read_at, \
    reply, replied_at, claimed_at, delivery, message_id, delivery_error, deleted_at";
const CHAT_COLUMNS: &str =
    "id, task, text, sent_at, message_id, status, error, claimed_at, deleted_at";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    pub id: i64,
    pub task: String,
    pub session_id: String,
    pub session_name: String,
    pub title: String,
    pub body: String,
    pub created_at: String,
    pub read_at: String,
    pub reply: String,
    pub replied_at: String,
    pub claimed_at: String,
    pub delivery: String,
    pub message_id: String,
    pub delivery_error: String,
    pub deleted_at: String,
    /// (text, replied_at), oldest first.
    pub replies: Vec<(String, String)>,
}

impl Note {
    pub fn label(&self) -> String {
        format!("n{}", self.id)
    }

    pub fn unread(&self) -> bool {
        self.read_at.is_empty()
    }

    /// False while the latest reply is in flight, waiting or failed: a new
    /// one would overwrite its delivery state.
    pub fn can_reply(&self) -> bool {
        self.delivery == "none" || self.delivery == "sent"
    }

    pub fn json(&self) -> Value {
        let replies: Vec<Value> = self
            .replies
            .iter()
            .map(|(t, at)| json!({"text": t, "replied_at": at}))
            .collect();
        json!({
            "id": self.label(),
            "task": self.task,
            "session_id": self.session_id,
            "session_name": self.session_name,
            "title": self.title,
            "body": self.body,
            "created_at": self.created_at,
            "read_at": self.read_at,
            "reply": self.reply,
            "replied_at": self.replied_at,
            "delivery": self.delivery,
            "replies": replies,
        })
    }

    pub fn line(&self) -> String {
        let mut state = if self.read_at.is_empty() {
            "unread".to_owned()
        } else {
            "read".to_owned()
        };
        if self.delivery != "none" {
            state = format!("{state}/reply {}", self.delivery);
        }
        let task = if self.task.is_empty() {
            String::new()
        } else {
            format!("#{}", self.task)
        };
        format!(
            "{}\t{state}\t{}\t{task}\t{}",
            self.label(),
            self.session_name,
            self.title
        )
    }
}

/// Reads n12 or 12.
pub fn parse_note_id(s: &str) -> Result<i64> {
    let rest = s.strip_prefix('n').unwrap_or(s);
    match rest.parse::<i64>() {
        Ok(id) if id > 0 && digits(rest) => Ok(id),
        _ => err(2, format!("bad note id {}", repr(s))),
    }
}

pub struct NoteInput {
    pub task: String,
    pub title: String,
    pub body: String,
    pub session_id: String,
    pub name: String,
    /// Files or folders to copy in with the note.
    pub attach: Vec<String>,
}

fn check_note(n: &NoteInput) -> Result<()> {
    if !n.task.is_empty() {
        check_task(&n.task)?;
    }
    if blank(&n.title) {
        err(2, "a --title is required")
    } else if n.title.contains(['\r', '\n']) {
        err(2, "--title must be one line")
    } else if n.title.chars().count() > TITLE_MAX {
        err(2, format!("--title is over {TITLE_MAX} characters"))
    } else if n.body.len() > BODY_MAX {
        err(2, format!("--body is over {BODY_MAX} bytes"))
    } else {
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chat {
    pub id: i64,
    pub task: String,
    pub text: String,
    pub sent_at: String,
    pub message_id: String,
    pub status: String,
    pub error: String,
    pub claimed_at: String,
    pub deleted_at: String,
}

impl Chat {
    pub fn label(&self) -> String {
        format!("c{}", self.id)
    }

    pub fn json(&self) -> Value {
        json!({
            "id": self.label(),
            "task": self.task,
            "text": self.text,
            "sent_at": self.sent_at,
            "status": self.status,
            "message_id": self.message_id,
            "error": self.error,
        })
    }
}

/// A Go `time.ParseDuration`.
pub fn parse_duration(s: &str) -> std::result::Result<i128, String> {
    let bad = || format!("time: invalid duration {}", go_quote(s));
    let (neg, mut rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if rest == "0" {
        return Ok(0);
    }
    if rest.is_empty() {
        return Err(bad());
    }
    let mut total: f64 = 0.0;
    while !rest.is_empty() {
        let int_len = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (int, after) = rest.split_at(int_len);
        let (frac, after) = match after.strip_prefix('.') {
            Some(a) => {
                let n = a.bytes().take_while(u8::is_ascii_digit).count();
                a.split_at(n)
            }
            None => ("", after),
        };
        if int.is_empty() && frac.is_empty() {
            return Err(bad());
        }
        let unit_len = after
            .bytes()
            .take_while(|b| *b != b'.' && !b.is_ascii_digit())
            .count();
        let (unit, after) = after.split_at(unit_len);
        if unit.is_empty() {
            return Err(format!("time: missing unit in duration {}", go_quote(s)));
        }
        let scale: f64 = match unit {
            "ns" => 1.0,
            "us" | "µs" | "μs" => 1e3,
            "ms" => 1e6,
            "s" => 1e9,
            "m" => 60e9,
            "h" => 3600e9,
            _ => {
                return Err(format!(
                    "time: unknown unit {} in duration {}",
                    go_quote(unit),
                    go_quote(s)
                ));
            }
        };
        let value: f64 = format!("{}.{}", if int.is_empty() { "0" } else { int }, frac)
            .parse()
            .map_err(|_| bad())?;
        total += value * scale;
        if total > i64::MAX as f64 {
            return Err(bad());
        }
        rest = after;
    }
    let ns = total as i128;
    Ok(if neg { -ns } else { ns })
}

fn go_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// One delete's outcome.
#[derive(Default)]
pub struct DeleteResult {
    /// (id, kind, mode)
    pub deleted: Vec<(String, &'static str, &'static str)>,
    /// (id, reason, message an explicit ID prints)
    pub skipped: Vec<(String, String, String)>,
    pub refused: bool,
}

pub(crate) enum Target {
    Decision(String),
    Note(i64),
    Chat(i64),
}

impl Target {
    fn label(&self) -> String {
        match self {
            Target::Decision(id) => id.clone(),
            Target::Note(n) => format!("n{n}"),
            Target::Chat(n) => format!("c{n}"),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Target::Decision(_) => "decision",
            Target::Note(_) => "note",
            Target::Chat(_) => "chat",
        }
    }
}

/// Reads n12, c151, 580.1, 580.g or 580.g2; a bare number could be a task.
pub(crate) fn parse_target(s: &str) -> Result<Target> {
    let bad = || {
        err(
            2,
            format!("bad id {}: use nN, cN, TASK.N or TASK.gN", repr(s)),
        )
    };
    if let Some(rest) = s.strip_prefix('n').filter(|r| digits(r)) {
        return rest.parse().map(Target::Note).or_else(|_| bad());
    }
    if let Some(rest) = s.strip_prefix('c').filter(|r| digits(r)) {
        return rest.parse().map(Target::Chat).or_else(|_| bad());
    }
    let Some((task, suffix)) = s.rsplit_once('.') else {
        return bad();
    };
    let ok = !task.is_empty()
        && (digits(suffix)
            || suffix
                .strip_prefix('g')
                .is_some_and(|g| g.is_empty() || digits(g)));
    if !ok {
        return bad();
    }
    let suffix = match suffix.strip_prefix('g') {
        Some(g) if g.trim_start_matches('0') == "1" => "g",
        _ => suffix,
    };
    Ok(Target::Decision(format!("{task}.{suffix}")))
}

struct Row {
    target: Target,
    hidden: bool,
    refuse: Option<(String, String)>,
    decision: Option<Decision>,
}

const IN_FLIGHT: &str = "in flight; try again in a minute";

fn decision_row(d: Decision) -> Row {
    let refuse = |why: &str| Some((why.to_owned(), format!("{} is {why}", d.id)));
    let approved = d.answer_kind == "pick" && d.option_text(&d.answer_option) == "Approve";
    let refuse = if d.status == "open" {
        refuse("open; withdraw it first")
    } else if d.status == BLOCKED {
        refuse(&format!("{}; withdraw it first", d.state()))
    } else if d.prod.is_some() && approved {
        refuse("an approved prod ask; it stays as the audit trail")
    } else if matches!(d.delivery.as_str(), "held" | "sending" | "waiting") {
        let why = "has an answer waiting for delivery";
        Some((why.to_owned(), format!("{} {why}", d.id)))
    } else {
        None
    };
    Row {
        target: Target::Decision(d.id.clone()),
        hidden: !d.deleted_at.is_empty(),
        refuse,
        decision: Some(d),
    }
}

fn flight_row(target: Target, hidden: bool, sending: bool, claimed_at: &str) -> Row {
    let refuse = (sending && claimed_at >= stale_cutoff().as_str()).then(|| {
        (
            IN_FLIGHT.to_owned(),
            format!("{} {IN_FLIGHT}", target.label()),
        )
    });
    Row {
        target,
        hidden,
        refuse,
        decision: None,
    }
}

fn note_row(n: Note) -> Row {
    flight_row(
        Target::Note(n.id),
        !n.deleted_at.is_empty(),
        n.delivery == "sending",
        &n.claimed_at,
    )
}

fn chat_row(c: Chat) -> Row {
    flight_row(
        Target::Chat(c.id),
        !c.deleted_at.is_empty(),
        c.status == "sending",
        &c.claimed_at,
    )
}

impl Inbox {
    pub fn issue_grant(&self, sid: &str, task: &str, issued_by: &str, ttl_ns: i128) -> Result<i64> {
        if blank(sid) {
            return err(2, "a session id is required");
        }
        if !task.is_empty() {
            check_task(task)?;
        }
        if ttl_ns <= 0 {
            return err(2, "--expires must be positive");
        }
        let ns = i64::try_from(ttl_ns).unwrap_or(i64::MAX);
        let expires = stamp_of(now() + chrono::Duration::nanoseconds(ns));
        self.immediate(|ib| {
            ib.exec(
                "INSERT INTO note_grants (session_id, task, issued_by, created_at, expires_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![sid, task, issued_by, stamp(), expires],
            )?;
            Ok(ib.conn.last_insert_rowid())
        })
    }

    fn take_grant(&self, n: &NoteInput) -> Result<i64> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM note_grants WHERE session_id = ?1 AND used_at = '' AND expires_at > ?2 \
                 AND (task = '' OR task = ?3) ORDER BY id LIMIT 1",
                params![n.session_id, stamp(), n.task],
                |r| r.get(0),
            )
            .optional()?;
        let Some(id) = id else {
            return err(1, NO_GRANT);
        };
        self.exec(
            "UPDATE note_grants SET used_at = ?1 WHERE id = ?2",
            params![stamp(), id],
        )?;
        Ok(id)
    }

    /// Stores a note from chief or a grant holder, pruning notes read over
    /// 30 days ago (unless a reply awaits delivery) and spent grants.
    pub fn add_note(&self, n: &NoteInput) -> Result<Note> {
        check_note(n)?;
        let files = attach::check(&n.attach, Usage::default())?;
        let mut added = Vec::new();
        let mut pruned_paths = StoredPaths::new();
        let done = self.immediate(|ib| {
            let grant = if n.name == NOTE_SENDER {
                0
            } else {
                ib.take_grant(n)?
            };
            let pruned = " FROM notes WHERE read_at != '' AND read_at < ?1 AND delivery NOT IN ('sending', 'failed', 'waiting')";
            let cutoff = stamp_ago(KEEP_FOR);
            pruned_paths = ib.stored_paths(
                &format!("owner IN (SELECT 'n' || id{pruned})"),
                [&cutoff],
            )?;
            ib.exec(
                &format!("DELETE FROM note_replies WHERE note_id IN (SELECT id{pruned})"),
                [&cutoff],
            )?;
            ib.exec(
                &format!("DELETE FROM attachments WHERE owner IN (SELECT 'n' || id{pruned})"),
                [&cutoff],
            )?;
            ib.exec(&format!("DELETE{pruned}"), [&cutoff])?;
            ib.exec(
                "DELETE FROM note_grants WHERE id != ?1 AND (used_at != '' OR expires_at <= ?2)",
                params![grant, stamp()],
            )?;
            ib.exec(
                "INSERT INTO notes (task, session_id, session_name, title, body, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![n.task, n.session_id, n.name, n.title, n.body, stamp()],
            )?;
            let id = ib.conn.last_insert_rowid();
            if grant != 0 {
                ib.exec(
                    "UPDATE note_grants SET note_id = ?1 WHERE id = ?2",
                    params![id, grant],
                )?;
            }
            ib.store_attachments(&format!("n{id}"), &files, &mut added)?;
            Ok(id)
        });
        let id = match done {
            Ok(id) => id,
            Err(e) => {
                attach::remove_copies(&added);
                return Err(e);
            }
        };
        attach::drop_stored(&pruned_paths);
        self.note(id)
    }

    pub fn notes_any(&self, cond: &str, p: impl Params) -> Result<Vec<Note>> {
        let mut out = {
            let mut q = self.conn.prepare(&format!(
                "SELECT {NOTE_COLUMNS} FROM notes WHERE {cond} ORDER BY created_at DESC, id DESC"
            ))?;
            let rows = q.query_map(p, |r| {
                Ok(Note {
                    id: r.get(0)?,
                    task: r.get(1)?,
                    session_id: r.get(2)?,
                    session_name: r.get(3)?,
                    title: r.get(4)?,
                    body: r.get(5)?,
                    created_at: r.get(6)?,
                    read_at: r.get(7)?,
                    reply: r.get(8)?,
                    replied_at: r.get(9)?,
                    claimed_at: r.get(10)?,
                    delivery: r.get(11)?,
                    message_id: r.get(12)?,
                    delivery_error: r.get(13)?,
                    deleted_at: r.get(14)?,
                    replies: Vec::new(),
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut q = self
            .conn
            .prepare("SELECT text, replied_at FROM note_replies WHERE note_id = ?1 ORDER BY id")?;
        for n in &mut out {
            n.replies = q
                .query_map([n.id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(out)
    }

    pub fn note(&self, id: i64) -> Result<Note> {
        match self
            .notes_any("deleted_at = '' AND id = ?1", [id])?
            .into_iter()
            .next()
        {
            Some(n) => Ok(n),
            None => err(2, format!("no note n{id}")),
        }
    }

    /// What the panel shows, newest first; `all` adds every note kept.
    pub fn notes(&self, all: bool) -> Result<Vec<Note>> {
        if all {
            return self.notes_any("deleted_at = ''", []);
        }
        self.notes_any(
            &format!("deleted_at = '' AND {VISIBLE_NOTES}"),
            [stamp_ago(VISIBLE_FOR)],
        )
    }

    /// A note already in the wanted state keeps its read time.
    pub fn mark_notes(&self, ids: &[i64], read: bool) -> Result<()> {
        self.immediate(|ib| {
            for id in ids {
                ib.note(*id)?;
            }
            let at = if read { stamp() } else { String::new() };
            for id in ids {
                ib.exec(
                    "UPDATE notes SET read_at = ?1 WHERE id = ?2 AND (read_at = '') = ?3",
                    params![at, id, i64::from(read)],
                )?;
            }
            Ok(())
        })
    }

    pub fn mark_all_notes(&self, read: bool) -> Result<()> {
        if read {
            self.exec(
                "UPDATE notes SET read_at = ?1 WHERE read_at = ''",
                [stamp()],
            )?;
        } else {
            self.exec(
                "UPDATE notes SET read_at = '' WHERE read_at != '' AND read_at >= ?1",
                [stamp_ago(VISIBLE_FOR)],
            )?;
        }
        Ok(())
    }

    pub fn refile(&self, id: i64, task: &str) -> Result<Note> {
        let task = task.strip_prefix('#').unwrap_or(task);
        let task = if task == "-" { "" } else { task };
        if !task.is_empty() && !digits(task) {
            return err(2, format!("bad task {}: digits, or - to clear", repr(task)));
        }
        self.immediate(|ib| {
            let mut n = ib.note(id)?;
            n.task = task.to_owned();
            ib.exec(
                "UPDATE notes SET task = ?1 WHERE id = ?2",
                params![task, id],
            )?;
            Ok(n)
        })
    }

    pub fn chats_any(&self, cond: &str, p: impl Params) -> Result<Vec<Chat>> {
        let mut q = self.conn.prepare(&format!(
            "SELECT {CHAT_COLUMNS} FROM chats WHERE {cond} ORDER BY id"
        ))?;
        let rows = q.query_map(p, |r| {
            Ok(Chat {
                id: r.get(0)?,
                task: r.get(1)?,
                text: r.get(2)?,
                sent_at: r.get(3)?,
                message_id: r.get(4)?,
                status: r.get(5)?,
                error: r.get(6)?,
                claimed_at: r.get(7)?,
                deleted_at: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Visible chats, newest first.
    pub fn chats(&self, task: &str) -> Result<Vec<Chat>> {
        let mut cs = if task.is_empty() {
            self.chats_any("deleted_at = ''", [])?
        } else {
            self.chats_any("deleted_at = '' AND task = ?1", [task])?
        };
        cs.reverse();
        Ok(cs)
    }

    fn target_row(&self, t: &Target) -> Result<Option<Row>> {
        Ok(match t {
            Target::Decision(id) => self
                .select_any("id = ?1", [id])?
                .into_iter()
                .next()
                .map(|d| self.decision_row(d))
                .transpose()?,
            Target::Note(n) => self
                .notes_any("id = ?1", [n])?
                .into_iter()
                .next()
                .map(note_row),
            Target::Chat(n) => self
                .chats_any("id = ?1", [n])?
                .into_iter()
                .next()
                .map(chat_row),
        })
    }

    /// A step that blocked asks wait for stays, so that they can say why.
    fn decision_row(&self, d: Decision) -> Result<Row> {
        let waiting = self.waited_for(&d.id)?;
        let mut row = decision_row(d);
        if let (Some(id), None) = (waiting.first(), &row.refuse) {
            let why = format!("waited for by {id}; withdraw {id} first");
            let msg = format!("{} is {why}", row.target.label());
            row.refuse = Some((why, msg));
        }
        Ok(row)
    }

    /// Every decision, note and chat of task; hidden rows only matter to a purge.
    fn task_rows(&self, task: &str, purge: bool) -> Result<Vec<Row>> {
        let keep = |deleted: &str| purge || deleted.is_empty();
        let mut out: Vec<Row> = self
            .select_any("task = ?1", [task])?
            .into_iter()
            .filter(|d| keep(&d.deleted_at))
            .map(|d| self.decision_row(d))
            .collect::<Result<_>>()?;
        out.extend(
            self.notes_any("task = ?1", [task])?
                .into_iter()
                .filter(|n| keep(&n.deleted_at))
                .map(note_row),
        );
        out.extend(
            self.chats_any("task = ?1", [task])?
                .into_iter()
                .filter(|c| keep(&c.deleted_at))
                .map(chat_row),
        );
        Ok(out)
    }

    /// Hides (or purges) ids and every closed row of task. Checks and writes
    /// share one BEGIN IMMEDIATE; an explicit ID that fails a guard writes nothing.
    pub fn delete(
        &self,
        ids: &[String],
        task: &str,
        purge: bool,
        dry_run: bool,
    ) -> Result<DeleteResult> {
        let targets = ids
            .iter()
            .map(|s| parse_target(s))
            .collect::<Result<Vec<_>>>()?;
        if !task.is_empty() && !digits(task) {
            return err(2, format!("bad --task {}: digits only", repr(task)));
        }
        if targets.is_empty() && task.is_empty() {
            return err(2, "give IDs or --task");
        }
        let mode = if purge { "purge" } else { "hide" };
        let mut purged = StoredPaths::new();
        let res = self.immediate(|ib| {
            let mut res = DeleteResult::default();
            let mut rows: Vec<Row> = Vec::new();
            let mut seen: Vec<String> = Vec::new();
            // (row, id, kind, explicit): explicit IDs first, then the task's rows.
            let mut found = Vec::new();
            for t in &targets {
                found.push((ib.target_row(t)?, t.label(), t.kind(), true));
            }
            if !task.is_empty() {
                for r in ib.task_rows(task, purge)? {
                    let (id, kind) = (r.target.label(), r.target.kind());
                    found.push((Some(r), id, kind, false));
                }
            }
            for (row, id, kind, strict) in found {
                if seen.contains(&id) {
                    continue;
                }
                seen.push(id.clone());
                let Some(mut r) = row else {
                    let msg = format!("no {kind} {id}");
                    res.skipped.push((id, "not found".into(), msg));
                    res.refused = true;
                    continue;
                };
                if r.refuse.is_none() && r.hidden && !purge && strict {
                    r.refuse = Some(("already deleted".into(), format!("{id} is already deleted")));
                }
                if let Some((reason, msg)) = r.refuse.take() {
                    res.skipped.push((id, reason, msg));
                    res.refused |= strict;
                    continue;
                }
                rows.push(r);
            }
            if res.refused {
                return Ok(res);
            }
            let at = stamp();
            for r in rows {
                res.deleted.push((r.target.label(), r.target.kind(), mode));
                if dry_run {
                    continue;
                }
                let owner = match &r.target {
                    Target::Decision(id) => Some(format!("d{id}")),
                    Target::Note(n) => Some(format!("n{n}")),
                    Target::Chat(_) => None,
                };
                if let Some(owner) = owner.filter(|_| purge) {
                    purged.extend(ib.stored_paths("owner = ?1", [&owner])?);
                    ib.exec("DELETE FROM attachments WHERE owner = ?1", [&owner])?;
                }
                ib.remove(&r, purge, &at)?;
            }
            Ok(res)
        })?;
        attach::drop_stored(&purged);
        Ok(res)
    }

    fn remove(&self, r: &Row, purge: bool, at: &str) -> Result<()> {
        match (&r.target, purge) {
            (Target::Decision(id), false) => {
                self.exec(
                    "UPDATE decisions SET deleted_at = ?1 WHERE id = ?2",
                    params![at, id],
                )?;
            }
            (Target::Decision(id), true) => {
                if let Some(d) = &r.decision {
                    self.exec(
                        "INSERT INTO decision_seq (task, gate, seq) VALUES (?1, ?2, ?3) \
                         ON CONFLICT (task, gate) DO UPDATE SET seq = MAX(seq, excluded.seq)",
                        params![d.task, i64::from(d.gate), d.seq],
                    )?;
                }
                for table in ["decision_options", "decision_drafts", "prod_actions"] {
                    self.exec(&format!("DELETE FROM {table} WHERE decision_id = ?1"), [id])?;
                }
                self.exec("DELETE FROM decisions WHERE id = ?1", [id])?;
            }
            (Target::Note(n), false) => {
                self.exec(
                    "UPDATE notes SET deleted_at = ?1 WHERE id = ?2",
                    params![at, n],
                )?;
            }
            (Target::Note(n), true) => {
                self.exec("DELETE FROM note_replies WHERE note_id = ?1", [n])?;
                self.exec("DELETE FROM notes WHERE id = ?1", [n])?;
            }
            (Target::Chat(n), false) => {
                self.exec(
                    "UPDATE chats SET deleted_at = ?1 WHERE id = ?2",
                    params![at, n],
                )?;
            }
            (Target::Chat(n), true) => {
                self.exec("DELETE FROM chats WHERE id = ?1", [n])?;
            }
        }
        Ok(())
    }

    /// Tasks of open decisions and visible notes the board was not asked
    /// about within a day, in task order.
    pub fn unresolved(&self) -> Result<Vec<String>> {
        self.strings(
            &format!(
                "SELECT task FROM (SELECT task FROM decisions WHERE task != '' AND status = 'open' \
                 AND deleted_at = '' UNION SELECT task FROM notes WHERE task != '' AND deleted_at = '' \
                 AND {VISIBLE_NOTES}) WHERE task NOT IN (SELECT task FROM task_projects \
                 WHERE checked_at >= ?2) ORDER BY task"
            ),
            params![stamp_ago(VISIBLE_FOR), stamp_ago(PROJECT_TTL)],
        )
    }

    pub fn project_fresh(&self, task: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM task_projects WHERE task = ?1 AND checked_at >= ?2",
            params![task, stamp_ago(PROJECT_TTL)],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Asks the board about each task; a failed lookup is counted, never raised.
    pub fn resolve_projects(&self, tasks: &[String]) -> (usize, usize) {
        let bin = std::env::var("ZEN_BOARD_BIN")
            .ok()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "zen-board".into());
        let (mut resolved, mut failed) = (0, 0);
        for task in tasks {
            let stored = board_project(&bin, task).and_then(|tag| {
                self.exec(
                    "INSERT INTO task_projects (task, project, checked_at) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(task) DO UPDATE SET project = excluded.project, \
                     checked_at = excluded.checked_at",
                    params![task, tag, stamp()],
                )
                .ok()
            });
            match stored {
                Some(_) => resolved += 1,
                None => failed += 1,
            }
        }
        (resolved, failed)
    }
}

/// `zen-board project <task> --json`'s tag, "" when the board has no such
/// task (exit 2); None when the board could not be asked.
fn board_project(bin: &str, task: &str) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(["project", task, "--json"]);
    let out = zen_am::run(&mut cmd, Some(Duration::from_secs(8))).ok()?;
    match out.code {
        2 => Some(String::new()),
        0 => {
            let v: Value = serde_json::from_str(&out.stdout).ok()?;
            let tag = match v.get("tag") {
                None | Some(Value::Null) => "",
                Some(Value::String(s)) => s.as_str(),
                Some(_) => return None,
            };
            Some(tag.trim().to_owned())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        let label = |s: &str| parse_target(s).map(|t| (t.kind(), t.label())).ok();
        assert_eq!(label("n12"), Some(("note", "n12".into())));
        assert_eq!(label("c151"), Some(("chat", "c151".into())));
        assert_eq!(label("580.g01"), Some(("decision", "580.g".into())));
        assert_eq!(label("580.g2"), Some(("decision", "580.g2".into())));
        assert_eq!(label("a.b.3"), Some(("decision", "a.b.3".into())));
        assert_eq!(label("580"), None);
        assert_eq!(label("580.x"), None);
        assert!(
            parse_target("n").is_err_and(|e| e.msg == "bad id 'n': use nN, cN, TASK.N or TASK.gN")
        );
    }

    #[test]
    fn note_ids() {
        assert_eq!(parse_note_id("n12").ok(), Some(12));
        assert_eq!(parse_note_id("7").ok(), Some(7));
        assert!(parse_note_id("n0").is_err() && parse_note_id("n+1").is_err());
        assert!(parse_note_id("nn1").is_err_and(|e| e.code == 2 && e.msg == "bad note id 'nn1'"));
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("12h0m0s"), Ok(12 * 3600 * 1_000_000_000));
        assert_eq!(parse_duration("1.5h"), Ok(5400 * 1_000_000_000));
        assert_eq!(parse_duration("-90m"), Ok(-5400 * 1_000_000_000));
        assert_eq!(parse_duration("0"), Ok(0));
        assert_eq!(
            parse_duration("5"),
            Err("time: missing unit in duration \"5\"".into())
        );
        assert_eq!(
            parse_duration("5d"),
            Err("time: unknown unit \"d\" in duration \"5d\"".into())
        );
        assert_eq!(
            parse_duration(""),
            Err("time: invalid duration \"\"".into())
        );
    }
}
