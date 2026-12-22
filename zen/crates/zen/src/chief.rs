//! zen-chief: message the live chief session, whatever its id is now.

use std::ffi::OsString;
use std::process::Command;

use serde_json::{Value, json};
use zen_am::{Out, RunError, Session, run as run_command};
use zen_core::{args, out, py};

const HELP: &str = "Message the live chief.

usage: zen-chief <message> [--json]
       zen-chief --status <id> [--json]

Exit codes: 0 ok, 1 several chiefs or agent-manager failed or refused,
2 usage, 3 no live chief.
";
const SENDER: &str = "zenha";
const NAME: &str = "chief";
const SENDER_REFUSED: &str = "a sender name is for a caller with no session";
const NO_CHIEF_EXIT: i32 = 3;

type Failure = (i32, String);

fn fail(msg: impl Into<String>) -> Failure {
    (1, msg.into())
}

/// The id of the one live chief session.
fn resolve(sessions: Option<Vec<Session>>) -> Result<String, Failure> {
    let sessions =
        sessions.ok_or_else(|| fail("could not list sessions (agent-manager failed)"))?;
    let live: Vec<&Session> = sessions
        .iter()
        .filter(|s| zen_am::field(s, "name") == NAME && zen_am::is_live(s))
        .collect();
    let id = |s: &Session| s.get("id").map_or_else(|| "None".into(), py::str_of);
    match live.as_slice() {
        [] => Err((NO_CHIEF_EXIT, format!("no live session named '{NAME}'"))),
        [one] => Ok(id(one)),
        many => {
            let ids: Vec<String> = many.iter().map(|s| id(s)).collect();
            Err(fail(format!(
                "{} live sessions named '{NAME}': {}",
                many.len(),
                ids.join(", ")
            )))
        }
    }
}

fn agent_manager(args: &[&str]) -> Result<Out, Failure> {
    run_command(Command::new("agent-manager").args(args), None).map_err(|e| {
        fail(match e {
            RunError::NotFound => "agent-manager not found",
            RunError::TimedOut => "agent-manager timed out",
        })
    })
}

fn status(id: &str) -> Result<String, Failure> {
    let mut r = agent_manager(&["message-status", id, "--from", SENDER, "--json"])?;
    if r.code != 0 && r.stderr.contains(SENDER_REFUSED) {
        r = agent_manager(&["message-status", id, "--json"])?;
    }
    if r.code != 0 {
        let text = if r.stderr.is_empty() {
            r.stdout.trim()
        } else {
            r.stderr.trim()
        };
        return Err(fail(if text.is_empty() {
            format!("agent-manager exited {}", r.code)
        } else {
            text.to_string()
        }));
    }
    let data: Value =
        serde_json::from_str(&r.stdout).map_err(|_| fail("message-status printed no JSON"))?;
    data.get("state")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| fail("message-status printed no state"))
}

fn send(message: &str) -> Result<(String, String), Failure> {
    let session = resolve(zen_am::list_sessions())?;
    let (id, error) = zen_am::send_message(&session, message, SENDER);
    if id.is_empty() {
        return Err(fail(error));
    }
    Ok((id, session))
}

fn usage(msg: &str) -> Failure {
    (2, msg.into())
}

fn chief(args: &[String]) -> Result<(), Failure> {
    // As argparse did, a dash-leading argument with a space is a message.
    let (dashed, options): (Vec<String>, Vec<String>) = args
        .iter()
        .cloned()
        .partition(|a| a.starts_with('-') && a.contains(' ') && !a.starts_with("--status="));
    let mut p =
        args::parse(&options, &["--json", "--help", "-h"], &["--status"]).map_err(|e| usage(&e))?;
    p.pos.extend(dashed);
    if p.flag("--help") || p.flag("-h") {
        out::print(HELP);
        return Ok(());
    }
    if p.pos.len() > 1 {
        return Err(usage("unrecognized arguments"));
    }
    let as_json = p.flag("--json");
    match (p.pos.first(), p.value("--status")) {
        (None, Some(id)) => {
            let value = status(id)?;
            let line = if as_json {
                py::dumps(&json!({"status": value}), None)
            } else {
                value
            };
            out::print(&format!("{line}\n"));
        }
        (Some(message), None) => {
            if message.trim().is_empty() {
                return Err(usage("message is empty"));
            }
            let (id, session) = send(message)?;
            let line = if as_json {
                py::dumps(&json!({"id": id, "session": session}), None)
            } else {
                id
            };
            out::print(&format!("{line}\n"));
        }
        _ => return Err(usage("give a message, or --status ID")),
    }
    Ok(())
}

pub fn run(raw: Vec<OsString>) -> i32 {
    match chief(&args::text(raw)) {
        Ok(()) => 0,
        Err((code, msg)) => out::fail("zen-chief", &msg, code),
    }
}
