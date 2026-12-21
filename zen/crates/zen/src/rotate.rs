//! zen-rotate: restart a long-running agent session in place from a handoff
//! note it writes itself (port of scripts/rotate.py). The session id never
//! changes: the conversation is cleared with a typed /clear and resumed from
//! the note. State files and their formats are the old tool's, so both can
//! take turns.

mod text;

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Number, Value};
use zen_am::transcript::{assistant_message, last_end_turn, records, text_of, transcript_path};
use zen_am::{Session, field, find_session, is_live, list_sessions, run as run_proc};
use zen_core::time::{iso_epoch, local_from_epoch};
use zen_core::{config, paths, py};

use text::{
    DEFER, MAX_REQUESTS, NOTE_MAX, READY, SECTIONS, cancel_text, fmt_span, iso, marker_of,
    note_sections, prompt_state, request_text, rerequest_text, resume_text,
};

const GROUP: &str = "chief";
const PROTECTED: [&str; 2] = ["chief", "orchestrator"];
const TMUX_SOCKET: &str = "agentmgr";
const REST_STATUSES: [&str; 2] = ["finished", "idle"];
const SENDER: &str = "zen-rotate";
const NOTES_KEPT: usize = 30;
const MAX_MISSES: i64 = 2;
const REQUEST_TIMEOUT: f64 = 20.0 * 60.0;
const CLEAR_BACKOFF: f64 = 60.0 * 60.0;
const PAUSE_AFTER: i64 = 3;
const PANE_TAIL: usize = 15;

struct RotateError(String);

type R<T> = Result<T, RotateError>;

fn err<T>(msg: impl Into<String>) -> R<T> {
    Err(RotateError(msg.into()))
}

// --- clock, paths ---------------------------------------------------------

fn parse_stamp(value: &str) -> Option<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .or_else(|| iso_epoch(value))
}

fn pinned_clock() -> R<Option<f64>> {
    match std::env::var("ZEN_ROTATE_NOW")
        .ok()
        .filter(|v| !v.is_empty())
    {
        None => Ok(None),
        Some(v) => match parse_stamp(&v) {
            Some(t) => Ok(Some(t)),
            None => err(format!("ZEN_ROTATE_NOW: bad time {}", py::repr_str(&v))),
        },
    }
}

fn now() -> f64 {
    if let Ok(Some(t)) = pinned_clock() {
        return t;
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn state_dir() -> PathBuf {
    match std::env::var_os("ZEN_ROTATE_STATE").filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => paths::home().join(".cache/zen/rotate"),
    }
}

fn handoff_dir(key: &str) -> PathBuf {
    paths::home()
        .join(".cache/zen/handoff")
        .join(key.replace(':', "-"))
}

fn marker_path(session_id: &str) -> PathBuf {
    state_dir().join(format!("clearing-{session_id}"))
}

fn ensure_state_dir() -> PathBuf {
    let dir = state_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    dir
}

fn chmod(path: &Path, mode: u32) {
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

// --- config ---------------------------------------------------------------

struct RoleConfig {
    enabled: bool,
    quiet_minutes: f64,
}

struct Config {
    hours: f64,
    defer_minutes: f64,
    roles: Vec<(String, RoleConfig)>,
}

impl Config {
    fn role(&self, name: &str) -> Option<&RoleConfig> {
        self.roles.iter().find(|(n, _)| n == name).map(|(_, r)| r)
    }
}

fn g(x: f64) -> String {
    format!("{x}")
}

fn number(value: Option<&Value>, default: f64, what: &str, minimum: f64) -> R<f64> {
    let Some(v) = value else {
        return Ok(default);
    };
    let n = match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        other => {
            return err(format!(
                "{what}: expected a number, got {}",
                py::repr(other)
            ));
        }
    };
    if n < minimum {
        return err(format!(
            "{what}: must be at least {}, got {}",
            g(minimum),
            py::repr(v)
        ));
    }
    Ok(n)
}

fn load_config() -> R<Config> {
    let merged = config::load().map_err(RotateError)?;
    let Some(raw) = merged.get("rotate").and_then(Value::as_object) else {
        return err("zen.json: rotate is missing");
    };
    let hours = number(raw.get("hours"), 6.0, "rotate.hours", 0.01)?;
    let defer_minutes = number(raw.get("defer_minutes"), 30.0, "rotate.defer_minutes", 0.0)?;
    let Some(raw_roles) = raw.get("roles").and_then(Value::as_object) else {
        return err("zen.json: rotate.roles is missing");
    };
    let mut roles = Vec::new();
    for (name, entry) in raw_roles {
        let Some(entry) = entry.as_object() else {
            return err(format!("rotate.roles.{name}: expected an object"));
        };
        let enabled = match entry.get("enabled") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return err(format!(
                    "rotate.roles.{name}.enabled: expected true or false"
                ));
            }
        };
        let quiet_minutes = number(
            entry.get("quiet_minutes"),
            0.0,
            &format!("rotate.roles.{name}.quiet_minutes"),
            0.0,
        )?;
        roles.push((
            name.clone(),
            RoleConfig {
                enabled,
                quiet_minutes,
            },
        ));
    }
    Ok(Config {
        hours,
        defer_minutes,
        roles,
    })
}

// --- state ----------------------------------------------------------------

/// A JSON number that keeps Python's int/float distinction in the state file.
#[derive(Clone, Copy)]
enum Num {
    I(i64),
    F(f64),
}

impl Num {
    fn f(self) -> f64 {
        match self {
            Num::I(i) => i.to_string().parse().unwrap_or(0.0),
            Num::F(f) => f,
        }
    }

    fn value(self) -> Value {
        match self {
            Num::I(i) => Value::from(i),
            Num::F(f) => Number::from_f64(f).map_or(Value::Null, Value::Number),
        }
    }

    fn of(v: Option<&Value>) -> Num {
        match v {
            Some(Value::Number(n)) => match n.as_i64() {
                Some(i) => Num::I(i),
                None => Num::F(n.as_f64().unwrap_or(0.0)),
            },
            _ => Num::I(0),
        }
    }
}

#[derive(Clone)]
struct Cycle {
    phase: String,
    session: String,
    conversation: String,
    saved: String,
    note: String,
    requests: i64,
    misses: i64,
    requested_at: Num,
    base_uuid: String,
    age: Num,
    backoff_until: Num,
    cancels: i64,
    paused: bool,
    block: String,
    last_rotation: Num,
    last_note: String,
    last_cancel: String,
}

impl Default for Cycle {
    fn default() -> Self {
        Cycle {
            phase: "idle".into(),
            session: String::new(),
            conversation: String::new(),
            saved: String::new(),
            note: String::new(),
            requests: 0,
            misses: 0,
            requested_at: Num::I(0),
            base_uuid: String::new(),
            age: Num::I(0),
            backoff_until: Num::I(0),
            cancels: 0,
            paused: false,
            block: String::new(),
            last_rotation: Num::I(0),
            last_note: String::new(),
            last_cancel: String::new(),
        }
    }
}

impl Cycle {
    fn in_flight(&self) -> bool {
        self.phase != "idle"
    }

    fn from_value(m: &Map<String, Value>) -> Cycle {
        let d = Cycle::default();
        let s = |k: &str, dflt: &str| m.get(k).map_or_else(|| dflt.to_string(), py::str_of);
        let i = |k: &str| match Num::of(m.get(k)) {
            Num::I(i) => i,
            Num::F(f) => f.trunc().to_string().parse().unwrap_or(0),
        };
        Cycle {
            phase: s("phase", &d.phase),
            session: s("session", ""),
            conversation: s("conversation", ""),
            saved: s("saved", ""),
            note: s("note", ""),
            requests: i("requests"),
            misses: i("misses"),
            requested_at: Num::of(m.get("requested_at")),
            base_uuid: s("base_uuid", ""),
            age: Num::of(m.get("age")),
            backoff_until: Num::of(m.get("backoff_until")),
            cancels: i("cancels"),
            paused: py::truthy(m.get("paused")),
            block: s("block", ""),
            last_rotation: Num::of(m.get("last_rotation")),
            last_note: s("last_note", ""),
            last_cancel: s("last_cancel", ""),
        }
    }

    fn to_value(&self) -> Value {
        let mut m = Map::new();
        let mut put = |k: &str, v: Value| {
            m.insert(k.to_string(), v);
        };
        put("phase", self.phase.clone().into());
        put("session", self.session.clone().into());
        put("conversation", self.conversation.clone().into());
        put("saved", self.saved.clone().into());
        put("note", self.note.clone().into());
        put("requests", self.requests.into());
        put("misses", self.misses.into());
        put("requested_at", self.requested_at.value());
        put("base_uuid", self.base_uuid.clone().into());
        put("age", self.age.value());
        put("backoff_until", self.backoff_until.value());
        put("cancels", self.cancels.into());
        put("paused", self.paused.into());
        put("block", self.block.clone().into());
        put("last_rotation", self.last_rotation.value());
        put("last_note", self.last_note.clone().into());
        put("last_cancel", self.last_cancel.clone().into());
        Value::Object(m)
    }
}

#[derive(Default)]
struct State {
    cycles: Vec<(String, Cycle)>,
}

impl State {
    fn idx(&mut self, key: &str) -> usize {
        match self.cycles.iter().position(|(k, _)| k == key) {
            Some(i) => i,
            None => {
                self.cycles.push((key.to_string(), Cycle::default()));
                self.cycles.len() - 1
            }
        }
    }

    /// The cycle for `key`, created idle when absent.
    fn cycle(&mut self, key: &str) -> &mut Cycle {
        let i = self.idx(key);
        &mut self.cycles[i].1
    }

    fn get(&self, key: &str) -> Option<&Cycle> {
        self.cycles.iter().find(|(k, _)| k == key).map(|(_, c)| c)
    }

    fn remove(&mut self, key: &str) {
        self.cycles.retain(|(k, _)| k != key);
    }
}

fn state_path() -> PathBuf {
    state_dir().join("state.json")
}

fn load_state() -> R<State> {
    let path = state_path();
    let mut state = State::default();
    if !path.exists() {
        return Ok(state);
    }
    let text =
        fs::read_to_string(&path).map_err(|e| RotateError(format!("{}: {e}", path.display())))?;
    let raw: Value =
        serde_json::from_str(&text).map_err(|e| RotateError(format!("{}: {e}", path.display())))?;
    let Some(raw) = raw.as_object() else {
        return err(format!("{}: not a JSON object", path.display()));
    };
    for (key, entry) in raw {
        if let Some(m) = entry.as_object() {
            state.cycles.push((key.clone(), Cycle::from_value(m)));
        }
    }
    Ok(state)
}

fn save_state(state: &State) {
    let path = state_path();
    let _ = fs::create_dir_all(state_dir());
    let tmp = path.with_extension("tmp");
    let value: Map<String, Value> = state
        .cycles
        .iter()
        .map(|(k, c)| (k.clone(), c.to_value()))
        .collect();
    if fs::write(&tmp, py::dumps(&Value::Object(value), Some(1))).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

/// Some(file) when this process holds the flock; it ends with the file.
fn lock() -> Option<File> {
    let dir = ensure_state_dir();
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(dir.join("lock"))
        .ok()?;
    file.try_lock().ok().map(|()| file)
}

fn log(message: &str) {
    let t = local_from_epoch(now());
    let line = format!("{} {message}", t.format("%H:%M"));
    zen_core::out::print(&format!("{line}\n"));
    let path = ensure_state_dir().join("rotate.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {line}", t.format("%Y-%m-%d"));
    }
}

// --- external commands ------------------------------------------------------

/// `(exit code, stdout)`; 127 when the binary is missing.
fn run_cmd(argv: &[&str]) -> (i32, String) {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]);
    match run_proc(&mut cmd, None) {
        Ok(out) => (out.code, out.stdout),
        Err(_) => (127, String::new()),
    }
}

fn pane_target(session_id: &str) -> String {
    format!("am_{session_id}")
}

fn capture_pane(session_id: &str) -> Option<String> {
    let target = pane_target(session_id);
    let (code, out) = run_cmd(&[
        "tmux",
        "-L",
        TMUX_SOCKET,
        "capture-pane",
        "-p",
        "-t",
        &target,
    ]);
    (code == 0).then_some(out)
}

fn type_clear(session_id: &str) -> bool {
    let target = pane_target(session_id);
    run_cmd(&[
        "tmux",
        "-L",
        TMUX_SOCKET,
        "send-keys",
        "-t",
        &target,
        "/clear",
        "Enter",
    ])
    .0 == 0
}

/// Queues a message; "" on success, else why it failed (also logged).
fn send(session_id: &str, message: &str) -> String {
    let attempt = |extra: &[&str]| {
        let mut cmd = Command::new("agent-manager");
        cmd.args(["send", session_id, message]).args(extra);
        run_proc(&mut cmd, None)
    };
    // A caller that has a session is refused a sender name; a failed send
    // delivers nothing, so the plain retry cannot send twice.
    let mut r = attempt(&["--from", SENDER]);
    if matches!(&r, Ok(o) if o.code != 0) {
        r = attempt(&[]);
    }
    let error = match r {
        Err(_) => "agent-manager not found".to_string(),
        Ok(o) if o.code == 0 => return String::new(),
        Ok(o) => {
            let squashed = o.stderr.split_whitespace().collect::<Vec<_>>().join(" ");
            let cut: String = squashed.chars().take(300).collect();
            if cut.is_empty() {
                format!("exit {}", o.code)
            } else {
                cut
            }
        }
    };
    log(&format!("send to {session_id} failed: {error}"));
    error
}

/// "" when no approved prod action is open, else why the restart waits.
fn open_approvals() -> String {
    let (code, out) = run_cmd(&["zen-inbox", "approval", "open"]);
    match code {
        1 => String::new(),
        0 => {
            let ids: Vec<&str> = out
                .lines()
                .filter_map(|l| l.split_whitespace().next())
                .collect();
            format!("approved prod action open ({})", ids.join(", "))
        }
        c => format!("zen-inbox approval open failed (exit {c})"),
    }
}

// --- transcripts -------------------------------------------------------------

fn transcript(session: &Session) -> Option<PathBuf> {
    transcript_path(session, None).filter(|p| p.exists())
}

fn first_timestamp(path: &Path) -> Option<f64> {
    let text = String::from_utf8_lossy(&fs::read(path).ok()?).into_owned();
    text.split(['\n', '\r']).find_map(|line| {
        let rec: Value = serde_json::from_str(line).ok()?;
        parse_stamp(rec.as_object()?.get("timestamp")?.as_str()?)
    })
}

fn session_age(session: &Session) -> Option<f64> {
    let started = first_timestamp(&transcript(session)?)?;
    Some((now() - started).max(0.0))
}

/// `(uuid, text)` of every end_turn assistant message, oldest first.
fn end_turns(path: &Path) -> Vec<(String, String)> {
    let recs = records(path);
    let mut texts: HashMap<String, Vec<String>> = HashMap::new();
    let mut out = Vec::new();
    for (i, rec) in recs.iter().enumerate() {
        let Some(msg) = assistant_message(rec) else {
            continue;
        };
        let msg_id = msg
            .get("id")
            .filter(|v| py::truthy(Some(v)))
            .map_or_else(|| format!("rec-{i}"), py::str_of);
        let parts = texts.entry(msg_id).or_default();
        parts.push(text_of(msg));
        if msg.get("stop_reason").and_then(Value::as_str) == Some("end_turn") {
            let text = parts
                .iter()
                .filter(|p| !p.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            let uuid = rec.get("uuid").map_or_else(|| i.to_string(), py::str_of);
            out.push((uuid, text.trim().to_string()));
        }
    }
    out
}

/// End turns after `base_uuid`; None when it is no longer there.
fn turns_since(path: &Path, base_uuid: &str) -> Option<Vec<(String, String)>> {
    let turns = end_turns(path);
    if base_uuid.is_empty() {
        return Some(turns);
    }
    let i = turns.iter().position(|(u, _)| u == base_uuid)?;
    Some(turns[i + 1..].to_vec())
}

// --- handoff notes -------------------------------------------------------------

fn gitleaks_problem(path: &Path) -> String {
    let config = paths::repo().join("git/gitleaks.toml");
    let (code, _) = run_cmd(&[
        "gitleaks",
        "dir",
        &path.to_string_lossy(),
        "--config",
        &config.to_string_lossy(),
        "--redact",
        "--no-banner",
        "--exit-code",
        "3",
    ]);
    match code {
        0 => String::new(),
        3 => "gitleaks found a secret; name it by where it lives instead".into(),
        127 => "gitleaks not found (brew install gitleaks / sudo pacman -S gitleaks)".into(),
        c => format!("gitleaks exited {c}"),
    }
}

/// Problems with a handoff note; empty when it is valid. Sets it to 0600.
fn check_note(path: &Path) -> Vec<String> {
    if !path.is_file() {
        return vec![format!("no note at {}", path.display())];
    }
    chmod(path, 0o600);
    let text = String::from_utf8_lossy(&fs::read(path).unwrap_or_default()).into_owned();
    let mut problems = Vec::new();
    let len = text.chars().count();
    if len > NOTE_MAX {
        problems.push(format!("{len} characters, over the {NOTE_MAX} limit"));
    }
    let sections = note_sections(&text);
    for (title, _) in SECTIONS {
        match sections.get(title) {
            None => problems.push(format!("missing heading '## {title}'")),
            Some(body) if body.trim().is_empty() => {
                problems.push(format!("section '## {title}' is empty (write none)"));
            }
            Some(_) => {}
        }
    }
    let leak = gitleaks_problem(path);
    if !leak.is_empty() {
        problems.push(leak);
    }
    problems
}

fn new_note_path(key: &str) -> PathBuf {
    let dir = handoff_dir(key);
    let _ = fs::create_dir_all(&dir);
    chmod(&dir, 0o700);
    let stamp = local_from_epoch(now()).format("%Y%m%d-%H%M%S");
    dir.join(format!("{stamp}.md"))
}

fn prune_notes(key: &str) {
    let mut notes: Vec<PathBuf> = fs::read_dir(handoff_dir(key))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    notes.sort();
    let excess = notes.len().saturating_sub(NOTES_KEPT);
    for old in &notes[..excess] {
        let _ = fs::remove_file(old);
    }
}

/// The saved prompt `name` from agent-manager, or "" when unavailable.
fn preset_text(name: &str) -> String {
    let out = ensure_state_dir().join("presets.json");
    let timeout = Duration::try_from_secs_f64(env_seconds("ZEN_ROTATE_EXPORT_TIMEOUT", 30.0))
        .unwrap_or(Duration::from_secs(30));
    let mut cmd = Command::new("agent-manager");
    cmd.args(["export", "--presets"]).arg(&out);
    let ok = run_proc(&mut cmd, Some(timeout)).is_ok_and(|r| r.code == 0);
    let data: Option<Value> = ok
        .then(|| fs::read_to_string(&out).ok())
        .flatten()
        .and_then(|t| serde_json::from_str(&t).ok());
    let _ = fs::remove_file(&out);
    data.and_then(|d| {
        d.get("presets")?.as_array()?.iter().find_map(|p| {
            (p.get("name")?.as_str()? == name)
                .then(|| p.get("instructions")?.as_str().map(str::to_string))
                .flatten()
        })
    })
    .unwrap_or_default()
}

/// Path of the preset file next to the role's notes, "" without a preset.
fn write_preset(key: &str, saved: &str) -> String {
    let text = if saved.is_empty() {
        String::new()
    } else {
        preset_text(saved)
    };
    if text.is_empty() {
        return String::new();
    }
    let dir = handoff_dir(key);
    let path = dir.join("preset.txt");
    let result = fs::create_dir_all(&dir)
        .and_then(|()| fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)))
        .and_then(|()| fs::write(&path, &text))
        .and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(0o600)));
    match result {
        Ok(()) => path.to_string_lossy().into_owned(),
        Err(e) => {
            log(&format!("could not write the preset file for {key}: {e}"));
            String::new()
        }
    }
}

// --- the cycle ------------------------------------------------------------------

fn need_sessions() -> R<Vec<Session>> {
    match list_sessions() {
        Some(s) => Ok(s),
        None => err("agent-manager sessions failed"),
    }
}

fn role_session<'a>(name: &str, sessions: &'a [Session]) -> Result<&'a Session, String> {
    let live: Vec<&Session> = sessions
        .iter()
        .filter(|s| field(s, "name") == name && field(s, "group") == GROUP && is_live(s))
        .collect();
    match live.as_slice() {
        [] => Err(format!("no live session named {name} in group {GROUP}")),
        [one] => Ok(one),
        many => Err(format!(
            "{} live sessions named {name} in group {GROUP}",
            many.len()
        )),
    }
}

fn cycle_session<'a>(key: &str, cycle: &Cycle, sessions: &'a [Session]) -> Option<&'a Session> {
    let found = match key.strip_prefix("session:") {
        Some(id) => find_session(id, sessions),
        None => role_session(key, sessions).ok(),
    }?;
    if !is_live(found) {
        return None;
    }
    if !cycle.session.is_empty() && field(found, "id") != cycle.session {
        return None;
    }
    Some(found)
}

fn conversation_of(s: &Session) -> String {
    s.get("agent_session_id")
        .filter(|v| py::truthy(Some(v)))
        .map(py::str_of)
        .unwrap_or_default()
}

fn id_of(s: &Session) -> String {
    s.get("id").map(py::str_of).unwrap_or_else(|| "None".into())
}

fn status_block(session: &Session) -> String {
    let status = zen_am::status(session);
    if REST_STATUSES.contains(&status.as_str()) {
        String::new()
    } else {
        format!(
            "status is {}",
            if status.is_empty() {
                "unknown"
            } else {
                &status
            }
        )
    }
}

/// Why the session is not at rest; "" when it is.
fn rest_block(session: &Session, quiet_seconds: f64) -> String {
    let status = status_block(session);
    if !status.is_empty() {
        return status;
    }
    let tool = session
        .get("tool")
        .map_or_else(|| "claude".to_string(), py::str_of);
    if tool != "claude" {
        return format!("tool is {tool}, not claude");
    }
    if quiet_seconds > 0.0
        && let Some(path) = transcript(session)
        && let Ok(modified) = fs::metadata(&path).and_then(|m| m.modified())
    {
        let mtime = modified
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let idle = now() - mtime;
        if idle < quiet_seconds {
            return format!(
                "transcript written {} ago, needs {} quiet",
                fmt_span(idle.max(0.0)),
                fmt_span(quiet_seconds)
            );
        }
    }
    let Some(screen) = capture_pane(&id_of(session)) else {
        return "pane unreadable".into();
    };
    match prompt_state(&screen) {
        "text" => "text typed in the prompt".into(),
        "none" => "a dialog is open or the prompt is not showing".into(),
        _ => open_approvals(),
    }
}

/// Why a new session listing forbids the clear; "" when it does not.
fn fresh_block(key: &str, cycle: &Cycle) -> R<String> {
    let sessions = need_sessions()?;
    let Some(session) = cycle_session(key, cycle, &sessions) else {
        return Ok("the session is gone".into());
    };
    if conversation_of(session) != cycle.conversation {
        return Ok("the conversation changed".into());
    }
    Ok(status_block(session))
}

fn gate_block(cycle: &Cycle) -> String {
    if cycle.paused {
        return "paused after 3 cancelled restarts (zen-rotate resume)".into();
    }
    if cycle.backoff_until.f() > now() {
        return format!(
            "backoff for {} more",
            fmt_span(cycle.backoff_until.f() - now())
        );
    }
    String::new()
}

fn start_cycle(key: &str, cycle: &mut Cycle, session: &Session, saved: &str, age: Num) -> bool {
    let sid = id_of(session);
    let note = new_note_path(key);
    let base = transcript(session).map_or_else(String::new, |p| last_end_turn(&p).0);
    let error = send(&sid, &request_text(key, &note));
    if !error.is_empty() {
        cycle.block = format!("agent-manager send failed: {error}");
        return false;
    }
    cycle.phase = "requested".into();
    cycle.session = sid.clone();
    cycle.conversation = conversation_of(session);
    cycle.saved = saved.into();
    cycle.note = note.to_string_lossy().into_owned();
    cycle.requests = 1;
    cycle.misses = 0;
    cycle.requested_at = Num::F(now());
    cycle.base_uuid = base;
    cycle.age = age;
    cycle.block.clear();
    log(&format!(
        "requested a handoff note from {key} ({sid}): {}",
        note.display()
    ));
    true
}

fn end_cycle(key: &str, state: &mut State) {
    if key.starts_with("session:") {
        state.remove(key);
        return;
    }
    let c = state.cycle(key);
    c.phase = "idle".into();
    c.requests = 0;
    c.misses = 0;
    c.requested_at = Num::I(0);
    c.base_uuid.clear();
    c.conversation.clear();
    c.note.clear();
}

fn cancel(
    key: &str,
    state: &mut State,
    config: &Config,
    reason: &str,
    has_session: bool,
    backoff: Option<f64>,
) {
    let c = state.cycle(key);
    if has_session {
        send(&c.session, &cancel_text(reason, &c.note));
    }
    c.cancels += 1;
    c.backoff_until = Num::F(now() + backoff.unwrap_or(config.defer_minutes * 60.0));
    c.block = format!("cancelled: {reason}");
    c.last_cancel = format!("{} {reason}", iso(now()));
    log(&format!("cancelled {key}: {reason}"));
    if c.cancels >= PAUSE_AFTER && !key.starts_with("session:") {
        c.paused = true;
        log(&format!(
            "paused {key}: {PAUSE_AFTER} cancelled restarts in a row"
        ));
    }
    end_cycle(key, state);
}

/// Whether the request went out.
fn rerequest(key: &str, state: &mut State, config: &Config, gap: &str, base: &str) -> bool {
    let c = state.cycle(key);
    if c.requests >= MAX_REQUESTS {
        cancel(
            key,
            state,
            config,
            &format!("{MAX_REQUESTS} requests without a clean handoff"),
            true,
            None,
        );
        return false;
    }
    let text = rerequest_text(&c.note, gap, c.requests + 1);
    let error = send(&c.session, &text);
    if !error.is_empty() {
        c.block = format!("agent-manager send failed: {error}");
        return false;
    }
    c.requests += 1;
    c.requested_at = Num::F(now());
    c.base_uuid = base.into();
    c.block = format!("asked again: {gap}");
    log(&format!("asked {key} again: {gap}"));
    true
}

fn miss(key: &str, state: &mut State, config: &Config, gap: &str, base: &str) {
    if state.cycle(key).misses + 1 >= MAX_MISSES {
        cancel(key, state, config, gap, true, None);
    } else if rerequest(key, state, config, gap, base) {
        state.cycle(key).misses += 1;
    }
}

fn env_seconds(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

fn confirm_clear(session_id: &str, old_conversation: &str) -> bool {
    let wait = env_seconds("ZEN_ROTATE_CLEAR_WAIT", 20.0).max(0.0);
    let poll = env_seconds("ZEN_ROTATE_CLEAR_POLL", 1.0).max(0.0);
    let deadline = Instant::now() + Duration::from_secs_f64(wait);
    loop {
        let sessions = list_sessions().unwrap_or_default();
        let current = sessions
            .iter()
            .find(|s| field(s, "id") == session_id)
            .map(|s| field(s, "agent_session_id"));
        if current.is_some_and(|c| !c.is_empty() && c != old_conversation) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_secs_f64(poll));
    }
}

fn clear_and_resume(key: &str, state: &mut State, config: &Config) {
    let c = state.cycle(key);
    let sid = c.session.clone();
    let conversation = c.conversation.clone();
    let marker = marker_path(&sid);
    let _ = fs::create_dir_all(state_dir());
    let _ = fs::write(&marker, &conversation);
    let cleared = type_clear(&sid) && confirm_clear(&sid, &conversation);
    let _ = fs::remove_file(&marker);
    if !cleared {
        let pane = capture_pane(&sid).unwrap_or_default();
        let lines = py::splitlines(&pane);
        let tail = lines[lines.len().saturating_sub(PANE_TAIL)..].join("\n");
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(state_dir().join("rotate.log"))
        {
            let _ = write!(f, "pane of {sid} after an unconfirmed /clear:\n{tail}\n");
        }
        cancel(
            key,
            state,
            config,
            "the /clear was not confirmed",
            true,
            Some(CLEAR_BACKOFF),
        );
        return;
    }
    state.cycle(key).phase = "cleared".into();
    send_resume(key, state);
}

fn send_resume(key: &str, state: &mut State) {
    let c = state.cycle(key);
    let preset = write_preset(key, &c.saved);
    if !c.saved.is_empty() && preset.is_empty() {
        log(&format!(
            "no saved prompt {} to hand {key}; resuming without it",
            py::repr_str(&c.saved)
        ));
    }
    if !send(&c.session, &resume_text(&c.note, &preset)).is_empty() {
        c.block = "cleared, but the resume message was not sent; retrying".into();
        log(&format!(
            "{key} is cleared but the resume send failed; retrying next tick"
        ));
        return;
    }
    log(&format!(
        "rotated {key}: {} old, note {}",
        fmt_span(c.age.f()),
        c.note
    ));
    finish_resume(key, state);
}

fn finish_resume(key: &str, state: &mut State) {
    let c = state.cycle(key);
    c.last_rotation = Num::F(now());
    c.last_note = c.note.clone();
    c.cancels = 0;
    c.backoff_until = Num::I(0);
    c.block.clear();
    c.last_cancel.clear();
    prune_notes(key);
    end_cycle(key, state);
}

/// One step of a cycle in flight.
fn advance(key: &str, state: &mut State, config: &Config, sessions: &[Session]) -> R<()> {
    let snapshot = state.cycle(key).clone();
    let session = cycle_session(key, &snapshot, sessions);
    if snapshot.phase == "cleared" {
        match session {
            None => cancel(key, state, config, "the session is gone", false, None),
            Some(_) => send_resume(key, state),
        }
        return Ok(());
    }
    let Some(session) = session else {
        cancel(key, state, config, "the session is gone", false, None);
        return Ok(());
    };
    let changed = "the conversation changed before the restart";
    if conversation_of(session) != snapshot.conversation {
        cancel(key, state, config, changed, true, None);
        return Ok(());
    }
    let timed_out = now() - snapshot.requested_at.f() > REQUEST_TIMEOUT;
    let path = transcript(session);
    let turns = match &path {
        Some(p) => turns_since(p, &snapshot.base_uuid),
        None => Some(vec![]),
    };
    let Some(turns) = turns else {
        cancel(key, state, config, changed, true, None);
        return Ok(());
    };
    if !REST_STATUSES.contains(&zen_am::status(session).as_str()) || turns.is_empty() {
        if timed_out {
            cancel(
                key,
                state,
                config,
                "no turn end within 20 minutes of the request",
                true,
                None,
            );
        } else {
            state.cycle(key).block = "waiting for the handoff turn to end".into();
        }
        return Ok(());
    }
    let (last_uuid, last_text) = &turns[turns.len() - 1];
    let (marker, reason) = marker_of(last_text);
    if marker == DEFER {
        let c = state.cycle(key);
        c.backoff_until = Num::F(now() + config.defer_minutes * 60.0);
        c.block = format!("deferred: {reason}");
        log(&format!("{key} deferred: {reason}"));
        end_cycle(key, state);
        return Ok(());
    }
    if marker != READY {
        if turns[..turns.len() - 1]
            .iter()
            .any(|(_, t)| marker_of(t).0 == READY)
        {
            let gap = format!("a later turn ran after your {READY}");
            rerequest(key, state, config, &gap, last_uuid);
        } else {
            let gap = format!("your turn did not end with {READY} or {DEFER} <reason>");
            miss(key, state, config, &gap, last_uuid);
        }
        return Ok(());
    }
    let problems = check_note(Path::new(&snapshot.note));
    if !problems.is_empty() {
        let gap = format!("the note is not valid: {}", problems.join("; "));
        miss(key, state, config, &gap, last_uuid);
        return Ok(());
    }
    let pending = path.as_deref().map_or_else(Vec::new, |p| {
        zen_am::transcript::pending_background(&records(p))
    });
    if !pending.is_empty() {
        let gap = format!("background runs are still running: {}", pending.join(", "));
        miss(key, state, config, &gap, last_uuid);
        return Ok(());
    }
    let mut block = rest_block(session, 0.0);
    if block.is_empty() {
        block = fresh_block(key, &snapshot)?;
    }
    if !block.is_empty() {
        if timed_out {
            let reason = format!("not at rest for 20 minutes ({block})");
            cancel(key, state, config, &reason, true, None);
        } else {
            state.cycle(key).block = block;
        }
        return Ok(());
    }
    clear_and_resume(key, state, config);
    Ok(())
}

/// Starts a cycle for an enabled role when it is due and at rest.
fn consider(name: &str, state: &mut State, config: &Config, sessions: &[Session]) {
    let quiet = config.role(name).map_or(0.0, |r| r.quiet_minutes);
    let cycle = state.cycle(name);
    cycle.block = gate_block(cycle);
    if !cycle.block.is_empty() {
        return;
    }
    let session = match role_session(name, sessions) {
        Ok(s) => s,
        Err(problem) => {
            cycle.block = problem;
            return;
        }
    };
    let Some(age) = session_age(session) else {
        return;
    };
    if age < config.hours * 3600.0 {
        return;
    }
    cycle.block = rest_block(session, quiet * 60.0);
    if cycle.block.is_empty() {
        start_cycle(name, cycle, session, name, Num::F(age));
    }
}

// --- commands ---------------------------------------------------------------------

fn cmd_tick() -> R<i32> {
    let config = load_config()?;
    let Some(_held) = lock() else {
        return Ok(0);
    };
    let mut state = load_state()?;
    let enabled: Vec<&str> = config
        .roles
        .iter()
        .filter(|(_, r)| r.enabled)
        .map(|(n, _)| n.as_str())
        .collect();
    let flying: Vec<String> = state
        .cycles
        .iter()
        .filter(|(_, c)| c.in_flight())
        .map(|(k, _)| k.clone())
        .collect();
    if enabled.is_empty() && flying.is_empty() {
        return Ok(0);
    }
    let sessions = need_sessions()?;
    let result = (|| {
        for key in &flying {
            advance(key, &mut state, &config, &sessions)?;
        }
        for name in enabled {
            if !flying.iter().any(|f| f == name) {
                consider(name, &mut state, &config, &sessions);
            }
        }
        Ok(())
    })();
    save_state(&state);
    result.map(|()| 0)
}

fn cmd_now(role: Option<&str>, session_key: Option<&str>, saved: &str) -> R<i32> {
    let config = load_config()?;
    let Some(_held) = lock() else {
        return err("another zen-rotate is running; try again in a moment");
    };
    let mut state = load_state()?;
    let sessions = need_sessions()?;
    let (key, quiet, session, saved) = match (role, session_key) {
        (Some(role), _) => {
            let Some(cfg) = config.role(role) else {
                return err(format!(
                    "unknown role {} (zen.json rotate.roles)",
                    py::repr_str(role)
                ));
            };
            let session = role_session(role, &sessions).map_err(RotateError)?;
            (role.to_string(), cfg.quiet_minutes * 60.0, session, role)
        }
        (None, key) => {
            let key = key.unwrap_or_default();
            let found = find_session(key, &sessions).filter(|s| is_live(s));
            let Some(session) = found else {
                return err(format!("no live session {}", py::repr_str(key)));
            };
            let name = field(session, "name");
            if PROTECTED.contains(&name) || config.role(name).is_some() {
                return err(format!(
                    "{name} is a role session; use zen-rotate now <role>"
                ));
            }
            (format!("session:{}", id_of(session)), 0.0, session, saved)
        }
    };
    let age = match session_age(session) {
        Some(a) if a != 0.0 => Num::F(a),
        _ => Num::I(0),
    };
    let result = (|| {
        let cycle = state.cycle(&key);
        if cycle.in_flight() {
            return err(format!("a restart of {key} is already in flight"));
        }
        let mut block = gate_block(cycle);
        if block.is_empty() {
            block = rest_block(session, quiet);
        }
        if !block.is_empty() {
            return err(format!("{key} is not at rest: {block}"));
        }
        if !start_cycle(&key, cycle, session, saved, age) {
            return err(format!("could not message {key}: {}", cycle.block));
        }
        Ok(0)
    })();
    if state.get(&key).is_some_and(|c| !c.in_flight()) && key.starts_with("session:") {
        state.remove(&key);
    }
    save_state(&state);
    result
}

fn status_rows(config: &Config, state: &State, sessions: &[Session]) -> Vec<Value> {
    let mut keys: Vec<&str> = config.roles.iter().map(|(n, _)| n.as_str()).collect();
    keys.extend(
        state
            .cycles
            .iter()
            .map(|(k, _)| k.as_str())
            .filter(|k| config.role(k).is_none()),
    );
    keys.into_iter()
        .map(|key| {
            let cycle = state.get(key).cloned().unwrap_or_default();
            let role = config.role(key);
            let session = match key.strip_prefix("session:") {
                Some(id) => find_session(id, sessions),
                None => role_session(key, sessions).ok(),
            };
            let age = session.and_then(session_age);
            let due_in = age.map(|a| (config.hours * 3600.0 - a).max(0.0));
            let secs = |v: Option<f64>| {
                v.map_or(Value::Null, |x| {
                    Value::from(x.round_ties_even().to_string().parse::<i64>().unwrap_or(0))
                })
            };
            let block = {
                let gate = gate_block(&cycle);
                if gate.is_empty() {
                    cycle.block.clone()
                } else {
                    gate
                }
            };
            let opt = |s: String| {
                if s.is_empty() {
                    Value::Null
                } else {
                    Value::from(s)
                }
            };
            let mut row = Map::new();
            row.insert("role".into(), key.into());
            row.insert("enabled".into(), role.is_some_and(|r| r.enabled).into());
            row.insert(
                "session".into(),
                session
                    .and_then(|s| s.get("id").cloned())
                    .unwrap_or(Value::Null),
            );
            row.insert("age_seconds".into(), secs(age));
            row.insert("due_in_seconds".into(), secs(due_in));
            row.insert(
                "phase".into(),
                if cycle.paused {
                    "paused".to_string()
                } else {
                    cycle.phase.clone()
                }
                .into(),
            );
            row.insert("block".into(), block.into());
            row.insert("cancels".into(), cycle.cancels.into());
            row.insert(
                "last_rotation".into(),
                if cycle.last_rotation.f() != 0.0 {
                    iso(cycle.last_rotation.f()).into()
                } else {
                    Value::Null
                },
            );
            row.insert("last_cancel".into(), opt(cycle.last_cancel.clone()));
            row.insert("last_note".into(), opt(cycle.last_note.clone()));
            Value::Object(row)
        })
        .collect()
}

fn cmd_status(as_json: bool) -> R<i32> {
    let config = load_config()?;
    let rows = status_rows(&config, &load_state()?, &need_sessions()?);
    if as_json {
        zen_core::out::print(&format!("{}\n", py::dumps(&Value::Array(rows), None)));
        return Ok(0);
    }
    let span = |v: &Value| {
        v.as_i64().map_or("-".to_string(), |s| {
            fmt_span(s.to_string().parse().unwrap_or(0.0))
        })
    };
    let or_dash = |v: &Value| match v {
        Value::String(s) if !s.is_empty() => s.clone(),
        _ => "-".to_string(),
    };
    for row in &rows {
        let off = if row["enabled"] == Value::Bool(true) {
            ""
        } else {
            " (off)"
        };
        let parts = [
            format!("{}{off}", py::str_of(&row["role"])),
            format!("session {}", or_dash(&row["session"])),
            format!("age {}", span(&row["age_seconds"])),
            format!("due in {}", span(&row["due_in_seconds"])),
            format!("phase {}", py::str_of(&row["phase"])),
            format!("block {}", or_dash(&row["block"])),
            format!("last rotation {}", or_dash(&row["last_rotation"])),
            format!("last cancel {}", or_dash(&row["last_cancel"])),
            format!("last note {}", or_dash(&row["last_note"])),
        ];
        zen_core::out::print(&format!("{}\n", parts.join(" · ")));
    }
    Ok(0)
}

fn cmd_check_note(path: &str) -> i32 {
    let problems = check_note(Path::new(path));
    let mut out = String::new();
    for p in &problems {
        out.push_str(p);
        out.push('\n');
    }
    if problems.is_empty() {
        out.push_str("ok\n");
    }
    zen_core::out::print(&out);
    i32::from(!problems.is_empty())
}

fn known_role(config: &Config, role: &str) -> R<()> {
    if config.role(role).is_none() {
        return err(format!(
            "unknown role {} (zen.json rotate.roles)",
            py::repr_str(role)
        ));
    }
    Ok(())
}

/// Ends a cleared cycle as resumed when the resume was sent by hand.
fn cmd_done(role: &str) -> R<i32> {
    let config = load_config()?;
    known_role(&config, role)?;
    let Some(_held) = lock() else {
        return err("another zen-rotate is running; try again in a moment");
    };
    let mut state = load_state()?;
    let phase = state.cycle(role).phase.clone();
    if phase != "cleared" {
        return err(format!("{role} is not cleared (phase {phase})"));
    }
    log(&format!(
        "{role} closed as resumed by hand: note {}",
        state.cycle(role).note
    ));
    finish_resume(role, &mut state);
    save_state(&state);
    zen_core::out::print(&format!("{role}: cycle ended as resumed\n"));
    Ok(0)
}

fn cmd_resume(role: &str) -> R<i32> {
    let config = load_config()?;
    known_role(&config, role)?;
    let Some(_held) = lock() else {
        return err("another zen-rotate is running; try again in a moment");
    };
    let mut state = load_state()?;
    let c = state.cycle(role);
    c.paused = false;
    c.cancels = 0;
    c.backoff_until = Num::I(0);
    c.block.clear();
    c.last_cancel.clear();
    save_state(&state);
    zen_core::out::print(&format!("{role}: pause and backoff lifted\n"));
    Ok(0)
}

// --- command line -------------------------------------------------------------------

const USAGE: &str = "usage: zen-rotate [-h] {tick,status,now,check-note,done,resume} ...";

const HELP: &str = "usage: zen-rotate [-h] {tick,status,now,check-note,done,resume} ...

Restart a long-running agent session in place from its own handoff note.

positional arguments:
  {tick,status,now,check-note,done,resume}
    tick                one step per enabled role and cycle in flight
    status              per role: session, age, phase, block
    now                 start a cycle now, skipping the age check
    check-note          validate a handoff note
    done                end a cleared cycle as resumed, no send
    resume              lift a role's pause and backoff

options:
  -h, --help            show this help message and exit
";

fn usage_error(msg: &str) -> i32 {
    eprintln!("{USAGE}\nzen-rotate: error: {msg}");
    2
}

fn dispatch(args: &[String]) -> R<i32> {
    let Some(command) = args.first() else {
        return Ok(usage_error("the following arguments are required: command"));
    };
    let rest = &args[1..];
    if matches!(command.as_str(), "-h" | "--help") {
        zen_core::out::print(HELP);
        return Ok(0);
    }
    if rest.iter().any(|a| a == "-h" || a == "--help") {
        zen_core::out::print(&format!("usage: zen-rotate {command} [-h]\n"));
        return Ok(0);
    }
    match command.as_str() {
        "tick" | "status" | "now" | "done" | "resume" => pinned_clock().map(|_| ())?,
        _ => {}
    }
    match command.as_str() {
        "tick" if rest.is_empty() => cmd_tick(),
        "status" => match rest {
            [] => cmd_status(false),
            [f] if f == "--json" => cmd_status(true),
            [other, ..] => Ok(usage_error(&format!("unrecognized arguments: {other}"))),
        },
        "now" => {
            let (mut role, mut session, mut saved) = (None, None, None);
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                if let Some(v) = a.strip_prefix("--session=") {
                    session = Some(v.to_string());
                } else if let Some(v) = a.strip_prefix("--saved=") {
                    saved = Some(v.to_string());
                } else if a == "--session" || a == "--saved" {
                    let Some(v) = it.next() else {
                        return Ok(usage_error(&format!("argument {a}: expected one argument")));
                    };
                    if a == "--session" {
                        session = Some(v.clone());
                    } else {
                        saved = Some(v.clone());
                    }
                } else if a.starts_with('-') || role.is_some() {
                    return Ok(usage_error(&format!("unrecognized arguments: {a}")));
                } else {
                    role = Some(a.clone());
                }
            }
            if role.is_none() == session.is_none() {
                return Ok(usage_error("give a role, or --session ID"));
            }
            if saved.as_deref().is_some_and(|s| !s.is_empty()) && session.is_none() {
                return Ok(usage_error("--saved needs --session"));
            }
            cmd_now(
                role.as_deref(),
                session.as_deref(),
                saved.as_deref().unwrap_or(""),
            )
        }
        "check-note" => match rest {
            [path] => Ok(cmd_check_note(path)),
            [] => Ok(usage_error("the following arguments are required: path")),
            [_, extra, ..] => Ok(usage_error(&format!("unrecognized arguments: {extra}"))),
        },
        "done" | "resume" => match rest {
            [role] => {
                if command == "done" {
                    cmd_done(role)
                } else {
                    cmd_resume(role)
                }
            }
            [] => Ok(usage_error("the following arguments are required: role")),
            [_, extra, ..] => Ok(usage_error(&format!("unrecognized arguments: {extra}"))),
        },
        "tick" => Ok(usage_error(&format!("unrecognized arguments: {}", rest[0]))),
        other => Ok(usage_error(&format!(
            "argument command: invalid choice: {} (choose from 'tick', 'status', 'now', 'check-note', 'done', 'resume')",
            py::repr_str(other)
        ))),
    }
}

pub fn run(args: Vec<OsString>) -> i32 {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    match dispatch(&args) {
        Ok(code) => code,
        Err(RotateError(msg)) => {
            eprintln!("zen-rotate: {msg}");
            1
        }
    }
}
