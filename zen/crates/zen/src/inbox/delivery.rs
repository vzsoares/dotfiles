use std::collections::HashMap;

use chrono::{Duration, Local};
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
    delivery_state::{Message, Session, State, transcript_verdict},
    send::Outgoing,
    store::{Inbox, Result, age, err, now, parse_stamp, stamp, stamp_of},
};

#[derive(Default, Serialize)]
struct Entry {
    id: i64,
    kind: String,
    source: String,
    source_id: String,
    sender: String,
    recipient_id: String,
    recipient_name: String,
    body: String,
    reason: String,
    sent_at: String,
    first_seen: String,
    last_seen: String,
    state: String,
    resolution: String,
    closed_at: String,
}

impl Entry {
    fn recipient(&self) -> &str {
        if !self.recipient_name.is_empty() {
            &self.recipient_name
        } else if !self.recipient_id.is_empty() {
            &self.recipient_id
        } else {
            "?"
        }
    }
    fn when(&self) -> &str {
        if self.sent_at.is_empty() {
            &self.first_seen
        } else {
            &self.sent_at
        }
    }
    fn line(&self) -> String {
        let mut parts = vec![
            self.kind.replace("false_drop", "false drop"),
            format!("{} → {}", self.sender, self.recipient()),
            age(self.when(), now()),
        ];
        if !self.reason.is_empty() {
            parts.push(self.reason.clone());
        }
        let preview = self.body.split_whitespace().collect::<Vec<_>>().join(" ");
        if !preview.is_empty() {
            parts.push(format!("“{preview}”"));
        }
        if self.state != "open" {
            parts.push(self.resolution.clone());
        }
        parts.join(" · ")
    }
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
fn routine(s: &Session) -> bool {
    regex::Regex::new(r"^.+-(0[1-9]|1[0-2])(0[1-9]|[12][0-9]|3[01])$")
        .expect("valid regex")
        .is_match(&s.name)
}
fn classify(m: &Message, sessions: &HashMap<String, Session>) -> (String, String, bool) {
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
                let st = s.status.to_lowercase();
                let why = if ["dead", "finished", "stopped", "exited"].contains(&st.as_str()) {
                    "not running".into()
                } else if ["wait", "input", "permission", "dialog", "ask"]
                    .iter()
                    .any(|x| st.contains(x))
                {
                    "a dialog on screen".into()
                } else {
                    format!("not delivered yet ({})", s.status)
                };
                ("held", why)
            }
        }
    };
    (
        kind.into(),
        reason,
        kind == "held" && now() - m.sent < Duration::minutes(5),
    )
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
fn log_telemetry(ib: &Inbox, sessions: &HashMap<String, Session>) -> Result<()> {
    if ib.conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='tool_calls'",
        [],
        |r| r.get::<_, i64>(0),
    )? == 0
    {
        return Ok(());
    }
    let mut stmt=ib.conn.prepare("SELECT CAST(id AS TEXT),am_session,ts,error FROM tool_calls WHERE ok=0 AND tool LIKE '%send_session' AND mcp_server LIKE '%agent-manager%' AND ts>=?")?;
    let since = (now() - Duration::days(1))
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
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
fn scan(ib: &Inbox, json_out: bool) -> Result<()> {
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
    let closed = entries(ib, "source='am_inbox' AND state!='open'", [])?;
    let plan: Vec<_> = rows
        .iter()
        .filter(|m| !closed.iter().any(|e| e.source_id == m.id.to_string()))
        .map(|m| (m, classify(m, &sessions)))
        .collect();
    ib.immediate(|ib| {
        for (m, v) in &plan {
            record(ib, m, &sessions, v)?;
        }
        log_telemetry(ib, &sessions)?;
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
    if json_out {
        dumps(
            &json!({"unavailable":why,"rows":rows.len(),"open":open,"lost":lost,"false_drops_week":false_drops}),
        );
    } else {
        let head = if why.is_empty() {
            format!(
                "scanned {} message{}",
                rows.len(),
                if rows.len() == 1 { "" } else { "s" }
            )
        } else {
            format!("unavailable: {why}")
        };
        let lost = if lost > 0 {
            format!(" ({lost} lost)")
        } else {
            String::new()
        };
        out(&format!(
            "{head} · {open} open entr{}{lost} · {false_drops} false drop{} this week",
            if open == 1 { "y" } else { "ies" },
            if false_drops == 1 { "" } else { "s" }
        ));
    }
    Ok(())
}
fn status(kind: &str, reason: &str) -> String {
    match kind {
        "false_drop" => "false drop".into(),
        "lost" => "lost".into(),
        "held" | "unverified" | "refused" => format!("{kind}: {reason}"),
        _ => "delivered".into(),
    }
}
fn check(ib: &Inbox, mid: &str, json_out: bool) -> Out {
    let mut verdict = "unknown".to_owned();
    let mut why = String::new();
    let mut found = None;
    if let Ok(id) = mid.trim().parse::<i64>() {
        let canonical = id.to_string();
        match State::open() {
            Err(e) => why = e,
            Ok(st) => {
                if let Some(m) = st
                    .rows(Some(id))
                    .map_err(|e| Fail::Usage(format!("unavailable: {e}")))?
                    .pop()
                {
                    let sessions = st
                        .sessions()
                        .map_err(|e| Fail::Usage(format!("unavailable: {e}")))?;
                    let v = classify(&m, &sessions);
                    ib.immediate(|ib| record(ib, &m, &sessions, &v))?;
                    verdict = status(&v.0, &v.1);
                }
            }
        }
        found = entries(ib, "source='am_inbox' AND source_id=?", [canonical])?.pop();
        if let Some(e) = &found
            && verdict == "unknown"
        {
            verdict = if e.resolution == "delivered_late" {
                "delivered".into()
            } else {
                status(&e.kind, &e.reason)
            };
        }
        if verdict != "unknown" {
            why.clear();
        }
    }
    if json_out {
        let mut v = json!({"message_id":mid,"status":verdict,"why":why});
        if let Some(e) = found {
            v["entry"] = json!(e);
        }
        dumps(&v);
    } else if why.is_empty() {
        out(&verdict);
    } else {
        out(&format!("{verdict} (unavailable: {why})"));
    }
    if verdict == "unknown" {
        Err(Fail::Exit(1))
    } else {
        Ok(())
    }
}
fn resend(ib: &Inbox, id: i64, to_chief: bool) -> Result<(Entry, String)> {
    let mut e = open_entry(ib, id)?;
    if e.body.is_empty() {
        return err(1, format!("delivery entry {id} has no body to resend"));
    }
    let sessions = am::sessions();
    if sessions.is_none() {
        return err(3, "agent-manager could not list sessions");
    }
    let (target, name, label) = if to_chief {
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
        (chief[0].clone(), "chief", "chief")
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
        (target, e.recipient_name.as_str(), e.recipient())
    };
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
    let (ok, mid, error, _) = ib.attempt(
        &target,
        &Outgoing {
            name,
            body: &msg,
            key: format!("resend:{id}"),
        },
        || am::send(&target, &msg),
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
pub fn command(argv: &[String]) -> Out {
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
        "scan" => scan(&ib, as_json)?,
        "list" => {
            let es = entries(
                &ib,
                if p.flag("all") {
                    "1 ORDER BY state='open' DESC,id DESC"
                } else {
                    "state='open' ORDER BY id DESC"
                },
                [],
            )?;
            if as_json {
                dumps(&json!(es));
            } else if es.is_empty() {
                out("no delivery problems");
            } else {
                for e in es {
                    out(&format!("{}\t{}", e.id, e.line()));
                }
            }
        }
        "check" => return check(&ib, &p.args[0], as_json),
        "dismiss" => {
            let e=ib.immediate(|ib|{let mut e=open_entry(ib,id)?;e.state="dismissed".into();e.resolution="dismissed".into();e.closed_at=stamp();ib.exec("UPDATE delivery_log SET state='dismissed',resolution='dismissed',closed_at=?1,last_seen=?1 WHERE id=?2",params![e.closed_at,id])?;Ok(e)})?;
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
