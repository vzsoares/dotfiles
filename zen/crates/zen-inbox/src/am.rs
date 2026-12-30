//! What zen-inbox runs outside itself to deliver: agent-manager, zen-chief,
//! tmux and the attention bell. The parity cases pin each call's argv.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use zen_am::{RunError, Session, run};
use zen_core::py;

use super::text::strip;

const SEND_TIMEOUT: Duration = Duration::from_secs(30);
/// A revive starts the agent under whatever load the machine has.
const REVIVE_TIMEOUT: Duration = Duration::from_secs(90);
pub const SOCKET: &str = "agentmgr";
const SENDER_REFUSED: &str = "a sender name is for a caller with no session";
const CHIEF_DOWN_EXIT: i32 = 3;
pub const CHIEF_NAME: &str = "chief";
pub const SUBMITTED: &str = "submitted";
pub const STILL_STUCK: &str = "still stuck";
const FOLLOWUP_INTERVAL: Duration = Duration::from_secs(1);
const FOLLOWUP_WINDOW: Duration = Duration::from_secs(15);

/// `None` when agent-manager could not be asked.
pub type Sessions = Option<Vec<Session>>;

pub(crate) enum Ran {
    Done(zen_am::Out),
    TimedOut,
    Missing,
}

pub(crate) fn exec(argv: &[&str]) -> Ran {
    exec_for(argv, SEND_TIMEOUT)
}

fn exec_for(argv: &[&str], timeout: Duration) -> Ran {
    let Some((bin, rest)) = argv.split_first() else {
        return Ran::Missing;
    };
    let mut cmd = Command::new(bin);
    cmd.args(rest).stdin(Stdio::null());
    match run(&mut cmd, Some(timeout)) {
        Ok(out) => Ran::Done(out),
        Err(RunError::TimedOut) => Ran::TimedOut,
        Err(RunError::NotFound) => Ran::Missing,
    }
}

/// A single JSON value, numbers kept as written; None on anything else.
fn decode(s: &str) -> Option<Value> {
    serde_json::from_str(s).ok()
}

pub fn sessions() -> Sessions {
    let Ran::Done(r) = exec(&["agent-manager", "sessions", "--json"]) else {
        return None;
    };
    if r.code != 0 {
        return None;
    }
    let out = if r.stdout.is_empty() { "[]" } else { &r.stdout };
    match decode(out)? {
        Value::Array(list) => Some(
            list.into_iter()
                .filter_map(|v| match v {
                    Value::Object(m) => Some(m),
                    _ => None,
                })
                .collect(),
        ),
        _ => None,
    }
}

pub fn find<'a>(sessions: &'a Sessions, id: &str) -> Option<&'a Session> {
    sessions
        .as_ref()?
        .iter()
        .find(|s| s.get("id").and_then(Value::as_str) == Some(id))
}

/// The session's status, or "gone" when it cannot receive.
pub fn status(s: Option<&Session>) -> String {
    let Some(s) = s else {
        return "gone".into();
    };
    if !py::truthy(s.get("running")) || py::truthy(s.get("archived")) {
        return "gone".into();
    }
    if s.get("status").and_then(Value::as_str) == Some("dead") {
        return "gone".into();
    }
    if !py::truthy(s.get("status")) {
        return "unknown".into();
    }
    s.get("status").map(py::str_of).unwrap_or_default()
}

pub fn live(s: Option<&Session>) -> bool {
    status(s) != "gone"
}

/// Listed, not archived, and gone: it can come back.
pub fn down(s: Option<&Session>) -> bool {
    s.is_some_and(|x| !py::truthy(x.get("archived"))) && !live(s)
}

/// The ids of the live sessions named `name`.
pub fn live_named(sessions: &Sessions, name: &str) -> Vec<String> {
    let Some(list) = sessions else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|s| {
            let id = s.get("id").and_then(Value::as_str).unwrap_or_default();
            let n = s.get("name").and_then(Value::as_str).unwrap_or_default();
            (!name.is_empty() && n == name && !id.is_empty() && live(Some(s)))
                .then(|| id.to_owned())
        })
        .collect()
}

pub fn gone_text(sid: &str) -> String {
    format!("session {sid} is gone (dead, archived or missing)")
}

/// `(ok, message id, error)`.
pub(crate) fn send(sid: &str, message: &str) -> (bool, String, String) {
    let ss = sessions();
    if ss.is_some() && !live(find(&ss, sid)) {
        return (false, String::new(), gone_text(sid));
    }
    let mut r = exec(&[
        "agent-manager",
        "send",
        sid,
        message,
        "--from",
        "zen-inbox",
        "--json",
    ]);
    if let Ran::Done(out) = &r
        && out.code != 0
        && out.stderr.contains(SENDER_REFUSED)
    {
        r = exec(&["agent-manager", "send", sid, message, "--json"]);
    }
    let out = match r {
        Ran::Done(out) => out,
        Ran::TimedOut => {
            return (
                false,
                String::new(),
                format!(
                    "agent-manager send timed out after {}s",
                    SEND_TIMEOUT.as_secs()
                ),
            );
        }
        Ran::Missing => return (false, String::new(), "agent-manager not found".into()),
    };
    if out.code != 0 {
        let text = if out.stderr.is_empty() {
            &out.stdout
        } else {
            &out.stderr
        };
        let text = match strip(text) {
            "" => format!("agent-manager send exited {}", out.code),
            t => t.to_owned(),
        };
        return (false, String::new(), text);
    }
    let raw = if out.stdout.is_empty() {
        "{}"
    } else {
        &out.stdout
    };
    let data = match decode(raw) {
        Some(Value::Object(m)) => m,
        Some(_) => return (true, String::new(), String::new()),
        None => serde_json::Map::new(),
    };
    for key in ["error", "refused"] {
        if py::truthy(data.get(key)) {
            let text = data.get(key).map(py::str_of).unwrap_or_default();
            return (false, String::new(), text);
        }
    }
    let mid = data
        .get("message_id")
        .or_else(|| data.get("id"))
        .map(py::str_of)
        .unwrap_or_default();
    (true, mid, String::new())
}

/// zen-chief's JSON reply, else `(error, chief is down)`.
pub(crate) fn zen_chief(args: &[&str]) -> Result<serde_json::Map<String, Value>, (String, bool)> {
    let mut argv = vec!["zen-chief", "--json"];
    argv.extend_from_slice(args);
    let out = match exec(&argv) {
        Ran::Done(out) => out,
        Ran::TimedOut => return Err(("zen-chief timed out".into(), false)),
        Ran::Missing => return Err(("zen-chief not found (run ./link-bin)".into(), false)),
    };
    if out.code != 0 {
        let stderr = strip(&out.stderr);
        let text = match strip(stderr.strip_prefix("zen-chief: ").unwrap_or(stderr)) {
            "" => format!("zen-chief exited {}", out.code),
            t => t.to_owned(),
        };
        return Err((text, out.code == CHIEF_DOWN_EXIT));
    }
    match decode(&out.stdout) {
        Some(Value::Object(m)) => Ok(m),
        _ => Err(("zen-chief printed no JSON".into(), false)),
    }
}

/// Queues `message` for the live chief: `(message id, error, chief is down)`.
pub(crate) fn chief(message: &str) -> (String, String, bool) {
    match zen_chief(&["--", message]) {
        Err((e, down)) => (String::new(), e, down),
        Ok(data) => match data.get("id").map(py::str_of).unwrap_or_default() {
            id if id.is_empty() => (
                String::new(),
                "zen-chief printed no message id".into(),
                false,
            ),
            id => (id, String::new(), false),
        },
    }
}

/// agent-manager's state of a message: `(state, error)`.
pub(crate) fn message_status(mid: &str) -> (String, String) {
    let base = ["agent-manager", "message-status", mid];
    let mut r = exec(&[&base[..], &["--from", "zen-inbox", "--json"]].concat());
    if let Ran::Done(out) = &r
        && out.code != 0
        && out.stderr.contains(SENDER_REFUSED)
    {
        r = exec(&[&base[..], &["--json"]].concat());
    }
    let out = match r {
        Ran::Done(out) => out,
        Ran::TimedOut => {
            return (
                String::new(),
                "agent-manager message-status timed out".into(),
            );
        }
        Ran::Missing => return (String::new(), "agent-manager not found".into()),
    };
    if out.code != 0 {
        let text = match strip(&out.stderr) {
            "" => format!("agent-manager message-status exited {}", out.code),
            t => t.to_owned(),
        };
        return (String::new(), text);
    }
    match decode(&out.stdout) {
        Some(Value::Object(m)) if py::truthy(m.get("state")) => (
            m.get("state").map(py::str_of).unwrap_or_default(),
            String::new(),
        ),
        _ => (String::new(), "message-status printed no state".into()),
    }
}

/// Why agent-manager did not withdraw a message.
#[derive(Clone, Debug, PartialEq)]
pub enum Kept {
    /// The running nanduti lets only the sending session withdraw.
    TooOld,
    /// nanduti counts this process as a session, and not the sender.
    Inside,
    Typing,
    /// It may still be withdrawn after this.
    TimedOut,
    Other(String),
}

pub(crate) fn take_back(mid: i64) -> Result<(), Kept> {
    let mid = mid.to_string();
    let out = match exec(&["agent-manager", "cancel-message", &mid, "--json"]) {
        Ran::Done(out) if out.code == 0 => return Ok(()),
        Ran::Done(out) => out,
        Ran::TimedOut => return Err(Kept::TimedOut),
        Ran::Missing => return Err(Kept::Other("agent-manager not found".into())),
    };
    let text = strip(&out.stderr);
    Err(if text.contains("not inside an Agent Manager session") {
        Kept::TooOld
    } else if text.contains("was not sent by this session") {
        Kept::Inside
    } else if text.contains("already being typed in") {
        Kept::Typing
    } else if text.is_empty() {
        Kept::Other(format!("agent-manager cancel-message exited {}", out.code))
    } else {
        Kept::Other(text.to_owned())
    })
}

/// Whether agent-manager refused a send because the session's agent ended.
pub fn exited(err: &str) -> bool {
    [
        "is not running (its agent has exited)",
        "is not running; revive it with",
    ]
    .iter()
    .any(|s| err.contains(s))
}

const AGENT_EXITED: &str = "'s agent has exited";

/// What a delivery kept for a session whose agent ended says it waits on.
pub fn exited_text(name: &str) -> String {
    format!("{name}{AGENT_EXITED}")
}

/// Whether `reason` is an [`exited_text`].
pub fn is_exited_text(reason: &str) -> bool {
    reason.ends_with(AGENT_EXITED)
}

/// SQL for a stored reason that is an [`exited_text`].
pub(crate) fn exited_sql(col: &str) -> String {
    format!("{col} LIKE '%{}'", AGENT_EXITED.replace('\'', "''"))
}

/// Relaunches a session's ended agent on its conversation.
pub(crate) fn revive(sid: &str) -> Result<(), String> {
    match exec_for(&["agent-manager", "revive", sid], REVIVE_TIMEOUT) {
        Ran::Done(out) if out.code == 0 => Ok(()),
        Ran::Done(out) => Err(match (strip(&out.stderr), strip(&out.stdout)) {
            ("", "") => format!("exit {}", out.code),
            ("", t) | (t, _) => t.to_owned(),
        }),
        Ran::TimedOut => Err("timed out".into()),
        Ran::Missing => Err("agent-manager not found".into()),
    }
}

/// Whether a send error may pass on its own.
pub fn transient(err: &str) -> bool {
    let l = err.to_lowercase();
    [
        "too many messages",
        "timed out",
        "agent-manager not found",
        "connection refused",
        "agent-manager is not running",
        "is running is not known",
    ]
    .iter()
    .any(|s| l.contains(s))
}

pub fn attach_command(sid: &str) -> String {
    format!(
        "tmux -L {SOCKET} attach -t {}",
        shell_quote(&format!("am_{sid}"))
    )
}

fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    let safe = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if safe {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r#"'"'"'"#))
    }
}

/// `s` after its leading ASCII digits, when it has any.
fn digits(s: &str) -> Option<&str> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    (n > 0).then(|| &s[n..])
}

/// `^❯ (\[Pasted text #\d+( \+\d+ lines)?\] ?)+$`
fn paste_line(line: &str) -> bool {
    let Some(mut rest) = line.strip_prefix("❯ ") else {
        return false;
    };
    let mut any = false;
    while !rest.is_empty() {
        let Some(r) = rest.strip_prefix("[Pasted text #").and_then(digits) else {
            return false;
        };
        let r = match r.strip_prefix(" +").and_then(digits) {
            Some(after) => match after.strip_prefix(" lines") {
                Some(a) => a,
                None => return false,
            },
            None => r,
        };
        let Some(r) = r.strip_prefix(']') else {
            return false;
        };
        rest = r.strip_prefix(' ').unwrap_or(r);
        any = true;
    }
    any
}

fn is_rule(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && t.chars().all(|c| c == '─')
}

/// The screen's input box holds nothing but unsent paste placeholders,
/// framed by ─ rules.
pub fn stuck_paste(screen: &str) -> bool {
    let screen = screen.replace('\u{a0}', " ");
    let lines: Vec<&str> = screen.split('\n').collect();
    for (i, line) in lines.iter().enumerate() {
        if !paste_line(line.trim_end_matches(' ')) {
            continue;
        }
        let above = lines[..i].iter().rev().find(|l| !l.trim().is_empty());
        let below = lines[i + 1..].iter().find(|l| !l.trim().is_empty());
        if above.is_some_and(|l| is_rule(l)) && below.is_some_and(|l| is_rule(l)) {
            return true;
        }
    }
    false
}

fn tmux(args: &[&str]) -> Option<String> {
    let mut argv = vec!["tmux", "-L", SOCKET];
    argv.extend_from_slice(args);
    match exec(&argv) {
        Ran::Done(out) if out.code == 0 => Some(out.stdout),
        _ => None,
    }
}

/// Submits a paste agent-manager's Enter left unsent: Enter once, after two
/// captures in a row show it stuck. "" on anything else.
pub(crate) fn followup(sid: &str) -> String {
    let ss = sessions();
    let sess = find(&ss, sid);
    if sess.and_then(|s| s.get("tool")).and_then(Value::as_str) != Some("claude")
        || status(sess) == "gone"
    {
        return String::new();
    }
    let name = sess
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
        .unwrap_or(sid)
        .to_owned();
    let target = format!("am_{sid}");
    let deadline = Instant::now() + FOLLOWUP_WINDOW;
    let (mut streak, mut pressed) = (0, false);
    loop {
        let Some(screen) = tmux(&["capture-pane", "-p", "-t", &target]) else {
            return String::new();
        };
        let stuck = stuck_paste(&screen);
        if pressed {
            if !stuck {
                return SUBMITTED.into();
            }
            bell(&format!("{name}: pasted answer still stuck"));
            return STILL_STUCK.into();
        }
        let st = status(find(&sessions(), sid));
        if st == "gone" || st == "working" {
            return String::new();
        }
        if stuck {
            streak += 1;
        } else if streak > 0 {
            return String::new();
        }
        if streak >= 2 {
            if tmux(&["send-keys", "-t", &target, "Enter"]).is_none() {
                return String::new();
            }
            pressed = true;
        } else if Instant::now() > deadline {
            return String::new();
        }
        std::thread::sleep(FOLLOWUP_INTERVAL);
    }
}

/// Posts the banner from a child left running; nothing over SSH.
fn bell(body: &str) {
    if std::env::var_os("SSH_CONNECTION").is_some_and(|v| !v.is_empty()) {
        return;
    }
    let mut cmd = if cfg!(target_os = "macos") {
        let msg = if body.starts_with('[') {
            format!("\\{body}")
        } else {
            body.to_owned()
        };
        let mut c = Command::new("terminal-notifier");
        c.args(["-title", "zen-inbox", "-message", &msg, "-sound", "Ping"]);
        c
    } else {
        let mut c = Command::new("zen-bell");
        c.args(["window-attention", "-n", "zen-inbox", "-b", body]);
        c
    };
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_lines() {
        assert!(paste_line("❯ [Pasted text #1]"));
        assert!(paste_line("❯ [Pasted text #1 +20 lines] [Pasted text #2] "));
        assert!(!paste_line("❯ [Pasted text #] "));
        assert!(!paste_line("❯ [Pasted text #1 +2] "));
        assert!(!paste_line("❯ hello"));
        for other in [
            "❯ 1. Yes",
            "❯ [Pasted text #1 +12 lines] and more",
            "❯ fix [Pasted text #1 +12 lines]",
        ] {
            assert!(!paste_line(other), "{other}");
        }
        assert!(!stuck_paste(
            "❯ [Pasted text #1]\nworking on it\n──────\n❯ \n──────\n"
        ));
        assert!(!paste_line("❯ "));
        let framed = "──────\n❯ [Pasted text #3 +4 lines]\n\n──────\n";
        assert!(stuck_paste(framed));
        assert!(!stuck_paste("❯ [Pasted text #3 +4 lines]\n──────"));
    }

    #[test]
    fn quoting_and_transient() {
        assert_eq!(attach_command("ab-1"), "tmux -L agentmgr attach -t am_ab-1");
        assert_eq!(shell_quote("a'b c"), r#"'a'"'"'b c'"#);
        assert!(transient("Too many messages to s1"));
        assert!(!transient("session s1 is gone"));
    }
}
