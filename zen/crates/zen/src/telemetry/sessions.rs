//! Session metadata: agent-manager rows, role, repo and model (port of
//! sessions.go).

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use rusqlite::Connection;
use serde::Deserialize;

use super::hook::nullable;
use super::{Fail, Now, gofmt};

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct AmSession {
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub group: String,
    #[serde(deserialize_with = "nullable")]
    pub directory: String,
    #[serde(deserialize_with = "nullable")]
    pub environment: String,
    #[serde(deserialize_with = "nullable")]
    pub agent_session_id: String,
}

/// agent-manager's sessions, archived ones included.
pub fn am_rows() -> Result<Vec<AmSession>, Fail> {
    let out = output_within(
        Command::new("agent-manager").args(["sessions", "--json"]),
        Duration::from_secs(30),
    )
    .map_err(|e| Fail::from(format!("agent-manager sessions: {e}")))?;
    serde_json::from_slice::<Option<Vec<AmSession>>>(&out)
        .map(Option::unwrap_or_default)
        .map_err(|e| Fail::from(format!("agent-manager sessions: {e}")))
}

/// stdout of a command that exits 0 within `limit`; else Go's exec error text.
fn output_within(cmd: &mut Command, limit: Duration) -> Result<Vec<u8>, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!("exec: {name:?}: executable file not found in $PATH")
            }
            _ => format!("fork/exec {name}: {}", zen_flowdb::os_err(&e)),
        })?;
    let mut stdout = child.stdout.take().ok_or("no stdout pipe")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        stdout.read_to_end(&mut buf).map(|_| buf)
    });
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        if let Ok(Some(st)) = child.try_wait() {
            break st;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("signal: killed".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let buf = reader
        .join()
        .map_err(|_| "reader panicked".to_owned())?
        .map_err(|e| zen_flowdb::os_err(&e))?;
    match status.code() {
        Some(0) => Ok(buf),
        Some(n) => Err(format!("exit status {n}")),
        None => Err("signal: killed".into()),
    }
}

pub fn by_agent_session(rows: Vec<AmSession>) -> HashMap<String, AmSession> {
    rows.into_iter()
        .filter(|r| !r.agent_session_id.is_empty())
        .map(|r| (r.agent_session_id.clone(), r))
        .collect()
}

/// Best effort: a missing or failing agent-manager yields no rows.
pub fn am_sessions() -> HashMap<String, AmSession> {
    by_agent_session(am_rows().unwrap_or_default())
}

pub fn role_of(name: &str, dir: &str, env: &str) -> &'static str {
    if env == "role-explorer" {
        "explorer"
    } else if name.eq_ignore_ascii_case("chief") {
        "chief"
    } else if name.eq_ignore_ascii_case("orchestrator") {
        "orchestrator"
    } else if name.starts_with("spec-") {
        "spec-writer"
    } else if is_worktree(dir) {
        "worker"
    } else {
        "agent"
    }
}

fn git_out(dir: &str, args: &[&str]) -> Option<String> {
    if dir.is_empty() || !Path::new(dir).is_dir() {
        return None;
    }
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// `filepath.Dir`: everything up to the last `/`, cleaned.
fn dir_of(p: &str) -> String {
    clean(p.rfind('/').map_or("", |i| &p[..=i]))
}

/// `filepath.Clean`.
fn clean(p: &str) -> String {
    let rooted = p.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." if parts.last().is_some_and(|l| *l != "..") => {
                parts.pop();
            }
            ".." if rooted => {}
            s => parts.push(s),
        }
    }
    let body = parts.join("/");
    match (rooted, body.is_empty()) {
        (true, _) => format!("/{body}"),
        (false, true) => ".".into(),
        (false, false) => body,
    }
}

/// A linked worktree, or once removed, a dir under `<repo>-worktrees/`.
fn is_worktree(dir: &str) -> bool {
    if let Some(out) = git_out(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ],
    ) {
        let lines: Vec<&str> = out.split('\n').collect();
        return lines.len() == 2 && lines[0] != lines[1];
    }
    dir_of(dir).ends_with("-worktrees")
}

/// The repo a dir belongs to: the parent of its git common dir.
pub fn repo_of(dir: &str) -> String {
    if dir.is_empty() {
        return String::new();
    }
    if let Some(out) = git_out(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ) {
        return gofmt::base(&dir_of(&out)).to_owned();
    }
    let parent = dir_of(dir);
    if parent.ends_with("-worktrees") {
        return gofmt::base(&parent)
            .trim_end_matches("-worktrees")
            .to_owned();
    }
    gofmt::base(dir).to_owned()
}

/// The last assistant message.model in the transcript's final MiB.
pub fn last_model(transcript: &Path) -> String {
    const TAIL: u64 = 1 << 20;
    let Ok(mut f) = std::fs::File::open(transcript) else {
        return String::new();
    };
    if let Ok(md) = f.metadata()
        && md.len() > TAIL
    {
        let _ = f.seek(SeekFrom::Start(md.len() - TAIL));
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    buf.split(|&b| b == b'\n')
        .rev()
        .map(model_of)
        .find(|m| !m.is_empty())
        .unwrap_or_default()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ModelLine {
    #[serde(rename = "type", deserialize_with = "nullable")]
    kind: String,
    #[serde(deserialize_with = "nullable")]
    message: ModelMsg,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ModelMsg {
    #[serde(deserialize_with = "nullable")]
    model: String,
}

pub fn model_of(line: &[u8]) -> String {
    let has = |needle: &[u8]| line.windows(needle.len()).any(|w| w == needle);
    if !has(b"\"model\"") || !has(b"\"assistant\"") {
        return String::new();
    }
    match serde_json::from_slice::<ModelLine>(line) {
        Ok(e) if e.kind == "assistant" && !e.message.model.starts_with('<') => e.message.model,
        _ => String::new(),
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Meta {
    pub session_id: String,
    pub am_session: String,
    pub name: String,
    pub group: String,
    pub role: String,
    pub model: String,
    pub repo: String,
}

pub fn upsert(conn: &Connection, m: &Meta, now: &Now) -> rusqlite::Result<usize> {
    conn.execute(
        "INSERT INTO tool_sessions (session_id, am_session, name, grp, role, model, repo, updated)
		VALUES (?, ?, ?, ?, ?, ?, ?, ?)
		ON CONFLICT (session_id) DO UPDATE SET
			am_session = CASE WHEN excluded.am_session != '' THEN excluded.am_session ELSE am_session END,
			name = CASE WHEN excluded.name != '' THEN excluded.name ELSE name END,
			grp = CASE WHEN excluded.grp != '' THEN excluded.grp ELSE grp END,
			role = CASE WHEN excluded.name != '' OR name = '' THEN excluded.role ELSE role END,
			model = CASE WHEN excluded.model != '' THEN excluded.model ELSE model END,
			repo = CASE WHEN excluded.repo != '' THEN excluded.repo ELSE repo END,
			updated = excluded.updated",
        rusqlite::params![
            m.session_id,
            m.am_session,
            m.name,
            m.group,
            m.role,
            m.model,
            m.repo,
            gofmt::ts(now)
        ],
    )
}

/// A session's metadata from agent-manager, else the first cwd its calls saw.
pub fn meta_for(session_id: &str, cwd: &str, model: &str, am: &HashMap<String, AmSession>) -> Meta {
    let mut m = Meta {
        session_id: session_id.to_owned(),
        model: model.to_owned(),
        ..Meta::default()
    };
    let (mut dir, mut env) = (cwd.to_owned(), String::new());
    if let Some(s) = am.get(session_id) {
        m.am_session.clone_from(&s.id);
        m.name.clone_from(&s.name);
        m.group.clone_from(&s.group);
        env.clone_from(&s.environment);
        if !s.directory.is_empty() {
            dir.clone_from(&s.directory);
        }
    }
    m.role = role_of(&m.name, &dir, &env).to_owned();
    m.repo = repo_of(&dir);
    m
}

pub fn projects_dir(home: &Path) -> PathBuf {
    home.join(".claude").join("projects")
}

/// `<projects>/*/<session>.jsonl`, the first in name order.
pub fn find_transcript(home: &Path, session_id: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(projects_dir(home))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    dirs.sort();
    let file = format!("{session_id}.jsonl");
    dirs.into_iter()
        .map(|d| d.join(&file))
        .find(|p| std::fs::symlink_metadata(p).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_repos() {
        assert_eq!(role_of("x", "", "role-explorer"), "explorer");
        assert_eq!(role_of("Chief", "", ""), "chief");
        assert_eq!(role_of("spec-1274", "", ""), "spec-writer");
        assert_eq!(role_of("w", "/gone/dotfiles-worktrees/w1", ""), "worker");
        assert_eq!(role_of("w", "/gone/dotfiles", ""), "agent");
        assert_eq!(repo_of("/gone/dotfiles-worktrees/w1"), "dotfiles");
        assert_eq!(repo_of("/gone/dotfiles"), "dotfiles");
        assert_eq!(dir_of("/a/b/"), "/a/b");
        assert_eq!(dir_of("/a/./b/../c"), "/a");
        assert_eq!(dir_of("../x"), "..");
        assert_eq!(dir_of("/x"), "/");
        assert_eq!(dir_of("/a"), "/");
        assert_eq!(dir_of("a"), ".");
    }

    #[test]
    fn model_lines() {
        assert_eq!(
            model_of(br#"{"type":"assistant","message":{"model":"claude-x"}}"#),
            "claude-x"
        );
        assert_eq!(
            model_of(br#"{"type":"assistant","message":{"model":"<synthetic>"}}"#),
            ""
        );
        assert_eq!(
            model_of(br#"{"type":"user","message":{"model":"assistant"}}"#),
            ""
        );
    }
}
