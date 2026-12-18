//! The sink checklist on one rolling board task, and the filed/mark-done/
//! sink-task/entry commands (port of sinktask.go and the tail of report.go).
//! telemetry_entries mirrors which checklist items are open.

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};

use super::report::{Report, Row, pct};
use super::{Fail, Now, gofmt, open_cli};

const APPEND_COUNT: usize = 3;

pub struct AppendItem {
    pub key: String,
    pub total_ms: i64,
    pub out_bytes: i64,
    pub item: String,
}

pub struct CloseItem {
    pub key: String,
    pub prev_ms: i64,
    pub cur_ms: i64,
    pub prev_out: i64,
    pub cur_out: i64,
    pub drop_pct: f64,
}

#[derive(Default)]
pub struct Checklist {
    pub task: String,
    pub append: Vec<AppendItem>,
    pub close: Vec<CloseItem>,
}

/// What a checklist item starts with, so a longer key never matches it.
fn item_prefix(key: &str) -> String {
    format!("{key} ·")
}

#[derive(Default, Clone, Copy)]
pub struct SinkTotal {
    ms: i64,
    out: i64,
}

/// A drop of 50% or more from a nonzero previous week.
fn halved(prev: i64, cur: i64) -> bool {
    prev > 0 && cur * 2 <= prev
}

/// Halved on time or bytes, and a metric that was 0 stayed 0.
fn improved(prev: SinkTotal, cur: SinkTotal) -> bool {
    (halved(prev.ms, cur.ms) || halved(prev.out, cur.out))
        && cur.ms * 2 <= prev.ms
        && cur.out * 2 <= prev.out
}

pub fn sink_totals(rows: &[Row], excluded: impl Fn(&str) -> bool) -> HashMap<String, SinkTotal> {
    let mut out: HashMap<String, SinkTotal> = HashMap::new();
    for r in rows {
        if r.background || excluded(&r.key) {
            continue;
        }
        let t = out.entry(r.key.clone()).or_default();
        if let Some(d) = r.dur_ms {
            t.ms += d;
        }
        t.out += r.out_bytes;
    }
    out
}

fn sink_task(conn: &Connection) -> rusqlite::Result<String> {
    conn.query_row(
        "SELECT value FROM telemetry_meta WHERE key = 'sink_task'",
        [],
        |r| r.get(0),
    )
    .optional()
    .map(Option::unwrap_or_default)
}

fn open_entries(conn: &Connection) -> rusqlite::Result<BTreeSet<String>> {
    let mut q = conn.prepare("SELECT sink_key FROM telemetry_entries WHERE closed_at = ''")?;
    let rows = q.query_map([], |r| r.get(0))?;
    rows.collect()
}

pub fn build(
    conn: &Connection,
    rep: &Report,
    cur: &HashMap<String, SinkTotal>,
    prev: &HashMap<String, SinkTotal>,
) -> rusqlite::Result<Checklist> {
    let mut c = Checklist {
        task: sink_task(conn)?,
        ..Checklist::default()
    };
    let open = open_entries(conn)?;
    let mut queued: BTreeSet<&str> = BTreeSet::new();
    let lists: [(&[super::report::Sink], bool); 2] = [(&rep.sinks, true), (&rep.byte_sinks, false)];
    for (sinks, by_time) in lists {
        let mut n = 0;
        for s in sinks {
            if n == APPEND_COUNT {
                break;
            }
            if open.contains(&s.key) || queued.contains(s.key.as_str()) {
                continue;
            }
            queued.insert(&s.key);
            n += 1;
            let metric = if by_time {
                gofmt::fmt_dur(s.total_ms)
            } else {
                format!("{} out", gofmt::fmt_bytes(s.out_bytes))
            };
            c.append.push(AppendItem {
                key: s.key.clone(),
                total_ms: s.total_ms,
                out_bytes: s.out_bytes,
                item: format!(
                    "{} {metric} over {} days ({})",
                    item_prefix(&s.key),
                    rep.days,
                    rep.week
                ),
            });
        }
    }
    for k in &open {
        let (p, n) = (
            prev.get(k).copied().unwrap_or_default(),
            cur.get(k).copied().unwrap_or_default(),
        );
        if !improved(p, n) {
            continue;
        }
        let drop_pct = if p.ms == 0 {
            pct(p.out - n.out, p.out)
        } else {
            pct(p.ms - n.ms, p.ms)
        };
        c.close.push(CloseItem {
            key: k.clone(),
            prev_ms: p.ms,
            cur_ms: n.ms,
            prev_out: p.out,
            cur_out: n.out,
            drop_pct,
        });
    }
    Ok(c)
}

impl Checklist {
    pub fn json(&self) -> Value {
        json!({
            "task": self.task,
            "append": self.append.iter().map(|a| json!({
                "key": a.key, "total_ms": a.total_ms, "total_out_bytes": a.out_bytes, "item": a.item,
            })).collect::<Vec<_>>(),
            "close": self.close.iter().map(|x| json!({
                "key": x.key, "match": item_prefix(&x.key), "prev_ms": x.prev_ms, "cur_ms": x.cur_ms,
                "prev_out_bytes": x.prev_out, "cur_out_bytes": x.cur_out, "drop_pct": gofmt::num_f64(x.drop_pct),
            })).collect::<Vec<_>>(),
        })
    }
}

pub fn run_sink_task(
    home: &Path,
    task: &str,
    fold: &[String],
    out: &mut impl Write,
    now: Now,
) -> Result<(), Fail> {
    let conn = open_cli(home)?;
    if task.is_empty() {
        writeln!(out, "{}", sink_task(&conn)?)?;
        return Ok(());
    }
    conn.execute(
        "INSERT INTO telemetry_meta (key, value) VALUES ('sink_task', ?)
		ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [task],
    )?;
    for old in fold {
        let keys: Vec<String> = {
            let mut q = conn.prepare(
                "SELECT DISTINCT sink_key FROM telemetry_filed WHERE task_id = ? ORDER BY sink_key",
            )?;
            q.query_map([old], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        for k in keys {
            // A fold never reopens an entry already ticked.
            let n = conn.execute(
                "INSERT OR IGNORE INTO telemetry_entries (sink_key, added_at, closed_at) VALUES (?, ?, '')",
                [&k, &gofmt::ts(&now)],
            )?;
            if n > 0 {
                writeln!(out, "{k}")?;
            }
        }
    }
    Ok(())
}

pub fn run_entry(
    home: &Path,
    action: &str,
    key: &str,
    out: &mut impl Write,
    now: Now,
) -> Result<(), Fail> {
    let conn = open_cli(home)?;
    let stamp = gofmt::ts(&now);
    if action == "add" {
        let n = conn.execute(
            "INSERT INTO telemetry_entries (sink_key, added_at, closed_at) VALUES (?, ?, '')
		ON CONFLICT (sink_key) DO UPDATE SET added_at = excluded.added_at, closed_at = ''
		WHERE telemetry_entries.closed_at != ''",
            [key, &stamp],
        )?;
        writeln!(out, "{}", if n > 0 { "added" } else { "already open" })?;
        return Ok(());
    }
    let n = conn.execute(
        "UPDATE telemetry_entries SET closed_at = ? WHERE sink_key = ? AND closed_at = ''",
        [&stamp, key],
    )?;
    if n == 0 {
        return Err(Fail::from(format!("no open entry {}", gofmt::quote(key))));
    }
    writeln!(out, "closed")?;
    Ok(())
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn improved_needs_both_metrics_halved_or_zero() {
        let t = |ms, out| SinkTotal { ms, out };
        assert!(improved(t(100, 100), t(50, 40)));
        assert!(!improved(t(100, 100), t(50, 60)));
        assert!(improved(t(0, 100), t(0, 10)));
        assert!(!improved(t(0, 100), t(5, 10)));
        assert!(!improved(t(0, 0), t(0, 0)));
    }
}
