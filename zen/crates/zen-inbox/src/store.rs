//! zen-flow.db for zen-inbox: path, connection, clock, decisions and their
//! ID order.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as Atomic};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use zen_flowdb::rusqlite::{self, Connection, OptionalExtension, Params, Row, params};

use super::after::{self, BLOCKED};
use super::client::{Client, Exec};
use super::schema;
use super::text::{self, repr};

pub const LETTERS: &str = "abcd";
/// A 'sending' row older than this is a crashed send, not one in flight.
pub const STALE_SECONDS: i64 = 60;
pub const KIND_MANUAL: &str = "manual";
pub const KIND_AGENT_RUNS: &str = "agent-runs";
pub const ANSWER_NOTE: &str = "note";
pub const RAN_IT_NOTE: &str = "user ran it; skip your run";

/// An error with the exit code the CLI reports it with.
#[derive(Debug)]
pub struct Error {
    pub msg: String,
    pub code: i32,
}

impl Error {
    /// Whether an answer to `id` was refused because the ask changed since it was read.
    pub fn amended(&self, id: &str) -> bool {
        self.msg == amended_text(id)
    }
}

fn amended_text(id: &str) -> String {
    format!("{id} was amended")
}

pub fn amended_err<T>(id: &str) -> Result<T> {
    err(1, amended_text(id))
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn err<T>(code: i32, msg: impl Into<String>) -> Result<T> {
    Err(Error {
        msg: msg.into(),
        code,
    })
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error {
            msg: format!("db error: {e}"),
            code: 4,
        }
    }
}

/// The clock. `ZEN_INBOX_NOW` (RFC 3339) pins it for tests, only on a db named
/// by `ZEN_FLOW_DB`: an approval's age is read from it.
pub fn now() -> DateTime<Utc> {
    std::env::var_os("ZEN_FLOW_DB")
        .filter(|v| !v.is_empty())
        .and_then(|_| std::env::var("ZEN_INBOX_NOW").ok())
        .and_then(|v| DateTime::parse_from_rfc3339(&v).ok())
        .map_or_else(Utc::now, |t| t.with_timezone(&Utc))
}

/// Python's `isoformat(timespec="seconds")` in UTC; stamps compare as strings.
pub fn stamp_of(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

pub fn stamp() -> String {
    stamp_of(now())
}

pub fn stamp_ago(d: Duration) -> String {
    stamp_of(now() - chrono::Duration::from_std(d).unwrap_or_default())
}

pub fn stale_cutoff() -> String {
    stamp_ago(Duration::from_secs(STALE_SECONDS as u64))
}

/// A stored stamp read the way `datetime.fromisoformat` would.
pub fn parse_stamp(s: &str) -> Option<DateTime<Utc>> {
    let fixed = match s.as_bytes().get(10) {
        Some(b' ') => format!("{}T{}", &s[..10], &s[11..]),
        _ => s.to_owned(),
    };
    DateTime::parse_from_rfc3339(&fixed)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// The time since `stamp` as 5s, 3m, 2h or 4d.
pub fn age(stamp: &str, at: DateTime<Utc>) -> String {
    let Some(then) = parse_stamp(stamp) else {
        return "?".into();
    };
    let secs = (at - then).num_milliseconds() / 1000;
    for (unit, size) in [("d", 86400), ("h", 3600), ("m", 60)] {
        if secs >= size {
            return format!("{}{unit}", secs / size);
        }
    }
    format!("{}s", secs.max(0))
}

/// `$ZEN_FLOW_DB`, else `<vault>/config/zen-flow.db`; errors read like Go's.
pub fn db_path(home: &Path) -> Result<PathBuf> {
    if let Some(v) = std::env::var_os("ZEN_FLOW_DB").filter(|v| !v.is_empty()) {
        return Ok(expand_user(&v.to_string_lossy(), home));
    }
    let config = vault(home)?.join("config");
    if !config.is_dir() {
        return err(4, format!("vault config dir missing: {}", config.display()));
    }
    Ok(config.join("zen-flow.db"))
}

/// The vault `~/.claude/second-brain.json` names.
pub(crate) fn vault(home: &Path) -> Result<PathBuf> {
    let brain = home.join(".claude").join("second-brain.json");
    let raw = std::fs::read(&brain).map_err(|e| Error {
        msg: format!(
            "vault config unreadable: {}: {}",
            brain.display(),
            os_error(&e, &brain)
        ),
        code: 4,
    })?;
    let cfg: Value = serde_json::from_slice(&raw).map_err(|e| Error {
        msg: format!("vault config unreadable: {}: {e}", brain.display()),
        code: 4,
    })?;
    let Some(vault) = cfg.get("vault").and_then(Value::as_str) else {
        return err(4, format!("no vault in {}", brain.display()));
    };
    Ok(expand_user(vault, home))
}

pub(crate) fn expand_user(p: &str, home: &Path) -> PathBuf {
    if p == "~" {
        return home.to_path_buf();
    }
    match p.strip_prefix("~/") {
        Some(rest) => PathBuf::from(format!("{}/{rest}", home.display())),
        None => PathBuf::from(p),
    }
}

/// Python's OSError text: `[Errno 2] No such file or directory: 'path'`.
fn os_error(e: &std::io::Error, path: &Path) -> String {
    match e.raw_os_error() {
        Some(n) => {
            let msg = zen_flowdb::os_err(e);
            let mut c = msg.chars();
            let msg: String = match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect(),
                None => msg,
            };
            format!("[Errno {n}] {msg}: {}", repr(&path.display().to_string()))
        }
        None => e.to_string(),
    }
}

pub struct Inbox {
    pub conn: Connection,
    /// The calling agent session; answers for it are handed back, never sent.
    pub self_id: String,
    pub am: Arc<dyn Client>,
    /// Whether the user's own panel runs this: only it answers a prod ask,
    /// confirms a manual step or records that the user ran a command.
    pub user: Arc<AtomicBool>,
    /// `$HOME`, which attachments are copied under.
    pub home: PathBuf,
    /// Push asks (new, old) an opened ask took the place of, still to be told.
    pub(crate) replaced: RefCell<Vec<(Decision, Decision)>>,
}

impl Inbox {
    /// Opens the database with WAL and a 5 s busy timeout, creating or
    /// migrating it first when needed.
    pub fn open(path: &Path) -> Result<Inbox> {
        let conn = schema::open(path).map_err(|why| Error {
            msg: format!("db unavailable: {}: {why}", path.display()),
            code: 4,
        })?;
        Ok(Inbox {
            conn,
            self_id: String::new(),
            am: Arc::new(Exec::default()),
            user: Arc::default(),
            home: std::env::var_os("HOME").unwrap_or_default().into(),
            replaced: RefCell::default(),
        })
    }

    pub fn is_user(&self) -> bool {
        self.user.load(Atomic::Relaxed)
    }

    /// Runs `f` inside BEGIN IMMEDIATE ... COMMIT, rolled back on error.
    pub fn immediate<T>(&self, f: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match f(self) {
            Ok(v) => match self.conn.execute_batch("COMMIT") {
                Ok(()) => Ok(v),
                Err(e) => {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    Err(e.into())
                }
            },
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                self.replaced.borrow_mut().clear();
                Err(e)
            }
        }
    }

    pub fn exec(&self, sql: &str, p: impl Params) -> Result<usize> {
        Ok(self.conn.execute(sql, p)?)
    }

    /// Strings of the first column of every row.
    pub fn strings(&self, sql: &str, p: impl Params) -> Result<Vec<String>> {
        let mut q = self.conn.prepare(sql)?;
        let rows = q.query_map(p, |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The visible decisions matching `cond`, in ID order.
    pub fn select(&self, cond: &str, p: impl Params) -> Result<Vec<Decision>> {
        self.select_any(&format!("deleted_at = '' AND ({cond})"), p)
    }

    /// Like `select`, hidden rows included.
    pub fn select_any(&self, cond: &str, p: impl Params) -> Result<Vec<Decision>> {
        let mut out = {
            let mut q = self
                .conn
                .prepare(&format!("SELECT {COLUMNS} FROM decisions WHERE {cond}"))?;
            let rows = q.query_map(p, Decision::from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for d in &mut out {
            self.fill(d)?;
        }
        sort_by_id(&mut out);
        Ok(out)
    }

    fn fill(&self, d: &mut Decision) -> Result<()> {
        d.prod = self.prod_action(&d.id)?;
        if !d.after_id.is_empty() {
            let q = "SELECT question FROM decisions WHERE id = ?1";
            let found = self.strings(q, [&d.after_id])?;
            d.after_question = found.into_iter().next().unwrap_or_default();
        }
        let mut q = self.conn.prepare(
            "SELECT letter, text FROM decision_options WHERE decision_id = ?1 ORDER BY letter",
        )?;
        d.options = q
            .query_map([&d.id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        d.report_run = d.kind == KIND_AGENT_RUNS
            && d.status == "answered"
            && d.ran_at.is_empty()
            && !d.user_ran()
            && after::agent_may_run(d)
            && !self.waited_for(&d.id)?.is_empty();
        if let Some((title, brief)) = self
            .conn
            .query_row(
                "SELECT title, brief FROM decision_briefs WHERE session_id = ?1 AND task = ?2",
                params![d.session_id, d.task],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
        {
            d.title = title;
            d.brief = brief;
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<Decision> {
        let found = self.select_any("id = ?1", [id])?;
        match found.into_iter().next() {
            None => err(1, format!("no decision {id}")),
            Some(d) if !d.deleted_at.is_empty() => err(1, format!("{id} is deleted")),
            Some(d) => Ok(d),
        }
    }

    pub fn prod_action(&self, id: &str) -> Result<Option<ProdAction>> {
        Ok(self
            .conn
            .query_row(
                "SELECT action, repo, branch, sha, cmd, used_at, used_by, pushed_sha, pushed_at, \
                 pushed_by FROM prod_actions WHERE decision_id = ?1",
                [id],
                |r| {
                    Ok(ProdAction {
                        action: r.get(0)?,
                        repo: r.get(1)?,
                        branch: r.get(2)?,
                        sha: r.get(3)?,
                        cmd: r.get(4)?,
                        used_at: r.get(5)?,
                        used_by: r.get(6)?,
                        pushed_sha: r.get(7)?,
                        pushed_at: r.get(8)?,
                        pushed_by: r.get(9)?,
                    })
                },
            )
            .optional()?)
    }
}

const COLUMNS: &str = "id, task, seq, gate, session_id, session_name, question, context, rec, \
    status, amended, answer_kind, answer_option, answer_text, note, created_at, updated_at, \
    answered_at, delivery, message_id, delivery_error, rev, body, kind, confirmed_at, deleted_at, \
    replaced_by, after_id, after_told, ran_at";

/// What a prod-action ask approves; a run binds repo and cmd only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProdAction {
    pub action: String,
    pub repo: String,
    pub branch: String,
    pub sha: String,
    pub cmd: String,
    pub used_at: String,
    pub used_by: String,
    pub pushed_sha: String,
    pub pushed_at: String,
    pub pushed_by: String,
}

/// One decision row with its options, prod binding and session+task brief.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decision {
    pub id: String,
    pub task: String,
    pub seq: i64,
    pub gate: bool,
    pub session_id: String,
    pub session_name: String,
    pub question: String,
    pub body: String,
    pub context: String,
    pub rec: String,
    pub status: String,
    pub amended: bool,
    pub answer_kind: String,
    pub answer_option: String,
    pub answer_text: String,
    pub note: String,
    pub created_at: String,
    pub updated_at: String,
    pub answered_at: String,
    pub delivery: String,
    pub message_id: String,
    pub delivery_error: String,
    pub options: Vec<(String, String)>,
    pub rev: i64,
    pub title: String,
    pub brief: String,
    pub prod: Option<ProdAction>,
    pub kind: String,
    pub confirmed_at: String,
    pub deleted_at: String,
    /// The newer push ask that closed this one.
    pub replaced_by: String,
    /// The step this ask was filed after, and its question.
    pub after_id: String,
    pub after_question: String,
    /// Why this blocked ask stays shut, as its asker last heard it.
    pub after_told: String,
    /// When the asker reported that it ran this --agent-runs ask.
    pub ran_at: String,
    /// An ask waits for the asker to report that it ran this one.
    pub report_run: bool,
}

impl Decision {
    fn from_row(r: &Row) -> rusqlite::Result<Decision> {
        Ok(Decision {
            id: r.get(0)?,
            task: r.get(1)?,
            seq: r.get(2)?,
            gate: r.get::<_, i64>(3)? != 0,
            session_id: r.get(4)?,
            session_name: r.get(5)?,
            question: r.get(6)?,
            context: r.get(7)?,
            rec: r.get(8)?,
            status: r.get(9)?,
            amended: r.get::<_, i64>(10)? != 0,
            answer_kind: r.get(11)?,
            answer_option: r.get(12)?,
            answer_text: r.get(13)?,
            note: r.get(14)?,
            created_at: r.get(15)?,
            updated_at: r.get(16)?,
            answered_at: r.get(17)?,
            delivery: r.get(18)?,
            message_id: r.get(19)?,
            delivery_error: r.get(20)?,
            rev: r.get(21)?,
            body: r.get(22)?,
            kind: r.get(23)?,
            confirmed_at: r.get(24)?,
            deleted_at: r.get(25)?,
            replaced_by: r.get(26)?,
            after_id: r.get(27)?,
            after_told: r.get(28)?,
            ran_at: r.get(29)?,
            report_run: false,
            ..Decision::default()
        })
    }

    /// The status, which ask replaced this one, or what it waits for.
    pub fn state(&self) -> String {
        if !self.replaced_by.is_empty() {
            format!("replaced by {}", self.replaced_by)
        } else if self.status == BLOCKED {
            format!("blocked until {} has run", self.after_id)
        } else {
            self.status.clone()
        }
    }

    pub fn option_text(&self, letter: &str) -> &str {
        self.options
            .iter()
            .find(|(l, _)| l == letter)
            .map_or("", |(_, t)| t)
    }

    /// Whether `letter` is a manual ask's Done.
    pub fn manual_done(&self, letter: &str) -> bool {
        self.kind == KIND_MANUAL && letter == "a"
    }

    /// Whether picking `letter` takes the panel's typed y: a prod Approve or a manual Done.
    pub fn needs_confirm(&self, letter: &str) -> bool {
        self.manual_done(letter) || (self.prod.is_some() && self.option_text(letter) == "Approve")
    }

    /// Whether a send with a note may close the ask; prod and manual asks
    /// need the panel's explicit Approve or Done.
    pub fn note_closes(&self) -> bool {
        self.prod.is_none() && self.kind != KIND_MANUAL
    }

    pub fn user_ran(&self) -> bool {
        self.kind == KIND_AGENT_RUNS && !self.confirmed_at.is_empty()
    }

    /// The `--json` shape; key order is part of the output.
    pub fn json(&self) -> Value {
        let opts: Vec<Value> = self
            .options
            .iter()
            .map(|(l, t)| json!({"letter": l, "text": t}))
            .collect();
        let mut m = Map::new();
        let mut put = |k: &str, v: Value| {
            m.insert(k.into(), v);
        };
        put("id", json!(self.id));
        put("task", json!(self.task));
        put("seq", json!(self.seq));
        put("gate", json!(self.gate));
        put("session_id", json!(self.session_id));
        put("session_name", json!(self.session_name));
        put("question", json!(self.question));
        put("context", json!(self.context));
        put("rec", json!(self.rec));
        put("status", json!(self.status));
        put("amended", json!(self.amended));
        put("answer_kind", json!(self.answer_kind));
        put("answer_option", json!(self.answer_option));
        put("answer_text", json!(self.answer_text));
        put("note", json!(self.note));
        put("created_at", json!(self.created_at));
        put("updated_at", json!(self.updated_at));
        put("answered_at", json!(self.answered_at));
        put("delivery", json!(self.delivery));
        put("message_id", json!(self.message_id));
        put("delivery_error", json!(self.delivery_error));
        put("options", Value::Array(opts));
        put("rev", json!(self.rev));
        put("title", json!(self.title));
        put("brief", json!(self.brief));
        if !self.body.is_empty() {
            put("body", json!(self.body));
        }
        if !self.kind.is_empty() {
            put("kind", json!(self.kind));
            put("confirmed_at", json!(self.confirmed_at));
        }
        if !self.replaced_by.is_empty() {
            put("replaced_by", json!(self.replaced_by));
        }
        if !self.after_id.is_empty() {
            put("after_id", json!(self.after_id));
            put("after_question", json!(self.after_question));
        }
        if !self.ran_at.is_empty() {
            put("ran_at", json!(self.ran_at));
        }
        Value::Object(m)
    }
}

/// The suffix an answer carries when the panel confirmed it.
pub fn confirm_note(d: &Decision) -> String {
    if d.user_ran() {
        format!(" ({RAN_IT_NOTE})")
    } else if !d.confirmed_at.is_empty() {
        " (confirmed)".into()
    } else {
        String::new()
    }
}

/// One answer as the message and `show` print it; `width` None keeps the question whole.
pub fn answer_line(d: &Decision, width: Option<usize>) -> String {
    let mut answer = match d.answer_kind.as_str() {
        "pick" => format!("{}: {}", d.answer_option, d.option_text(&d.answer_option)),
        ANSWER_NOTE => "closed by your note (no option picked)".into(),
        _ => format!("free text: {}", d.answer_text),
    };
    answer += &confirm_note(d);
    if d.report_run {
        answer += &format!("; then run: zen-inbox ran {}", d.id);
    }
    let question = match width {
        Some(w) => text::clip(&d.question, w),
        None => d.question.clone(),
    };
    let mut head = d.id.clone();
    if !question.is_empty() {
        head = format!("{head} {question}");
    }
    let line = format!("{head} → {answer}");
    if d.note.is_empty() {
        line
    } else {
        format!("{line}\n  Note: {}", d.note)
    }
}

pub fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Two digit strings by value, without overflow.
fn cmp_num(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

struct IdKey<'a> {
    num_task: bool,
    task: &'a str,
    gate: bool,
    n: &'a str,
}

fn key_of(id: &str) -> IdKey<'_> {
    let (task, suffix) = id.rsplit_once('.').unwrap_or(("", id));
    let (gate, n) = match suffix.strip_prefix('g') {
        Some("") => (true, "1"),
        Some(n) => (true, n),
        None if digits(suffix) => (false, suffix),
        None => (false, "0"),
    };
    IdKey {
        num_task: digits(task),
        task,
        gate,
        n,
    }
}

/// Numeric tasks first by value, then plain IDs before gates, then the
/// sequence number by value.
pub fn compare_id(a: &str, b: &str) -> Ordering {
    let (ka, kb) = (key_of(a), key_of(b));
    kb.num_task
        .cmp(&ka.num_task)
        .then_with(|| {
            if ka.num_task {
                cmp_num(ka.task, kb.task)
            } else {
                ka.task.cmp(kb.task)
            }
        })
        .then_with(|| ka.gate.cmp(&kb.gate))
        .then_with(|| cmp_num(ka.n, kb.n))
}

pub fn sort_by_id(ds: &mut [Decision]) {
    ds.sort_by(|a, b| compare_id(&a.id, &b.id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_order_like_go() {
        let mut ids = vec![
            "b.1", "10.1", "9.g2", "9.g", "9.10", "9.2", "a.1", "009.3", "x",
        ];
        ids.sort_by(|a, b| compare_id(a, b));
        assert_eq!(
            ids,
            vec![
                "9.2", "009.3", "9.10", "9.g", "9.g2", "10.1", "x", "a.1", "b.1"
            ]
        );
    }

    #[test]
    fn age_and_stamps() {
        let at = parse_stamp("2026-01-01T12:00:00+00:00");
        assert!(at.is_some());
        let Some(at) = at else { return };
        assert_eq!(age("2026-01-01 11:59:30Z", at), "30s");
        assert_eq!(age("2026-01-01T09:00:00+00:00", at), "3h");
        assert_eq!(age("2025-12-29T12:00:00+00:00", at), "3d");
        assert_eq!(age("2026-01-01T12:00:09+00:00", at), "0s");
        assert_eq!(age("garbage", at), "?");
        assert_eq!(stamp_of(at), "2026-01-01T12:00:00+00:00");
    }
}
