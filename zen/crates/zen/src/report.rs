//! zen-report: scheduled routines and one-shot messages (port of
//! scripts/report.py). State lives in ~/.cache/zen/report/.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta};
use serde_json::{Map, Value, json};
use zen_am::{RunError, run as sh};
use zen_core::{config, out, paths, py, time as ztime};

#[path = "report_once.rs"]
mod once;

type Res<T> = Result<T, String>;

const TOOL: &str = "zen-report";
const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const LOG_CAP: u64 = 1_000_000;
const HANDLED: [&str; 3] = ["sent", "stale", "missed"];
const SLOT_FMT: &str = "%Y-%m-%dT%H:%M";
const SEC_FMT: &str = "%Y-%m-%dT%H:%M:%S";
const ONCE_KEEP_DAYS: i64 = 14;
const ONCE_AHEAD_DAYS: i64 = 60;
const LATE_NOTE_MIN: i64 = 10;
const GRANT_MAX_H: i64 = 12;
const GRANT_MIN_H: i64 = 1;
const SPAWN_TIMEOUT: &str = "agent-manager spawn timed out";
const SENDER: &str = "zen-report";
const CHIEF: &str = "chief";
const USAGE: &str = "usage: zen-report [-h] {tick,status,run,at,list,cancel} ...\n";
/// First argument of the run under the lock, then where its result line goes. Not
/// an environment variable: that would reach every session this starts.
const LOCKED_ARG: &str = "--locked-result";
/// Set in the run under the lock.
static RESULT: OnceLock<String> = OnceLock::new();

#[derive(Clone, Default)]
struct Spawn {
    group: String,
    directory: String,
    note: bool,
    legacy: Vec<&'static str>,
}

struct Job {
    id: String,
    at: NaiveTime,
    weekday: Option<u32>,
    until: Option<NaiveTime>,
    prompt: String,
    spawn: Option<Spawn>,
}

type State = Map<String, Value>;

pub fn run(args: Vec<OsString>) -> i32 {
    let mut args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    // An inherited marker must not reach anything started here.
    let leaked = ["ZEN_REPORT_LOCKED", "ZEN_REPORT_OUT"];
    if leaked.iter().any(|v| std::env::var_os(v).is_some()) {
        return without(&leaked, &args);
    }
    if args.first().is_some_and(|a| a == LOCKED_ARG) && args.len() > 1 {
        let _ = RESULT.set(args[1].clone());
        args.drain(..2);
    }
    let cmd = match parse_args(&args) {
        Ok(Some(c)) => c,
        Ok(None) => return 0,
        Err(e) => {
            eprint!("{USAGE}");
            eprintln!("{TOOL}: error: {e}");
            return 2;
        }
    };
    match dispatch(&args, cmd) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{TOOL}: {e}");
            2
        }
    }
}

enum Cmd {
    Tick,
    Status { json: bool },
    Run { job: String, force: bool },
    At(AtArgs),
    List { all: bool, json: bool },
    Cancel { id: String, json: bool },
}

struct AtArgs {
    when: String,
    prompt: String,
    to: Option<String>,
    expires: Option<String>,
    key: Option<String>,
    json: bool,
}

/// Argparse-like parsing: options anywhere, `--opt=value` allowed.
fn parse_args(args: &[String]) -> Res<Option<Cmd>> {
    let Some(name) = args.first() else {
        return Err("the following arguments are required: cmd".into());
    };
    if name == "-h" || name == "--help" {
        out::print(&format!(
            "{USAGE}\nScheduled chief routines.\n\npositional arguments:\n  {{tick,status,run,at,list,cancel}}\n    tick    deliver every due job\n    status  show every job\n    run     deliver one job now\n    at      add a one-shot message to a session\n    list    pending one-shots\n    cancel  cancel a pending one-shot\n"
        ));
        return Ok(None);
    }
    let (flags, valued): (&[&str], &[&str]) = match name.as_str() {
        "tick" => (&[], &[]),
        "status" | "cancel" => (&["--json"], &[]),
        "run" => (&["--force"], &[]),
        "at" => (&["--json"], &["--to", "--expires", "--key"]),
        "list" => (&["--all", "--json"], &[]),
        other => {
            return Err(format!(
                "argument cmd: invalid choice: {} (choose from 'tick', 'status', 'run', 'at', 'list', 'cancel')",
                py::repr_str(other)
            ));
        }
    };
    let mut set: Vec<&str> = Vec::new();
    let mut vals: BTreeMap<&str, String> = BTreeMap::new();
    let mut pos: Vec<String> = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        let (opt, inline) = match a.split_once('=') {
            Some((o, v)) if o.starts_with("--") => (o, Some(v.to_string())),
            _ => (a, None),
        };
        if let Some(f) = flags.iter().find(|f| **f == opt) {
            set.push(f);
        } else if let Some(v) = valued.iter().find(|f| **f == opt) {
            let value = match inline {
                Some(v) => v,
                None => {
                    i += 1;
                    args.get(i)
                        .cloned()
                        .ok_or_else(|| format!("argument {opt}: expected one argument"))?
                }
            };
            vals.insert(v, value);
        } else if a == "-h" || a == "--help" {
            out::print(USAGE);
            return Ok(None);
        } else if a.starts_with('-') && a.len() > 1 {
            return Err(format!("unrecognized arguments: {a}"));
        } else {
            pos.push(a.to_string());
        }
        i += 1;
    }
    let want = match name.as_str() {
        "run" | "cancel" => 1,
        "at" => 2,
        _ => 0,
    };
    if pos.len() < want {
        return Err("the following arguments are required".into());
    }
    if pos.len() > want {
        return Err(format!("unrecognized arguments: {}", pos[want..].join(" ")));
    }
    let has = |f: &str| set.contains(&f);
    let mut pos = pos.into_iter();
    Ok(Some(match name.as_str() {
        "tick" => Cmd::Tick,
        "status" => Cmd::Status {
            json: has("--json"),
        },
        "run" => Cmd::Run {
            job: pos.next().unwrap_or_default(),
            force: has("--force"),
        },
        "at" => Cmd::At(AtArgs {
            when: pos.next().unwrap_or_default(),
            prompt: pos.next().unwrap_or_default(),
            to: vals.get("--to").cloned(),
            expires: vals.get("--expires").cloned(),
            key: vals.get("--key").cloned(),
            json: has("--json"),
        }),
        "list" => Cmd::List {
            all: has("--all"),
            json: has("--json"),
        },
        _ => Cmd::Cancel {
            id: pos.next().unwrap_or_default(),
            json: has("--json"),
        },
    }))
}

/// Starts this command over without `vars`; returns only when that fails.
fn without(vars: &[&str], args: &[String]) -> i32 {
    let Ok(exe) = std::env::current_exe().and_then(|p| p.canonicalize()) else {
        eprintln!("{TOOL}: cannot find my own executable");
        return 2;
    };
    let mut cmd = Command::new(exe);
    cmd.arg("report").args(args);
    for v in vars {
        cmd.env_remove(v);
    }
    let e = cmd.exec();
    eprintln!("{TOOL}: cannot restart: {e}");
    2
}

fn under_lock() -> bool {
    RESULT.get().is_some()
}

fn dispatch(argv: &[String], cmd: Cmd) -> Res<i32> {
    match cmd {
        Cmd::List { all, json } => return once::list(all, json),
        Cmd::At(a) => {
            return if under_lock() {
                once::add(&a)
            } else {
                Ok(locked(argv))
            };
        }
        Cmd::Cancel { id, json } => {
            return if under_lock() {
                once::cancel(&id, json)
            } else {
                Ok(locked(argv))
            };
        }
        _ => {}
    }
    let jobs = load_jobs()?;
    let state_path = cache_dir().join("state.json");
    if let Cmd::Status { json } = cmd {
        return status(&jobs, &state_path, json);
    }
    if !under_lock() {
        if matches!(cmd, Cmd::Tick) && !anything_due(&jobs, &state_path)? {
            return Ok(0);
        }
        return Ok(locked(argv));
    }
    if let Cmd::Run { job, force } = cmd {
        return run_one(&jobs, &state_path, &job, force);
    }
    let a = tick(&jobs, &state_path)?;
    let b = once::tick(&once::path())?;
    Ok(a.max(b))
}

// ---------------------------------------------------------------- clock, io

fn cache_dir() -> PathBuf {
    paths::home().join(".cache/zen/report")
}

fn now() -> Res<NaiveDateTime> {
    match std::env::var("ZEN_REPORT_NOW") {
        Ok(p) if !p.is_empty() => ztime::parse_iso(&p)
            .map(|(t, _)| t)
            .ok_or_else(|| format!("Invalid isoformat string: {}", py::repr_str(&p))),
        _ => Ok(ztime::now_local()),
    }
}

fn iso(d: NaiveDateTime) -> String {
    d.format(SLOT_FMT).to_string()
}

fn iso_sec(d: NaiveDateTime) -> String {
    d.format(SEC_FMT).to_string()
}

fn pretty(s: &str) -> String {
    s.replace('T', " ")
}

fn unique_tmp(dir: &Path, prefix: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{prefix}{}-{n}", std::process::id()))
}

/// Temp file in the same dir (0600), then rename over `path`.
fn write_atomic(path: &Path, prefix: &str, text: &str) -> Res<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = unique_tmp(dir, prefix);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    drop(f);
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Keeps only the last half of a log over the cap, in place (launchd appends).
fn cap_file(path: &Path) {
    let cap = |path: &Path| -> std::io::Result<()> {
        if fs::metadata(path)?.len() <= LOG_CAP {
            return Ok(());
        }
        let mut f = OpenOptions::new().read(true).write(true).open(path)?;
        f.seek(SeekFrom::End(-i64::try_from(LOG_CAP / 2).unwrap_or(0)))?;
        let mut tail = Vec::new();
        f.read_to_end(&mut tail)?;
        let tail = match tail.iter().position(|b| *b == b'\n') {
            Some(i) => &tail[i + 1..],
            None => &tail[..],
        };
        f.seek(SeekFrom::Start(0))?;
        f.write_all(tail)?;
        f.set_len(u64::try_from(tail.len()).unwrap_or(0))
    };
    let _ = cap(path);
}

fn log(line: &str) {
    let path = cache_dir().join("report.log");
    let stamp = now().map(iso_sec).unwrap_or_default();
    let _ = fs::create_dir_all(cache_dir());
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{stamp} {line}");
    }
    cap_file(&path);
}

fn banner(job: &str, slot: &str) {
    let (title, msg) = (
        "zen-report",
        format!("{job} {slot} missed: window closed undelivered"),
    );
    let mut cmd;
    if paths::which("terminal-notifier").is_some() {
        cmd = Command::new("terminal-notifier");
        cmd.args(["-title", title, "-message", &msg]);
    } else if paths::which("osascript").is_some() {
        cmd = Command::new("osascript");
        cmd.args([
            "-e",
            &format!("display notification \"{msg}\" with title \"{title}\""),
        ]);
    } else {
        return;
    }
    let _ = sh(&mut cmd, Some(Duration::from_secs(30)));
}

fn emit(text: &str) {
    match RESULT.get() {
        Some(p) => {
            let _ = fs::write(p, format!("{text}\n"));
        }
        None => out::print(&format!("{text}\n")),
    }
}

// ---------------------------------------------------------------- durations

fn fmt_dur(secs: i64) -> String {
    let mut left = secs;
    let mut out = String::new();
    for (size, unit) in [(86400, 'd'), (3600, 'h'), (60, 'm'), (1, 's')] {
        let n = left.div_euclid(size);
        left = left.rem_euclid(size);
        if n != 0 {
            out.push_str(&format!("{n}{unit}"));
        }
    }
    if out.is_empty() { "0s".into() } else { out }
}

/// `90s`, `30m`, `4h`, `1h30m`, `2d`, in seconds.
fn parse_dur(text: &str) -> Res<i64> {
    let bad = || {
        format!(
            "bad duration {} (like 90s, 30m, 4h, 1h30m, 2d)",
            py::repr_str(text)
        )
    };
    let mut total: i64 = 0;
    let mut digits = String::new();
    let mut parts = 0;
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        let unit = match c {
            'd' => 86400,
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return Err(bad()),
        };
        let n: i64 = digits.parse().map_err(|_| bad())?;
        total = total.saturating_add(n.saturating_mul(unit));
        digits.clear();
        parts += 1;
    }
    if parts == 0 || !digits.is_empty() {
        return Err(bad());
    }
    if total <= 0 {
        return Err(format!("duration {} is zero", py::repr_str(text)));
    }
    Ok(total)
}

// ------------------------------------------------------------- job config

fn hhmm(value: Option<&Value>, what: &str) -> Res<NaiveTime> {
    if let Some(t) = value.and_then(Value::as_str).and_then(ztime::parse_clock) {
        return Ok(t);
    }
    Err(format!(
        "{what}: expected HH:MM, got {}",
        py::repr(value.unwrap_or(&Value::Null))
    ))
}

fn parse_spawn(value: Option<&Value>, jid: &str) -> Res<Option<Spawn>> {
    let default = Spawn {
        group: "me".into(),
        ..Spawn::default()
    };
    let obj = match value {
        None | Some(Value::Null) => return Ok(Some(default)),
        Some(Value::Bool(false)) => return Ok(None),
        Some(Value::Object(o)) => o,
        Some(_) => return Err(format!("{jid}.spawn: expected an object or false")),
    };
    let legacy: Vec<_> = ["model", "effort"]
        .into_iter()
        .filter(|key| obj.contains_key(*key))
        .collect();
    for (key, v) in obj {
        if legacy.contains(&key.as_str()) {
            continue;
        }
        if !["group", "directory", "note"].contains(&key.as_str()) {
            return Err(format!("{jid}.spawn: unknown key {}", py::repr_str(key)));
        }
        let ok = if key == "note" {
            v.is_boolean()
        } else {
            v.is_string()
        };
        if !ok {
            let want = if key == "note" { "bool" } else { "str" };
            return Err(format!("{jid}.spawn.{key}: expected {want}"));
        }
    }
    let text = |k: &str, d: &str| obj.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
    let out = Spawn {
        group: text("group", "me"),
        directory: text("directory", ""),
        note: obj.get("note").and_then(Value::as_bool).unwrap_or(false),
        legacy,
    };
    if out.group.is_empty() {
        return Err(format!("{jid}.spawn.group: must not be empty"));
    }
    Ok(Some(out))
}

fn load_jobs() -> Res<Vec<Job>> {
    let cfg = config::load()?;
    let raw = cfg
        .get("report")
        .and_then(|r| r.get("jobs"))
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("zen.json: report.jobs is missing or empty")?;
    let mut jobs = Vec::new();
    for item in raw {
        let Some(item) = item.as_object() else {
            return Err("report.jobs: each job must be an object".into());
        };
        let (jid, prompt) = (
            item.get("id").and_then(Value::as_str).unwrap_or(""),
            item.get("prompt").and_then(Value::as_str).unwrap_or(""),
        );
        if jid.is_empty() || prompt.is_empty() {
            return Err("report.jobs: each job needs a string id and prompt".into());
        }
        let wd = item.get("weekday").filter(|v| !v.is_null());
        let weekday = match wd {
            None => None,
            Some(v) => match v
                .as_str()
                .and_then(|s| WEEKDAYS.iter().position(|d| *d == s))
            {
                Some(i) => Some(u32::try_from(i).map_err(|e| e.to_string())?),
                None => {
                    return Err(format!(
                        "{jid}: weekday must be one of {}",
                        WEEKDAYS.join(", ")
                    ));
                }
            },
        };
        let until_raw = item.get("window_until");
        let until = if until_raw.and_then(Value::as_str) == Some("next-week") {
            None
        } else {
            Some(hhmm(until_raw, &format!("{jid}.window_until"))?)
        };
        jobs.push(Job {
            id: jid.to_string(),
            at: hhmm(item.get("at"), &format!("{jid}.at"))?,
            weekday,
            until,
            prompt: prompt.to_string(),
            spawn: parse_spawn(item.get("spawn"), jid)?,
        });
    }
    Ok(jobs)
}

// ------------------------------------------------------------------ slots

fn weekday_ok(job: &Job, day: NaiveDate) -> bool {
    job.weekday
        .is_none_or(|w| day.weekday().num_days_from_monday() == w)
}

/// The newest slot at or before `at`.
fn latest_slot(job: &Job, at: NaiveDateTime) -> Res<NaiveDateTime> {
    for back in 0..8 {
        let day = at.date() - TimeDelta::days(back);
        if !weekday_ok(job, day) {
            continue;
        }
        let slot = day.and_time(job.at);
        if slot <= at {
            return Ok(slot);
        }
    }
    Err(format!("{}: no slot found", job.id))
}

fn next_slot(job: &Job, at: NaiveDateTime) -> Res<NaiveDateTime> {
    for ahead in 0..8 {
        let day = at.date() + TimeDelta::days(ahead);
        if !weekday_ok(job, day) {
            continue;
        }
        let slot = day.and_time(job.at);
        if slot > at {
            return Ok(slot);
        }
    }
    Err(format!("{}: no slot found", job.id))
}

fn window_end(job: &Job, slot: NaiveDateTime) -> NaiveDateTime {
    let Some(until) = job.until else {
        return slot + TimeDelta::days(7);
    };
    let end = slot.date().and_time(until);
    if end > slot {
        end
    } else {
        end + TimeDelta::days(1)
    }
}

// ------------------------------------------------------------------ state

fn load_state(path: &Path) -> State {
    let parsed = fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    match parsed {
        Some(Value::Object(m)) => m.into_iter().filter(|(_, v)| v.is_object()).collect(),
        _ => State::new(),
    }
}

fn save_state(path: &Path, state: &State) -> Res<()> {
    let text = py::dumps(&Value::Object(state.clone()), Some(2));
    write_atomic(path, ".state-", &format!("{text}\n"))
}

fn entry_str<'a>(state: &'a State, job: &str, key: &str) -> Option<&'a str> {
    state.get(job)?.get(key)?.as_str()
}

fn handled(state: &State, job: &Job, slot: NaiveDateTime) -> bool {
    entry_str(state, &job.id, "slot") == Some(iso(slot).as_str())
        && entry_str(state, &job.id, "result").is_some_and(|r| HANDLED.contains(&r))
}

fn record(
    state: &mut State,
    job: &str,
    slot: NaiveDateTime,
    result: &str,
    mid: Option<&str>,
    reason: &str,
    via: &str,
) -> Res<()> {
    let mut entry = Map::new();
    entry.insert("slot".into(), json!(iso(slot)));
    entry.insert("result".into(), json!(result));
    entry.insert("at".into(), json!(iso_sec(now()?)));
    if let Some(m) = mid.filter(|m| !m.is_empty()) {
        entry.insert("id".into(), json!(m));
    }
    if !via.is_empty() {
        entry.insert("via".into(), json!(via));
    }
    if !reason.is_empty() {
        entry.insert("reason".into(), json!(reason));
    }
    state.insert(job.to_string(), Value::Object(entry));
    let mid = mid.unwrap_or("");
    let detail = if result != "sent" {
        result.to_string()
    } else if via == "spawn" {
        format!("spawned {mid}")
    } else if via == "existing" {
        format!("sent {mid} (live session already there)")
    } else {
        format!("sent {mid}")
    };
    let tail = if reason.is_empty() {
        String::new()
    } else {
        format!(": {reason}")
    };
    log(&format!("{job} {} {detail}{tail}", iso(slot)));
    Ok(())
}

// --------------------------------------------------------------- delivery

fn first_line(out: &zen_am::Out) -> Option<String> {
    let text = if out.stderr.is_empty() {
        &out.stdout
    } else {
        &out.stderr
    };
    py::splitlines(text.trim())
        .first()
        .map(|s| (*s).to_string())
}

/// `(chief message id, failure reason)`.
fn deliver(job: &Job, slot: NaiveDateTime) -> (Option<String>, String) {
    let message = format!("[zen-report] {} {}: {}", job.id, iso(slot), job.prompt);
    let r = sh(
        Command::new("zen-chief").args([&message, "--json"]),
        Some(Duration::from_secs(120)),
    );
    let out = match r {
        Ok(o) => o,
        Err(RunError::NotFound) => return (None, "zen-chief not found".into()),
        Err(RunError::TimedOut) => return (None, "zen-chief timed out".into()),
    };
    if out.code != 0 {
        let why = first_line(&out).unwrap_or_else(|| format!("zen-chief exited {}", out.code));
        return (None, why);
    }
    let mid = serde_json::from_str::<Value>(&out.stdout)
        .ok()
        .and_then(|d| d.get("id").cloned())
        .filter(|v| !v.is_null() && v != "");
    match mid {
        Some(m) => (Some(py::str_of(&m)), String::new()),
        None => (None, "zen-chief printed no message id".into()),
    }
}

fn session_label(job: &Job, slot: NaiveDateTime) -> String {
    format!("{}-{}", job.id, slot.format("%m%d"))
}

fn late_note(at: NaiveDateTime, slot: NaiveDateTime) -> (bool, String) {
    let late = (at - slot).num_seconds();
    let note = format!(" (late by {})", fmt_dur(late - late.rem_euclid(60)));
    (late >= LATE_NOTE_MIN * 60, note)
}

fn routine_prompt(job: &Job, slot: NaiveDateTime) -> Res<String> {
    let (late, note) = late_note(now()?, slot);
    Ok(format!(
        "[zen-report] {} {}{}: {}",
        job.id,
        iso(slot),
        if late { note.as_str() } else { "" },
        job.prompt
    ))
}

/// The session id in spawn's --json: top-level, or under `session`.
fn spawned_id(data: &Value) -> String {
    let inner = data.get("session").filter(|v| v.is_object());
    for source in [Some(data), inner].into_iter().flatten() {
        for key in ["session_id", "id"] {
            if let Some(s) = source
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return s.to_string();
            }
        }
    }
    String::new()
}

/// `(session id, failure reason)`: spawn the slot's routine session.
fn spawn_session(job: &Job, slot: NaiveDateTime, sp: &Spawn) -> Res<(String, String)> {
    let mut cmd = Command::new("zen-route");
    cmd.args(["spawn", "normal", "--name", &session_label(job, slot)])
        .args([
            "--group",
            &sp.group,
            "--env",
            "role-worker",
            "--saved",
            "routine",
        ]);
    if !sp.directory.is_empty() {
        cmd.args(["--directory", &sp.directory]);
    }
    cmd.args(["--prompt", &routine_prompt(job, slot)?, "--json"]);
    cmd.current_dir(paths::home());
    let out = match sh(&mut cmd, Some(Duration::from_secs(120))) {
        Ok(o) => o,
        Err(RunError::NotFound) => {
            return Ok((String::new(), "zen-route or agent-manager not found".into()));
        }
        Err(RunError::TimedOut) => return Ok((String::new(), SPAWN_TIMEOUT.into())),
    };
    if out.code != 0 {
        let why =
            first_line(&out).unwrap_or_else(|| format!("agent-manager spawn exited {}", out.code));
        return Ok((String::new(), why));
    }
    let id = serde_json::from_str::<Value>(&out.stdout)
        .map(|d| spawned_id(&d))
        .unwrap_or_default();
    if id.is_empty() {
        return Ok((
            String::new(),
            "agent-manager spawn printed no session id".into(),
        ));
    }
    Ok((id, String::new()))
}

/// Issues the session its one-use note grant; a failure only logs.
fn grant_note(job: &Job, slot: NaiveDateTime, sid: &str) -> Res<()> {
    let left = (window_end(job, slot) - now()?).num_seconds();
    let secs = left.clamp(GRANT_MIN_H * 3600, GRANT_MAX_H * 3600);
    let head = format!("{} {} note-grant failed:", job.id, iso(slot));
    let r = sh(
        Command::new("zen-inbox").args(["note-grant", sid, "--expires", &format!("{secs}s")]),
        Some(Duration::from_secs(60)),
    );
    match r {
        Err(RunError::NotFound) => {
            log(&format!(
                "{head} [Errno 2] No such file or directory: 'zen-inbox'"
            ));
        }
        Err(RunError::TimedOut) => log(&format!("{head} timed out after 60 seconds")),
        Ok(o) if o.code != 0 => {
            let why = first_line(&o).unwrap_or_else(|| o.code.to_string());
            log(&format!("{head} {why}"));
        }
        Ok(o) => log(&format!(
            "{} {} note-grant {} for {sid}",
            job.id,
            iso(slot),
            o.stdout.trim()
        )),
    }
    Ok(())
}

/// `(id of a live session with this name, failure reason)`.
fn existing_session(name: &str) -> (String, String) {
    let Some(sessions) = zen_am::list_sessions() else {
        return (String::new(), "could not list sessions".into());
    };
    let live = sessions
        .iter()
        .find(|s| zen_am::field(s, "name") == name && zen_am::is_live(s));
    (
        live.and_then(|s| s.get("id"))
            .map(py::str_of)
            .unwrap_or_default(),
        String::new(),
    )
}

fn attempt(state: &mut State, job: &Job, slot: NaiveDateTime) -> Res<bool> {
    let mut why = String::new();
    if let Some(sp) = &job.spawn {
        for key in &sp.legacy {
            log(&format!(
                "{} {} warning: spawn.{key} ignored; zen-route picks model and effort",
                job.id,
                iso(slot)
            ));
        }
        let (mut sid, w) = existing_session(&session_label(job, slot));
        why = w;
        let mut via = "existing";
        if sid.is_empty() && why.is_empty() {
            (sid, why) = spawn_session(job, slot, sp)?;
            via = "spawn";
        }
        if !sid.is_empty() {
            record(state, &job.id, slot, "sent", Some(&sid), "", via)?;
            if sp.note {
                grant_note(job, slot, &sid)?;
            }
            return Ok(true);
        }
        if why == SPAWN_TIMEOUT {
            record(
                state,
                &job.id,
                slot,
                "failed",
                None,
                &format!("spawn: {why}"),
                "",
            )?;
            return Ok(false);
        }
        log(&format!("{} {} fallback: chief ({why})", job.id, iso(slot)));
    }
    let (mid, reason) = deliver(job, slot);
    let Some(mid) = mid else {
        let reason = if why.is_empty() {
            reason
        } else {
            format!("spawn: {why}; chief: {reason}")
        };
        record(state, &job.id, slot, "failed", None, &reason, "")?;
        return Ok(false);
    };
    let via = if why.is_empty() { "" } else { "chief" };
    record(state, &job.id, slot, "sent", Some(&mid), "", via)?;
    Ok(true)
}

/// Unhandled slots: job, slot, window open.
fn due_plan<'a>(
    jobs: &'a [Job],
    state: &State,
    at: NaiveDateTime,
) -> Res<Vec<(&'a Job, NaiveDateTime, bool)>> {
    let mut plan = Vec::new();
    for job in jobs {
        let slot = latest_slot(job, at)?;
        if handled(state, job, slot) {
            continue;
        }
        plan.push((job, slot, at < window_end(job, slot)));
    }
    Ok(plan)
}

fn tick(jobs: &[Job], state_path: &Path) -> Res<i32> {
    let at = now()?;
    let mut state = load_state(state_path);
    let plan = due_plan(jobs, &state, at)?;
    let newest_daily = plan
        .iter()
        .filter(|(j, _, open)| *open && j.weekday.is_none())
        .map(|(_, s, _)| *s)
        .max();
    let latest_any = jobs
        .iter()
        .filter(|j| j.weekday.is_none())
        .map(|j| latest_slot(j, at))
        .collect::<Res<Vec<_>>>()?
        .into_iter()
        .max();
    let mut failed = false;
    for (job, slot, open) in plan {
        let was_failed = entry_str(&state, &job.id, "slot") == Some(iso(slot).as_str())
            && entry_str(&state, &job.id, "result") == Some("failed");
        if job.until.is_none()
            && job.weekday.is_some()
            && !state.contains_key(&job.id)
            && at - slot > TimeDelta::hours(1)
        {
            record(&mut state, &job.id, slot, "stale", None, "new job", "")?;
        } else if open && job.weekday.is_none() && Some(slot) != newest_daily {
            record(&mut state, &job.id, slot, "stale", None, "superseded", "")?;
        } else if open {
            failed |= !attempt(&mut state, job, slot)?;
        } else if was_failed
            || (state.contains_key(&job.id) && !latest_any.is_some_and(|l| l > slot))
        {
            record(&mut state, &job.id, slot, "missed", None, "", "")?;
            banner(&job.id, &iso(slot));
        } else {
            record(&mut state, &job.id, slot, "stale", None, "superseded", "")?;
        }
        save_state(state_path, &state)?;
    }
    Ok(i32::from(failed))
}

fn describe(entry: &Map<String, Value>) -> String {
    let get = |k: &str| entry.get(k).map(py::str_of);
    let result = get("result").unwrap_or_else(|| "?".into());
    let id = get("id").unwrap_or_else(|| "?".into());
    let via = entry.get("via").and_then(Value::as_str);
    if result == "sent" && matches!(via, Some("spawn" | "existing")) {
        return format!("spawned {id}");
    }
    if result == "sent" {
        let suffix = if via == Some("chief") {
            " (fallback: chief)"
        } else {
            ""
        };
        return format!("sent {id}{suffix}");
    }
    match entry.get("reason").filter(|r| py::truthy(Some(r))) {
        Some(r) if result == "failed" => format!("{result}: {}", py::str_of(r)),
        _ => result,
    }
}

fn status(jobs: &[Job], state_path: &Path, as_json: bool) -> Res<i32> {
    let at = now()?;
    let state = load_state(state_path);
    let mut rows = Vec::new();
    for job in jobs {
        if let Some(sp) = &job.spawn {
            for key in &sp.legacy {
                eprintln!(
                    "{TOOL}: {}.spawn.{key} ignored; remove it from ~/.config/zen/config.json",
                    job.id
                );
            }
        }
        let e = state.get(&job.id).and_then(Value::as_object);
        let get = |k: &str| e.and_then(|e| e.get(k)).cloned().unwrap_or(Value::Null);
        rows.push(json!({
            "job": job.id,
            "next": iso(next_slot(job, at)?),
            "last_slot": get("slot"),
            "result": e.filter(|e| !e.is_empty()).map_or(Value::Null, |e| json!(describe(e))),
            "at": get("at"),
        }));
    }
    let once_jobs = match once::load(&once::path()) {
        Ok((_, j)) => j,
        Err(e) => {
            eprintln!("{TOOL}: {e}");
            Vec::new()
        }
    };
    let mut pending: Vec<&once::Once> =
        once_jobs.iter().filter(|j| j.status == "pending").collect();
    pending.sort_by_key(|j| j.sort_key());
    let next = pending.first();
    if as_json {
        let once = json!({
            "pending": pending.len(),
            "next": next.map_or(Value::Null, |j| json!({"id": j.id, "due": j.due, "to": j.to_name})),
        });
        rows.push(json!({"job": "once", "once": once}));
        out::print(&format!("{}\n", py::dumps(&Value::Array(rows), Some(2))));
        return Ok(0);
    }
    for r in &rows {
        let s = |k: &str| r[k].as_str().filter(|s| !s.is_empty());
        let line = format!(
            "{:<10} next {}  last {}  {}  {}",
            s("job").unwrap_or(""),
            s("next").unwrap_or(""),
            s("last_slot").unwrap_or("-"),
            s("result").unwrap_or("-"),
            s("at").unwrap_or("")
        );
        out::print(&format!("{}\n", line.trim_end()));
    }
    match next {
        Some(n) => out::print(&format!(
            "once: {} pending, next {} -> {}\n",
            pending.len(),
            pretty(&n.due),
            n.to_name
        )),
        None => out::print("once: none\n"),
    }
    Ok(0)
}

fn run_one(jobs: &[Job], state_path: &Path, job_id: &str, force: bool) -> Res<i32> {
    let Some(job) = jobs.iter().find(|j| j.id == job_id) else {
        eprintln!("{TOOL}: unknown job {}", py::repr_str(job_id));
        return Ok(2);
    };
    let slot = latest_slot(job, now()?)?;
    let mut state = load_state(state_path);
    if !force && handled(&state, job, slot) {
        eprintln!(
            "{TOOL}: {} {} already {} (--force)",
            job.id,
            iso(slot),
            entry_str(&state, &job.id, "result").unwrap_or("")
        );
        return Ok(1);
    }
    if force && job.spawn.is_some() {
        let (sid, _) = existing_session(&session_label(job, slot));
        if !sid.is_empty() {
            eprintln!(
                "{TOOL}: {} refused: live session {sid} already runs today's slot",
                job.id
            );
            return Ok(1);
        }
    }
    let ok = attempt(&mut state, job, slot)?;
    save_state(state_path, &state)?;
    Ok(i32::from(!ok))
}

/// Lock-free peek: an unhandled recurring slot or a due one-shot.
fn anything_due(jobs: &[Job], state_path: &Path) -> Res<bool> {
    let at = now()?;
    if !due_plan(jobs, &load_state(state_path), at)?.is_empty() {
        return Ok(true);
    }
    match once::load(&once::path()) {
        Ok((_, list)) => Ok(!once::due(&list, at).is_empty()),
        Err(_) => Ok(true),
    }
}

/// Re-runs the command under zen-lock so overlapping runs never double-send;
/// a command's result comes back through a file, the lock's output on stderr.
fn locked(argv: &[String]) -> i32 {
    cap_file(&cache_dir().join("launchd.log"));
    let Ok(exe) = std::env::current_exe().and_then(|p| p.canonicalize()) else {
        eprintln!("{TOOL}: cannot find my own executable");
        return 2;
    };
    let result = unique_tmp(&std::env::temp_dir(), "zen-report-out-");
    if File::create(&result).is_err() {
        eprintln!("{TOOL}: cannot create a temp file");
        return 2;
    }
    let mut cmd = Command::new("zen-lock");
    cmd.args(["report", "--wait", "30", "--"])
        .arg(&exe)
        .arg("report")
        .arg(LOCKED_ARG)
        .arg(&result)
        .args(argv);
    let r = sh(&mut cmd, None);
    let body = fs::read_to_string(&result).unwrap_or_default();
    let _ = fs::remove_file(&result);
    out::print(&body);
    let Ok(r) = r else {
        eprintln!("{TOOL}: zen-lock not found");
        return 127;
    };
    let first = argv.first().map(String::as_str);
    if matches!(first, Some("at" | "cancel")) || (first == Some("run") && r.code != 0) {
        let mut lines = py::splitlines(&r.stdout);
        lines.pop();
        if !lines.is_empty() {
            eprintln!("{}", lines.join("\n"));
        }
    } else {
        out::print(&r.stdout);
    }
    eprint!("{}", r.stderr);
    if r.code == 75 { 1 } else { r.code }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(weekday: Option<u32>, until: Option<NaiveTime>) -> Job {
        Job {
            id: "j".into(),
            at: NaiveTime::from_hms_opt(9, 0, 0).unwrap_or_default(),
            weekday,
            until,
            prompt: "p".into(),
            spawn: None,
        }
    }

    fn dt(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, SLOT_FMT).unwrap_or_default()
    }

    #[test]
    fn slots_daily_and_weekly() {
        let daily = job(None, None);
        assert_eq!(
            latest_slot(&daily, dt("2026-12-18T08:00")),
            Ok(dt("2026-12-17T09:00"))
        );
        assert_eq!(
            latest_slot(&daily, dt("2026-12-18T09:00")),
            Ok(dt("2026-12-18T09:00"))
        );
        assert_eq!(
            next_slot(&daily, dt("2026-12-18T09:00")),
            Ok(dt("2026-12-19T09:00"))
        );
        // 2026-12-18 is a Friday
        let mon = job(Some(0), None);
        assert_eq!(
            latest_slot(&mon, dt("2026-12-18T12:00")),
            Ok(dt("2026-12-14T09:00"))
        );
        assert_eq!(
            next_slot(&mon, dt("2026-12-18T12:00")),
            Ok(dt("2026-12-21T09:00"))
        );
    }

    #[test]
    fn window_ends() {
        let t = |h| NaiveTime::from_hms_opt(h, 0, 0);
        let slot = dt("2026-12-18T09:00");
        assert_eq!(window_end(&job(None, t(12)), slot), dt("2026-12-18T12:00"));
        assert_eq!(window_end(&job(None, t(8)), slot), dt("2026-12-19T08:00"));
        assert_eq!(
            window_end(&job(Some(4), None), slot),
            dt("2026-12-25T09:00")
        );
    }

    #[test]
    fn durations() {
        assert_eq!(parse_dur("1h30m"), Ok(5400));
        assert_eq!(parse_dur("2d"), Ok(172_800));
        assert!(parse_dur("0s").is_err());
        assert!(parse_dur("5").is_err());
        assert!(parse_dur("").is_err());
        assert!(parse_dur("1x").is_err());
        assert_eq!(fmt_dur(5400), "1h30m");
        assert_eq!(fmt_dur(0), "0s");
        assert_eq!(fmt_dur(90_061), "1d1h1m1s");
    }

    #[test]
    fn late_notes_round_down_to_minutes() {
        let (late, note) = late_note(dt("2026-12-18T09:45"), dt("2026-12-18T09:00"));
        assert!(late);
        assert_eq!(note, " (late by 45m)");
        assert!(!late_note(dt("2026-12-18T09:05"), dt("2026-12-18T09:00")).0);
    }

    #[test]
    fn spawn_config_rules() {
        let ok = parse_spawn(Some(&json!({"note": true})), "j");
        assert!(matches!(ok, Ok(Some(s)) if s.note && s.group == "me"));
        assert!(matches!(parse_spawn(Some(&json!(false)), "j"), Ok(None)));
        assert!(parse_spawn(Some(&json!({"x": 1})), "j").is_err());
        assert!(parse_spawn(Some(&json!({"note": "y"})), "j").is_err());
        assert!(parse_spawn(Some(&json!({"group": ""})), "j").is_err());
        let legacy = parse_spawn(Some(&json!({"effort": null, "model": [4]})), "j");
        assert!(matches!(legacy, Ok(Some(s)) if s.legacy == ["model", "effort"]));
        assert!(parse_spawn(Some(&json!({"legacy": []})), "j").is_err());
    }
}
