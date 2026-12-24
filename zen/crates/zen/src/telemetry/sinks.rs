//! The filed and mark-done commands, and the tasks filed per sink key.

use std::path::Path;

use rusqlite::Connection;

use super::{Fail, Now, gofmt, open_cli};

pub fn run_filed(home: &Path, week: &str, key: &str, task: &str, now: Now) -> Result<(), Fail> {
    let conn = open_cli(home)?;
    conn.execute(
        "INSERT INTO telemetry_filed (week, sink_key, task_id, filed_at) VALUES (?, ?, ?, ?)
		ON CONFLICT (week, sink_key) DO UPDATE SET task_id = excluded.task_id, filed_at = excluded.filed_at",
        [week, key, task, &gofmt::ts(&now)],
    )?;
    Ok(())
}

pub fn run_mark_done(home: &Path, week: &str, now: Now) -> Result<(), Fail> {
    let conn = open_cli(home)?;
    conn.execute(
        "INSERT OR REPLACE INTO telemetry_weeks (week, done_at) VALUES (?, ?)",
        [week, &gofmt::ts(&now)],
    )?;
    Ok(())
}

/// Filed tasks for a sink key, by week.
pub fn filed_for(conn: &Connection, key: &str) -> rusqlite::Result<Vec<(String, String)>> {
    let mut q =
        conn.prepare("SELECT week, task_id FROM telemetry_filed WHERE sink_key = ? ORDER BY week")?;
    let rows = q.query_map([key], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}
