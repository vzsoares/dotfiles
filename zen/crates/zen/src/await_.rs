//! zen-await: park until a watched agent-manager session has an event, then
//! classify its last message (port of scripts/await.py).
//!
//! Exit: 0 done, 10 escalation, 11 idle, 20 dead or errored, 124 timeout,
//! 2 usage error.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::{Value, json};
use zen_am::transcript::{
    assistant_message, label, last_end_turn, pending_background, records, text_of, transcript_path,
};
use zen_am::{Session, field, find_session, is_live as am_live, list_sessions, status};
use zen_core::out::{fail, print};
use zen_core::{py, time};

const TOOL: &str = "zen-await";
const EXIT_USAGE: i32 = 2;
const WAIT_SLICE: &str = "5m";
const STARTUP_GRACE: f64 = 600.0;
const BG_GRACE: &str = "45m";
const REREAD_TRIES: usize = 4;
const SUMMARY_MAX: usize = 1500;
const POLL: f64 = 1.0;
const PANE_TAIL: usize = 6;

const HELP: &str = "usage: zen-await <session>... [--timeout 4h] [--bg-grace 45m] [--new] [--json]
       zen-await --summary <session>... [--json]

Wait for a session to stop; exit 0 done, 10 escalation, 11 idle, 20 dead, 124 timeout.

  --timeout DUR   Give up after DUR (90s, 30m, 4h, 1h30m). Default 4h.
  --bg-grace DUR  How long a turn that ended with a Bash background run still
                  pending counts as working. Default 45m.
  --new           Ignore a final message already there.
  --summary       Classify now, no wait.
  --json          Print {session, task_id, state, summary} as JSON.
";

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Done,
    Escalation,
    Idle,
    Dead,
    Timeout,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Done => "done",
            State::Escalation => "escalation",
            State::Idle => "idle",
            State::Dead => "dead",
            State::Timeout => "timeout",
        }
    }

    fn exit(self) -> i32 {
        match self {
            State::Done => 0,
            State::Escalation => 10,
            State::Idle => 11,
            State::Dead => 20,
            State::Timeout => 124,
        }
    }

    fn severity(self) -> u8 {
        match self {
            State::Done => 0,
            State::Escalation => 1,
            State::Idle => 2,
            State::Dead | State::Timeout => 3,
        }
    }
}

struct Event {
    session: String,
    task_id: Option<String>,
    state: State,
    summary: String,
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("static pattern")
}

static MARKER: LazyLock<Regex> = LazyLock::new(|| re(r"\b(?:WORKER_DONE|SPEC_READY)\s+#?(\d+)\b"));
static TASK: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)(?:\btask\s*|#)(\d+)\b"));
static CODEX_BUSY: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^\s*[•◦●○·]?\s*[A-Z][a-z]+(?:\s[a-z]+)?\s*\((?:\d+h\s*)?(?:\d+m\s*)?\d+s\s*[•·]\s*esc to interrupt\)(?:\s+[·•].*)?\s*$",
    )
});
static DURATION_PART: LazyLock<Regex> = LazyLock::new(|| re(r"(\d+(?:\.\d+)?)([hms])"));
static ESCALATION: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    ["failing", "tried", "cause", "needs"]
        .iter()
        .map(|w| re(&format!(r"\b{w}\b")))
        .collect()
});

fn is_live(s: &Session) -> bool {
    am_live(s) && status(s) != "errored"
}

fn is_escalation(text: &str) -> bool {
    let lower = text.to_lowercase();
    ESCALATION.iter().all(|r| r.is_match(&lower))
}

/// Maps a final message to a state and the task it names.
fn classify(text: &str) -> (State, Option<String>) {
    if let Some(last) = MARKER.captures_iter(text).last() {
        return (State::Done, Some(last[1].to_string()));
    }
    let task_id = TASK.captures(text).map(|c| c[1].to_string());
    if is_escalation(text) {
        (State::Escalation, task_id)
    } else {
        (State::Idle, task_id)
    }
}

fn summarize(text: &str) -> String {
    let text = text.trim();
    let n = text.chars().count();
    if n <= SUMMARY_MAX {
        return text.to_string();
    }
    let start = text
        .char_indices()
        .nth(n - SUMMARY_MAX)
        .map_or(0, |(i, _)| i);
    format!("…{}", &text[start..])
}

/// `90s`, `30m`, `4h`, `1h30m`; a bare number is seconds.
fn parse_duration(value: &str) -> Result<f64, String> {
    let v = value.trim().to_lowercase();
    if !v.is_empty()
        && v.split_once('.')
            .map_or(v.bytes().all(|b| b.is_ascii_digit()), |(a, b)| {
                !a.is_empty()
                    && !b.is_empty()
                    && a.bytes().all(|c| c.is_ascii_digit())
                    && b.bytes().all(|c| c.is_ascii_digit())
            })
    {
        return v
            .parse()
            .map_err(|_| format!("bad duration: {}", py::repr_str(&v)));
    }
    let mut total = 0.0;
    let mut rebuilt = String::new();
    for c in DURATION_PART.captures_iter(&v) {
        rebuilt.push_str(&c[1]);
        rebuilt.push_str(&c[2]);
        let n: f64 = c[1].parse().map_err(|_| "bad duration".to_string())?;
        total += n * match &c[2] {
            "h" => 3600.0,
            "m" => 60.0,
            _ => 1.0,
        };
    }
    if rebuilt.is_empty() || rebuilt != v {
        return Err(format!("bad duration: {}", py::repr_str(&v)));
    }
    Ok(total)
}

fn fmt_duration(seconds: f64) -> String {
    if seconds >= 60.0 {
        format!("{}m", g(seconds / 60.0))
    } else {
        format!("{}s", g(seconds))
    }
}

/// Python's `:g` for the whole and short fractional numbers used here.
fn g(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{x:.0}")
    } else {
        let s = format!("{x:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn sleep(secs: f64) {
    thread::sleep(Duration::from_secs_f64(secs.max(0.0)));
}

fn now_epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn last_pi_stop(path: &Path) -> (String, String) {
    if !path.exists() {
        return Default::default();
    }
    for rec in records(path).iter().rev() {
        let msg = rec.get("message").filter(|m| m.is_object());
        if rec.get("type").and_then(Value::as_str) == Some("message")
            && let Some(msg) = msg
            && msg.get("role").and_then(Value::as_str) == Some("assistant")
            && msg.get("stopReason").and_then(Value::as_str) == Some("stop")
        {
            let id = rec.get("id").map_or_else(String::new, py::str_of);
            return (id, text_of(msg).trim().to_string());
        }
    }
    Default::default()
}

fn last_reply(s: &Session, root: Option<&Path>) -> (String, String) {
    let Some(path) = transcript_path(s, root) else {
        return Default::default();
    };
    if zen_am::transcript::is_pi(s) {
        last_pi_stop(&path)
    } else {
        last_end_turn(&path)
    }
}

/// Pending Bash background run IDs of a claude session and when its last
/// turn ended.
fn pending_runs(s: &Session, root: Option<&Path>) -> (Vec<String>, Option<f64>) {
    let path: Option<PathBuf> = transcript_path(s, root);
    let Some(path) = path.filter(|p| !zen_am::transcript::is_pi(s) && p.exists()) else {
        return (vec![], None);
    };
    let recs = records(&path);
    let ended = recs.iter().rev().find_map(|rec| {
        let msg = assistant_message(rec)?;
        (msg.get("stop_reason").and_then(Value::as_str) == Some("end_turn")).then(|| {
            rec.get("timestamp")
                .and_then(Value::as_str)
                .and_then(time::iso_epoch)
        })
    });
    (pending_background(&recs), ended.flatten())
}

fn event_for(s: &Session, root: Option<&Path>) -> Event {
    let (_, mut text) = last_reply(s, root);
    let (mut state, task_id) = classify(&text);
    if !is_live(s) && state != State::Done {
        state = State::Dead;
    } else if status(s) == "waiting" {
        // A pending prompt outranks whatever the previous final message said.
        state = State::Idle;
        text = format!("waiting for input\n{text}");
    }
    Event {
        session: label(s),
        task_id,
        state,
        summary: summarize(&text),
    }
}

enum Reread {
    Found(Session),
    Missing,
    Unknown,
}

/// Missing needs two consecutive readable, non-empty lists without it, `gap`
/// apart; a failed or empty read resets that count and is retried.
fn reread_session(session_id: &str, gap: f64) -> Reread {
    let mut misses = 0;
    for attempt in 0..REREAD_TRIES {
        if attempt > 0 {
            sleep(gap);
        }
        let Some(known) = list_sessions().filter(|k| !k.is_empty()) else {
            misses = 0;
            continue;
        };
        if let Some(found) = find_session(session_id, &known) {
            return Reread::Found(found.clone());
        }
        misses += 1;
        if misses == 2 {
            return Reread::Missing;
        }
    }
    Reread::Unknown
}

/// True when the tail of the pane shows a working status line.
fn pane_busy(pane: &str) -> bool {
    let lines: Vec<&str> = pane.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(PANE_TAIL)..]
        .iter()
        .any(|l| CODEX_BUSY.is_match(l))
}

/// A live codex session whose own pane still shows its working status line.
/// Codex writes no transcript zen-await reads; an unreadable pane is not busy.
fn codex_busy(s: &Session) -> bool {
    if field(s, "tool") != "codex" {
        return false;
    }
    let (code, out) = zen_am::agent_manager(&["read", field(s, "id"), "--json"]);
    if code != 0 {
        return false;
    }
    match serde_json::from_str::<Value>(&out) {
        Ok(Value::Object(m)) => m
            .get("output")
            .and_then(Value::as_str)
            .is_some_and(pane_busy),
        _ => false,
    }
}

/// False only when the manager shows the session dead or gone.
fn session_alive(session_id: &str, gap: f64) -> bool {
    match reread_session(session_id, gap) {
        Reread::Found(s) => is_live(&s),
        Reread::Missing => false,
        Reread::Unknown => true,
    }
}

struct Waiter {
    child: Child,
    out: JoinHandle<String>,
    err: JoinHandle<String>,
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<String> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

fn spawn_wait(session_id: &str) -> Option<Waiter> {
    let mut child = Command::new("agent-manager")
        .args(["wait", session_id, "--timeout", WAIT_SLICE, "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    Some(Waiter { child, out, err })
}

struct Opts {
    timeout: f64,
    new_only: bool,
    poll: f64,
    bg_grace: f64,
}

fn await_sessions(sessions: &[Session], o: &Opts, root: Option<&Path>) -> Event {
    let deadline =
        Instant::now() + Duration::from_secs_f64(o.timeout.clamp(0.0, 10.0 * 365.0 * 86400.0));
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut silent: Vec<(String, Instant)> = Vec::new();
    // Turn end per (session, reply uuid) when the transcript has no timestamp.
    let mut first_pending: Vec<((String, String), f64)> = Vec::new();
    if o.new_only {
        for s in sessions {
            seen.push((field(s, "id").to_string(), last_reply(s, root).0));
        }
    }
    let mut procs: Vec<(String, Option<Waiter>)> = Vec::new();
    let result = 'outer: loop {
        if Instant::now() >= deadline {
            break None;
        }
        for s in sessions {
            let sid = field(s, "id");
            if !procs.iter().any(|(id, _)| id == sid) {
                procs.push((sid.to_string(), spawn_wait(sid)));
            }
        }
        for s in sessions {
            let sid = field(s, "id").to_string();
            let Some(pos) = procs.iter().position(|(id, _)| *id == sid) else {
                continue;
            };
            let finished = match &mut procs[pos].1 {
                Some(w) => matches!(w.child.try_wait(), Ok(Some(_)) | Err(_)),
                None => true,
            };
            if !finished {
                continue;
            }
            let (_, waiter) = procs.remove(pos);
            let (out, err) = match waiter {
                Some(w) => (
                    w.out.join().unwrap_or_default(),
                    w.err.join().unwrap_or_default(),
                ),
                None => Default::default(),
            };
            if !out.trim().starts_with('{') {
                // Archived or deleted sessions get a refusal, not a JSON result;
                // a manager hiccup also lands here, so confirm before calling it.
                if session_alive(&sid, o.poll * 5.0) {
                    sleep(o.poll * 5.0);
                    continue;
                }
                break 'outer Some(Event {
                    session: label(s),
                    task_id: None,
                    state: State::Dead,
                    summary: summarize(&err),
                });
            }
            let Ok(Value::Object(result)) = serde_json::from_str::<Value>(&out) else {
                continue;
            };
            if !py::truthy(result.get("reached")) {
                continue;
            }
            let current = match result.get("session") {
                Some(Value::Object(c)) => c.clone(),
                _ => {
                    // The startup snapshot cannot tell dead from idle.
                    match reread_session(&sid, o.poll * 5.0) {
                        Reread::Unknown => continue,
                        Reread::Found(f) => f,
                        Reread::Missing => {
                            let mut c = s.clone();
                            c.insert("running".into(), Value::Bool(false));
                            c
                        }
                    }
                }
            };
            let uuid = last_reply(&current, root).0;
            let stale = is_live(&current) && status(&current) != "waiting";
            let seen_uuid = seen
                .iter()
                .find(|(id, _)| *id == sid)
                .map_or("", |(_, u)| u);
            if o.new_only && stale && uuid == seen_uuid {
                sleep(o.poll * 5.0);
                continue;
            }
            if stale && codex_busy(&current) {
                silent.retain(|(id, _)| *id != sid);
                sleep(o.poll * 5.0);
                continue;
            }
            if stale && uuid.is_empty() {
                let since = match silent.iter().find(|(id, _)| *id == sid) {
                    Some((_, t)) => *t,
                    None => {
                        silent.push((sid.clone(), Instant::now()));
                        Instant::now()
                    }
                };
                if since.elapsed().as_secs_f64() < STARTUP_GRACE {
                    sleep(o.poll * 5.0);
                    continue;
                }
                break 'outer Some(Event {
                    session: label(&current),
                    task_id: None,
                    state: State::Idle,
                    summary: format!("no reply yet after {}", fmt_duration(STARTUP_GRACE)),
                });
            }
            let mut event = event_for(&current, root);
            let (pending, mut ended) = if stale {
                pending_runs(&current, root)
            } else {
                (vec![], None)
            };
            if event.state == State::Idle && !pending.is_empty() {
                let end = match ended.take() {
                    Some(e) => e,
                    None => {
                        let key = (sid.clone(), uuid.clone());
                        match first_pending.iter().find(|(k, _)| *k == key) {
                            Some((_, t)) => *t,
                            None => {
                                first_pending.push((key, now_epoch()));
                                now_epoch()
                            }
                        }
                    }
                };
                if now_epoch() - end < o.bg_grace {
                    sleep(o.poll * 5.0);
                    continue;
                }
                event.summary = summarize(&format!(
                    "{}\nbackground run {} still pending after {}",
                    event.summary,
                    pending.join(", "),
                    fmt_duration(o.bg_grace)
                ));
            }
            break 'outer Some(event);
        }
        sleep(o.poll);
    };
    for (_, w) in procs {
        if let Some(mut w) = w {
            let _ = w.child.kill();
            let _ = w.child.wait();
        }
    }
    result.unwrap_or_else(|| Event {
        session: sessions.iter().map(label).collect::<Vec<_>>().join(", "),
        task_id: None,
        state: State::Timeout,
        summary: String::new(),
    })
}

fn emit(event: &Event, as_json: bool) {
    if as_json {
        let v = json!({
            "session": event.session,
            "task_id": event.task_id,
            "state": event.state.name(),
            "summary": event.summary,
        });
        print(&format!("{}\n", py::dumps(&v, None)));
        return;
    }
    let last = py::splitlines(&event.summary).last().copied().unwrap_or("");
    let task = event
        .task_id
        .as_ref()
        .map_or_else(|| "-".to_string(), |t| format!("#{t}"));
    let line = format!(
        "{} · {} · {task} · {last}",
        event.session,
        event.state.name()
    );
    print(&format!("{}\n", line.trim_end_matches([' ', '·'])));
}

struct Args {
    sessions: Vec<String>,
    timeout: String,
    bg_grace: String,
    new_only: bool,
    summary: bool,
    json: bool,
}

fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let mut a = Args {
        sessions: vec![],
        timeout: "4h".into(),
        bg_grace: BG_GRACE.into(),
        new_only: false,
        summary: false,
        json: false,
    };
    let mut i = 0;
    let mut only_args = false;
    while i < args.len() {
        let arg = args[i].as_str();
        i += 1;
        if only_args || !arg.starts_with("--") {
            a.sessions.push(arg.to_string());
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (arg, None),
        };
        let mut value = |what: &str| -> Result<String, String> {
            match inline.clone() {
                Some(v) => Ok(v),
                None => {
                    i += 1;
                    args.get(i - 1)
                        .cloned()
                        .ok_or_else(|| format!("Option '{what}' requires an argument."))
                }
            }
        };
        match name {
            "--" => only_args = true,
            "--help" => return Ok(None),
            "--timeout" => a.timeout = value(name)?,
            "--bg-grace" => a.bg_grace = value(name)?,
            "--new" => a.new_only = true,
            "--summary" => a.summary = true,
            "--json" => a.json = true,
            _ => return Err(format!("No such option: {arg}")),
        }
    }
    if a.sessions.is_empty() {
        return Err("Missing argument 'SESSIONS...'.".into());
    }
    Ok(Some(a))
}

pub fn run(args: Vec<OsString>) -> i32 {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let a = match parse_args(&args) {
        Ok(Some(a)) => a,
        Ok(None) => {
            print(HELP);
            return 0;
        }
        Err(e) => {
            eprint!("{HELP}\nError: {e}\n");
            return EXIT_USAGE;
        }
    };
    let Some(known) = list_sessions() else {
        return fail(TOOL, "agent-manager sessions failed", EXIT_USAGE);
    };
    let mut watched: Vec<Session> = Vec::new();
    for key in &a.sessions {
        match find_session(key, &known) {
            Some(s) => watched.push(s.clone()),
            None => {
                return fail(
                    TOOL,
                    &format!("unknown session {}", py::repr_str(key)),
                    EXIT_USAGE,
                );
            }
        }
    }
    if a.summary {
        let events: Vec<Event> = watched.iter().map(|s| event_for(s, None)).collect();
        for e in &events {
            emit(e, a.json);
        }
        let worst = events
            .iter()
            .fold(None::<&Event>, |best, e| match best {
                Some(b) if b.state.severity() >= e.state.severity() => Some(b),
                _ => Some(e),
            })
            .map_or(0, |e| e.state.exit());
        return worst;
    }
    let opts = match (parse_duration(&a.timeout), parse_duration(&a.bg_grace)) {
        (Ok(timeout), Ok(bg_grace)) => Opts {
            timeout,
            new_only: a.new_only,
            poll: POLL,
            bg_grace,
        },
        (Err(e), _) | (_, Err(e)) => {
            eprint!("{HELP}\nError: Invalid value: {e}\n");
            return EXIT_USAGE;
        }
    };
    let event = await_sessions(&watched, &opts, None);
    emit(&event, a.json);
    event.state.exit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_markers_escalations_and_idle() {
        let (s, id) = classify("all good\nWORKER_DONE 1274");
        assert!(s == State::Done && id.as_deref() == Some("1274"));
        let (s, id) = classify("SPEC_READY #7 then WORKER_DONE #9");
        assert!(s == State::Done && id.as_deref() == Some("9"));
        let (s, id) = classify("task 12: failing · tried a · cause b · needs c");
        assert!(s == State::Escalation && id.as_deref() == Some("12"));
        let (s, id) = classify("waiting on you, see #5");
        assert!(s == State::Idle && id.as_deref() == Some("5"));
        assert!(classify("failing and tried").0 == State::Idle);
    }

    #[test]
    fn pane_busy_matches_only_the_status_line() {
        let composer = "\n› Ask Codex\n\n  gpt-5 high";
        for (line, busy) in [
            ("• Working (3s • esc to interrupt)", true),
            (
                "◦ Thinking (1h 2m 3s • esc to interrupt) · 1 background terminal",
                true,
            ),
            ("Working (45s • esc to interrupt)", true),
            ("\"• Working (3s • esc to interrupt)\"", false),
            ("> • Working (3s • esc to interrupt)", false),
            ("it says Working (3s • esc to interrupt) here", false),
            ("• Worked for 3m 02s", false),
        ] {
            assert_eq!(pane_busy(&format!("{line}{composer}")), busy, "{line}");
        }
        let old = format!("• Working (3s • esc to interrupt)\n{}", "out\n".repeat(10));
        assert!(!pane_busy(&old));
        assert!(!pane_busy(""));
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("90s"), Ok(90.0));
        assert_eq!(parse_duration("1h30m"), Ok(5400.0));
        assert_eq!(parse_duration(" 45 "), Ok(45.0));
        assert_eq!(parse_duration("1.5"), Ok(1.5));
        assert!(parse_duration("1x").is_err());
        assert!(parse_duration("").is_err());
        assert!(parse_duration("1h junk").is_err());
        assert_eq!(fmt_duration(600.0), "10m");
        assert_eq!(fmt_duration(90.0), "1.5m");
        assert_eq!(fmt_duration(30.0), "30s");
    }

    #[test]
    fn summary_keeps_the_tail() {
        let long = "x".repeat(2000);
        let s = summarize(&long);
        assert_eq!(s.chars().count(), SUMMARY_MAX + 1);
        assert!(s.starts_with('…'));
    }

    #[test]
    fn args_accept_options_anywhere() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let a = parse_args(&v(&["a", "--timeout", "1m", "b", "--json"]))
            .ok()
            .flatten()
            .expect("parsed");
        assert_eq!(a.sessions, vec!["a", "b"]);
        assert_eq!(a.timeout, "1m");
        assert!(a.json);
        assert!(parse_args(&v(&["--bogus", "a"])).is_err());
        assert!(parse_args(&v(&[])).is_err());
    }
}
