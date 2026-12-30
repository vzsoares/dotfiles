use std::collections::HashMap;

use chrono::{DateTime, Duration, Local, Utc};
use rusqlite::{OptionalExtension, Params, params};
use serde::Serialize;
use serde_json::json;

use super::{
    Arity, Fail, Out,
    args::{Flag, b},
    dumps, help, open, out, parse, usage_err,
};
use super::{
    am::{self, Kept},
    delivery_state::{Message, Session, State, Withdrawn, state_path, transcript_verdict},
    pass::CHAT_CLAIMABLE,
    send::Outgoing,
    store::{Inbox, Result, age, err, now, parse_stamp, stale_cutoff, stamp, stamp_of},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Entry {
    pub id: i64,
    pub kind: String,
    pub source: String,
    pub source_id: String,
    pub sender: String,
    pub recipient_id: String,
    pub recipient_name: String,
    pub body: String,
    pub reason: String,
    pub sent_at: String,
    pub first_seen: String,
    pub last_seen: String,
    pub state: String,
    pub resolution: String,
    pub closed_at: String,
}

impl Entry {
    /// Whether the entry still asks for action.
    pub fn is_open(&self) -> bool {
        self.state == "open"
    }

    /// The recipient's name, else its id, else "?".
    pub fn recipient(&self) -> &str {
        if !self.recipient_name.is_empty() {
            &self.recipient_name
        } else if !self.recipient_id.is_empty() {
            &self.recipient_id
        } else {
            "?"
        }
    }

    /// When the message was sent, else when the entry was first seen.
    pub fn when(&self) -> &str {
        if self.sent_at.is_empty() {
            &self.first_seen
        } else {
            &self.sent_at
        }
    }

    pub fn kind_text(&self) -> String {
        if self.for_chief().is_some() {
            return "waits for chief".into();
        }
        self.kind.replace("false_drop", "false drop")
    }

    /// Since when an open entry is kept for a chief that has stopped, and what
    /// it waits on.
    pub fn for_chief(&self) -> Option<(&str, &str)> {
        let tail = chief_tail(&self.resolution).strip_prefix(FOR_CHIEF)?;
        tail.split_once(' ').filter(|_| self.is_open())
    }

    /// Whether nothing will move its message by itself.
    pub fn is_lost(&self) -> bool {
        self.is_open() && self.kind == "lost" && self.for_chief().is_none()
    }

    /// Its reason as a screen tells it.
    pub fn why(&self) -> &str {
        match self.for_chief() {
            Some((_, why)) if am::is_exited_text(why) => WHEN_BACK,
            Some((_, why)) => why,
            None => &self.reason,
        }
    }

    /// Closed because the message was withdrawn, returned or replaced.
    fn withdrawn(&self) -> bool {
        [WITHDRAWN, RETURNED, REPLACED, TAKEN_BY_USER]
            .iter()
            .any(|p| self.resolution.starts_with(p))
    }

    fn ending(&self) -> &str {
        match self.resolution.as_str() {
            "auto" => "false drop",
            "delivered_late" => "delivered late",
            other => other,
        }
    }

    /// A closed row for a pane too narrow for [`Entry::head`]: one word and
    /// the time first.
    pub fn short(&self, at: DateTime<Utc>) -> String {
        let how = self.ending();
        let word = if how.contains(SENT_TO_CHIEF) {
            SENT_TO_CHIEF
        } else if how.starts_with(TAKEN_FROM) || how.starts_with(TAKEN_BY_USER) {
            "taken back"
        } else if self.withdrawn() {
            how.split(' ').next().unwrap_or(how)
        } else {
            how
        };
        let when =
            parse_stamp(&self.closed_at).map_or_else(String::new, |t| format!(" {}", clock(t, at)));
        format!("{word}{when} · {} → {}", self.sender, self.recipient())
    }

    /// How a closed entry ended, in words, and when.
    pub fn how_closed(&self, at: DateTime<Utc>) -> String {
        let how = self.ending();
        match parse_stamp(&self.closed_at) {
            Some(t) => format!("{how} at {}", clock(t, at)),
            None => how.into(),
        }
    }

    /// An open one: kind, sender → recipient, age, reason, then a body preview.
    /// A closed one leads with how and when it closed, where a clipped row
    /// still shows it.
    pub fn line(&self, at: DateTime<Utc>) -> String {
        self.line_saying(at, self.why())
    }

    /// [`Entry::line`] with `why` for an open entry's reason.
    pub fn line_saying(&self, at: DateTime<Utc>, why: &str) -> String {
        let mut parts = vec![self.head(at)];
        if self.is_open() && !why.is_empty() {
            parts.push(why.to_owned());
        }
        let preview = self.body.split_whitespace().collect::<Vec<_>>().join(" ");
        if !preview.is_empty() {
            parts.push(format!("“{preview}”"));
        }
        parts.join(" · ")
    }

    /// How it is or ended, who, and its age.
    pub fn head(&self, at: DateTime<Utc>) -> String {
        let how = if self.is_open() {
            self.kind_text()
        } else {
            self.how_closed(at)
        };
        let to = self.recipient();
        format!("{how} · {} → {to} · {}", self.sender, age(self.when(), at))
    }
}

const WITHDRAWN: &str = "withdrawn by ";
const RETURNED: &str = "returned to ";
const REPLACED: &str = "replaced by a newer message from ";
const TAKEN_BY_USER: &str = "taken back by the user, sent by ";
/// Closed by R: taken back and sent to chief.
const TAKEN_FROM: &str = "taken back from ";
const SENT_TO_CHIEF: &str = "sent to chief";

/// Local HH:MM, with the date unless that is today.
pub fn clock(t: DateTime<Utc>, at: DateTime<Utc>) -> String {
    let t = t.with_timezone(&Local);
    let today = t.date_naive() == at.with_timezone(&Local).date_naive();
    t.format(if today { "%H:%M" } else { "%m-%d %H:%M" })
        .to_string()
}

fn entries(ib: &Inbox, cond: &str, p: impl Params) -> Result<Vec<Entry>> {
    let mut stmt=ib.conn.prepare(&format!("SELECT id, kind, source, source_id, sender, recipient_id, recipient_name, body, reason, sent_at, first_seen, last_seen, state, resolution, closed_at FROM delivery_log WHERE {cond}"))?;
    Ok(stmt
        .query_map(p, |r| {
            Ok(Entry {
                id: r.get(0)?,
                kind: r.get(1)?,
                source: r.get(2)?,
                source_id: r.get(3)?,
                sender: r.get(4)?,
                recipient_id: r.get(5)?,
                recipient_name: r.get(6)?,
                body: r.get(7)?,
                reason: r.get(8)?,
                sent_at: r.get(9)?,
                first_seen: r.get(10)?,
                last_seen: r.get(11)?,
                state: r.get(12)?,
                resolution: r.get(13)?,
                closed_at: r.get(14)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}
fn entry(ib: &Inbox, id: i64) -> Result<Entry> {
    entries(ib, "id = ?", [id])?
        .pop()
        .ok_or_else(|| super::store::Error {
            code: 1,
            msg: format!("no delivery entry {id}"),
        })
}
fn open_entry(ib: &Inbox, id: i64) -> Result<Entry> {
    let e = entry(ib, id)?;
    if e.state != "open" {
        return err(1, format!("delivery entry {id} is already {}", e.state));
    }
    Ok(e)
}
fn resolve(ib: &Inbox, resolution: &str, source: &str, source_id: &str) -> Result<()> {
    ib.exec("UPDATE delivery_log SET state='resolved', resolution=?1, closed_at=?2, last_seen=?2 WHERE state='open' AND source=?3 AND source_id=?4",params![resolution,stamp(),source,source_id])?;
    Ok(())
}
/// The words for a withdrawal, completed by the sender's name.
fn withdrawal(w: Withdrawn) -> (&'static str, Option<DateTime<Utc>>) {
    match w {
        Withdrawn::Cancelled(t) => (WITHDRAWN, Some(t)),
        Withdrawn::Returned(t) => (RETURNED, Some(t)),
        Withdrawn::Replaced(t) => (REPLACED, t),
        Withdrawn::TakenBack(t) => (TAKEN_BY_USER, Some(t)),
    }
}
/// Whether an open entry marked `mark` withdrew its message only to send a copy
/// that has not left: the text must not be lost with it. A session that sent
/// the message withdraws it under its own name, so `Cancelled` counts too.
fn ours(mark: &str, w: Withdrawn) -> bool {
    matches!(w, Withdrawn::TakenBack(_) | Withdrawn::Cancelled(_))
        && [SENDING, TAKING, TAKEN, STUCK]
            .iter()
            .any(|m| mark.starts_with(m))
}
/// An entry's mark now. Read after the message's row: a message this program
/// took back was marked before.
fn mark_now(ib: &Inbox, e: &Entry) -> Result<String> {
    Ok(ib
        .conn
        .query_row(
            "SELECT resolution FROM delivery_log WHERE id=?",
            [e.id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default())
}
/// Closes a withdrawn message's entry as of the withdrawal.
fn close_withdrawn(ib: &Inbox, w: Withdrawn, source: &str, source_id: &str) -> Result<()> {
    let (words, at) = withdrawal(w);
    ib.exec(
        "UPDATE delivery_log SET state='resolved', resolution=?1 || sender, closed_at=?2, last_seen=?3 WHERE state='open' AND source=?4 AND source_id=?5",
        params![words, at.map_or_else(stamp, stamp_of), stamp(), source, source_id],
    )?;
    Ok(())
}
fn routine(s: &Session) -> bool {
    regex::Regex::new(r"^.+-(0[1-9]|1[0-2])(0[1-9]|[12][0-9]|3[01])$")
        .expect("valid regex")
        .is_match(&s.name)
}
/// What keeps a queued message from being typed into `s`.
enum Holds {
    Closed,
    Dialog,
    Errored,
    Busy,
    /// Idle or finished with its window open.
    Rest,
}

/// state.db has no running column, so `running` is agent-manager's; None when
/// it does not say.
fn holds(s: &Session, running: Option<bool>) -> Holds {
    let st = s.status.to_lowercase();
    if s.archived || running == Some(false) || st == "dead" {
        Holds::Closed
    } else if st == "errored" {
        Holds::Errored
    } else if ["wait", "input", "permission", "dialog", "ask"]
        .iter()
        .any(|x| st.contains(x))
    {
        Holds::Dialog
    } else if ["working", "busy", "running", "starting"].contains(&st.as_str()) {
        Holds::Busy
    } else {
        Holds::Rest
    }
}

fn is_running(live: &am::Sessions, id: &str) -> Option<bool> {
    am::find(live, id).and_then(|s| s.get("running")?.as_bool())
}

fn classify(
    m: &Message,
    mark: &str,
    sessions: &HashMap<String, Session>,
    live: &am::Sessions,
) -> (String, String, bool) {
    if let Some(w) = m.withdrawn {
        if ours(mark, w) {
            return ("lost".into(), format!("taken back; {NOT_SENT}"), false);
        }
        let (words, t) = withdrawal(w);
        let sender = if m.sender_name.is_empty() {
            &m.sender_id
        } else {
            &m.sender_name
        };
        let when = t.map_or_else(String::new, |t| format!(" at {}", clock(t, now())));
        return ("cancelled".into(), format!("{words}{sender}{when}"), false);
    }
    let s = sessions.get(&m.session_id);
    let (kind, reason) = if m.dropped {
        match s {
            None => ("unverified", "dropped; recipient session is gone".into()),
            Some(s) if s.tool != "claude" => {
                ("unverified", format!("dropped; recipient runs {}", s.tool))
            }
            Some(s) => {
                let (kind, why) = transcript_verdict(m, s, sessions);
                (kind, why.into())
            }
        }
    } else if m.delivered {
        ("delivered", String::new())
    } else {
        match s {
            None => ("lost", "undelivered; recipient session is gone".into()),
            Some(s) if s.archived => (
                "lost",
                if routine(s) {
                    "undelivered; recipient is archived (routine session: falls back to chief)"
                } else {
                    "undelivered; recipient is archived"
                }
                .into(),
            ),
            Some(s) => {
                let why = match holds(s, is_running(live, &m.session_id)) {
                    Holds::Closed => "not running".into(),
                    Holds::Dialog => "a dialog on screen".into(),
                    Holds::Errored => "stopped on an error".into(),
                    Holds::Busy | Holds::Rest => format!("not delivered yet ({})", s.status),
                };
                ("held", why)
            }
        }
    };
    // A return notice waits for a busy sender; only its loss is a failure.
    let pending = kind == "held" && (m.notice || now() - m.sent < Duration::minutes(5));
    (kind.into(), reason, pending)
}
fn record(
    ib: &Inbox,
    m: &Message,
    sessions: &HashMap<String, Session>,
    v: &(String, String, bool),
) -> Result<()> {
    let (kind, reason, pending) = v;
    if *pending {
        return Ok(());
    }
    let id = m.id.to_string();
    if let Some(w) = m.withdrawn
        && kind == "cancelled"
    {
        return close_withdrawn(ib, w, "am_inbox", &id);
    }
    if kind == "delivered" {
        return resolve(ib, "delivered_late", "am_inbox", &id);
    }
    let false_drop = kind == "false_drop";
    let (state, resolution, closed) = if false_drop {
        ("resolved", "auto", stamp())
    } else {
        ("open", "", String::new())
    };
    let name = sessions.get(&m.session_id).map_or("", |s| s.name.as_str());
    let sender = if m.sender_name.is_empty() {
        &m.sender_id
    } else {
        &m.sender_name
    };
    ib.exec("INSERT INTO delivery_log (kind,source,source_id,sender,recipient_id,recipient_name,body,reason,sent_at,first_seen,last_seen,state,resolution,closed_at)
        VALUES (?1,'am_inbox',?2,?3,?4,?5,?6,?7,?8,?9,?9,?10,?11,?12)
        ON CONFLICT(source,source_id) DO UPDATE SET kind=excluded.kind,reason=CASE WHEN delivery_log.resolution!='' AND excluded.state='open' THEN delivery_log.reason ELSE excluded.reason END,last_seen=excluded.last_seen,recipient_name=excluded.recipient_name,
        body=CASE WHEN excluded.kind='false_drop' THEN '' WHEN excluded.body!='' THEN excluded.body ELSE delivery_log.body END,
        state=excluded.state,resolution=CASE WHEN excluded.state='open' THEN delivery_log.resolution ELSE excluded.resolution END,closed_at=excluded.closed_at WHERE delivery_log.state='open'",
        params![kind,id,sender,m.session_id,name,if false_drop{""}else{&m.body},reason,stamp_of(m.sent),stamp(),state,resolution,closed])?;
    Ok(())
}
fn log_telemetry(ib: &Inbox, sessions: &HashMap<String, Session>, back: Duration) -> Result<()> {
    if ib.conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='tool_calls'",
        [],
        |r| r.get::<_, i64>(0),
    )? == 0
    {
        return Ok(());
    }
    let mut stmt=ib.conn.prepare("SELECT CAST(id AS TEXT),am_session,ts,error FROM tool_calls WHERE ok=0 AND tool LIKE '%send_session' AND mcp_server LIKE '%agent-manager%' AND ts>=?")?;
    let since = (now() - back).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let failed = stmt
        .query_map([since], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, sender, ts, error) in failed {
        let name = sessions
            .get(&sender)
            .filter(|s| !s.name.is_empty())
            .map_or(sender.as_str(), |s| s.name.as_str());
        let sent = parse_stamp(&ts).map(stamp_of).unwrap_or_default();
        ib.exec("INSERT INTO delivery_log (kind,source,source_id,sender,recipient_id,reason,sent_at,first_seen,last_seen) VALUES ('refused','telemetry',?1,?2,'',?3,?4,?5,?5) ON CONFLICT(source,source_id) DO NOTHING",params![id,name,format!("send_session failed: {error}"),sent,stamp()])?;
    }
    let mut stmt=ib.conn.prepare("SELECT CAST(t.id AS TEXT),t.am_session,t.ts FROM delivery_log d JOIN tool_calls t ON t.id=CAST(d.source_id AS INTEGER) WHERE d.source='telemetry' AND d.state='open'")?;
    let open = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, sender, ts) in open {
        let Some(at) = parse_stamp(&ts) else { continue };
        let until = (at + Duration::minutes(10))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();
        let count=ib.conn.query_row("SELECT COUNT(*) FROM tool_calls WHERE ok=1 AND am_session=?1 AND tool LIKE '%send_session' AND mcp_server LIKE '%agent-manager%' AND ts>?2 AND ts<=?3",params![sender,ts,until],|r|r.get::<_,i64>(0))?;
        if count > 0 {
            resolve(ib, "retried", "telemetry", &id)?;
        }
    }
    Ok(())
}
/// What one scan saw; `unavailable` is why state.db was not read.
#[derive(Clone, Debug, Default)]
pub struct ScanReport {
    pub unavailable: String,
    pub rows: usize,
    pub open: i64,
    pub lost: i64,
    pub false_drops_week: i64,
}

impl ScanReport {
    fn text(&self) -> String {
        let head = if self.unavailable.is_empty() {
            format!(
                "scanned {} message{}",
                self.rows,
                if self.rows == 1 { "" } else { "s" }
            )
        } else {
            format!("unavailable: {}", self.unavailable)
        };
        let lost = if self.lost > 0 {
            format!(" ({} lost)", self.lost)
        } else {
            String::new()
        };
        format!(
            "{head} · {} open entr{}{lost} · {} false drop{} this week",
            self.open,
            if self.open == 1 { "y" } else { "ies" },
            self.false_drops_week,
            if self.false_drops_week == 1 { "" } else { "s" }
        )
    }
}

/// Copies agent-manager's delivery problems into delivery_log before its rows
/// age out, logs refused send_session calls and prunes old closed entries.
pub fn scan(ib: &Inbox) -> Result<ScanReport> {
    scan_back(ib, Duration::days(1))
}

/// The same, over the tool calls of the last `back` only: a day of them is
/// thousands of rows, too many to read every minute.
pub fn scan_back(ib: &Inbox, back: Duration) -> Result<ScanReport> {
    let read = State::open().and_then(|st| {
        Ok((
            st.rows(None).map_err(|e| e.to_string())?,
            st.sessions().map_err(|e| e.to_string())?,
        ))
    });
    let (rows, sessions, why) = match read {
        Ok((r, s)) => (r, s, String::new()),
        Err(e) => (Vec::new(), HashMap::new(), e),
    };
    // Source id to whether its entry is closed, and its mark. Read after the
    // rows: a message this program took back was marked before.
    let logged: HashMap<String, (bool, String)> = {
        let mut q = ib.conn.prepare(
            "SELECT source_id, state != 'open', resolution FROM delivery_log WHERE source = 'am_inbox'",
        )?;
        q.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<rusqlite::Result<_>>()?
    };
    // Asked only when a message waits: the panel scans every minute.
    let waiting = |m: &Message| !m.delivered && !m.dropped && m.withdrawn.is_none();
    let live = if rows.iter().any(waiting) {
        ib.am.sessions()
    } else {
        None
    };
    let plan: Vec<_> = rows
        .iter()
        .filter_map(|m| {
            let entry = logged.get(&m.id.to_string());
            if entry.is_some_and(|(closed, _)| *closed)
                || (m.delivered && !m.dropped && entry.is_none())
            {
                return None;
            }
            let mark = entry.map_or("", |(_, mark)| mark);
            Some((m, classify(m, mark, &sessions, &live)))
        })
        .collect();
    ib.immediate(|ib| {
        for (m, v) in &plan {
            record(ib, m, &sessions, v)?;
        }
        log_telemetry(ib, &sessions, back)?;
        ib.exec(
            "DELETE FROM delivery_log WHERE state!='open' AND closed_at!='' AND closed_at<?",
            [stamp_of(now() - Duration::days(30))],
        )?;
        Ok(())
    })?;
    for (m, v) in &plan {
        if v.0 == "lost"
            && sessions
                .get(&m.session_id)
                .is_some_and(|s| s.archived && routine(s))
            && falls_back(ib, m, &sessions)?
            && let Some(e) = entries(
                ib,
                "source='am_inbox' AND source_id=? AND state='open'",
                [m.id.to_string()],
            )?
            .pop()
            && e.for_chief().is_none()
        {
            let _ = send_again(ib, e.id, Way::Chief, false);
        }
    }
    if why.is_empty() {
        forward_lost(ib, &rows, &sessions)?;
    }
    let (open,lost,false_drops):(i64,i64,i64)=ib.conn.query_row(&format!("SELECT COUNT(*),COALESCE(SUM(kind='lost' AND {NOT_KEPT}),0),(SELECT COUNT(*) FROM delivery_log WHERE kind='false_drop' AND first_seen>=?) FROM delivery_log WHERE state='open'"),[stamp_of(now()-Duration::days(7))],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    Ok(ScanReport {
        unavailable: why,
        rows: rows.len(),
        open,
        lost,
        false_drops_week: false_drops,
    })
}
fn status(kind: &str, reason: &str) -> String {
    match kind {
        "false_drop" => "false drop".into(),
        "lost" => "lost".into(),
        "cancelled" => reason.into(),
        "held" | "unverified" | "refused" => format!("{kind}: {reason}"),
        _ => "delivered".into(),
    }
}
/// What `delivery check` says about one agent-manager message: delivered,
/// false drop, lost, held: <why>, unverified: <why> or unknown; `why` is set
/// on unknown when state.db could not be read.
#[derive(Clone, Debug, Default)]
pub struct Check {
    pub status: String,
    pub why: String,
    pub entry: Option<Entry>,
}

/// Classifies one message, whoever sent it, and records it as a scan would.
/// The outer error is a db error, the inner one state.db's.
pub fn check(ib: &Inbox, mid: &str) -> Result<std::result::Result<Check, String>> {
    let mut c = Check {
        status: "unknown".into(),
        ..Check::default()
    };
    let Ok(id) = mid.trim().parse::<i64>() else {
        return Ok(Ok(c));
    };
    match State::open() {
        Err(e) => c.why = e,
        Ok(st) => {
            let read = st.rows(Some(id)).and_then(|mut rows| {
                Ok(match rows.pop() {
                    Some(m) => Some((m, st.sessions()?)),
                    None => None,
                })
            });
            match read {
                Err(e) => return Ok(Err(e.to_string())),
                Ok(None) => {}
                Ok(Some((m, sessions))) => {
                    let known =
                        entries(ib, "source='am_inbox' AND source_id=?", [id.to_string()])?.pop();
                    let mark = known.as_ref().map_or("", |e| e.resolution.as_str());
                    let v = classify(&m, mark, &sessions, &ib.am.sessions());
                    ib.immediate(|ib| record(ib, &m, &sessions, &v))?;
                    c.status = match known {
                        // What became of its copy says more than the withdrawal.
                        Some(e)
                            if !e.is_open()
                                && !e.withdrawn()
                                && matches!(m.withdrawn, Some(Withdrawn::TakenBack(_))) =>
                        {
                            e.how_closed(now())
                        }
                        _ => status(&v.0, &v.1),
                    };
                }
            }
        }
    }
    c.entry = entries(ib, "source='am_inbox' AND source_id=?", [id.to_string()])?.pop();
    if let Some(e) = &c.entry
        && c.status == "unknown"
    {
        c.status = if e.resolution == "delivered_late" {
            "delivered".into()
        } else if e.withdrawn() {
            e.how_closed(now())
        } else {
            status(&e.kind, &e.reason)
        };
    }
    // "lost" would have its sender send it again.
    if c.entry.as_ref().is_some_and(|e| e.for_chief().is_some()) {
        c.status = format!("held: kept for chief, and {WHEN_BACK}; check again later");
    }
    if c.status != "unknown" {
        c.why.clear();
    }
    Ok(Ok(c))
}

fn cmd_check(ib: &Inbox, mid: &str, json_out: bool) -> Out {
    let c = check(ib, mid)?.map_err(|e| Fail::Usage(format!("unavailable: {e}")))?;
    if json_out {
        let mut v = json!({"message_id":mid,"status":c.status,"why":c.why});
        if let Some(e) = &c.entry {
            v["entry"] = json!(e);
        }
        dumps(&v);
    } else if c.why.is_empty() {
        out(&c.status);
    } else {
        out(&format!("{} (unavailable: {})", c.status, c.why));
    }
    if c.status == "unknown" {
        Err(Fail::Exit(1))
    } else {
        Ok(())
    }
}

/// The open entries, newest first; `all` adds the closed ones after them.
pub fn list(ib: &Inbox, all: bool) -> Result<Vec<Entry>> {
    entries(
        ib,
        if all {
            "1 ORDER BY state='open' DESC,id DESC"
        } else {
            "state='open' ORDER BY id DESC"
        },
        [],
    )
}

/// How many entries closed in the last 24 hours.
pub fn closed_lately(ib: &Inbox) -> Result<i64> {
    Ok(ib.conn.query_row(
        "SELECT COUNT(*) FROM delivery_log WHERE state != 'open' AND closed_at >= ?",
        [stamp_of(now() - Duration::hours(24))],
        |r| r.get(0),
    )?)
}

/// How many false drops were first seen in the last 7 days.
pub fn false_drops_week(ib: &Inbox) -> Result<i64> {
    Ok(ib.conn.query_row(
        "SELECT COUNT(*) FROM delivery_log WHERE kind = 'false_drop' AND first_seen >= ?",
        [stamp_of(now() - Duration::days(7))],
        |r| r.get(0),
    )?)
}

/// Records a message agent-manager says was dropped when state.db cannot tell
/// more: unverified, with the body for a resend.
pub fn log_status_drop(ib: &Inbox, mid: &str, name: &str, body: &str, why: &str) -> Result<()> {
    ib.immediate(|ib| {
        ib.exec(
            "INSERT INTO delivery_log (kind, source, source_id, sender, recipient_name, body, reason, \
             first_seen, last_seen) VALUES ('unverified', 'status_poll', ?1, 'zen-inbox', ?2, ?3, ?4, ?5, ?5) \
             ON CONFLICT(source, source_id) DO UPDATE SET reason = excluded.reason, \
             last_seen = excluded.last_seen, recipient_name = excluded.recipient_name, \
             body = CASE WHEN excluded.body != '' THEN excluded.body ELSE delivery_log.body END \
             WHERE delivery_log.state = 'open'",
            params![mid, name, body, format!("message-status says dropped; {why}"), stamp()],
        )?;
        Ok(())
    })
}

/// Closes an open entry without acting on it.
pub fn dismiss(ib: &Inbox, id: i64) -> Result<Entry> {
    ib.immediate(|ib| {
        let mut e = open_entry(ib, id)?;
        e.state = "dismissed".into();
        e.resolution = "dismissed".into();
        e.closed_at = stamp();
        ib.exec(
            "UPDATE delivery_log SET state='dismissed',resolution='dismissed',closed_at=?1,last_seen=?1 WHERE id=?2",
            params![e.closed_at, id],
        )?;
        Ok(e)
    })
}

fn to_the_chief(id: &str) -> (String, String, String) {
    (id.into(), am::CHIEF_NAME.into(), am::CHIEF_NAME.into())
}

/// [`pick_target`] for an entry kept for chief; None while it has to go on
/// waiting. Several chiefs become what it waits on.
fn chief_for_kept(ib: &Inbox, e: &Entry) -> Result<Option<(String, String, String)>> {
    let chief = am::live_named(&ib.am.sessions(), am::CHIEF_NAME);
    if let [id] = &chief[..] {
        return Ok(Some(to_the_chief(id)));
    }
    if chief.len() > 1
        && let Some((since, was)) = e.for_chief()
    {
        let why = format!("{} {TOO_MANY_CHIEFS}", chief.len());
        if was != why {
            let left = format!("{}{FOR_CHIEF}{since} {why}", bare(&e.resolution));
            mark(ib, e, &e.resolution, &left, &e.reason)?;
        }
    }
    Ok(None)
}

/// The session a resend goes to, with the name sent to and the one reported.
fn pick_target(ib: &Inbox, e: &Entry, to_chief: bool) -> Result<(String, String, String)> {
    let sessions = ib.am.sessions();
    if sessions.is_none() {
        return err(3, "agent-manager could not list sessions");
    }
    Ok(if to_chief {
        let chief = am::live_named(&sessions, am::CHIEF_NAME);
        if chief.len() != 1 {
            return err(
                1,
                format!(
                    "need exactly one live session named chief, found {}",
                    chief.len()
                ),
            );
        }
        to_the_chief(&chief[0])
    } else {
        let target = if !e.recipient_id.is_empty() && am::live(am::find(&sessions, &e.recipient_id))
        {
            e.recipient_id.clone()
        } else {
            let live = am::live_named(&sessions, &e.recipient_name);
            match live.len() {
                1 => live[0].clone(),
                0 => {
                    let closed = State::open()
                        .ok()
                        .and_then(|st| st.sessions().ok())
                        .is_some_and(|st| {
                            is_closed(&e.recipient_id, &e.recipient_name, &st, &sessions)
                        });
                    return err(
                        3,
                        if closed {
                            format!("{} is closed: nothing resent; {FORWARD_WAY}", e.recipient())
                        } else {
                            format!("{} is down: nothing resent", e.recipient())
                        },
                    );
                }
                n => {
                    return err(
                        3,
                        format!(
                            "{n} live sessions are named {}: resend by hand",
                            e.recipient_name
                        ),
                    );
                }
            }
        };
        (target, e.recipient_name.clone(), e.recipient().into())
    })
}

/// Reads the entry's message again. Refuses, and closes the entry, when it was
/// withdrawn or delivered since the last scan; refuses a resend while it is
/// still queued, since the copy would arrive twice.
fn refuse_unsendable(ib: &Inbox, e: &Entry, to_chief: bool) -> Result<()> {
    let Ok(mid) = e.source_id.parse::<i64>() else {
        return Ok(());
    };
    if !["am_inbox", "status_poll"].contains(&e.source.as_str()) {
        return Ok(());
    }
    let read = State::open().and_then(|st| {
        let rows = st.rows(Some(mid)).map_err(|x| x.to_string())?;
        let sessions = st.sessions().map_err(|x| x.to_string())?;
        Ok((rows, sessions))
    });
    // Pruned after a day, or no state.db: only an entry last seen queued could
    // still arrive twice.
    let may_be_queued = e.state == "open" && e.kind == "held";
    let way_out = format!(
        "look at {}'s screen and send the text yourself if it is missing; x dismisses the entry",
        e.recipient()
    );
    let (mut rows, sessions) = match read {
        Ok(read) => read,
        // A closed entry is not resent either way, and says why itself.
        Err(_) if e.state != "open" => return Ok(()),
        Err(_) if !may_be_queued && !state_path().exists() => return Ok(()),
        Err(why) => {
            return err(
                3,
                format!(
                    "could not check where message {mid} stands: {why}; nothing sent; {way_out}"
                ),
            );
        }
    };
    let Some(m) = rows.pop() else {
        if !may_be_queued {
            return Ok(());
        }
        return err(
            3,
            format!(
                "message {mid} can no longer be checked (nanduti has dropped it from its log): \
                 nothing sent; {way_out}"
            ),
        );
    };
    let mark = mark_now(ib, e)?;
    let Some(w) = m.withdrawn.filter(|w| !ours(&mark, *w)) else {
        if m.withdrawn.is_some() {
            return Ok(());
        }
        // A dropped message is never typed in again; a closed entry says so itself.
        if m.dropped || e.state != "open" {
            return Ok(());
        }
        let to = e.recipient();
        if m.delivered {
            resolve(ib, "delivered_late", &e.source, &e.source_id)?;
            return err(
                1,
                format!("message {mid} was delivered to {to} meanwhile: nothing sent"),
            );
        }
        let Some(s) = sessions.get(&m.session_id) else {
            return Ok(());
        };
        // Nobody reopens a routine session: its message goes on to chief.
        if s.archived && routine(s) {
            return Ok(());
        }
        // The copy leaves only once the original is taken back.
        if to_chief {
            return Ok(());
        }
        // A closed recipient never takes it: a live namesake may.
        if s.archived
            && e.kind == "lost"
            && am::live_named(&ib.am.sessions(), &e.recipient_name).len() == 1
        {
            return Ok(());
        }
        let why = match holds(s, is_running(&ib.am.sessions(), &m.session_id)) {
            Holds::Closed if s.archived => {
                format!(", which is closed: a resend cannot reach it; nothing sent; {FORWARD_WAY}")
            }
            Holds::Closed => format!(
                ", which is closed: it does not arrive until you open {to} again; nothing sent"
            ),
            Holds::Dialog => ", which needs an answer on its screen first; nothing sent".into(),
            Holds::Errored => {
                ", which stopped on an error; look at its screen; nothing sent".into()
            }
            Holds::Busy => format!(": it arrives when {to} is free; nothing sent"),
            Holds::Rest => ", which is at rest: it arrives by itself in a moment, or something on \
                            its screen (a typed draft) holds it; look at its screen; nothing sent"
                .into(),
        };
        return err(
            1,
            format!("message {mid} is still queued for {to}{why}; {TAKE_BACK_WAY}"),
        );
    };
    close_withdrawn(ib, w, &e.source, &e.source_id)?;
    let (words, t) = withdrawal(w);
    let mut why = format!("{words}{}", e.sender);
    if let Some(t) = t {
        why += &format!(" at {}", clock(t, now()));
    }
    if matches!(w, Withdrawn::Returned(_)) {
        why += ", never typed in";
    }
    err(1, why)
}

const ORCHESTRATOR: &str = "orchestrator";
const FORWARD_WAY: &str = "forward it from the panel (f) or dismiss it (x)";
const TAKE_BACK_WAY: &str = "R in the panel takes it back and sends it to chief";
/// Marks in an open entry's `resolution`: who is sending it, and how the last
/// automatic try ended.
const SENDING: &str = "sending ";
const FAILED: &str = "failed ";
const WAITING: &str = "waiting";
const STUCK: &str = "stuck";
/// Its message was taken back and the copy did not leave.
const TAKEN: &str = "taken ";
/// The take-back failed in a way that says nothing of its outcome.
const TAKING: &str = "taking ";
const NOT_SENT: &str = "its copy was not sent";
/// After any of the marks above, or alone: the message waits for chief since a
/// stamp, on what the words after it say.
const FOR_CHIEF: &str = " for chief ";
/// SQL for an entry without that.
pub(crate) const NOT_KEPT: &str = "instr(resolution, ' for chief ') = 0";
/// A message chief did not get for a reason that stays: keeps the scans off its
/// `reason`, which says so after [`NOT_TO_CHIEF`].
const REFUSED: &str = "refused";
pub const NOT_TO_CHIEF: &str = "it did not go to chief: ";
/// What a message kept for a stopped chief waits on, in its own line.
pub const WHEN_BACK: &str = "sent when chief is back";
/// Ends the words of a send that was kept because chief has stopped.
pub const CHIEF_STOPPED: &str = "chief has stopped";
/// After their number, what a kept message waits on.
pub const TOO_MANY_CHIEFS: &str = "sessions are named chief: close all but one";
const MAX_TRIES: u32 = 3;
/// A claim older than this was cut off: its send takes 30 s at most per call.
const CLAIM_SECS: i64 = 300;
/// agent-manager keeps a queued message about this long, so past it a copy
/// that left can no longer be found.
const TRACE_HOURS: i64 = 6;
const AUTO_FIRST: &str = "forwarded, recipient closed";
const AUTO_SECOND: &str = "forwarded again, recipient closed";
const TOO_OLD: &str = "closed: recipient gone, over a day old, not forwarded";

/// Whether the recipient is archived or deleted and no single live session has
/// its name. A session that is only stopped is not closed.
fn is_closed(id: &str, name: &str, state: &HashMap<String, Session>, live: &am::Sessions) -> bool {
    if live.is_none() || (id.is_empty() && name.is_empty()) {
        return false;
    }
    let shut = if id.is_empty() {
        !state.values().any(|s| s.name == name && !s.archived)
    } else {
        !am::live(am::find(live, id)) && state.get(id).is_none_or(|s| s.archived)
    };
    shut && am::live_named(live, name).len() != 1
}

/// The first of the recipient's starter, the orchestrator and chief that is
/// live and neither sent nor was meant for the message: (id, name).
fn receiver(
    state: &HashMap<String, Session>,
    live: &am::Sessions,
    recipient: &str,
    sender: (&str, &str),
    chief_only: bool,
) -> Option<(String, String)> {
    let one = |name: &str| match am::live_named(live, name).as_slice() {
        [id] => id.clone(),
        _ => String::new(),
    };
    let starter = state
        .get(recipient)
        .map_or_else(String::new, |s| s.spawned_by.clone());
    let chain = if chief_only {
        vec![one(am::CHIEF_NAME)]
    } else {
        vec![starter, one(ORCHESTRATOR), one(am::CHIEF_NAME)]
    };
    chain.into_iter().find_map(|id| {
        if id.is_empty() || id == sender.0 || id == recipient {
            return None;
        }
        let s = am::find(live, &id).filter(|s| am::live(Some(s)))?;
        let name = s
            .get("name")
            .and_then(|n| n.as_str())
            .filter(|n| !n.is_empty())
            .map_or_else(|| id.clone(), str::to_owned);
        (sender.1.is_empty() || name != sender.1).then_some((id, name))
    })
}

/// How many automatic forwards made `m`, and the sender's name then. The id
/// alone is not enough: a recreated state.db numbers from 1 again.
fn hops(ib: &Inbox, m: &Message) -> Result<(u8, String)> {
    let copy = ["(forwarded automatically", "(forwarded again"];
    if !copy.iter().any(|head| m.body.starts_with(head)) {
        return Ok((0, String::new()));
    }
    let tail = format!(" as message {}", m.id);
    let found = entries(ib, "state='resolved' AND resolution LIKE 'forwarded%'", [])?
        .into_iter()
        .find(|e| e.resolution.ends_with(&tail));
    Ok(match found {
        Some(e) if e.resolution.starts_with(AUTO_SECOND) => (2, e.sender),
        Some(e) if e.resolution.starts_with(AUTO_FIRST) => (1, e.sender),
        _ => (0, String::new()),
    })
}

/// What of the user's a message carries, None when an agent wrote it. Told by
/// the sender's session and zen-inbox's own message ids; in doubt the user's.
fn users_words(
    ib: &Inbox,
    m: &Message,
    state: &HashMap<String, Session>,
) -> Result<Option<&'static str>> {
    let id = m.id.to_string();
    for (table, word) in [
        ("decisions", "answer"),
        ("notes", "reply"),
        ("chats", "message"),
    ] {
        let sql = format!("SELECT COUNT(*) FROM {table} WHERE message_id = ?1");
        if ib.conn.query_row(&sql, [&id], |r| r.get::<_, i64>(0))? > 0 {
            return Ok(Some(word));
        }
    }
    // zen-inbox run by an agent sends the user's answers under the agent's id.
    for (head, word) in [
        ("[zen-inbox] Answers", "answer"),
        ("[zen-inbox] Reply", "reply"),
        ("[zen-inbox] ", "message"),
        ("(resent from the cockpit", "message"),
        ("(forwarded from the cockpit", "message"),
    ] {
        if m.body.starts_with(head) {
            return Ok(Some(word));
        }
    }
    // A return notice quotes what came back, which may be the user's.
    let quoted = [
        "[zen-inbox] ",
        "(resent from the cockpit",
        "(forwarded from the cockpit",
    ];
    if m.notice && quoted.iter().any(|q| m.body.contains(q)) {
        return Ok(Some("message"));
    }
    let agent = state
        .get(&m.sender_id)
        .is_some_and(|s| s.tool != "terminal");
    Ok((!agent).then_some("message"))
}

/// Whether a routine session's lost message takes its fallback to chief: an
/// agent's own, not from chief and not already a copy.
fn falls_back(ib: &Inbox, m: &Message, state: &HashMap<String, Session>) -> Result<bool> {
    let chiefs = state
        .get(&m.sender_id)
        .is_some_and(|s| s.name == am::CHIEF_NAME);
    Ok(!chiefs && hops(ib, m)?.0 == 0 && users_words(ib, m, state)?.is_none())
}

/// Closes an entry whose message was withdrawn or delivered since `rows` were
/// read, and says which. `claimed` is the mark this process claimed it over.
fn settled(ib: &Inbox, e: &Entry, claimed: Option<&str>) -> Result<Option<String>> {
    let Ok(mid) = e.source_id.parse::<i64>() else {
        return Ok(None);
    };
    if !["am_inbox", "status_poll"].contains(&e.source.as_str()) {
        return Ok(None);
    }
    let row = State::open()
        .ok()
        .and_then(|st| st.rows(Some(mid)).ok()?.pop());
    let Some(m) = row else {
        return Ok(None);
    };
    if let Some(w) = m.withdrawn {
        let mark = match claimed {
            Some(mark) => mark.to_owned(),
            None => mark_now(ib, e)?,
        };
        if ours(&mark, w) {
            return Ok(None);
        }
        close_withdrawn(ib, w, &e.source, &e.source_id)?;
        return Ok(Some(format!("{}{}", withdrawal(w).0, e.sender)));
    }
    if m.delivered && !m.dropped {
        resolve(ib, "delivered_late", &e.source, &e.source_id)?;
        return Ok(Some(format!("message {mid} was delivered meanwhile")));
    }
    Ok(None)
}

/// Writes `mark` and `reason` on an open entry still marked `was`; false when
/// another process got there first.
fn mark(ib: &Inbox, e: &Entry, was: &str, mark: &str, reason: &str) -> Result<bool> {
    ib.immediate(|ib| {
        Ok(ib.exec(
            "UPDATE delivery_log SET resolution=?1, reason=?2 WHERE id=?3 AND state='open' AND resolution=?4",
            params![mark, reason, e.id, was],
        )? == 1)
    })
}

fn close(ib: &Inbox, id: i64, resolution: &str) -> Result<()> {
    ib.immediate(|ib| {
        ib.exec(
            "UPDATE delivery_log SET state='resolved', resolution=?1, closed_at=?2, last_seen=?2 WHERE state='open' AND id=?3",
            params![resolution, stamp(), id],
        )?;
        Ok(())
    })
}

/// The part of a mark that keeps its message for chief; "" without one.
fn chief_tail(mark: &str) -> &str {
    mark.find(FOR_CHIEF).map_or("", |i| &mark[i..])
}

/// A mark without its [`chief_tail`].
fn bare(mark: &str) -> &str {
    &mark[..mark.len() - chief_tail(mark).len()]
}

/// A claim's time and the tries before it.
fn claim_of(resolution: &str) -> Option<(DateTime<Utc>, u32)> {
    let (at, tries) = bare(resolution).strip_prefix(SENDING)?.split_once(' ')?;
    Some((parse_stamp(at)?, tries.parse().ok()?))
}

/// How many automatic tries an entry's mark counts.
fn tries_of(resolution: &str) -> u32 {
    [FAILED, TAKEN, TAKING]
        .iter()
        .find_map(|m| {
            let left = bare(resolution).strip_prefix(m)?;
            left.split(' ').next()?.parse().ok()
        })
        .unwrap_or(0)
}

/// The kind an entry had before its original was taken back, which made it
/// lost; "" when that was lost too.
fn kind_before(resolution: &str) -> &str {
    [TAKEN, TAKING]
        .iter()
        .find_map(|m| bare(resolution).strip_prefix(m)?.split_once(' '))
        .map_or("", |(_, kind)| kind)
}

/// The mark of a take-back whose copy did not leave: `word`, the tries and
/// [`kind_before`].
fn back_mark(word: &str, e: &Entry) -> String {
    let kind = match e.kind.as_str() {
        "lost" => kind_before(&e.resolution),
        kind => kind,
    };
    let mark = format!("{word}{} {kind}", tries_of(&e.resolution));
    mark.trim_end().to_owned()
}

/// What stands between an entry and its copy.
enum Original {
    /// Nothing can type it in any more.
    Gone,
    TakenBack,
    /// It arrived, or was withdrawn by another: the entry is closed.
    Settled(String),
    Kept(Kept),
}

/// Takes a still queued message back, for an entry this process has claimed:
/// the copy may leave only on `Gone` or `TakenBack`.
fn take_back(ib: &Inbox, e: &Entry) -> Result<Original> {
    let Ok(mid) = e.source_id.parse::<i64>() else {
        return Ok(Original::Gone);
    };
    if !["am_inbox", "status_poll"].contains(&e.source.as_str()) || !state_path().exists() {
        return Ok(Original::Gone);
    }
    let read = || {
        State::open().and_then(|st| {
            let row = st.rows(Some(mid)).map_err(|x| x.to_string())?.pop();
            Ok((row, st.sessions().map_err(|x| x.to_string())?))
        })
    };
    if let Some(why) = settled(ib, e, Some(&e.resolution))? {
        return Ok(Original::Settled(why));
    }
    let (m, sessions) = match read() {
        Ok((Some(m), sessions)) => (m, sessions),
        Ok((None, _)) => return Ok(Original::Gone),
        Err(why) => return Ok(Original::Kept(Kept::Other(why))),
    };
    if m.withdrawn.is_some() {
        return Ok(Original::TakenBack);
    }
    if m.dropped || !sessions.contains_key(&m.session_id) {
        return Ok(Original::Gone);
    }
    // A recreated state.db numbers from 1 again.
    if m.body != e.body {
        return Ok(if e.kind == "held" {
            Original::Kept(Kept::Other("that number is another message now".into()))
        } else {
            Original::Gone
        });
    }
    let Err(kept) = ib.am.take_back(mid) else {
        return Ok(Original::TakenBack);
    };
    // The call can fail after it worked.
    let unclear = match &kept {
        Kept::TimedOut => true,
        Kept::Other(why) => !why.contains("already cancelled"),
        _ => false,
    };
    if let Ok((Some(m), _)) = read()
        && (matches!(m.withdrawn, Some(Withdrawn::TakenBack(_)))
            || unclear && matches!(m.withdrawn, Some(Withdrawn::Cancelled(_))))
    {
        return Ok(Original::TakenBack);
    }
    Ok(match settled(ib, e, Some(&e.resolution))? {
        Some(why) => Original::Settled(why),
        // An older nanduti refuses the desk cockpit as it does any session.
        None if kept == Kept::Inside && State::open().is_ok_and(|st| !st.takes_back()) => {
            Original::Kept(Kept::TooOld)
        }
        None => Original::Kept(kept),
    })
}

fn kept_text(k: &Kept, e: &Entry) -> String {
    let (mid, to) = (&e.source_id, e.recipient());
    match k {
        Kept::TooOld => format!(
            "the running nanduti is too old to take message {mid} back from {to}; restart its daemon first"
        ),
        Kept::Inside => format!(
            "this runs inside a nanduti session, which can take back only its own messages, not message {mid} to {to}"
        ),
        Kept::Typing => format!("nanduti already started typing message {mid} into {to}"),
        Kept::TimedOut => {
            format!("nanduti did not say whether message {mid} was taken back from {to}")
        }
        Kept::Other(why) => format!("could not take message {mid} back from {to}: {why}"),
    }
}

/// Why a message sent to chief may also reach its first recipient.
fn twice_text(k: &Kept, e: &Entry) -> String {
    let (mid, to) = (&e.source_id, e.recipient());
    match k {
        Kept::Typing => format!("message {mid} was already being typed into {to}"),
        _ => format!("message {mid} could not be taken back from {to}"),
    }
}

/// The original's state behind a send that may go ahead.
#[derive(Clone, Copy, PartialEq)]
enum Freed {
    Taken,
    /// The take-back may still land: this entry then holds the only text.
    Unsure,
    /// Gone, or left queued.
    No,
}

/// A lost message is sent on even when its original stays queued: a copy too
/// many is the smaller fault. None while nanduti types the original in.
fn send_anyway(k: &Kept) -> Option<Freed> {
    match k {
        Kept::Typing => None,
        Kept::TimedOut | Kept::Other(_) => Some(Freed::Unsure),
        Kept::TooOld | Kept::Inside => Some(Freed::No),
    }
}

/// Takes the original back before a send that holds `claim`. With `must` the
/// send needs it gone. An error means nothing may be sent.
fn free_original(ib: &Inbox, e: &Entry, claim: &str, must: bool) -> Result<Freed> {
    match try_free(ib, e, claim)? {
        Ok(freed) => Ok(freed),
        Err(kept) => {
            let anyway = send_anyway(&kept);
            if let Some(freed) = anyway.filter(|_| !must) {
                return Ok(freed);
            }
            let left = if anyway == Some(Freed::Unsure) {
                let tail = chief_tail(&e.resolution);
                format!("{}{tail}", back_mark(TAKING, e))
            } else {
                e.resolution.clone()
            };
            mark(ib, e, claim, &left, &e.reason)?;
            err(3, format!("{}: nothing sent", kept_text(&kept, e)))
        }
    }
}

/// One take-back for a send that holds `claim`: what it freed, or why the
/// original stays. An error means nothing may be sent.
fn try_free(ib: &Inbox, e: &Entry, claim: &str) -> Result<std::result::Result<Freed, Kept>> {
    Ok(match take_back(ib, e) {
        Ok(Original::Gone) => Ok(Freed::No),
        Ok(Original::TakenBack) => Ok(Freed::Taken),
        Ok(Original::Settled(why)) => return err(1, format!("{why}: nothing sent")),
        Ok(Original::Kept(k)) => Err(k),
        Err(x) => {
            mark(ib, e, claim, &e.resolution, &e.reason)?;
            return Err(x);
        }
    })
}

/// The entry's reason without what the last automatic try added.
fn scan_reason(e: &Entry) -> &str {
    let base = e.reason.split("; forwarding ").next().unwrap_or_default();
    base.trim_end_matches(NOBODY)
}

/// The entry's reason without why chief did not get it.
fn first_reason(e: &Entry) -> &str {
    let base = e.reason.split(NOT_TO_CHIEF).next().unwrap_or_default();
    base.trim_end_matches("; ")
}

/// Gives up `claim` after a send that failed, leaving `tail` as what the
/// message waits on. A message taken back stays open as lost: this entry then
/// holds its only copy.
fn unsent(ib: &Inbox, e: &Entry, claim: &str, freed: Freed, tail: &str) -> Result<()> {
    let left = match freed {
        Freed::Taken => None,
        Freed::Unsure => Some(format!("{}{tail}", back_mark(TAKING, e))),
        Freed::No => Some(format!("{}{tail}", bare(&e.resolution))),
    };
    if let Some(left) = left {
        mark(ib, e, claim, &left, &e.reason)?;
        return Ok(());
    }
    let reason = if first_reason(e).ends_with(NOT_SENT) {
        first_reason(e).to_owned()
    } else if e.kind == "held" {
        format!("taken back from {}; {NOT_SENT}", e.recipient())
    } else {
        format!("{}; taken back, {NOT_SENT}", scan_reason(e))
    };
    let left = format!("{}{tail}", back_mark(TAKEN, e));
    ib.immediate(|ib| {
        ib.exec(
            "UPDATE delivery_log SET kind='lost', resolution=?1, reason=?2 WHERE id=?3 AND state='open' AND resolution=?4",
            params![left, reason, e.id, claim],
        )?;
        Ok(())
    })
}

/// Claims an entry for one send; None when another process holds it.
fn claim(ib: &Inbox, e: &Entry, tries: u32) -> Result<Option<String>> {
    if being_sent(e) {
        return Ok(None);
    }
    let claim = format!("{SENDING}{} {tries}{}", stamp(), chief_tail(&e.resolution));
    Ok(mark(ib, e, &e.resolution, &claim, &e.reason)?.then_some(claim))
}

fn being_sent(e: &Entry) -> bool {
    claim_of(&e.resolution).is_some_and(|(at, _)| now() - at < Duration::seconds(CLAIM_SECS))
}

/// Takes `e` for a pass; None when another message to chief is being sent.
fn claim_kept(ib: &Inbox, e: &Entry) -> Result<Option<String>> {
    if let Some(why) = already_sent(ib, e)? {
        return err(1, format!("{why}: nothing sent"));
    }
    let claim = format!("{SENDING}{} 0{}", stamp(), chief_tail(&e.resolution));
    let got = ib.immediate(|ib| {
        Ok(ib.chief_turn()? == Turn::Entry(e.id)
            && ib.exec(
                "UPDATE delivery_log SET resolution=?1 WHERE id=?2 AND state='open' AND resolution=?3",
                params![claim, e.id, e.resolution],
            )? == 1)
    })?;
    Ok(got.then_some(claim))
}

/// What the next send to chief takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Turn {
    Nothing,
    /// Another process is sending one.
    Busy,
    Chat,
    Entry(i64),
}

/// The open entries kept for a chief that has stopped, oldest first.
pub(crate) fn for_chief(ib: &Inbox) -> Result<Vec<Entry>> {
    let mut es = entries(
        ib,
        &format!("state='open' AND resolution LIKE '%{FOR_CHIEF}%' ORDER BY id"),
        [],
    )?;
    es.sort_by(|a, b| a.for_chief().map(|w| w.0).cmp(&b.for_chief().map(|w| w.0)));
    Ok(es)
}

impl Inbox {
    /// Which of the chats and the kept entries goes to chief next, by when the
    /// user sent it.
    pub(crate) fn chief_turn(&self) -> Result<Turn> {
        let sending = "deleted_at = '' AND status = 'sending' AND claimed_at >= ?1";
        let kept = for_chief(self)?;
        if kept.iter().any(being_sent) || !self.chats_any(sending, [stale_cutoff()])?.is_empty() {
            return Ok(Turn::Busy);
        }
        let chats = self.chats_any(
            &format!("deleted_at = '' AND ({CHAT_CLAIMABLE})"),
            [stale_cutoff()],
        )?;
        let since = |e: &Entry| e.for_chief().map(|(at, _)| at.to_owned());
        Ok(match (chats.first(), kept.first()) {
            (None, None) => Turn::Nothing,
            (Some(c), Some(e)) if since(e).is_some_and(|at| at <= c.sent_at) => Turn::Entry(e.id),
            (None, Some(e)) => Turn::Entry(e.id),
            (Some(_), _) => Turn::Chat,
        })
    }
}

/// One try at a kept entry: whether it left, whether it stopped waiting without
/// that, and the words. A refusal that does not pass by itself ends the wait:
/// what is behind it would never leave.
pub(crate) fn send_kept(ib: &Inbox, id: i64) -> Result<(bool, bool, String)> {
    let done = send_again(ib, id, Way::Kept, true);
    let e = entry(ib, id)?;
    match done {
        Ok((_, text)) => Ok((!e.is_open(), false, text)),
        Err(x) if !e.is_open() => Ok((false, false, x.msg)),
        // Another panel took it meanwhile.
        Err(x) if being_sent(&e) => Ok((false, false, x.msg)),
        Err(x) => {
            if e.for_chief().is_some() {
                let left = match bare(&e.resolution) {
                    "" => REFUSED,
                    left => left,
                };
                // Of a queued one the scan's words would go out of date.
                let base = match first_reason(&e) {
                    base if base.is_empty() || e.kind == "held" => String::new(),
                    base => format!("{base}; "),
                };
                let reason = format!("{base}{NOT_TO_CHIEF}{}", x.msg);
                mark(ib, &e, &e.resolution, left, &reason)?;
            }
            Ok((
                false,
                true,
                format!("a message kept for chief did not go: {}", x.msg),
            ))
        }
    }
}

/// The copy of message `source_id` that an earlier, unfinished send left in
/// agent-manager's queue: (message id, recipient id). Only its first header
/// counts: a copy of a copy quotes the older one.
fn copy_of<'a>(rows: &'a [Message], source_id: &str) -> Option<&'a Message> {
    let original: i64 = source_id.parse().ok()?;
    rows.iter().filter(|m| m.id > original).find(|m| {
        let Some((head, rest)) = m.body.split_once("message ") else {
            return false;
        };
        let Some(after) = rest.strip_prefix(source_id) else {
            return false;
        };
        (head.starts_with("(forwarded ") && after.starts_with(':'))
            || (head.starts_with("(resent ")
                && (after.starts_with(" of ") || after.starts_with(", meant for ")))
    })
}

/// Closes an entry whose copy is already queued, and says so: a send that
/// timed out or was cut off may have left. A claim cut off long ago cannot be
/// checked, so it is never sent again by itself.
fn already_sent(ib: &Inbox, e: &Entry) -> Result<Option<String>> {
    // Other sources' ids are not message numbers.
    if !["am_inbox", "status_poll"].contains(&e.source.as_str()) {
        return Ok(None);
    }
    let cut = claim_of(&e.resolution);
    let marked = cut.is_some()
        || [FAILED, TAKEN, TAKING]
            .iter()
            .any(|m| e.resolution.starts_with(m));
    let read = State::open().and_then(|st| {
        let rows = st.rows(None).map_err(|x| x.to_string())?;
        Ok((rows, st.sessions().map_err(|x| x.to_string())?))
    });
    let Ok((rows, sessions)) = read else {
        return Ok(marked.then(|| "could not check whether it already left".into()));
    };
    if let Some(copy) = copy_of(&rows, &e.source_id) {
        let to = sessions
            .get(&copy.session_id)
            .map_or(copy.session_id.as_str(), |s| s.name.as_str());
        let head = if copy.body.starts_with("(forwarded automatically") {
            AUTO_FIRST
        } else if copy.body.starts_with("(forwarded again") {
            AUTO_SECOND
        } else {
            "forwarded, already sent"
        };
        let mid = copy.id;
        close(ib, e.id, &format!("{head}: to {to} as message {mid}"))?;
        return Ok(Some(format!(
            "entry {} already left as message {mid}",
            e.id
        )));
    }
    if cut.is_some_and(|(at, _)| now() - at > Duration::hours(TRACE_HOURS)) {
        let reason = format!("{}; a send was cut off and may have left", e.reason);
        mark(ib, e, &e.resolution, STUCK, &reason)?;
        return Ok(Some("a send was cut off and may have left".into()));
    }
    Ok(None)
}

/// A manual send's claim: an error when another one is running.
fn claim_by_hand(ib: &Inbox, e: &Entry) -> Result<String> {
    if let Some(why) = already_sent(ib, e)? {
        return err(1, format!("{why}: nothing sent"));
    }
    match claim(ib, e, 0)? {
        Some(c) => Ok(c),
        None => err(
            1,
            format!("delivery entry {} is being sent right now", e.id),
        ),
    }
}

/// The forwarded text: who wrote it, for whom and when.
fn forwarded(e: &Entry, how: &str, from: &str) -> String {
    let meant = if e.recipient_name.is_empty() || e.recipient_id.is_empty() {
        e.recipient().to_owned()
    } else {
        format!("{} ({})", e.recipient_name, e.recipient_id)
    };
    let at = parse_stamp(e.when()).map_or_else(|| "?".into(), |t| clock(t, now()));
    let from = if from.is_empty() {
        String::new()
    } else {
        format!(" from {from},")
    };
    // Other sources' ids are not message numbers.
    let what = if ["am_inbox", "status_poll"].contains(&e.source.as_str()) {
        format!("message {}", e.source_id)
    } else {
        format!("entry {}", e.id)
    };
    format!(
        "({how}: {what}:{from} meant for {meant}, sent at {at}) {}",
        e.body
    )
}

/// Sends agents' messages lost to a closed recipient on to whoever can still
/// use them. The user's words stay for the user.
fn forward_lost(ib: &Inbox, rows: &[Message], state: &HashMap<String, Session>) -> Result<()> {
    let lost = entries(
        ib,
        "state='open' AND kind='lost' AND source='am_inbox' ORDER BY id",
        [],
    )?;
    let mut live: Option<am::Sessions> = None;
    for e in lost {
        let Some(m) = rows.iter().find(|m| m.id.to_string() == e.source_id) else {
            continue;
        };
        let s = state.get(&m.session_id);
        if e.body.is_empty()
            || match m.withdrawn {
                // nanduti stamps a withdrawn message delivered too.
                Some(w) => !ours(&e.resolution, w),
                None => m.delivered && !m.dropped,
            }
            || s.is_some_and(|s| {
                !s.archived || routine(s) && falls_back(ib, m, state).unwrap_or(true)
            })
            || e.resolution == STUCK
            || e.for_chief().is_some()
        {
            continue;
        }
        let (hop, first_sender) = hops(ib, m)?;
        // A copy is an agent's message whoever's process sent it.
        if hop >= 2 || (hop == 0 && users_words(ib, m, state)?.is_some()) {
            continue;
        }
        let live = live.get_or_insert_with(|| ib.am.sessions());
        if !is_closed(&e.recipient_id, &e.recipient_name, state, live) {
            continue;
        }
        let tries = match claim_of(&e.resolution) {
            Some((at, _)) if now() - at < Duration::seconds(CLAIM_SECS) => continue,
            Some((_, n)) => n + 1,
            None => tries_of(&e.resolution),
        };
        if tries >= MAX_TRIES {
            continue;
        }
        if ["", REFUSED].contains(&e.resolution.as_str())
            && parse_stamp(&e.first_seen).is_some_and(|t| now() - t > Duration::hours(24))
        {
            close(ib, e.id, TOO_OLD)?;
            continue;
        }
        let sender = if hop == 0 {
            (m.sender_id.as_str(), m.sender_name.as_str())
        } else {
            ("", first_sender.as_str())
        };
        let base = scan_reason(&e);
        let Some((target, name)) = receiver(state, live, &m.session_id, sender, hop == 1) else {
            if e.resolution.is_empty() {
                mark(ib, &e, "", WAITING, &format!("{base}{NOBODY}"))?;
            }
            continue;
        };
        if !ib.send_hold(&target)?.is_empty()
            || settled(ib, &e, None)?.is_some()
            || already_sent(ib, &e)?.is_some()
        {
            continue;
        }
        let Some(claim) = claim(ib, &e, tries)? else {
            continue;
        };
        let freed = match take_back(ib, &e)? {
            Original::Gone => Freed::No,
            Original::TakenBack => Freed::Taken,
            Original::Settled(_) => continue,
            Original::Kept(k) => match send_anyway(&k) {
                Some(freed) => freed,
                None => {
                    mark(ib, &e, &claim, &e.resolution, &e.reason)?;
                    continue;
                }
            },
        };
        let (how, from, head) = if hop == 0 {
            (
                "forwarded automatically, recipient closed",
                format!("{} ({})", e.sender, m.sender_id),
                AUTO_FIRST,
            )
        } else {
            (
                "forwarded again, recipient closed",
                String::new(),
                AUTO_SECOND,
            )
        };
        let text = forwarded(&e, how, &from);
        let (ok, mid, error) = send_paced(ib, &target, &text)?;
        if ok {
            let as_message = if mid.is_empty() {
                String::new()
            } else {
                format!(" as message {mid}")
            };
            close(ib, e.id, &format!("{head}: to {name}{as_message}"))?;
        } else {
            let gave_up = if tries + 1 >= MAX_TRIES {
                format!(" (gave up after {MAX_TRIES} tries)")
            } else {
                String::new()
            };
            let left = match freed {
                Freed::Taken => TAKEN,
                Freed::Unsure => TAKING,
                Freed::No => FAILED,
            };
            mark(
                ib,
                &e,
                &claim,
                &format!("{left}{}", tries + 1),
                &format!("{base}; forwarding to {name} failed: {error}{gave_up}"),
            )?;
        }
    }
    Ok(())
}
/// One send counted against the target's pace. Not `Inbox::attempt`: a refusal
/// stays on the entry itself, with no line of its own.
fn send_paced(ib: &Inbox, target: &str, text: &str) -> Result<(bool, String, String)> {
    ib.immediate(|ib| {
        ib.exec(
            "INSERT INTO send_log (target, at) VALUES (?1, ?2)",
            params![target, stamp()],
        )?;
        Ok(())
    })?;
    Ok(ib.am.send(target, text))
}

const NOBODY: &str = "; nobody live to forward it to";

/// An open entry whose recipient is closed, as the panel tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shut {
    /// "answer", "reply" or "message" of the user's; "" for an agent's.
    pub words: &'static str,
    /// Who Forward sends it to: (id, name).
    pub to: Option<(String, String)>,
}

/// The open entries a resend cannot reach, by entry id.
pub fn shut(ib: &Inbox, open: &[Entry]) -> Result<HashMap<i64, Shut>> {
    let mut out = HashMap::new();
    let can = |e: &&Entry| {
        e.is_open()
            && e.for_chief().is_none()
            && !e.body.is_empty()
            && ["lost", "unverified", "refused"].contains(&e.kind.as_str())
            && !(e.recipient_id.is_empty() && e.recipient_name.is_empty())
    };
    if !open.iter().any(|e| can(&e)) {
        return Ok(out);
    }
    let Ok(st) = State::open() else {
        return Ok(out);
    };
    let (Ok(state), Ok(rows)) = (st.sessions(), st.rows(None)) else {
        return Ok(out);
    };
    // Only a recipient state.db no longer holds as open is worth asking about.
    let gone = |e: &&Entry| {
        can(e)
            && if e.recipient_id.is_empty() {
                !state
                    .values()
                    .any(|s| s.name == e.recipient_name && !s.archived)
            } else {
                state.get(&e.recipient_id).is_none_or(|s| s.archived)
            }
    };
    if !open.iter().any(|e| gone(&e)) {
        return Ok(out);
    }
    let live = ib.am.sessions();
    for e in open.iter().filter(gone) {
        if is_closed(&e.recipient_id, &e.recipient_name, &state, &live) {
            let (words, sender) = whose(ib, e, &rows, &state)?;
            let to = receiver(
                &state,
                &live,
                &e.recipient_id,
                (&sender.0, &sender.1),
                false,
            );
            out.insert(e.id, Shut { words, to });
        }
    }
    Ok(out)
}

/// The user's words in an entry ("" for an agent's) and its sender.
fn whose(
    ib: &Inbox,
    e: &Entry,
    rows: &[Message],
    state: &HashMap<String, Session>,
) -> Result<(&'static str, (String, String))> {
    let row = rows.iter().find(|m| {
        ["am_inbox", "status_poll"].contains(&e.source.as_str()) && m.id.to_string() == e.source_id
    });
    let Some(m) = row else {
        let word = if e.source_id.starts_with("answers:") {
            "answer"
        } else {
            "message"
        };
        return Ok((word, (String::new(), e.sender.clone())));
    };
    let (hop, first_sender) = hops(ib, m)?;
    if hop > 0 {
        return Ok(("", (String::new(), first_sender)));
    }
    let words = users_words(ib, m, state)?.unwrap_or("");
    Ok((words, (m.sender_id.clone(), m.sender_name.clone())))
}

/// Sends an open entry whose recipient is closed to the receiver `shut` named,
/// `expect` being its id, and closes the entry.
pub fn forward(ib: &Inbox, id: i64, expect: &str) -> Result<String> {
    let e = open_entry(ib, id)?;
    let Some(info) = shut(ib, std::slice::from_ref(&e))?.remove(&id) else {
        return err(
            1,
            format!("{} is not closed: nothing forwarded", e.recipient()),
        );
    };
    let Some((target, name)) = info.to.filter(|(t, _)| t == expect) else {
        return err(1, "who would receive it changed: press f again");
    };
    if let Some(why) = settled(ib, &e, None)? {
        return err(1, format!("{why}: nothing sent"));
    }
    let text = forwarded(
        &e,
        "forwarded from the cockpit, recipient closed",
        &e.sender,
    );
    let hold = ib.send_hold(&target)?;
    if !hold.is_empty() {
        return err(3, format!("forward to {name}: {hold}"));
    }
    let claim = claim_by_hand(ib, &e)?;
    let freed = free_original(ib, &e, &claim, false)?;
    let (ok, mid, error) = send_paced(ib, &target, &text)?;
    if !ok {
        unsent(ib, &e, &claim, freed, chief_tail(&e.resolution))?;
        return err(3, format!("forward to {name}: {error}"));
    }
    let as_message = if mid.is_empty() {
        String::new()
    } else {
        format!(" as message {mid}")
    };
    close(
        ib,
        id,
        &format!("forwarded from the cockpit: to {name}{as_message}"),
    )?;
    Ok(format!("forwarded entry {id} to {name}{as_message}"))
}

/// Tells the agent that sent a message what the user did with it; the words
/// for the panel, "" when the message was the user's own.
fn tell_sender(ib: &Inbox, e: &Entry, chief: &str, as_message: &str) -> Result<String> {
    let read = State::open().and_then(|st| {
        let mid = e.source_id.parse().map_err(|_| "not a message id")?;
        let row = st.rows(Some(mid)).map_err(|x| x.to_string())?.pop();
        Ok((row, st.sessions().map_err(|x| x.to_string())?))
    });
    let Ok((Some(m), state)) = read else {
        return Ok(format!("; {} was not told", e.sender));
    };
    if m.sender_id == chief || users_words(ib, &m, &state)?.is_some() {
        return Ok(String::new());
    }
    if !am::live(am::find(&ib.am.sessions(), &m.sender_id)) {
        return Ok(format!("; {} is not running, so it was not told", e.sender));
    }
    let (mid, to) = (&e.source_id, e.recipient());
    let text = format!(
        "[zen-inbox] The user took back your message {mid} to {to} before it was typed in and sent it to chief{as_message}; {to} never saw it."
    );
    let hold = ib.send_hold(&m.sender_id)?;
    let (ok, _, error) = if hold.is_empty() {
        send_paced(ib, &m.sender_id, &text)?
    } else {
        (false, String::new(), hold)
    };
    Ok(if ok {
        format!("; told {}", e.sender)
    } else {
        format!("; could not tell {}: {error}", e.sender)
    })
}

/// Sends an open entry's body again, to its recipient or to chief, and closes
/// it. A message still queued is taken back first, and only for chief.
pub fn resend(ib: &Inbox, id: i64, to_chief: bool) -> Result<(Entry, String)> {
    let way = if to_chief { Way::Chief } else { Way::Back };
    send_again(ib, id, way, true)
}

/// The panel's R: [`resend`] to chief, sent even when a still queued original
/// cannot be taken back; the words then say it may arrive twice. When chief has
/// stopped the entry stays open and a pass sends it once chief is back.
pub fn send_to_chief(ib: &Inbox, id: i64) -> Result<(Entry, String)> {
    send_again(ib, id, Way::ChiefAnyway, true)
}

/// Where a resend goes, and whether a queued original stops it.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Back,
    Chief,
    ChiefAnyway,
    /// [`Way::ChiefAnyway`] again, by the pass, for an entry that waits. It is
    /// returned still open when it has to wait longer.
    Kept,
}

fn send_again(ib: &Inbox, id: i64, way: Way, by_hand: bool) -> Result<(Entry, String)> {
    let to_chief = way != Way::Back;
    // Also first: a closed or unreachable entry still says what became of it.
    refuse_unsendable(ib, &entry(ib, id)?, to_chief)?;
    let mut e = open_entry(ib, id)?;
    if e.body.is_empty() {
        return err(1, format!("delivery entry {id} has no body to resend"));
    }
    let waits = |why: &str| Ok((entry(ib, id)?, format!("waiting for chief: {why}")));
    let (target, name, label) = if way == Way::Kept {
        match chief_for_kept(ib, &e)? {
            Some(chief) => chief,
            None => return waits(entry(ib, id)?.why()),
        }
    } else {
        pick_target(ib, &e, to_chief)?
    };
    if to_chief && e.kind == "held" && target == e.recipient_id {
        return err(
            1,
            format!(
                "message {} already waits for chief: nothing sent",
                e.source_id
            ),
        );
    }
    let at = parse_stamp(e.when()).map_or("?".into(), |t| {
        t.with_timezone(&Local).format("%H:%M").to_string()
    });
    let mut msg = format!(
        "(resent from the cockpit: {}'s message {} of {at}) {}",
        e.sender, e.source_id, e.body
    );
    if to_chief {
        let meant = if !e.recipient_name.is_empty() && !e.recipient_id.is_empty() {
            format!("{} ({})", e.recipient_name, e.recipient_id)
        } else {
            e.recipient().into()
        };
        msg = msg.replacen(" of ", &format!(", meant for {meant}, of "), 1);
    }
    refuse_unsendable(ib, &e, to_chief)?;
    // Known before anything is taken back: these sends would not leave.
    let hold = ib.send_hold(&target)?;
    if !hold.is_empty() {
        if way == Way::Kept {
            return waits(&hold);
        }
        return err(3, format!("resend to {label}: {hold}"));
    }
    let limit = ib.am.send_limit();
    if msg.len() > limit {
        return err(
            3,
            format!("resend to {label}: the copy is too long: over agent-manager's {limit} bytes"),
        );
    }
    // The message stays with a working recipient while chief is known to be stopped.
    let exited = am::exited_text(&name);
    if way == Way::ChiefAnyway {
        if e.for_chief().is_some_and(|(_, why)| why == exited) {
            return err(3, format!("{exited}: this message already waits for it"));
        }
        let waits = |e: &Entry| e.for_chief().is_some_and(|(_, why)| why == exited);
        if ib.waiting_chats()?.iter().any(|c| c.error == exited) || for_chief(ib)?.iter().any(waits)
        {
            return err(3, format!("{exited}: nothing sent"));
        }
    }
    let claim = if way == Way::Kept {
        match claim_kept(ib, &e)? {
            Some(claim) => claim,
            None => return waits("another message to chief is being sent right now"),
        }
    } else {
        claim_by_hand(ib, &e)?
    };
    let mut twice = None;
    let freed = if matches!(way, Way::ChiefAnyway | Way::Kept) {
        try_free(ib, &e, &claim)?.unwrap_or_else(|kept| {
            twice = Some(twice_text(&kept, &e));
            send_anyway(&kept).unwrap_or(Freed::No)
        })
    } else {
        free_original(ib, &e, &claim, e.kind == "held")?
    };
    let taken = freed == Freed::Taken;
    let attempt = ib.attempt(
        &target,
        &Outgoing {
            name: &name,
            body: &msg,
            key: format!("resend:{id}"),
        },
        || ib.am.send(&target, &msg),
    );
    let (ok, mid, error, deferred) = match attempt {
        Ok(a) => a,
        Err(x) => {
            unsent(ib, &e, &claim, freed, chief_tail(&e.resolution))?;
            return Err(x);
        }
    };
    let keeps = match way {
        Way::ChiefAnyway => error == exited,
        Way::Kept => deferred,
        _ => false,
    };
    if !ok && keeps {
        let since = e
            .for_chief()
            .map_or_else(stamp, |(since, _)| since.to_owned());
        unsent(
            ib,
            &e,
            &claim,
            freed,
            &format!("{FOR_CHIEF}{since} {error}"),
        )?;
        let why = if error == exited {
            CHIEF_STOPPED
        } else {
            &error
        };
        let text = if taken {
            format!(
                "took message {} back from {} and kept it for chief: {why}",
                e.source_id,
                e.recipient()
            )
        } else if let Some(twice) = twice {
            format!("{twice}, so it may arrive twice; it is kept for chief: {why}")
        } else {
            format!("the message is kept for chief: {why}")
        };
        return Ok((entry(ib, id)?, text));
    }
    if !ok {
        let tail = if way == Way::Kept {
            ""
        } else {
            chief_tail(&e.resolution)
        };
        unsent(ib, &e, &claim, freed, tail)?;
        let kept = if taken {
            format!(
                "; message {} was taken back from {}, so send it again from here",
                e.source_id,
                e.recipient()
            )
        } else {
            String::new()
        };
        return err(3, format!("resend to {label}: {error}{kept}"));
    }
    let as_message = if mid.is_empty() {
        String::new()
    } else {
        format!(" as message {mid}")
    };
    let mut text = format!("resent entry {id} to {label}{as_message}");
    let mut how = if matches!(way, Way::ChiefAnyway | Way::Kept) {
        format!("{SENT_TO_CHIEF}{as_message}")
    } else {
        "resent".to_owned()
    };
    if taken && to_chief {
        how = format!("{TAKEN_FROM}{}, {SENT_TO_CHIEF}{as_message}", e.recipient());
        text = format!(
            "took message {} back from {} and sent it to chief{as_message}",
            e.source_id,
            e.recipient()
        );
    }
    if let Some(why) = twice {
        text = format!("sent to chief{as_message}; it may arrive twice: {why}");
    }
    let kind = kind_before(&e.resolution).to_owned();
    if !kind.is_empty() {
        e.kind = kind;
        ib.immediate(|ib| {
            ib.exec(
                "UPDATE delivery_log SET kind=?1 WHERE state='open' AND id=?2",
                params![e.kind, id],
            )
        })?;
    }
    close(ib, id, &how)?;
    if taken && to_chief && by_hand {
        // Already sent: a failure here must not read as nothing sent.
        text += &tell_sender(ib, &e, &target, &as_message)
            .unwrap_or_else(|x| format!("; could not tell {}: {}", e.sender, x.msg));
    }
    e.state = "resolved".into();
    e.resolution = how;
    Ok((e, text))
}
pub(crate) fn command(argv: &[String]) -> Out {
    const SUBS: &[(&str, &str)] = &[
        ("scan", "Scan delivery problems"),
        ("list", "List delivery problems"),
        ("check", "Check a message"),
        ("dismiss", "Dismiss an entry"),
        ("resend", "Resend an entry"),
    ];
    const JSON: Flag = b("json", "print as JSON");
    let Some(cmd) = argv.first() else {
        help("zen-inbox delivery", "Delivery log", SUBS, &[]);
        return Err(Fail::Exit(2));
    };
    if ["--help", "-h", "help"].contains(&cmd.as_str()) {
        help("zen-inbox delivery", "Delivery log", SUBS, &[]);
        return Ok(());
    }
    let flags = match cmd.as_str() {
        "list" => vec![JSON, b("all", "include closed entries")],
        "resend" => vec![JSON, b("to-chief", "send to chief")],
        "scan" | "check" | "dismiss" => vec![JSON],
        _ => {
            return Err(Fail::Usage(format!(
                "unknown command \"{cmd}\" for \"zen-inbox delivery\""
            )));
        }
    };
    let arity = if ["scan", "list"].contains(&cmd.as_str()) {
        Arity::None
    } else {
        Arity::Exact(1)
    };
    let Some(p) = parse(
        &format!("delivery {cmd}"),
        "Delivery log",
        &argv[1..],
        &flags,
        arity,
    )?
    else {
        return Ok(());
    };
    let as_json = p.flag("json");
    let id = if ["dismiss", "resend"].contains(&cmd.as_str()) {
        p.args[0]
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| usage_err(&format!("not an entry id: {}", p.args[0])))?
    } else {
        0
    };
    let ib = open()?;
    match cmd.as_str() {
        "scan" => {
            let rep = scan(&ib)?;
            if as_json {
                dumps(
                    &json!({"unavailable":rep.unavailable,"rows":rep.rows,"open":rep.open,"lost":rep.lost,"false_drops_week":rep.false_drops_week}),
                );
            } else {
                out(&rep.text());
            }
        }
        "list" => {
            let es = list(&ib, p.flag("all"))?;
            if as_json {
                dumps(&json!(es));
            } else if es.is_empty() {
                out("no delivery problems");
            } else {
                for e in es {
                    out(&format!("{}\t{}", e.id, e.line(now())));
                }
            }
        }
        "check" => return cmd_check(&ib, &p.args[0], as_json),
        "dismiss" => {
            let e = dismiss(&ib, id)?;
            if as_json {
                dumps(&json!(e));
            } else {
                out(&format!("dismissed entry {}", p.args[0]));
            }
        }
        "resend" => {
            let (e, text) = resend(&ib, id, p.flag("to-chief"))?;
            if as_json {
                dumps(&json!(e));
            } else {
                out(&text);
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
