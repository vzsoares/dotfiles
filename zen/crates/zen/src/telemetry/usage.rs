//! Token usage per model and UTC day (port of usage.go).

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;

use chrono::{DateTime, FixedOffset, TimeDelta};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Value, json};

use super::hook::nullable;
use super::import::{Transcript, go_time};
use super::{Fail, Now, gofmt, open_cli};

#[derive(Default, Clone, Copy)]
struct Tokens {
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
}

#[derive(Default)]
struct Row {
    tokens: Tokens,
    messages: i64,
}

/// Sums assistant usage per (model, day). A response streamed as several
/// lines repeats its message id: the last line wins.
#[derive(Default)]
pub struct Tally {
    by_msg: HashMap<String, ((String, String), Tokens)>,
    anon: usize,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UsageLine {
    #[serde(rename = "type", deserialize_with = "nullable")]
    kind: String,
    #[serde(deserialize_with = "go_time")]
    timestamp: Option<DateTime<FixedOffset>>,
    #[serde(deserialize_with = "nullable")]
    message: UsageMsg,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UsageMsg {
    #[serde(deserialize_with = "nullable")]
    id: String,
    #[serde(deserialize_with = "nullable")]
    model: String,
    #[serde(deserialize_with = "nullable")]
    usage: UsageCounts,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UsageCounts {
    #[serde(deserialize_with = "nullable")]
    input_tokens: i64,
    #[serde(deserialize_with = "nullable")]
    output_tokens: i64,
    #[serde(deserialize_with = "nullable")]
    cache_read_input_tokens: i64,
    #[serde(deserialize_with = "nullable")]
    cache_creation_input_tokens: i64,
}

/// A missing timestamp is Go's zero time.
pub fn day_of(t: Option<&DateTime<FixedOffset>>) -> String {
    t.map_or_else(
        || "0001-01-01".into(),
        |t| t.to_utc().format("%Y-%m-%d").to_string(),
    )
}

impl Tally {
    pub fn add(&mut self, line: &[u8]) {
        let has = |n: &[u8]| line.windows(n.len()).any(|w| w == n);
        if !has(b"\"usage\"") || !has(b"\"assistant\"") {
            return;
        }
        let Ok(e) = serde_json::from_slice::<UsageLine>(line) else {
            return;
        };
        if e.kind != "assistant" || e.message.model.is_empty() || e.message.model.starts_with('<') {
            return;
        }
        let id = if e.message.id.is_empty() {
            self.anon += 1;
            format!("anon-{}", self.anon)
        } else {
            e.message.id
        };
        let u = e.message.usage;
        self.by_msg.insert(
            id,
            (
                (e.message.model, day_of(e.timestamp.as_ref())),
                Tokens {
                    input: u.input_tokens,
                    output: u.output_tokens,
                    cache_read: u.cache_read_input_tokens,
                    cache_write: u.cache_creation_input_tokens,
                },
            ),
        );
    }

    fn rows(&self) -> BTreeMap<(String, String), Row> {
        let mut out: BTreeMap<(String, String), Row> = BTreeMap::new();
        for (key, t) in self.by_msg.values() {
            let r = out.entry(key.clone()).or_default();
            r.messages += 1;
            r.tokens.input += t.input;
            r.tokens.output += t.output;
            r.tokens.cache_read += t.cache_read;
            r.tokens.cache_write += t.cache_write;
        }
        out
    }
}

/// Replaces a transcript's rows (a live session's totals grow); the count
/// of rows that were new.
pub fn insert(conn: &mut Connection, t: &Transcript, u: &Tally) -> rusqlite::Result<usize> {
    // IMMEDIATE: a deferred read-then-write cannot wait out a WAL writer.
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut added = 0;
    for ((model, day), r) in u.rows() {
        let seen: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM tool_usage WHERE session_id = ? AND agent_id = ? AND model = ? AND day = ?",
                rusqlite::params![t.session_id, t.agent_id, model, day],
                |row| row.get(0),
            )
            .optional()?;
        if seen.is_none() {
            added += 1;
        }
        tx.execute(
            "INSERT INTO tool_usage
			(session_id, agent_id, agent_type, model, day, messages, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens)
			VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
			ON CONFLICT (session_id, agent_id, model, day) DO UPDATE SET
				agent_type = excluded.agent_type, messages = excluded.messages,
				input_tokens = excluded.input_tokens, output_tokens = excluded.output_tokens,
				cache_read_tokens = excluded.cache_read_tokens, cache_write_tokens = excluded.cache_write_tokens",
            rusqlite::params![
                t.session_id,
                t.agent_id,
                t.agent_type,
                model,
                day,
                r.messages,
                r.tokens.input,
                r.tokens.output,
                r.tokens.cache_read,
                r.tokens.cache_write
            ],
        )?;
    }
    tx.commit()?;
    Ok(added)
}

struct Stat {
    role: String,
    agent: String,
    model: String,
    runs: i64,
    messages: i64,
    tokens: Tokens,
}

fn load_stats(conn: &Connection, from: &str, to: &str) -> rusqlite::Result<Vec<Stat>> {
    let mut q = conn.prepare(
        "SELECT COALESCE(NULLIF(s.role, ''), 'unknown'),
			CASE WHEN u.agent_id = '' THEN 'main' WHEN u.agent_type = '' THEN 'subagent' ELSE u.agent_type END,
			u.model, COUNT(DISTINCT u.session_id || '/' || u.agent_id), SUM(u.messages),
			SUM(u.input_tokens), SUM(u.output_tokens), SUM(u.cache_read_tokens), SUM(u.cache_write_tokens)
		FROM tool_usage u LEFT JOIN tool_sessions s ON s.session_id = u.session_id
		WHERE u.day >= ? AND u.day <= ?
		GROUP BY 1, 2, 3
		ORDER BY SUM(u.input_tokens + u.output_tokens + u.cache_read_tokens + u.cache_write_tokens) DESC, 1, 2, 3",
    )?;
    let rows = q.query_map([from, to], |r| {
        Ok(Stat {
            role: r.get(0)?,
            agent: r.get(1)?,
            model: r.get(2)?,
            runs: r.get(3)?,
            messages: r.get(4)?,
            tokens: Tokens {
                input: r.get(5)?,
                output: r.get(6)?,
                cache_read: r.get(7)?,
                cache_write: r.get(8)?,
            },
        })
    })?;
    rows.collect()
}

fn stat_json(s: &Stat) -> Value {
    json!({
        "role": s.role, "agent": s.agent, "model": s.model, "runs": s.runs, "messages": s.messages,
        "input_tokens": s.tokens.input, "output_tokens": s.tokens.output,
        "cache_read_tokens": s.tokens.cache_read, "cache_write_tokens": s.tokens.cache_write,
    })
}

pub fn run_by_model(
    home: &Path,
    days: i64,
    as_json: bool,
    out: &mut impl Write,
    now: Now,
) -> Result<(), Fail> {
    let conn = open_cli(home)?;
    let day = |t: chrono::DateTime<chrono::Utc>| t.format("%Y-%m-%d").to_string();
    let end = now.to_utc();
    let back = |t: chrono::DateTime<chrono::Utc>, n: i64| {
        TimeDelta::try_days(n)
            .and_then(|d| t.checked_sub_signed(d))
            .unwrap_or(t)
    };
    let start = back(end, days - 1);
    let prev_end = back(start, 1);
    let prev_start = back(prev_end, days - 1);
    let (from, to) = (day(start), day(end));
    let current = load_stats(&conn, &from, &to)?;
    let (pfrom, pto) = (day(prev_start), day(prev_end));
    let previous = load_stats(&conn, &pfrom, &pto)?;
    if as_json {
        let v = json!({
            "from": from, "to": to, "days": days,
            "current": current.iter().map(stat_json).collect::<Vec<_>>(),
            "previous": previous.iter().map(stat_json).collect::<Vec<_>>(),
        });
        out.write_all(gofmt::json(&v).as_bytes())?;
        return Ok(());
    }
    let mut b = String::from("# Tokens by model\n\n");
    let mut section = |title: String, rows: &[Stat]| {
        b.push_str(&format!("## {title}\n\n"));
        if rows.is_empty() {
            b.push_str("No usage recorded. Run `zen-telemetry import`.\n\n");
            return;
        }
        b.push_str("| role | agent | model | runs | input | output | cache read | cache write |\n|---|---|---|---|---|---|---|---|\n");
        for m in rows {
            b.push_str(&format!(
                "| {} | {} | `{}` | {} | {} | {} | {} | {} |\n",
                m.role,
                m.agent,
                m.model,
                m.runs,
                m.tokens.input,
                m.tokens.output,
                m.tokens.cache_read,
                m.tokens.cache_write
            ));
        }
        b.push('\n');
    };
    section(format!("{from} to {to}"), &current);
    section(format!("Previous: {pfrom} to {pto}"), &previous);
    out.write_all(b.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_line_per_message_wins() {
        let mut t = Tally::default();
        t.add(br#"{"type":"assistant","timestamp":"2026-11-10T23:30:00-03:00","message":{"id":"m1","model":"x","usage":{"input_tokens":1}}}"#);
        t.add(br#"{"type":"assistant","timestamp":"2026-11-10T23:30:00-03:00","message":{"id":"m1","model":"x","usage":{"input_tokens":5,"output_tokens":2}}}"#);
        t.add(br#"{"type":"assistant","message":{"model":"x","usage":{"input_tokens":1}}}"#);
        t.add(
            br#"{"type":"assistant","message":{"model":"<synthetic>","usage":{"input_tokens":1}}}"#,
        );
        t.add(br#"{"type":"assistant","message":{"model":"x","usage":{"input_tokens":1.5}}}"#);
        let rows = t.rows();
        let r = &rows[&("x".to_owned(), "2026-11-11".to_owned())];
        assert_eq!((r.messages, r.tokens.input, r.tokens.output), (1, 5, 2));
        assert_eq!(rows[&("x".to_owned(), "0001-01-01".to_owned())].messages, 1);
        assert_eq!(rows.len(), 2);
    }
}
