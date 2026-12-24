//! zen-am-prune: delete agent-manager session rows archived long ago. Dry run
//! unless `--apply`. The archive time is state.db's `last_status_at`, read only.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use zen_am::Session;
use zen_core::{args, out, paths, py, vault};
use zen_flowdb::rusqlite::types::Value as Sql;
use zen_flowdb::rusqlite::{Connection, OpenFlags, params_from_iter};

const HELP: &str = "Delete agent-manager rows archived more than --days ago (dry run by default).

usage: zen-am-prune [--days 3] [--apply]

Exit codes: 0 ok, 1 a read or a delete failed, 2 usage.
";
const PROTECTED: [&str; 2] = ["chief", "orchestrator"];
const PENDING_DELIVERY: [&str; 4] = ["sending", "failed", "waiting", "held"];

type Result<T> = std::result::Result<T, String>;

fn say(line: &str) {
    out::print(&format!("{line}\n"));
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// `$ZEN_AM_STATE_DB`, else the state.db of the manager `agent-manager` on PATH
/// runs: nanduti's when it links to nanduti, else agent-manager's.
fn state_db_path() -> PathBuf {
    if let Some(p) = env_path("ZEN_AM_STATE_DB") {
        return p;
    }
    let base = if cfg!(target_os = "macos") {
        paths::home().join("Library/Application Support")
    } else {
        paths::config_home()
    };
    let nanduti = paths::which("agent-manager")
        .map(|p| paths::resolve(&p))
        .is_some_and(|p| p.file_name().is_some_and(|n| n == "nanduti"));
    if !nanduti {
        return base.join("agent-manager/state.db");
    }
    match env_path("NANDUTI_HOME") {
        Some(home) => home.join("state.db"),
        None => base.join("nanduti/state.db"),
    }
}

fn flow_db_path() -> Result<PathBuf> {
    if let Some(p) = env_path("ZEN_FLOW_DB") {
        return Ok(match p.strip_prefix("~") {
            Ok(rest) => paths::home().join(rest),
            Err(_) => p,
        });
    }
    Ok(vault::path()?.join("config/zen-flow.db"))
}

fn read_only(path: &Path, what: &str) -> Result<Connection> {
    if !path.is_file() {
        return Err(format!("no database at {}", path.display()));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let fail = |e| format!("{what}: {e}");
    let db = Connection::open_with_flags(path, flags).map_err(fail)?;
    db.busy_timeout(Duration::from_secs(5)).map_err(fail)?;
    Ok(db)
}

fn rows<const N: usize>(
    db: &Connection,
    sql: &str,
    params: &[&str],
) -> zen_flowdb::rusqlite::Result<Vec<[Sql; N]>> {
    let mut q = db.prepare(sql)?;
    let found = q.query_map(params_from_iter(params), |r| {
        let mut row = std::array::from_fn(|_| Sql::Null);
        for (i, cell) in row.iter_mut().enumerate() {
            *cell = r.get(i)?;
        }
        Ok(row)
    })?;
    found.collect()
}

fn text(v: &Sql) -> String {
    match v {
        Sql::Text(s) => s.clone(),
        Sql::Integer(i) => i.to_string(),
        _ => String::new(),
    }
}

/// Session id and last status change in epoch seconds.
fn archive_times(path: &Path) -> Result<Vec<(String, f64)>> {
    let what = "agent-manager state.db";
    let db = read_only(path, what)?;
    let found = rows::<2>(&db, "SELECT id, last_status_at FROM sessions", &[])
        .map_err(|e| format!("{what}: {e}"))?;
    Ok(found
        .iter()
        .filter_map(|[id, at]| {
            let at = match at {
                Sql::Integer(i) => *i as f64,
                Sql::Real(f) => *f,
                Sql::Text(s) => s.parse().unwrap_or(0.0),
                _ => 0.0,
            };
            // No archive time keeps the row.
            if at.is_nan() || at <= 0.0 {
                return None;
            }
            // agent-manager stores nanoseconds; tolerate ms and s.
            let secs = if at > 1e15 {
                at / 1e9
            } else if at > 1e12 {
                at / 1e3
            } else {
                at
            };
            Some((text(id), secs))
        })
        .collect())
}

/// am session ids zen-inbox or zen-telemetry still need.
struct Holds {
    inbox: HashSet<String>,
    delivery: HashSet<String>,
    no_meta: HashSet<String>,
}

fn flow_holds(path: &Path) -> Result<Holds> {
    let what = "zen-flow.db";
    let db = read_only(path, what)?;
    let marks = vec!["?"; PENDING_DELIVERY.len()].join(",");
    let ids = |sql: &str, params: &[&str]| -> Result<HashSet<String>> {
        let found = rows::<1>(&db, sql, params).map_err(|e| format!("{what}: {e}"))?;
        Ok(found.iter().map(|[v]| text(v)).collect())
    };
    let mut inbox = ids(
        &format!(
            "SELECT session_id FROM decisions WHERE status IN ('open', 'blocked') OR delivery IN ({marks})"
        ),
        &PENDING_DELIVERY,
    )?;
    inbox.extend(ids(
        &format!("SELECT session_id FROM notes WHERE deleted_at = '' AND delivery IN ({marks})"),
        &PENDING_DELIVERY,
    )?);
    Ok(Holds {
        inbox,
        delivery: ids(
            "SELECT recipient_id FROM delivery_log WHERE state = 'open'",
            &[],
        )?,
        no_meta: ids(
            "SELECT DISTINCT c.am_session FROM tool_calls c
             LEFT JOIN tool_sessions s ON s.session_id = c.session_id
             WHERE s.session_id IS NULL AND c.am_session != ''",
            &[],
        )?,
    })
}

/// `format(days, "g")` for the values a day count takes.
fn days_text(days: f64) -> String {
    let digits = if days == 0.0 || !days.is_finite() {
        0
    } else {
        (5 - days.abs().log10().floor() as i64).clamp(0, 17) as usize
    };
    let text = format!("{days:.digits$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text.to_lowercase()
    }
}

fn shown(s: &Session, key: &str, default: &str) -> String {
    s.get(key).map_or_else(|| default.to_string(), py::str_of)
}

/// Why row `s` stays; "" when it may be deleted.
fn keep_reason(
    s: &Session,
    archived_at: &[(String, f64)],
    holds: &Holds,
    days: f64,
    now: f64,
) -> String {
    let sid = shown(s, "id", "");
    if !py::truthy(s.get("archived"))
        || py::truthy(s.get("running"))
        || zen_am::field(s, "status") != "dead"
    {
        return "live or unarchived".into();
    }
    let name = shown(s, "name", "").to_lowercase();
    if PROTECTED.contains(&name.as_str()) {
        return format!("named {name}");
    }
    let Some(at) = archived_at.iter().rev().find(|(id, _)| *id == sid) else {
        return "no archive time in state.db".into();
    };
    if now - at.1 <= days * 86400.0 {
        return format!("archived within {} days", days_text(days));
    }
    let held = [
        (&holds.inbox, "open zen-inbox decision or pending answer"),
        (&holds.delivery, "open delivery entry"),
        (&holds.no_meta, "telemetry meta missing"),
    ];
    held.iter()
        .find(|(set, _)| set.contains(&sid))
        .map_or_else(String::new, |(_, why)| (*why).to_string())
}

fn read_sessions() -> Result<Vec<Session>> {
    zen_am::list_sessions().ok_or_else(|| "agent-manager sessions --json failed".into())
}

type Plan = (Vec<Session>, Vec<(Session, String)>);

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn plan(days: f64, at: f64) -> Result<Plan> {
    let sessions = read_sessions()?;
    let archived_at = archive_times(&state_db_path())?;
    let holds = flow_holds(&flow_db_path()?)?;
    let (mut drop, mut keep) = (Vec::new(), Vec::new());
    for s in sessions {
        let reason = keep_reason(&s, &archived_at, &holds, days, at);
        if reason.is_empty() {
            drop.push(s);
        } else {
            keep.push((s, reason));
        }
    }
    Ok((drop, keep))
}

fn label(s: &Session) -> String {
    format!(
        "{}  {}  [{}]",
        shown(s, "id", "None"),
        shown(s, "name", ""),
        shown(s, "group", "")
    )
}

fn summary(dropped: usize, keep: &[(Session, String)], verb: &str) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for (_, reason) in keep {
        match counts.iter_mut().find(|(r, _)| *r == reason) {
            Some(c) => c.1 += 1,
            None => counts.push((reason, 1)),
        }
    }
    // Stable, so ties keep the order first seen.
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    let parts: Vec<String> = counts.iter().map(|(r, n)| format!("{n} {r}")).collect();
    let tail = if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    };
    format!("{verb} {dropped}; kept {}{tail}", keep.len())
}

fn fill_telemetry() -> Result<()> {
    let done = Command::new("zen-telemetry")
        .arg("fill")
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "zen-telemetry not found".to_string(),
            _ => format!("zen-telemetry: {e}"),
        })?;
    let stdout = String::from_utf8_lossy(&done.stdout);
    if !done.status.success() {
        let stderr = String::from_utf8_lossy(&done.stderr);
        let detail = if stderr.is_empty() { &stdout } else { &stderr };
        return Err(format!("zen-telemetry fill failed: {}", detail.trim()));
    }
    say(stdout.trim());
    Ok(())
}

/// None when deleted, Some("") when already gone, else why it failed.
fn delete(id: &str) -> Option<std::result::Result<(), String>> {
    let done = match Command::new("agent-manager").args(["delete", id]).output() {
        Ok(d) => d,
        Err(_) => return Some(Err("agent-manager not found".into())),
    };
    if done.status.success() {
        return Some(Ok(()));
    }
    let stdout = String::from_utf8_lossy(&done.stdout);
    let stderr = String::from_utf8_lossy(&done.stderr);
    if format!("{stderr}{stdout}").contains(&format!("session {id} does not exist")) {
        return None;
    }
    let detail = if stderr.is_empty() { &stdout } else { &stderr };
    let detail = detail.trim();
    Some(Err(if detail.is_empty() {
        format!("exit {}", done.status.code().unwrap_or(-1))
    } else {
        detail.to_string()
    }))
}

fn apply(days: f64) -> Result<i32> {
    fill_telemetry()?;
    let (drop, mut keep) = plan(days, now())?;
    for (s, reason) in &keep {
        say(&format!("keep    {}  ({reason})", label(s)));
    }
    let mut deleted = 0;
    for s in &drop {
        let sid = shown(s, "id", "None");
        // Agents archive, restore and revive meanwhile: judge the row again.
        let Some(fresh) = read_sessions()?
            .into_iter()
            .find(|r| r.get("id") == s.get("id"))
        else {
            say(&format!("gone    {}", label(s)));
            continue;
        };
        let holds = flow_holds(&flow_db_path()?)?;
        let reason = keep_reason(
            &fresh,
            &archive_times(&state_db_path())?,
            &holds,
            days,
            now(),
        );
        if !reason.is_empty() {
            say(&format!("skip    {}  ({reason})", label(&fresh)));
            keep.push((fresh, reason));
            continue;
        }
        match delete(&sid) {
            None => say(&format!("gone    {}", label(s))),
            Some(Ok(())) => {
                deleted += 1;
                say(&format!("deleted {}", label(s)));
            }
            Some(Err(e)) => {
                eprintln!("failed  {}: {e}", label(s));
                say(&summary(deleted, &keep, "deleted"));
                return Ok(1);
            }
        }
    }
    say(&summary(deleted, &keep, "deleted"));
    Ok(0)
}

fn dry_run(days: f64) -> Result<i32> {
    let (drop, keep) = plan(days, now())?;
    for s in &drop {
        say(&format!("delete  {}", label(s)));
    }
    for (s, reason) in &keep {
        say(&format!("keep    {}  ({reason})", label(s)));
    }
    say(&summary(drop.len(), &keep, "would delete"));
    say("dry run: nothing deleted; --apply deletes");
    Ok(0)
}

pub fn run(raw: Vec<OsString>) -> i32 {
    let usage = |msg: &str| {
        eprintln!("usage: zen-am-prune [-h] [--days DAYS] [--apply]\nzen-am-prune: error: {msg}");
        2
    };
    let p = match args::parse(&args::text(raw), &["--apply", "--help", "-h"], &["--days"]) {
        Ok(p) => p,
        Err(e) => return usage(&e),
    };
    if p.flag("--help") || p.flag("-h") {
        out::print(HELP);
        return 0;
    }
    if !p.pos.is_empty() {
        return usage("unrecognized arguments");
    }
    let days = match p.value("--days").map(|d| d.trim().parse::<f64>()) {
        None => 3.0,
        Some(Ok(d)) => d,
        Some(Err(_)) => return usage("argument --days: invalid float value"),
    };
    if days.is_nan() || days < 0.0 {
        return usage("--days must be >= 0");
    }
    let done = if p.flag("--apply") {
        apply(days)
    } else {
        dry_run(days)
    };
    done.unwrap_or_else(|e| out::fail("zen-am-prune", &e, 1))
}
