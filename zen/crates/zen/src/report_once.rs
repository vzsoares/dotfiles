//! zen-report one-shots: `~/.cache/zen/report/once.json`.

use std::path::{Path, PathBuf};

use chrono::{NaiveDateTime, NaiveTime, TimeDelta};
use serde_json::{Value, json};
use zen_am::{Session, field, is_live};
use zen_core::{out, py, time as ztime};

use super::{
    AtArgs, CHIEF, LATE_NOTE_MIN, ONCE_AHEAD_DAYS, ONCE_KEEP_DAYS, Res, SEC_FMT, SENDER, SLOT_FMT,
    banner, cache_dir, emit, fmt_dur, iso, iso_sec, log, now, parse_dur, pretty, write_atomic,
};

const PROMPT_CAP: usize = 4000;
const FALLBACK_AFTER_SECS: i64 = 3600;

pub struct Once {
    pub id: String,
    pub due: String,
    to_id: String,
    pub to_name: String,
    creator: String,
    creator_id: String,
    created: String,
    prompt: String,
    key: String,
    expires: i64,
    pub status: String,
    finished: String,
    mid: String,
    fallback: String,
    reason: String,
    unresolved_since: String,
}

impl Once {
    pub fn sort_key(&self) -> (String, i64) {
        (
            self.due.clone(),
            self.id.get(1..).and_then(|n| n.parse().ok()).unwrap_or(0),
        )
    }

    fn due_at(&self) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(&self.due, SLOT_FMT).unwrap_or_default()
    }

    fn to_value(&self) -> Value {
        json!({
            "id": self.id, "due": self.due, "to_id": self.to_id, "to_name": self.to_name,
            "creator": self.creator, "creator_id": self.creator_id, "created": self.created,
            "prompt": self.prompt, "key": self.key, "expires": self.expires,
            "status": self.status, "finished": self.finished, "mid": self.mid,
            "fallback": self.fallback, "reason": self.reason,
            "unresolved_since": self.unresolved_since,
        })
    }

    fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let req = |k: &str| obj.get(k).and_then(Value::as_str).map(str::to_string);
        let opt = |k: &str, d: &str| match obj.get(k) {
            None => Some(d.to_string()),
            Some(v) => v.as_str().map(str::to_string),
        };
        Some(Self {
            id: req("id")?,
            due: req("due")?,
            to_id: req("to_id")?,
            to_name: req("to_name")?,
            creator: req("creator")?,
            creator_id: req("creator_id")?,
            created: req("created")?,
            prompt: req("prompt")?,
            key: opt("key", "")?,
            expires: match obj.get("expires") {
                None => 0,
                Some(v) => v.as_i64()?,
            },
            status: opt("status", "pending")?,
            finished: opt("finished", "")?,
            mid: opt("mid", "")?,
            fallback: opt("fallback", "")?,
            reason: opt("reason", "")?,
            unresolved_since: opt("unresolved_since", "")?,
        })
    }

    fn target_label(&self) -> String {
        format!("{} ({})", self.to_name, self.to_id)
    }

    fn result(&self) -> String {
        let extra = if self.fallback.is_empty() {
            String::new()
        } else {
            format!(" fallback {}", self.fallback)
        };
        let mid = if self.mid.is_empty() {
            String::new()
        } else {
            format!(" {}", self.mid)
        };
        format!("{}{extra}{mid}", self.status)
    }
}

pub fn path() -> PathBuf {
    cache_dir().join("once.json")
}

/// `(next id number, jobs)`. A corrupt file is an error, never overwritten.
pub fn load(path: &Path) -> Res<(i64, Vec<Once>)> {
    if !path.is_file() {
        return Ok((1, Vec::new()));
    }
    let bad = || format!("{}: unreadable, fix or remove it", path.display());
    let data: Value = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(bad)?;
    let jobs = data
        .get("jobs")
        .and_then(Value::as_array)
        .ok_or_else(bad)?
        .iter()
        .map(Once::from_value)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(bad)?;
    let nxt = match data.get("next").ok_or_else(bad)? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .ok_or_else(bad)?;
    let top = jobs
        .iter()
        .filter_map(|j| j.id.get(1..)?.parse::<i64>().ok())
        .map(|n| n + 1)
        .max()
        .unwrap_or(0);
    Ok((nxt.max(top), jobs))
}

fn save(path: &Path, nxt: i64, jobs: &[Once]) -> Res<()> {
    let cutoff = iso_sec(now()? - TimeDelta::days(ONCE_KEEP_DAYS));
    let kept: Vec<Value> = jobs
        .iter()
        .filter(|j| j.status == "pending" || j.finished.as_str() >= cutoff.as_str())
        .map(Once::to_value)
        .collect();
    let doc = json!({"next": nxt, "jobs": kept});
    write_atomic(path, ".once-", &format!("{}\n", py::dumps(&doc, Some(2))))
}

fn parse_when(text: &str, at: NaiveDateTime) -> Res<NaiveDateTime> {
    let floor = at.with_second0();
    let due = if let Some(d) = text.strip_prefix('+') {
        (at + TimeDelta::seconds(parse_dur(d)?)).with_second0()
    } else if is_hhmm(text) {
        let t = ztime::parse_clock(&format!("{text:0>5}"))
            .ok_or_else(|| format!("bad time {}", py::repr_str(text)))?;
        let due = at.date().and_time(t);
        if due < floor {
            return Err(format!("{text} is already past today; give the date"));
        }
        due
    } else {
        ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"]
            .iter()
            .find_map(|f| NaiveDateTime::parse_from_str(text, f).ok())
            .ok_or_else(|| {
                format!(
                    "bad time {} (YYYY-MM-DD HH:MM, HH:MM or +<dur>)",
                    py::repr_str(text)
                )
            })?
    };
    if due < floor {
        return Err(format!("{text} is in the past"));
    }
    if due > at + TimeDelta::days(ONCE_AHEAD_DAYS) {
        return Err(format!("{text} is more than 60 days ahead"));
    }
    Ok(due)
}

fn is_hhmm(text: &str) -> bool {
    let Some((h, m)) = text.split_once(':') else {
        return false;
    };
    (1..=2).contains(&h.len())
        && m.len() == 2
        && h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
}

trait Second0 {
    fn with_second0(self) -> Self;
}

impl Second0 for NaiveDateTime {
    fn with_second0(self) -> Self {
        let t = self.time();
        let t = NaiveTime::from_hms_nano_opt(
            chrono::Timelike::hour(&t),
            chrono::Timelike::minute(&t),
            0,
            chrono::Timelike::nanosecond(&t),
        )
        .unwrap_or(t);
        self.date().and_time(t)
    }
}

/// `(id, reason)`: the one live session with this name.
fn live_named(name: &str, sessions: &[Session]) -> (String, String) {
    let live: Vec<&Session> = sessions
        .iter()
        .filter(|s| field(s, "name") == name && is_live(s))
        .collect();
    match live.len() {
        1 => (field(live[0], "id").to_string(), String::new()),
        0 => (
            String::new(),
            format!("no live session named {}", py::repr_str(name)),
        ),
        n => (
            String::new(),
            format!("{n} live sessions named {}", py::repr_str(name)),
        ),
    }
}

/// `(session id, reason)`: the stored id if live, else the one live name.
fn resolve_target(to_id: &str, to_name: &str, sessions: Option<&[Session]>) -> (String, String) {
    let Some(sessions) = sessions else {
        return (
            String::new(),
            "could not list sessions (agent-manager failed)".into(),
        );
    };
    if sessions
        .iter()
        .any(|s| field(s, "id") == to_id && is_live(s))
    {
        return (to_id.to_string(), String::new());
    }
    live_named(to_name, sessions)
}

fn session_name(sid: &str, sessions: &[Session]) -> String {
    sessions
        .iter()
        .find(|s| field(s, "id") == sid && s.get("name").is_some_and(Value::is_string))
        .map_or_else(|| sid.to_string(), |s| field(s, "name").to_string())
}

fn launchd_installed() -> bool {
    cfg!(target_os = "macos")
        && zen_core::paths::home()
            .join("Library/LaunchAgents/local.zen.report.plist")
            .is_file()
}

pub fn add(args: &AtArgs) -> Res<i32> {
    let at = now()?;
    let prompt = args.prompt.trim();
    if prompt.is_empty() {
        return Err("empty prompt".into());
    }
    if prompt.len() > PROMPT_CAP {
        return Err(format!("prompt over {PROMPT_CAP} bytes"));
    }
    let due = parse_when(&args.when, at)?;
    let expires = match args.expires.as_deref().filter(|e| !e.is_empty()) {
        Some(e) => parse_dur(e)?,
        None => 0,
    };
    let sessions =
        zen_am::list_sessions().ok_or("could not list sessions (agent-manager failed)")?;
    let me = std::env::var("AGENT_MANAGER_SESSION_ID").unwrap_or_default();
    let want = args
        .to
        .as_deref()
        .filter(|t| !t.is_empty())
        .unwrap_or(if me.is_empty() { CHIEF } else { &me })
        .to_string();
    let (to_id, to_name) = if sessions
        .iter()
        .any(|s| field(s, "id") == want && is_live(s))
    {
        (want.clone(), session_name(&want, &sessions))
    } else {
        let (id, why) = live_named(&want, &sessions);
        if id.is_empty() {
            return Err(format!("--to {want}: {why}"));
        }
        (id, want.clone())
    };
    let path = path();
    let (mut nxt, mut jobs) = load(&path)?;
    let creator = if me.is_empty() {
        "user".to_string()
    } else {
        session_name(&me, &sessions)
    };
    let due_s = iso(due);
    let pending = |j: &&Once| j.status == "pending";
    let same = jobs
        .iter()
        .position(|j| pending(&j) && j.to_id == to_id && j.due == due_s && j.prompt == prompt);
    let keyed = args.key.as_deref().filter(|k| !k.is_empty()).and_then(|k| {
        jobs.iter()
            .position(|j| pending(&j) && j.key == k && j.to_id == to_id)
    });
    let idx = if let Some(i) = same {
        i
    } else if let Some(i) = keyed {
        let j = &mut jobs[i];
        j.due = due_s.clone();
        j.prompt = prompt.to_string();
        j.expires = expires;
        j.to_name = to_name.clone();
        j.creator = creator;
        j.creator_id = me;
        j.created = iso(at);
        j.reason.clear();
        j.unresolved_since.clear();
        log(&format!(
            "once {} re-armed due {} to {to_name}",
            j.id,
            pretty(&due_s)
        ));
        i
    } else {
        let job = Once {
            id: format!("o{nxt}"),
            due: due_s.clone(),
            to_id,
            to_name: to_name.clone(),
            creator,
            creator_id: me,
            created: iso(at),
            prompt: prompt.to_string(),
            key: args.key.clone().unwrap_or_default(),
            expires,
            status: "pending".into(),
            finished: String::new(),
            mid: String::new(),
            fallback: String::new(),
            reason: String::new(),
            unresolved_since: String::new(),
        };
        nxt += 1;
        log(&format!(
            "once {} added due {} to {to_name}",
            job.id,
            pretty(&due_s)
        ));
        jobs.push(job);
        jobs.len() - 1
    };
    save(&path, nxt, &jobs)?;
    if !launchd_installed() {
        eprintln!(
            "zen-report: warning: no launchd agent installed, nothing will fire this job (run launchd/link on the Mac)"
        );
    }
    let job = &jobs[idx];
    emit(&if args.json {
        py::dumps(&job.to_value(), Some(2))
    } else {
        job.id.clone()
    });
    Ok(0)
}

pub fn list(show_all: bool, as_json: bool) -> Res<i32> {
    let (_, jobs) = load(&path())?;
    let cutoff = iso_sec(now()? - TimeDelta::days(ONCE_KEEP_DAYS));
    let mut shown: Vec<&Once> = jobs
        .iter()
        .filter(|j| j.status == "pending" || (show_all && j.finished.as_str() >= cutoff.as_str()))
        .collect();
    shown.sort_by_key(|j| j.sort_key());
    if as_json {
        let all: Vec<Value> = shown.iter().map(|j| j.to_value()).collect();
        out::print(&format!("{}\n", py::dumps(&Value::Array(all), Some(2))));
        return Ok(0);
    }
    for j in shown {
        let prompt: String = j.prompt.chars().take(60).collect();
        let expires = if j.expires != 0 {
            fmt_dur(j.expires)
        } else {
            "-".into()
        };
        let mut line = format!(
            "{:<5} {}  {}  by {}  key {}  expires {expires}  {}",
            j.id,
            pretty(&j.due),
            j.target_label(),
            j.creator,
            if j.key.is_empty() { "-" } else { &j.key },
            py::repr_str(&prompt)
        );
        if j.status != "pending" {
            line.push_str(&format!("  [{}]", j.result()));
        }
        if !j.reason.is_empty() {
            line.push_str(&format!("  failed: {}", j.reason));
        }
        out::print(&format!("{line}\n"));
    }
    Ok(0)
}

pub fn cancel(job_id: &str, as_json: bool) -> Res<i32> {
    let path = path();
    let (nxt, mut jobs) = load(&path)?;
    let Some(job) = jobs.iter_mut().find(|j| j.id == job_id) else {
        return Err(format!("unknown one-shot {}", py::repr_str(job_id)));
    };
    if job.status != "pending" {
        eprintln!("zen-report: {} already {}", job.id, job.result());
        return Ok(1);
    }
    job.status = "cancelled".into();
    job.finished = iso_sec(now()?);
    log(&format!("once {} cancelled", job.id));
    let text = if as_json {
        py::dumps(&job.to_value(), Some(2))
    } else {
        format!("cancelled {}", job.id)
    };
    save(&path, nxt, &jobs)?;
    emit(&text);
    Ok(0)
}

fn once_text(j: &Once, at: NaiveDateTime) -> String {
    let late = (at - j.due_at()).num_seconds();
    let note = if late >= LATE_NOTE_MIN * 60 {
        format!(" (late by {})", fmt_dur(late - late.rem_euclid(60)))
    } else {
        String::new()
    };
    format!(
        "[zen-report] once {} due {}{note}, set by {} at {}: {}",
        j.id,
        pretty(&j.due),
        j.creator,
        pretty(&j.created),
        j.prompt
    )
}

/// Sends one due job and updates it in place; false when it failed.
fn deliver(j: &mut Once, at: NaiveDateTime, sessions: Option<&[Session]>) -> bool {
    let (mut target, why) = resolve_target(&j.to_id, &j.to_name, sessions);
    let mut text = once_text(j, at);
    let mut to_name = j.to_name.clone();
    if !target.is_empty() {
        j.unresolved_since.clear();
    } else {
        if j.unresolved_since.is_empty() {
            j.unresolved_since = iso_sec(at);
        }
        let since = NaiveDateTime::parse_from_str(&j.unresolved_since, SEC_FMT).unwrap_or(at);
        if (at - since).num_seconds() < FALLBACK_AFTER_SECS {
            j.reason = why.clone();
            log(&format!("once {} failed: {why}", j.id));
            return false;
        }
        let (chief, chief_why) = match sessions {
            None => (String::new(), why.clone()),
            Some(s) => live_named(CHIEF, s),
        };
        if chief.is_empty() {
            j.reason = format!("{why}; chief: {chief_why}");
            log(&format!("once {} failed: {}", j.id, j.reason));
            return false;
        }
        target = chief;
        to_name = CHIEF.into();
        j.fallback = CHIEF.into();
        let head = format!(
            "[zen-report] once {} undeliverable to {}: {why}",
            j.id,
            j.target_label()
        );
        text = format!("{head}\n{text}");
    }
    let (mid, error) = zen_am::send_message(&target, &text, SENDER);
    if mid.is_empty() {
        j.reason = error.clone();
        j.fallback.clear();
        log(&format!("once {} failed: {error}", j.id));
        return false;
    }
    j.status = "sent".into();
    j.mid = mid.clone();
    j.reason.clear();
    j.finished = iso_sec(at);
    let fb = if j.fallback.is_empty() {
        String::new()
    } else {
        format!(" (fallback: {why})")
    };
    log(&format!("once {} sent {mid} to {to_name}{fb}", j.id));
    true
}

pub fn due(jobs: &[Once], at: NaiveDateTime) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..jobs.len())
        .filter(|&i| jobs[i].status == "pending" && jobs[i].due_at() <= at)
        .collect();
    idx.sort_by_key(|&i| jobs[i].sort_key());
    idx
}

pub fn tick(path: &Path) -> Res<i32> {
    let at = now()?;
    let (nxt, mut jobs) = load(path)?;
    let due = due(&jobs, at);
    if due.is_empty() {
        return Ok(0);
    }
    let mut sessions: Option<Vec<Session>> = None;
    let mut listed = false;
    let mut failed = false;
    for i in due {
        let j = &mut jobs[i];
        if j.expires != 0 && at >= j.due_at() + TimeDelta::seconds(j.expires) {
            j.status = "missed".into();
            j.finished = iso_sec(at);
            log(&format!("once {} missed: expired undelivered", j.id));
            banner(&j.id, &pretty(&j.due));
        } else {
            if !listed {
                sessions = zen_am::list_sessions();
                listed = true;
            }
            failed |= !deliver(j, at, sessions.as_deref());
        }
        save(path, nxt, &jobs)?;
    }
    Ok(i32::from(failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").unwrap_or_default()
    }

    #[test]
    fn when_forms() {
        let at = dt("2026-12-18T10:20:30");
        assert_eq!(parse_when("+30m", at), Ok(dt("2026-12-18T10:50:00")));
        assert_eq!(
            parse_when("9:05", at),
            Err("9:05 is already past today; give the date".to_string())
        );
        assert_eq!(parse_when("10:20", at), Ok(dt("2026-12-18T10:20:00")));
        assert_eq!(
            parse_when("2026-12-20 08:00", at),
            Ok(dt("2026-12-20T08:00:00"))
        );
        assert_eq!(
            parse_when("2026-12-20T08:00", at),
            Ok(dt("2026-12-20T08:00:00"))
        );
        assert!(parse_when("2026-12-01 08:00", at).is_err());
        assert!(parse_when("2027-12-01 08:00", at).is_err());
        assert!(parse_when("tomorrow", at).is_err());
        assert!(parse_when("25:00", at).is_err());
    }

    #[test]
    fn hhmm_shape() {
        assert!(is_hhmm("9:30") && is_hhmm("09:30"));
        assert!(!is_hhmm("9:3") && !is_hhmm("123:45") && !is_hhmm("a:bc"));
    }
}
