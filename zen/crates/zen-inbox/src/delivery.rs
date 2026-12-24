use std::collections::HashMap;

use chrono::{DateTime, Duration, Local, Utc};
use rusqlite::{Params, params};
use serde::Serialize;
use serde_json::json;

use super::{
    Arity, Fail, Out,
    args::{Flag, b},
    dumps, help, open, out, parse, usage_err,
};
use super::{
    am,
    delivery_state::{Message, Session, State, Withdrawn, state_path, transcript_verdict},
    send::Outgoing,
    store::{Inbox, Result, age, err, now, parse_stamp, stamp, stamp_of},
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
        self.kind.replace("false_drop", "false drop")
    }

    /// Closed because the message was withdrawn, returned or replaced.
    fn withdrawn(&self) -> bool {
        [WITHDRAWN, RETURNED, REPLACED]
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
        let word = if self.withdrawn() {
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
        let mut parts = vec![self.head(at)];
        if self.is_open() && !self.reason.is_empty() {
            parts.push(self.reason.clone());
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
    }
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
    sessions: &HashMap<String, Session>,
    live: &am::Sessions,
) -> (String, String, bool) {
    if let Some(w) = m.withdrawn {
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
    if let Some(w) = m.withdrawn {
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
        ON CONFLICT(source,source_id) DO UPDATE SET kind=excluded.kind,reason=excluded.reason,last_seen=excluded.last_seen,recipient_name=excluded.recipient_name,
        body=CASE WHEN excluded.kind='false_drop' THEN '' WHEN excluded.body!='' THEN excluded.body ELSE delivery_log.body END,
        state=excluded.state,resolution=excluded.resolution,closed_at=excluded.closed_at WHERE delivery_log.state='open'",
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
    // Source id to whether its entry is closed.
    let logged: HashMap<String, bool> = {
        let mut q = ib.conn.prepare(
            "SELECT source_id, state != 'open' FROM delivery_log WHERE source = 'am_inbox'",
        )?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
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
            if entry == Some(&true) || (m.delivered && !m.dropped && entry.is_none()) {
                return None;
            }
            Some((m, classify(m, &sessions, &live)))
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
            && let Some(e) = entries(
                ib,
                "source='am_inbox' AND source_id=? AND state='open'",
                [m.id.to_string()],
            )?
            .pop()
        {
            let _ = resend(ib, e.id, true);
        }
    }
    let (open,lost,false_drops):(i64,i64,i64)=ib.conn.query_row("SELECT COUNT(*),COALESCE(SUM(kind='lost'),0),(SELECT COUNT(*) FROM delivery_log WHERE kind='false_drop' AND first_seen>=?) FROM delivery_log WHERE state='open'",[stamp_of(now()-Duration::days(7))],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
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
                    let v = classify(&m, &sessions, &ib.am.sessions());
                    ib.immediate(|ib| record(ib, &m, &sessions, &v))?;
                    c.status = status(&v.0, &v.1);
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
        (chief[0].clone(), "chief".into(), "chief".into())
    } else {
        let target = if !e.recipient_id.is_empty() && am::live(am::find(&sessions, &e.recipient_id))
        {
            e.recipient_id.clone()
        } else {
            let live = am::live_named(&sessions, &e.recipient_name);
            match live.len() {
                1 => live[0].clone(),
                0 => return err(3, format!("{} is down: nothing resent", e.recipient())),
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
/// withdrawn or delivered since the last scan; refuses while it is still
/// queued, since only its sender can withdraw it and a copy would arrive twice.
fn refuse_unsendable(ib: &Inbox, e: &Entry) -> Result<()> {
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
    let Some(w) = m.withdrawn else {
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
        let why = match holds(s, is_running(&ib.am.sessions(), &m.session_id)) {
            Holds::Closed => format!(
                ", which is closed: it does not arrive until you open {to} again; nothing sent"
            ),
            Holds::Dialog => ", which needs an answer on its screen first; nothing sent".into(),
            Holds::Errored => {
                ", which stopped on an error; look at its screen; nothing sent".into()
            }
            Holds::Busy => format!(
                ": it arrives when {to} is free; only {} can withdraw it: nothing sent",
                e.sender
            ),
            Holds::Rest => ", which is at rest: it arrives by itself in a moment, or something on \
                            its screen (a typed draft) holds it; look at its screen; nothing sent"
                .into(),
        };
        return err(1, format!("message {mid} is still queued for {to}{why}"));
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

/// Sends an open entry's body again, to its recipient or to chief, and closes
/// it as resent.
pub fn resend(ib: &Inbox, id: i64, to_chief: bool) -> Result<(Entry, String)> {
    // Also first: a closed or unreachable entry still says what became of it.
    refuse_unsendable(ib, &entry(ib, id)?)?;
    let mut e = open_entry(ib, id)?;
    if e.body.is_empty() {
        return err(1, format!("delivery entry {id} has no body to resend"));
    }
    let (target, name, label) = pick_target(ib, &e, to_chief)?;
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
    refuse_unsendable(ib, &e)?;
    let (ok, mid, error, _) = ib.attempt(
        &target,
        &Outgoing {
            name: &name,
            body: &msg,
            key: format!("resend:{id}"),
        },
        || ib.am.send(&target, &msg),
    )?;
    if !ok {
        return err(3, format!("resend to {label}: {error}"));
    }
    ib.immediate(|ib|{ib.exec("UPDATE delivery_log SET state='resolved', resolution='resent', closed_at=?1,last_seen=?1 WHERE state='open' AND id=?2",params![stamp(),id])?;Ok(())})?;
    let mut text = format!("resent entry {id} to {label}");
    if !mid.is_empty() {
        text += &format!(" as message {mid}");
    }
    e.state = "resolved".into();
    e.resolution = "resent".into();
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
