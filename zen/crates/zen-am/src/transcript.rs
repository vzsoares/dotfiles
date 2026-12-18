//! Session transcripts: claude's `~/.claude/projects/<slug>/<id>.jsonl` and
//! pi's session files.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use zen_core::{paths, py};

use crate::{Session, field};

fn re(p: &str) -> Regex {
    Regex::new(p).expect("static pattern")
}

static BG_START: LazyLock<Regex> =
    LazyLock::new(|| re(r"^Command running in background with ID: ([\w-]+)"));
static TASK_ID: LazyLock<Regex> = LazyLock::new(|| re(r"<task-id>([\w-]+)</task-id>"));
// TaskStop's tool_result; a stopped run gets no <task-notification>.
static BG_STOP: LazyLock<Regex> =
    LazyLock::new(|| re(r#"^\{"message":"Successfully stopped task: ([\w-]+)"#));

fn is_sidechain(rec: &Value) -> bool {
    py::truthy(rec.get("isSidechain"))
}

/// Prompt queued while the agent was busy (a mid-turn `<task-notification>`).
fn queued_texts(rec: &Value) -> Vec<&str> {
    let attachment = rec.get("attachment");
    if rec.get("type").and_then(Value::as_str) != Some("attachment") || is_sidechain(rec) {
        return vec![];
    }
    match attachment {
        Some(a) if a.get("type").and_then(Value::as_str) == Some("queued_command") => a
            .get("prompt")
            .and_then(Value::as_str)
            .into_iter()
            .collect(),
        _ => vec![],
    }
}

/// `(tool_result texts, plain texts)` of a main-chain user record.
fn user_texts(rec: &Value) -> (Vec<String>, Vec<String>) {
    let msg = rec.get("message").filter(|m| m.is_object());
    if rec.get("type").and_then(Value::as_str) != Some("user") || is_sidechain(rec) {
        return (vec![], vec![]);
    }
    let Some(msg) = msg else {
        return (vec![], vec![]);
    };
    match msg.get("content") {
        Some(Value::String(s)) => (vec![], vec![s.clone()]),
        Some(Value::Array(blocks)) => {
            let (mut results, mut texts) = (vec![], vec![]);
            for block in blocks.iter().filter(|b| b.is_object()) {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => texts.push(text_field(block)),
                    Some("tool_result") => match block.get("content") {
                        Some(Value::String(s)) => results.push(s.clone()),
                        Some(Value::Array(inner)) => results.extend(
                            inner
                                .iter()
                                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                                .map(text_field),
                        ),
                        _ => {}
                    },
                    _ => {}
                }
            }
            (results, texts)
        }
        _ => (vec![], vec![]),
    }
}

fn text_field(block: &Value) -> String {
    block.get("text").map(py::str_of).unwrap_or_default()
}

/// IDs of Bash background runs not yet notified or stopped, oldest first.
pub fn pending_background(records: &[Value]) -> Vec<String> {
    let mut pending: Vec<String> = Vec::new();
    for rec in records {
        let (results, texts) = user_texts(rec);
        for result in &results {
            if let Some(c) = BG_START.captures(result) {
                let id = c[1].to_string();
                if !pending.contains(&id) {
                    pending.push(id);
                }
            }
            if let Some(c) = BG_STOP.captures(result) {
                pending.retain(|p| p != &c[1]);
            }
        }
        let queued = queued_texts(rec);
        for text in texts.iter().map(String::as_str).chain(queued) {
            if text.contains("<task-notification>") {
                for c in TASK_ID.captures_iter(text) {
                    pending.retain(|p| p != &c[1]);
                }
            }
        }
    }
    pending
}

pub fn project_slug(directory: &str) -> String {
    directory
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// pi's session dir name for a cwd (session-manager getDefaultSessionDirPath).
pub fn pi_slug(directory: &str) -> String {
    let trimmed = directory.strip_prefix(['/', '\\']).unwrap_or(directory);
    let body: String = trimmed
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') {
                '-'
            } else {
                c
            }
        })
        .collect();
    format!("--{body}--")
}

pub fn is_pi(s: &Session) -> bool {
    s.get("tool").and_then(Value::as_str) == Some("pi")
}

/// The transcript file of a session; `root` replaces the default base dirs.
pub fn transcript_path(s: &Session, root: Option<&Path>) -> Option<PathBuf> {
    let directory = s.get("directory")?.as_str()?;
    let agent_id = s.get("agent_session_id")?.as_str()?;
    if !is_pi(s) {
        let base = root.map_or_else(|| paths::home().join(".claude/projects"), Path::to_path_buf);
        return Some(
            base.join(project_slug(directory))
                .join(format!("{agent_id}.jsonl")),
        );
    }
    // Boxed pi (pi-box env profile) first, then host pi. The box names the
    // dir after the physical cwd (pwd -P).
    let bases: Vec<PathBuf> = match root {
        Some(r) => vec![r.to_path_buf()],
        None => vec![
            paths::home().join("pi-box/agent/sessions"),
            paths::home().join(".pi/agent/sessions"),
        ],
    };
    let suffix = format!("_{agent_id}.jsonl");
    let real = fs::canonicalize(directory).map_or_else(
        |_| directory.to_string(),
        |p| p.to_string_lossy().into_owned(),
    );
    for base in bases {
        let mut dirs = vec![directory.to_string()];
        if real != directory {
            dirs.push(real.clone());
        }
        for d in dirs {
            let mut found: Vec<PathBuf> = fs::read_dir(base.join(pi_slug(&d)))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().ends_with(&suffix))
                })
                .collect();
            found.sort();
            if let Some(last) = found.pop() {
                return Some(last);
            }
        }
    }
    None
}

/// Every JSON object line of a transcript (unreadable lines are skipped).
pub fn records(path: &Path) -> Vec<Value> {
    let text = fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    py::splitlines(&text)
        .into_iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(Value::is_object)
        .collect()
}

/// The `message` of a main-chain assistant record.
pub fn assistant_message(rec: &Value) -> Option<&Value> {
    if rec.get("type").and_then(Value::as_str) != Some("assistant") || is_sidechain(rec) {
        return None;
    }
    rec.get("message").filter(|m| m.is_object())
}

pub fn text_of(msg: &Value) -> String {
    match msg.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .map(text_field)
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// `(uuid, text)` of the last end_turn assistant message, or `("", "")`.
/// One API message can span several jsonl records (one per content block), so
/// text is gathered from every record sharing the end_turn message's id.
pub fn last_end_turn(path: &Path) -> (String, String) {
    if !path.exists() {
        return Default::default();
    }
    let recs = records(path);
    for i in (0..recs.len()).rev() {
        let Some(msg) = assistant_message(&recs[i]) else {
            continue;
        };
        if msg.get("stop_reason").and_then(Value::as_str) != Some("end_turn") {
            continue;
        }
        let msg_id = msg.get("id").filter(|v| py::truthy(Some(v)));
        let parts: Vec<String> = recs[..=i]
            .iter()
            .enumerate()
            .filter_map(|(j, rec)| {
                let other = assistant_message(rec)?;
                (j == i || (msg_id.is_some() && other.get("id") == msg_id)).then(|| text_of(other))
            })
            .filter(|p| !p.is_empty())
            .collect();
        let uuid = recs[i]
            .get("uuid")
            .map_or_else(|| i.to_string(), py::str_of);
        return (uuid, parts.join("\n").trim().to_string());
    }
    Default::default()
}

/// Name for a session in output: its name, else its id.
pub fn label(s: &Session) -> String {
    let name = field(s, "name");
    if name.is_empty() {
        s.get("id").map(py::str_of).unwrap_or_default()
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn slugs() {
        assert_eq!(project_slug("/a/b_c.d"), "-a-b-c-d");
        assert_eq!(pi_slug("/Users/me/x"), "--Users-me-x--");
    }

    #[test]
    fn background_runs_end_on_notification_or_stop() {
        let recs = vec![
            json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "content": "Command running in background with ID: b1"},
                {"type": "tool_result", "content": [{"type": "text", "text": "Command running in background with ID: b2"}]},
            ]}}),
            json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "content": "{\"message\":\"Successfully stopped task: b2\"}"},
            ]}}),
        ];
        assert_eq!(pending_background(&recs), vec!["b1"]);
        let mut more = recs;
        more.push(
            json!({"type": "attachment", "attachment": {"type": "queued_command",
            "prompt": "<task-notification><task-id>b1</task-id>"}}),
        );
        assert!(pending_background(&more).is_empty());
    }
}
