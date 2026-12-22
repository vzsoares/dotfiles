//! The `task_proposals` table of zen-flow.db. zen-board owns it; `user_version`
//! belongs to zen-inbox and is never set here.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use zen_flowdb::rusqlite::{self, Connection, OpenFlags, Row};
use zen_notion::{Error, Result, vault_config_dir};

use super::ops::{now, stamp};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS task_proposals (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  title TEXT NOT NULL,
  project TEXT NOT NULL,
  origin TEXT NOT NULL DEFAULT '',
  why TEXT NOT NULL DEFAULT '',
  asked TEXT NOT NULL DEFAULT '',
  priority TEXT NOT NULL DEFAULT '',
  human_only INTEGER NOT NULL DEFAULT 0,
  human_approval INTEGER NOT NULL DEFAULT 0,
  session_id TEXT NOT NULL DEFAULT '',
  role TEXT NOT NULL DEFAULT '',
  leftover INTEGER NOT NULL DEFAULT 0,
  status TEXT NOT NULL,
  choices TEXT NOT NULL DEFAULT '',
  fold_into TEXT NOT NULL DEFAULT '',
  decision_id TEXT NOT NULL DEFAULT '',
  task_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  asked_at TEXT NOT NULL DEFAULT '',
  settled_at TEXT NOT NULL DEFAULT '',
  settled_by TEXT NOT NULL DEFAULT '',
  settled_why TEXT NOT NULL DEFAULT ''
)
";

fn path() -> Result<PathBuf> {
    match std::env::var_os("ZEN_FLOW_DB").filter(|v| !v.is_empty()) {
        Some(p) => Ok(PathBuf::from(p)),
        None => Ok(vault_config_dir()?.join("zen-flow.db")),
    }
}

pub struct Store {
    pub db: Connection,
    path: PathBuf,
}

#[derive(Clone, Default)]
pub struct Proposal {
    pub id: i64,
    pub title: String,
    pub project: String,
    pub origin: String,
    pub why: String,
    pub priority: String,
    pub human_only: bool,
    pub human_approval: bool,
    pub role: String,
    pub leftover: bool,
    pub status: String,
    pub choices: String,
    pub fold_into: String,
    pub decision_id: String,
    pub task_id: String,
    pub created_at: String,
    pub asked_at: String,
    pub settled_by: String,
    pub settled_why: String,
}

impl Proposal {
    pub fn line(&self) -> String {
        let origin = if self.origin.is_empty() {
            String::new()
        } else {
            format!("  from #{}", self.origin)
        };
        format!(
            "p{}  {}  {}  {}{origin}  : {}",
            self.id, self.status, self.project, self.title, self.why
        )
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "project": self.project,
            "origin": self.origin,
            "why": self.why,
            "priority": self.priority,
            "human_only": self.human_only,
            "human_approval": self.human_approval,
            "role": self.role,
            "leftover": self.leftover,
            "status": self.status,
            "choices": self.choices,
            "fold_into": self.fold_into,
            "decision_id": self.decision_id,
            "task_id": self.task_id,
            "created_at": self.created_at,
            "asked_at": self.asked_at,
            "settled_by": self.settled_by,
            "settled_why": self.settled_why,
        })
    }
}

fn from_row(r: &Row) -> rusqlite::Result<Proposal> {
    Ok(Proposal {
        id: r.get("id")?,
        title: r.get("title")?,
        project: r.get("project")?,
        origin: r.get("origin")?,
        why: r.get("why")?,
        priority: r.get("priority")?,
        human_only: r.get("human_only")?,
        human_approval: r.get("human_approval")?,
        role: r.get("role")?,
        leftover: r.get("leftover")?,
        status: r.get("status")?,
        choices: r.get("choices")?,
        fold_into: r.get("fold_into")?,
        decision_id: r.get("decision_id")?,
        task_id: r.get("task_id")?,
        created_at: r.get("created_at")?,
        asked_at: r.get("asked_at")?,
        settled_by: r.get("settled_by")?,
        settled_why: r.get("settled_why")?,
    })
}

impl Store {
    /// The existing zen-flow db; never creates one.
    pub fn open() -> Result<Self> {
        let path = path()?;
        let fail = |e: rusqlite::Error| db_error(&path, &e);
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(&path, flags).map_err(fail)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(fail)?;
        db.execute_batch(SCHEMA).map_err(fail)?;
        Ok(Self { db, path })
    }

    pub fn fail(&self, e: rusqlite::Error) -> Error {
        db_error(&self.path, &e)
    }

    pub fn exec<P: rusqlite::Params>(&self, sql: &str, params: P) -> Result<usize> {
        self.db.execute(sql, params).map_err(|e| self.fail(e))
    }

    /// Oldest first; every row when no status is given.
    pub fn select(&self, statuses: &[&str]) -> Result<Vec<Proposal>> {
        let filter = if statuses.is_empty() {
            String::new()
        } else {
            format!(
                " WHERE status IN ({})",
                vec!["?"; statuses.len()].join(", ")
            )
        };
        let sql = format!("SELECT * FROM task_proposals{filter} ORDER BY id");
        let run = || {
            let mut q = self.db.prepare(&sql)?;
            let rows = q.query_map(rusqlite::params_from_iter(statuses), from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        };
        run().map_err(|e| self.fail(e))
    }

    pub fn update(&self, id: i64, values: &[(&str, &str)]) -> Result<()> {
        let columns: Vec<String> = values.iter().map(|(n, _)| format!("{n} = ?")).collect();
        let sql = format!(
            "UPDATE task_proposals SET {} WHERE id = ?",
            columns.join(", ")
        );
        let id = id.to_string();
        let params = values.iter().map(|(_, v)| *v).chain([id.as_str()]);
        self.exec(&sql, rusqlite::params_from_iter(params))?;
        Ok(())
    }

    /// Moves the row to `applying` only if nobody moved it since it was read.
    pub fn claim(&self, proposal: &Proposal) -> Result<bool> {
        let changed = self.exec(
            "UPDATE task_proposals SET status = 'applying' WHERE id = ? AND status = ? AND decision_id = ?",
            (proposal.id, &proposal.status, &proposal.decision_id),
        )?;
        Ok(changed == 1)
    }

    pub fn reopen(&self, id: i64) -> Result<()> {
        self.update(
            id,
            &[
                ("status", "open"),
                ("decision_id", ""),
                ("choices", ""),
                ("fold_into", ""),
                ("asked_at", ""),
            ],
        )
    }

    pub fn settle(
        &self,
        id: i64,
        status: &str,
        by: &str,
        reason: &str,
        task_id: &str,
    ) -> Result<()> {
        let at = stamp(now());
        self.update(
            id,
            &[
                ("status", status),
                ("settled_at", &at),
                ("settled_by", by),
                ("settled_why", reason),
                ("task_id", task_id),
            ],
        )
    }
}

fn db_error(path: &std::path::Path, e: &rusqlite::Error) -> Error {
    Error::config(format!("zen-flow db {}: {e}", path.display()))
}
