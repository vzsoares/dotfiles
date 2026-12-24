//! `resume.limit_switch`: which limited sessions may move to Codex, what was
//! already offered, and `zen-resume-watch switch`.

use std::fs::{self, File, OpenOptions};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::Value;
use zen_am::{Session, agent_manager, field};
use zen_core::out::fail;
use zen_core::{config, paths, py};

use super::{LIMIT, last_line, limit_cleared, run_merged, say, screen_tail, session_rows};

const TOOL: &str = "zen-resume-watch";
/// An offer older than the longest limit window belongs to an earlier limit.
const OFFER_TTL: u64 = 8 * 86_400;

static RESET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bresets?(?:\s+at)?\s+([^.·∙|()\n]{1,40})").expect("static pattern")
});

pub(super) fn enabled() -> bool {
    config::load().is_ok_and(|c| c["resume"]["limit_switch"] == Value::Bool(true))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Fixed under HOME: the watcher and `switch` run in different terminals.
fn state_dir() -> PathBuf {
    paths::home().join(".cache/zen/resume-watch")
}

fn offer_path(id: &str) -> PathBuf {
    state_dir().join(format!("offer-{id}"))
}

/// Held around "resume this session" and "switch this session", so only one of
/// them happens.
pub(super) fn lock(id: &str) -> Option<File> {
    fs::create_dir_all(state_dir()).ok()?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state_dir().join(format!("lock-{id}")))
        .ok()?;
    file.lock().ok()?;
    Some(file)
}

/// The reset time of the offer made for the current limit of `id`.
pub(super) fn offered(id: &str) -> Option<String> {
    let text = fs::read_to_string(offer_path(id)).ok()?;
    let (at, reset) = text.split_once('\t')?;
    (now().saturating_sub(at.parse().ok()?) < OFFER_TTL).then(|| reset.trim_end().to_string())
}

pub(super) fn withdraw(id: &str) {
    let _ = fs::remove_file(offer_path(id));
}

fn reset_text(tail: &str) -> String {
    RESET
        .captures_iter(tail)
        // "esc to reset input" is no reset time.
        .filter(|c| c[1].contains(|ch: char| ch.is_ascii_digit()))
        .last()
        .map_or_else(|| "time not shown".into(), |c| c[1].trim().to_string())
}

/// Every session, archived ones included; None when agent-manager cannot say.
pub(super) fn all_sessions() -> Option<Vec<Session>> {
    let (code, out) = agent_manager(&["sessions", "--all", "--json"]);
    (code == 0).then(|| session_rows(&out)).flatten()
}

pub(super) fn by_id<'a>(sessions: &'a [Session], id: &str) -> Option<&'a Session> {
    sessions.iter().find(|s| field(s, "id") == id)
}

/// The routing tier of a Claude model id or alias.
fn tier(routing: &Value, model: &str) -> Option<String> {
    let tiers = routing["providers"]["claude"]["tiers"].as_object()?;
    if let Some((name, _)) = tiers.iter().find(|(_, t)| t["model"] == model) {
        return Some(name.clone());
    }
    [
        ("haiku", "routine"),
        ("sonnet", "normal"),
        ("opus", "complex"),
    ]
    .iter()
    .find(|(family, _)| model.split(['-', '[']).any(|part| part == *family))
    .map(|(_, tier)| (*tier).to_string())
}

pub(super) struct Route {
    model: String,
    effort: String,
}

/// The Codex route for session `s`, or why it may not move.
pub(super) fn route_for(s: &Session) -> Result<Route, String> {
    let path = paths::repo().join("agents/routing.json");
    let routing: Value = fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(|| format!("cannot read {}", path.display()))?;
    let read_only = routing["read_only_roles"].as_array();
    let exempt = ["chief", "orchestrator"]
        .into_iter()
        .chain(read_only.into_iter().flatten().filter_map(Value::as_str));
    let (name, env) = (field(s, "name"), field(s, "environment"));
    for role in exempt {
        let by_name = matches!(role, "chief" | "orchestrator") && name == role;
        if by_name || env == format!("role-{role}") {
            return Err(format!("the {role} role stays on Claude"));
        }
    }
    let model = field(s, "model");
    if model.is_empty() {
        return Err("no model is recorded for it, so there is no Codex one to match".into());
    }
    let tier = tier(&routing, model)
        .ok_or_else(|| format!("{model} has no Codex match (only Haiku, Sonnet and Opus do)"))?;
    let out = match run_merged("zen-route", &["resolve", &tier, "--provider", "codex"]) {
        Some((0, out)) => out,
        Some((_, out)) => return Err(last_line(&out).to_string()),
        None => return Err("zen-route: command not found".into()),
    };
    let words: Vec<&str> = last_line(&out).split_whitespace().collect();
    let ["--tool", "codex", "--model", model, "--effort", effort] = words[..] else {
        return Err(format!("unexpected zen-route output: {}", last_line(&out)));
    };
    if crate::quota::codex_at_limit() {
        return Err("Codex is at its own usage limit".into());
    }
    Ok(Route {
        model: model.to_string(),
        effort: effort.to_string(),
    })
}

/// Prints the switch command for `id` once per limit event.
pub(super) fn offer(sessions: &[Session], id: &str, tail: &str) {
    let reset = reset_text(tail);
    if offered(id).as_deref() == Some(&reset) {
        return;
    }
    let Some(s) = by_id(sessions, id) else { return };
    if route_for(s).is_err() {
        return;
    }
    if fs::create_dir_all(state_dir()).is_err()
        || fs::write(offer_path(id), format!("{}\t{reset}\n", now())).is_err()
    {
        say(&format!("could not record the Codex offer for {id}"));
        return;
    }
    say(&format!(
        "{} ({id}) waits for the limit to reset ({reset}); to move it to Codex instead: {TOOL} switch {id}",
        field(s, "name")
    ));
}

/// A guard against mistakes, not a security wall. AGENT_MANAGER_SESSION_ID is
/// set in user terminals too; only agent sessions are in the session list.
fn inside_agent(sessions: &[Session]) -> bool {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    env("CLAUDECODE").is_some()
        || env("AGENT_MANAGER_AGENT_PID").is_some()
        || env("AGENT_MANAGER_SESSION_ID").is_some_and(|id| by_id(sessions, &id).is_some())
}

fn find<'a>(sessions: &'a [Session], key: &str) -> Result<&'a Session, String> {
    if let Some(s) = by_id(sessions, key) {
        return Ok(s);
    }
    let mut named = sessions
        .iter()
        .filter(|s| field(s, "name") == key && !py::truthy(s.get("archived")));
    match (named.next(), named.next()) {
        (Some(s), None) => Ok(s),
        (Some(_), Some(_)) => Err(format!("several sessions are named {key}: use the id")),
        _ => Err(format!("no session {key}")),
    }
}

fn movable(s: &Session) -> Result<(), String> {
    let name = field(s, "name");
    if py::truthy(s.get("archived")) || !py::truthy(s.get("running")) {
        Err(format!("{name} is not running"))
    } else if field(s, "tool") != "claude" {
        Err(format!("{name} is already on {}", field(s, "tool")))
    } else {
        Ok(())
    }
}

fn switch(key: &str) -> Result<String, String> {
    if !enabled() {
        return Err("resume.limit_switch is off in zen.json".into());
    }
    let list = || all_sessions().ok_or("agent-manager cannot list sessions");
    let sessions = list()?;
    if inside_agent(&sessions) {
        return Err("only you run this: open a terminal outside any agent session".into());
    }
    let id = field(find(&sessions, key)?, "id");
    let _held = lock(id).ok_or("cannot lock the session's state")?;
    let sessions = list()?;
    let s = find(&sessions, id)?;
    movable(s)?;
    let name = field(s, "name");
    // First, so the refusal names the role, model or Codex reason.
    let route = route_for(s).map_err(|why| format!("{name}: {why}"))?;
    if offered(id).is_none() {
        return Err(format!(
            "no open limit for {name}: the watcher has not offered it, or the limit has reset"
        ));
    }
    if !LIMIT.is_match(&screen_tail(id)) {
        return Err(format!("{name} no longer shows a usage limit"));
    }
    if limit_cleared() {
        return Err("the limit has reset: the watcher resumes the session".into());
    }
    let args = [
        "switch",
        id,
        "--tool",
        "codex",
        "--model",
        &route.model,
        "--effort",
        &route.effort,
    ];
    let (code, out) = run_merged("agent-manager", &args)
        .unwrap_or_else(|| (127, "agent-manager: command not found".into()));
    // A switch can fail after the session already changed tool.
    let after = all_sessions();
    let after = after.as_deref().and_then(|a| by_id(a, id));
    let on_claude = after.is_none_or(|s| field(s, "tool") == "claude");
    if code == 0 {
        withdraw(id);
        return Ok(format!(
            "moved {name} to Codex ({} / {})",
            route.model, route.effort
        ));
    }
    let lines: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let why = match lines.join(" ") {
        all if all.is_empty() => "agent-manager switch failed".to_string(),
        all => all,
    };
    Err(if on_claude {
        format!("{why}; {name} stays on Claude and resumes at the reset")
    } else {
        format!("{why}; {name} is on Codex now: check it, agent-manager revive {id}")
    })
}

pub(super) fn run(key: &str) -> i32 {
    match switch(key) {
        Ok(done) => {
            say(&done);
            0
        }
        Err(why) => fail(TOOL, &why, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reset_time_from_the_screen() {
        for (screen, want) in [
            ("Your limit will reset at 3pm.", "3pm"),
            (
                "5-hour limit reached ∙ resets 11:30pm (America/Sao_Paulo)",
                "11:30pm",
            ),
            ("Weekly limit reached · resets Oct 6 at 5pm", "Oct 6 at 5pm"),
            (
                "You've hit your 5-hour limit · resets 4pm (America/Sao_Paulo)",
                "4pm",
            ),
            (
                "You've hit your session limit · resets 12:20pm (America/Sao_Paulo)",
                "12:20pm",
            ),
            (
                "You've hit your Opus limit · resets Nov 24 at 4pm (America/Sao_Paulo)",
                "Nov 24 at 4pm",
            ),
            ("usage limit reached", "time not shown"),
            ("limit will reset at 3pm\npress esc to reset input", "3pm"),
        ] {
            assert_eq!(reset_text(screen), want, "{screen}");
        }
    }

    #[test]
    fn model_to_tier() {
        let routing = json!({"providers": {"claude": {"tiers": {
            "normal": {"model": "claude-sonnet-5-6"},
        }}}});
        for (model, want) in [
            ("claude-sonnet-5-6", Some("normal")),
            ("claude-opus-5-5", Some("complex")),
            ("opus[1m]", Some("complex")),
            ("haiku", Some("routine")),
            ("fable", None),
            ("", None),
        ] {
            assert_eq!(tier(&routing, model).as_deref(), want, "{model}");
        }
    }
}
