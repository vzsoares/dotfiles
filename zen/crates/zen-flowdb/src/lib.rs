//! zen-flow.db: its path, a WAL connection with a busy timeout, and schema
//! checks. The inbox tables are zen-inbox's to create and migrate. The
//! telemetry tables are the Go zen-telemetry's: the Rust side only checks them.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use rusqlite;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

/// The Go zen-telemetry's DDL. Only tests seed databases with it.
pub const TELEMETRY_SCHEMA: &str = include_str!("telemetry_schema.sql");

/// zen-inbox's schema, one step per `user_version`.
pub const INBOX_MIGRATIONS: &[&str] = &[
    include_str!("inbox/v01.sql"),
    include_str!("inbox/v02.sql"),
    include_str!("inbox/v03.sql"),
    include_str!("inbox/v04.sql"),
    include_str!("inbox/v05.sql"),
    include_str!("inbox/v06.sql"),
    include_str!("inbox/v07.sql"),
    include_str!("inbox/v08.sql"),
    include_str!("inbox/v09.sql"),
    include_str!("inbox/v10.sql"),
    include_str!("inbox/v11.sql"),
    include_str!("inbox/v12.sql"),
    include_str!("inbox/v13.sql"),
    include_str!("inbox/v14.sql"),
    include_str!("inbox/v15.sql"),
    include_str!("inbox/v16.sql"),
    include_str!("inbox/v17.sql"),
    include_str!("inbox/v18.sql"),
    include_str!("inbox/v19.sql"),
    include_str!("inbox/v20.sql"),
    include_str!("inbox/v21.sql"),
];

/// A database at the current inbox schema, for tests to seed from.
pub const INBOX_SCHEMA: &str = concat!(
    include_str!("inbox/v01.sql"),
    include_str!("inbox/v02.sql"),
    include_str!("inbox/v03.sql"),
    include_str!("inbox/v04.sql"),
    include_str!("inbox/v05.sql"),
    include_str!("inbox/v06.sql"),
    include_str!("inbox/v07.sql"),
    include_str!("inbox/v08.sql"),
    include_str!("inbox/v09.sql"),
    include_str!("inbox/v10.sql"),
    include_str!("inbox/v11.sql"),
    include_str!("inbox/v12.sql"),
    include_str!("inbox/v13.sql"),
    include_str!("inbox/v14.sql"),
    include_str!("inbox/v15.sql"),
    include_str!("inbox/v16.sql"),
    include_str!("inbox/v17.sql"),
    include_str!("inbox/v18.sql"),
    include_str!("inbox/v19.sql"),
    include_str!("inbox/v20.sql"),
    include_str!("inbox/v21.sql"),
    "PRAGMA user_version = 21;\n",
);

/// Every telemetry table and the columns the Rust zen-telemetry reads or writes.
pub const TELEMETRY_TABLES: &[(&str, &[&str])] = &[
    ("telemetry_meta", &["key", "value"]),
    (
        "tool_calls",
        &[
            "id",
            "session_id",
            "tool_use_id",
            "am_session",
            "agent_id",
            "agent_type",
            "prompt_id",
            "host",
            "cwd",
            "effort",
            "permission_mode",
            "ts",
            "duration_ms",
            "tool",
            "mcp_server",
            "exe",
            "exes",
            "input",
            "ok",
            "exit_code",
            "error",
            "interrupted",
            "timed_out",
            "background",
            "out_bytes",
            "in_bytes",
            "source",
        ],
    ),
    (
        "tool_sessions",
        &[
            "session_id",
            "am_session",
            "name",
            "grp",
            "role",
            "model",
            "repo",
            "updated",
        ],
    ),
    ("telemetry_weeks", &["week", "done_at"]),
    (
        "telemetry_filed",
        &["week", "sink_key", "task_id", "filed_at"],
    ),
    ("telemetry_entries", &["sink_key", "added_at", "closed_at"]),
    (
        "tool_usage",
        &[
            "session_id",
            "agent_id",
            "agent_type",
            "model",
            "day",
            "messages",
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
        ],
    ),
];

/// `$ZEN_FLOW_DB` (`~` expanded), else `<vault>/config/zen-flow.db` with the
/// vault from `~/.claude/second-brain.json`. Errors read like zen-inbox's.
pub fn path(home: &Path) -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("ZEN_FLOW_DB").filter(|p| !p.is_empty()) {
        return Ok(expand_home(&p.to_string_lossy(), home));
    }
    let brain = home.join(".claude/second-brain.json");
    let raw = fs::read(&brain).map_err(|e| {
        format!(
            "vault unavailable: open {}: {}",
            brain.display(),
            os_err(&e)
        )
    })?;
    let vault = serde_json::from_slice::<Value>(&raw)
        .ok()
        .and_then(|v| v.get("vault").and_then(Value::as_str).map(str::to_owned))
        .filter(|v| !v.is_empty())
        .ok_or("vault unavailable: no vault in second-brain.json")?;
    let config = expand_home(&vault, home).join("config");
    if !config.is_dir() {
        return Err(format!("vault unavailable: {} missing", config.display()));
    }
    Ok(config.join("zen-flow.db"))
}

fn expand_home(p: &str, home: &Path) -> PathBuf {
    match p {
        "~" => home.to_path_buf(),
        _ => match p.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(p),
        },
    }
}

/// An io error as Go prints it: the lowercase strerror text.
pub fn os_err(e: &std::io::Error) -> String {
    let text = e.to_string();
    let text = match text.rfind(" (os error ") {
        Some(i) => &text[..i],
        None => &text,
    };
    let mut c = text.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Opens an existing database read-write with WAL and `busy_ms` of busy
/// timeout. A missing file is an error: creating one is the schema owner's job.
pub fn open(path: &Path, busy_ms: u64) -> Result<Connection, String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    if !dir.is_dir() {
        return Err(format!("db dir missing: {}", dir.display()));
    }
    connect(path, busy_ms, OpenFlags::SQLITE_OPEN_READ_WRITE)
}

/// Like `open`, but creates a missing file. The folder must exist.
pub fn open_or_create(path: &Path, busy_ms: u64) -> Result<Connection, String> {
    let mode = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
    connect(path, busy_ms, mode)
}

fn connect(path: &Path, busy_ms: u64, mode: OpenFlags) -> Result<Connection, String> {
    let flags = mode | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI;
    let conn = Connection::open_with_flags(path, flags)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    conn.busy_timeout(Duration::from_millis(busy_ms))
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

/// The `table.column` names of `need` that the database lacks.
pub fn missing(conn: &Connection, need: &[(&str, &[&str])]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (table, cols) in need {
        let have = columns(conn, table).map_err(|e| e.to_string())?;
        if have.is_empty() {
            out.push((*table).to_owned());
            continue;
        }
        out.extend(
            cols.iter()
                .filter(|c| !have.iter().any(|h| h == *c))
                .map(|c| format!("{table}.{c}")),
        );
    }
    Ok(out)
}

fn columns(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut q = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    q.query_map([table], |r| r.get(0))?.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zen-flowdb-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        assert!(fs::create_dir_all(&d).is_ok());
        d.join("zen-flow.db")
    }

    #[test]
    fn open_refuses_a_missing_file_and_sets_wal() {
        let p = tmp("open");
        assert!(open(&p, 100).is_err());
        assert!(!p.exists(), "open creates nothing");
        let seed = Connection::open(&p).and_then(|c| c.execute_batch(TELEMETRY_SCHEMA));
        assert!(seed.is_ok());
        let conn = open(&p, 100);
        let mode: Option<String> = conn
            .ok()
            .and_then(|c| c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).ok());
        assert_eq!(mode.as_deref(), Some("wal"));
        assert!(
            open(Path::new("/nonexistent-dir/x.db"), 1)
                .is_err_and(|e| e == "db dir missing: /nonexistent-dir")
        );
    }

    #[test]
    fn missing_names_tables_and_columns() {
        let p = tmp("missing");
        let c = Connection::open(&p);
        assert!(c.is_ok());
        let Ok(c) = c else { return };
        assert!(c.execute_batch(TELEMETRY_SCHEMA).is_ok());
        assert_eq!(missing(&c, TELEMETRY_TABLES), Ok(vec![]));
        assert!(
            c.execute_batch("DROP TABLE tool_usage; CREATE TABLE tool_usage (session_id TEXT);")
                .is_ok()
        );
        let gone = missing(&c, TELEMETRY_TABLES).unwrap_or_default();
        assert!(gone.contains(&"tool_usage.model".to_owned()), "{gone:?}");
        assert!(c.execute_batch("DROP TABLE telemetry_weeks").is_ok());
        let gone = missing(&c, TELEMETRY_TABLES).unwrap_or_default();
        assert!(gone.contains(&"telemetry_weeks".to_owned()), "{gone:?}");
    }

    #[test]
    fn os_err_reads_like_go() {
        let e = std::io::Error::from_raw_os_error(2);
        assert_eq!(os_err(&e), "no such file or directory");
    }
}
