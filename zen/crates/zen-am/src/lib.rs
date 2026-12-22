//! The agent-manager client (its `--json` CLI contract, not its socket) and
//! the session transcript parsing shared by zen-await, zen-report,
//! zen-rotate and zen-resume-watch. Port of scripts/lib/sessions.py.

pub mod run;
pub mod transcript;

use std::process::Command;
use std::time::Duration;

use serde_json::{Map, Value};
use zen_core::py;

pub use run::{Out, RunError, run};

pub type Session = Map<String, Value>;

/// "errored" is not here: a usage limit leaves it set on a running session
/// until its next turn, and a send still lands.
pub const DEAD_STATUSES: &[&str] = &["dead"];

const SENDER_REFUSED: &str = "a sender name is for a caller with no session";

/// Runs agent-manager; `(127, "")` when the binary is not installed.
pub fn agent_manager(args: &[&str]) -> (i32, String) {
    match run(Command::new("agent-manager").args(args), None) {
        Ok(out) => (out.code, out.stdout),
        Err(_) => (127, String::new()),
    }
}

/// Session objects from JSON output; None when it is not a JSON list.
pub fn parse_sessions(out: &str) -> Option<Vec<Session>> {
    let text = if out.is_empty() { "[]" } else { out };
    match serde_json::from_str::<Value>(text).ok()? {
        Value::Array(items) => Some(
            items
                .into_iter()
                .filter_map(|v| match v {
                    Value::Object(o) => Some(o),
                    _ => None,
                })
                .collect(),
        ),
        _ => None,
    }
}

/// Sessions from `sessions --json`; None when agent-manager fails or lies.
pub fn list_sessions() -> Option<Vec<Session>> {
    let (code, out) = agent_manager(&["sessions", "--json"]);
    if code == 0 {
        parse_sessions(&out)
    } else {
        None
    }
}

/// A string field, or "" when it is absent or not a string.
pub fn field<'a>(s: &'a Session, key: &str) -> &'a str {
    s.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub fn status(s: &Session) -> String {
    s.get("status").map(py::str_of).unwrap_or_default()
}

pub fn is_live(s: &Session) -> bool {
    !py::truthy(s.get("archived"))
        && s.get("running") != Some(&Value::Bool(false))
        && !s
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|st| DEAD_STATUSES.contains(&st))
}

/// `agent-manager send` as `sender`; `(message id, error)`, one of them empty.
/// Retries without a sender name when agent-manager refuses it for a caller
/// with no session.
pub fn send_message(session_id: &str, message: &str, sender: &str) -> (String, String) {
    let attempt = |extra: &[&str]| {
        let mut cmd = Command::new("agent-manager");
        cmd.args(["send", session_id, message, "--json"])
            .args(extra);
        match run(&mut cmd, Some(Duration::from_secs(120))) {
            Ok(out) => Ok(out),
            Err(RunError::NotFound) => Err("agent-manager not found".to_string()),
            Err(RunError::TimedOut) => Err("agent-manager send timed out".to_string()),
        }
    };
    let mut r = attempt(&["--from", sender]);
    if let Ok(out) = &r
        && out.code != 0
        && out.stderr.contains(SENDER_REFUSED)
    {
        r = attempt(&[]);
    }
    let out = match r {
        Ok(out) => out,
        Err(e) => return (String::new(), e),
    };
    if out.code != 0 {
        let text = if out.stderr.is_empty() {
            &out.stdout
        } else {
            &out.stderr
        };
        let text = text.trim();
        let err = if text.is_empty() {
            format!("agent-manager exited {}", out.code)
        } else {
            text.to_string()
        };
        return (String::new(), err);
    }
    let raw = if out.stdout.is_empty() {
        "{}"
    } else {
        &out.stdout
    };
    if let Ok(Value::Object(data)) = serde_json::from_str::<Value>(raw) {
        for key in ["error", "refused"] {
            if py::truthy(data.get(key)) {
                return (
                    String::new(),
                    data.get(key).map(py::str_of).unwrap_or_default(),
                );
            }
        }
        let mid = match data.get("message_id") {
            Some(v) => Some(v),
            None => data.get("id"),
        };
        if let Some(mid) = mid.filter(|v| !v.is_null()) {
            return (py::str_of(mid), String::new());
        }
    }
    (
        String::new(),
        "agent-manager send printed no message id".into(),
    )
}

/// agent-manager's message cap before `limits` existed.
pub const LEGACY_MAX_MESSAGE: usize = 8000;
/// Keeps a message under Linux's 128 KiB cap on one argv string: send passes
/// it as an argument.
pub const ARGV_MAX: usize = 124 * 1024;

/// The largest message agent-manager takes, from `limits --json`;
/// [`LEGACY_MAX_MESSAGE`] on any error.
pub fn max_message_bytes() -> usize {
    ask_max_message_bytes().unwrap_or(LEGACY_MAX_MESSAGE)
}

/// The same, None when agent-manager could not be asked.
pub fn ask_max_message_bytes() -> Option<usize> {
    let mut cmd = Command::new("agent-manager");
    match run(
        cmd.args(["limits", "--json"]),
        Some(Duration::from_secs(30)),
    ) {
        Ok(out) if out.code == 0 => Some(limit_from(&out.stdout)),
        _ => None,
    }
}

fn limit_from(out: &str) -> usize {
    serde_json::from_str::<Value>(out)
        .ok()
        .and_then(|v| v.get("max_message_bytes").and_then(Value::as_u64))
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n > 0)
        .map_or(LEGACY_MAX_MESSAGE, |n| n.min(ARGV_MAX))
}

/// Match by id, then by name: live, then unarchived, then any (list order).
pub fn find_session<'a>(key: &str, sessions: &'a [Session]) -> Option<&'a Session> {
    if let Some(s) = sessions.iter().find(|s| field(s, "id") == key) {
        return Some(s);
    }
    let named: Vec<&Session> = sessions
        .iter()
        .filter(|s| field(s, "name") == key)
        .collect();
    let tiers: [&dyn Fn(&Session) -> bool; 3] = [
        &|s| is_live(s),
        &|s| !py::truthy(s.get("archived")),
        &|_| true,
    ];
    tiers
        .iter()
        .find_map(|tier| named.iter().copied().find(|s| tier(s)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sessions(v: Value) -> Vec<Session> {
        parse_sessions(&v.to_string()).unwrap_or_default()
    }

    #[test]
    fn find_prefers_id_then_live_name() {
        let list = sessions(json!([
            {"id": "a", "name": "w", "archived": true},
            {"id": "b", "name": "w", "running": false},
            {"id": "c", "name": "w"},
        ]));
        assert_eq!(find_session("a", &list).map(|s| field(s, "id")), Some("a"));
        assert_eq!(find_session("w", &list).map(|s| field(s, "id")), Some("c"));
        assert!(find_session("zz", &list).is_none());
        let none_live = sessions(json!([
            {"id": "a", "name": "w", "archived": true},
            {"id": "b", "name": "w", "running": false},
        ]));
        assert_eq!(
            find_session("w", &none_live).map(|s| field(s, "id")),
            Some("b")
        );
    }

    #[test]
    fn limit_reads_max_message_bytes() {
        assert_eq!(limit_from(r#"{"max_message_bytes": 32000}"#), 32000);
        assert_eq!(limit_from(r#"{"max_message_bytes": 999999999}"#), ARGV_MAX);
        for bad in [
            "",
            "{}",
            "[]",
            r#"{"max_message_bytes": 0}"#,
            r#"{"max_message_bytes": -5}"#,
            r#"{"max_message_bytes": "9"}"#,
        ] {
            assert_eq!(limit_from(bad), LEGACY_MAX_MESSAGE, "{bad}");
        }
    }

    #[test]
    fn liveness() {
        let l = sessions(json!([
            {"id": "a", "status": "dead"},
            {"id": "b", "status": "errored"},
            {"id": "c", "archived": 1},
        ]));
        assert!(!is_live(&l[0]));
        assert!(is_live(&l[1]));
        assert!(!is_live(&l[2]));
        assert!(parse_sessions("{}").is_none());
        assert_eq!(parse_sessions("").map(|v| v.len()), Some(0));
    }
}
