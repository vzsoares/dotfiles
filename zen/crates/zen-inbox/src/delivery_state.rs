use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

pub struct State {
    conn: Connection,
}
#[derive(Default)]
pub struct Session {
    pub name: String,
    pub tool: String,
    pub cwd: String,
    pub status: String,
    pub archived: bool,
    pub agent_ids: Vec<String>,
    /// The session that started this one, "" when not known.
    pub spawned_by: String,
}
pub struct Message {
    pub id: i64,
    pub session_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub body: String,
    pub sent: DateTime<Utc>,
    pub delivered: bool,
    pub dropped: bool,
    pub withdrawn: Option<Withdrawn>,
    /// nanduti's own notice carrying returned messages back to their sender.
    pub notice: bool,
}
/// Why a message must never be sent again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Withdrawn {
    Cancelled(DateTime<Utc>),
    /// The recipient ended first and nanduti gave it back to its sender.
    Returned(DateTime<Utc>),
    /// The time is when the old one was cancelled, if it was.
    Replaced(Option<DateTime<Utc>>),
    /// By a caller outside every session: the user.
    TakenBack(DateTime<Utc>),
}
fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}
pub fn state_path() -> PathBuf {
    if let Some(p) = env_path("ZEN_AM_STATE_DB") {
        return p;
    }
    let nanduti = zen_core::paths::which("agent-manager")
        .and_then(|p| p.canonicalize().ok())
        .is_some_and(|p| p.file_name().is_some_and(|n| n == "nanduti"));
    let config = if cfg!(target_os = "macos") {
        zen_core::paths::home().join("Library/Application Support")
    } else {
        zen_core::paths::config_home()
    };
    if nanduti {
        env_path("NANDUTI_HOME").unwrap_or_else(|| config.join("nanduti"))
    } else {
        config.join("agent-manager")
    }
    .join("state.db")
}
fn timestamp(n: i64) -> DateTime<Utc> {
    let t = match n {
        ..=0 => None,
        1..100_000_000_000 => DateTime::from_timestamp(n, 0),
        100_000_000_000..100_000_000_000_000 => DateTime::from_timestamp_millis(n),
        100_000_000_000_000..100_000_000_000_000_000 => DateTime::from_timestamp_micros(n),
        _ => Some(DateTime::from_timestamp_nanos(n)),
    };
    t.unwrap_or_else(|| {
        DateTime::parse_from_rfc3339("0001-01-01T00:00:00Z")
            .expect("valid date")
            .with_timezone(&Utc)
    })
}
impl State {
    pub fn open() -> Result<Self, String> {
        let path = state_path();
        if !path.exists() {
            return Err(format!("no agent-manager state.db at {}", path.display()));
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(2))
            .map_err(|e| e.to_string())?;
        for (table, columns) in [
            (
                "session_inbox",
                "id session_id sender_id sender_name body sent_at delivered_at dropped_at",
            ),
            (
                "sessions",
                "id name tool cwd status archived agent_session_id retired_agent_session_id released_agent_session_id",
            ),
        ] {
            let mut stmt = conn
                .prepare("SELECT name FROM pragma_table_info(?)")
                .map_err(|e| e.to_string())?;
            let have = stmt
                .query_map([table], |r| r.get::<_, String>(0))
                .and_then(|rs| rs.collect::<rusqlite::Result<Vec<_>>>())
                .map_err(|e| e.to_string())?;
            if have.is_empty() {
                return Err(format!("state.db has no {table} table"));
            }
            for col in columns.split_whitespace() {
                if !have.iter().any(|c| c == col) {
                    return Err(format!("state.db {table} has no {col} column"));
                }
            }
        }
        Ok(Self { conn })
    }
    /// Whether this nanduti lets the user take back another's message.
    pub fn takes_back(&self) -> bool {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('session_inbox') WHERE name = 'taken_back')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false)
    }
    pub fn rows(&self, id: Option<i64>) -> rusqlite::Result<Vec<Message>> {
        // Older nanduti (and agent-manager) lack these columns.
        let has = |col: &str| -> rusqlite::Result<bool> {
            self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('session_inbox') WHERE name = ?1)",
                [col],
                |r| r.get(0),
            )
        };
        let cancelled = if has("cancelled_at")? {
            "m.cancelled_at"
        } else {
            "0"
        };
        let replaced = if has("replaced_by")? {
            "m.replaced_by"
        } else {
            "0"
        };
        let taken = if has("taken_back")? {
            "m.taken_back"
        } else {
            "0"
        };
        let (returned, notice) = if cancelled != "0" && has("auto")? && has("fingerprint")? {
            (
                "m.cancelled_at > 0 AND EXISTS(SELECT 1 FROM session_inbox n WHERE n.session_id = m.sender_id \
                 AND n.sender_id = m.session_id AND n.sent_at = m.cancelled_at AND n.auto = 1 \
                 AND instr(n.fingerprint, 'bounce ') = 1)",
                "m.auto = 1 AND instr(m.fingerprint, 'bounce ') = 1",
            )
        } else {
            ("0", "0")
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT m.id, m.session_id, m.sender_id, m.sender_name, m.body, m.sent_at, m.delivered_at, \
             m.dropped_at, {cancelled}, {replaced}, {returned}, {notice}, {taken} \
             FROM session_inbox m WHERE (?1 IS NULL OR m.id = ?1) ORDER BY m.id"
        ))?;
        stmt.query_map([id], |r| {
            let delivered = r.get::<_, i64>(6)? > 0;
            let dropped = r.get::<_, i64>(7)? > 0;
            let cancelled: i64 = r.get(8)?;
            let replaced: i64 = r.get(9)?;
            // A replaced message that was typed in stays delivered.
            let withdrawn = if replaced > 0 && (cancelled > 0 || dropped || !delivered) {
                let at = (cancelled > 0).then(|| timestamp(cancelled));
                Some(Withdrawn::Replaced(at))
            } else if cancelled > 0 && r.get::<_, bool>(10)? {
                Some(Withdrawn::Returned(timestamp(cancelled)))
            } else if cancelled > 0 && r.get::<_, bool>(12)? {
                Some(Withdrawn::TakenBack(timestamp(cancelled)))
            } else {
                (cancelled > 0).then(|| Withdrawn::Cancelled(timestamp(cancelled)))
            };
            Ok(Message {
                id: r.get(0)?,
                session_id: r.get(1)?,
                sender_id: r.get(2)?,
                sender_name: r.get(3)?,
                body: r.get(4)?,
                sent: timestamp(r.get(5)?),
                delivered,
                dropped,
                withdrawn,
                notice: r.get(11)?,
            })
        })?
        .collect()
    }
    pub fn sessions(&self) -> rusqlite::Result<HashMap<String, Session>> {
        let spawned = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'spawned_by')",
            [],
            |r| r.get::<_, bool>(0),
        )?;
        let spawned = if spawned { "spawned_by" } else { "''" };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, name, tool, cwd, status, archived, agent_session_id, retired_agent_session_id, \
             released_agent_session_id, {spawned} FROM sessions"
        ))?;
        stmt.query_map([], |r| {
            let mut ids = Vec::new();
            for i in 6..9 {
                for id in r
                    .get::<_, String>(i)?
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                    .filter(|s| !s.is_empty())
                {
                    if !ids.iter().any(|s| s == id) {
                        ids.push(id.to_owned());
                    }
                }
            }
            Ok((
                r.get(0)?,
                Session {
                    name: r.get(1)?,
                    tool: r.get(2)?,
                    cwd: r.get(3)?,
                    status: r.get(4)?,
                    archived: r.get::<_, i64>(5)? != 0,
                    agent_ids: ids,
                    spawned_by: r.get(9)?,
                },
            ))
        })?
        .collect()
    }
}
fn paths(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
}
fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub fn transcript_verdict(
    message: &Message,
    session: &Session,
    sessions: &HashMap<String, Session>,
) -> (&'static str, &'static str) {
    let projects = env_path("ZEN_CLAUDE_PROJECTS").unwrap_or_else(|| {
        env_path("CLAUDE_CONFIG_DIR")
            .unwrap_or_else(|| zen_core::paths::home().join(".claude"))
            .join("projects")
    });
    let mut dirs = HashSet::new();
    let mut files = HashSet::new();
    for dir in paths(&projects) {
        for id in &session.agent_ids {
            let p = dir.join(format!("{id}.jsonl"));
            if p.exists() {
                files.insert(p);
                dirs.insert(dir.clone());
            }
        }
    }
    if !session.cwd.is_empty() {
        dirs.insert(projects.join(zen_am::transcript::project_slug(&session.cwd)));
    }
    for dir in dirs {
        for p in paths(&dir).filter(|p| p.extension().is_some_and(|x| x == "jsonl")) {
            let id = p.file_stem().and_then(|x| x.to_str()).unwrap_or_default();
            if !session.agent_ids.iter().any(|x| x == id)
                && sessions
                    .values()
                    .any(|s| s.agent_ids.iter().any(|x| x == id))
            {
                continue;
            }
            if p.metadata()
                .and_then(|m| m.modified())
                .ok()
                .is_some_and(|t| DateTime::<Utc>::from(t) >= message.sent - Duration::seconds(1))
            {
                files.insert(p);
            }
        }
    }
    if files.is_empty() {
        return ("unverified", "dropped; no transcript found");
    }
    let key: String = squash(&message.body).chars().take(200).collect();
    if !key.is_empty() {
        for p in files {
            if let Ok(f) = fs::File::open(p) {
                for line in BufReader::new(f).lines().map_while(Result::ok) {
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if v["type"] != "user" {
                        continue;
                    }
                    if v["timestamp"]
                        .as_str()
                        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                        .is_some_and(|t| {
                            t.with_timezone(&Utc) < message.sent - Duration::minutes(1)
                        })
                    {
                        continue;
                    }
                    let content = &v["message"]["content"];
                    let text = if let Some(t) = content.as_str() {
                        t.to_owned()
                    } else {
                        content
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|b| b["type"] == "text")
                            .filter_map(|b| b["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    if text.contains("[agent-manager] Message from") && squash(&text).contains(&key)
                    {
                        return ("false_drop", "marked dropped");
                    }
                }
            }
        }
    }
    ("lost", "dropped; not in its transcripts")
}
