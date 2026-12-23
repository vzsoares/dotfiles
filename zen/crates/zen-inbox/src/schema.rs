//! Creating and migrating the inbox's tables in zen-flow.db.

use std::fs::{DirBuilder, File};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use zen_flowdb::rusqlite::{self, Connection};
use zen_flowdb::{INBOX_MIGRATIONS, os_err};

pub const VERSION: i64 = INBOX_MIGRATIONS.len() as i64;

/// Connects and brings the schema up to `VERSION`; a newer one is left as is.
pub fn open(path: &Path) -> Result<Connection, String> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(dir)
        .map_err(|e| format!("mkdir {}: {}", dir.display(), os_err(&e)))?;
    // Switching a new db to WAL returns SQLITE_BUSY without waiting, so first
    // runs queue on the folder, as the Go binary does.
    let lock = File::open(dir).map_err(|e| format!("open {}: {}", dir.display(), os_err(&e)))?;
    lock.lock()
        .map_err(|e| format!("lock {}: {}", dir.display(), os_err(&e)))?;
    let conn = zen_flowdb::open_or_create(path, 5000)?;
    migrate(&conn).map_err(|e| e.to_string())?;
    Ok(conn)
}

fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    if version(conn)? >= VERSION {
        return Ok(());
    }
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let done = apply(conn).and_then(|()| conn.execute_batch("COMMIT"));
    if done.is_err() {
        let _ = conn.execute_batch("ROLLBACK");
    }
    done
}

/// Reads the version again: another process may have migrated before the lock.
fn apply(conn: &Connection) -> rusqlite::Result<()> {
    let from = usize::try_from(version(conn)?).unwrap_or(0);
    if from >= INBOX_MIGRATIONS.len() {
        return Ok(());
    }
    for step in &INBOX_MIGRATIONS[from..] {
        conn.execute_batch(step)?;
    }
    conn.pragma_update(None, "user_version", VERSION)
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
