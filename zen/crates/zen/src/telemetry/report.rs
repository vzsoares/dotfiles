//! `zen-telemetry report` and `fill` (port of report.go).

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;

use chrono::{DateTime, Datelike, TimeDelta, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Value, json};

use super::call::len_i64;
use super::exe::parse_command;
use super::redact::truncate;
use super::sessions::{self, AmSession};
use super::sinks::{self, Checklist};
use super::{Fail, Now, gofmt, open_cli};

const JOBS_JSON: &str = include_str!("../../../../../scripts/telemetry/jobs.json");
const RETRY_WINDOW_MS: i64 = 5 * 60 * 1000;
const RETENTION_DAYS: i64 = 365;
const SINK_COUNT: usize = 6;
const TOOL_ROWS: usize = 30;
const SLOW_GROUP_ROWS: usize = 10;
const UNMAPPED_ROWS: usize = 10;
const TOTALS_NOTE: &str = "Totals are sums of call durations: parallel calls overlap, so they can exceed wall time. Import rows are approximate and include permission waits.";

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Jobs {
    jobs: BTreeMap<String, Vec<String>>,
    subcommands: Vec<String>,
    primary: Vec<String>,
    exclude: Vec<String>,
}

impl Jobs {
    fn load() -> Result<Jobs, Fail> {
        serde_json::from_str(JOBS_JSON).map_err(|e| Fail::from(e.to_string()))
    }

    fn excluded(&self, key: &str) -> bool {
        match_any(&self.exclude, key)
    }
}

pub struct Opts {
    pub days: i64,
    pub slow_ms: i64,
    pub json: bool,
    pub due: bool,
}

pub struct Row {
    session: String,
    agent: String,
    ts: DateTime<Utc>,
    pub dur_ms: Option<i64>,
    input: String,
    ok: bool,
    timed_out: bool,
    pub background: bool,
    pub out_bytes: i64,
    name: String,
    repo: String,
    pub key: String,
    retry: bool,
}

impl Row {
    fn dur(&self) -> i64 {
        self.dur_ms.unwrap_or(0)
    }
}

#[derive(Clone)]
struct ToolStat {
    key: String,
    calls: usize,
    total_ms: i64,
    median_ms: i64,
    p90_ms: i64,
    fail_pct: f64,
    retry_pct: f64,
    timeouts: usize,
    median_out: i64,
    total_out: i64,
}

impl ToolStat {
    fn json(&self) -> Value {
        json!({
            "key": self.key, "calls": self.calls, "total_ms": self.total_ms,
            "median_ms": self.median_ms, "p90_ms": self.p90_ms,
            "fail_pct": gofmt::num_f64(self.fail_pct), "retry_pct": gofmt::num_f64(self.retry_pct),
            "timeouts": self.timeouts, "median_out_bytes": self.median_out, "total_out_bytes": self.total_out,
        })
    }
}

struct SlowGroup {
    key: String,
    calls: usize,
    total_ms: i64,
    excluded: bool,
    input: String,
    session: String,
    repo: String,
    duration_ms: i64,
}

pub struct Sink {
    pub key: String,
    title: String,
    calls: usize,
    pub total_ms: i64,
    pub out_bytes: i64,
    jobs: Vec<String>,
    filed: Vec<(String, String)>,
    markdown: String,
}

impl Sink {
    fn json(&self) -> Value {
        json!({
            "key": self.key, "title": self.title, "calls": self.calls, "total_ms": self.total_ms,
            "total_out_bytes": self.out_bytes, "jobs": self.jobs,
            "filed": self.filed.iter().map(|(w, t)| json!({"week": w, "task_id": t})).collect::<Vec<_>>(),
            "markdown": self.markdown,
        })
    }
}

pub struct Report {
    pub week: String,
    from: String,
    to: String,
    pub days: i64,
    slow_ms: i64,
    slow_count: usize,
    slow_total: i64,
    slow_groups: Vec<SlowGroup>,
    tools: Vec<ToolStat>,
    jobs: Vec<(String, Vec<ToolStat>)>,
    background: Vec<(String, usize)>,
    pub sinks: Vec<Sink>,
    pub byte_sinks: Vec<Sink>,
    unmapped: Vec<(String, usize, i64)>,
    checklist: Checklist,
}

fn iso_week(t: &Now) -> String {
    let w = t.iso_week();
    format!("{}-W{:02}", w.year(), w.week())
}

fn match_any(patterns: &[String], key: &str) -> bool {
    patterns.iter().any(|p| gofmt::path_match(p, key))
}

/// The tool name, or bash:<exe> for Bash: the first primary exe among the
/// call's exes, else the main one. Subcommand exes keep their first
/// non-flag argument (bash:agent-manager wait).
fn group_key(tool: &str, exe: &str, exes: &str, input: &str, jobs: &Jobs) -> String {
    if tool != "Bash" {
        return tool.to_owned();
    }
    let fields: Vec<&str> = exes.split_ascii_whitespace().collect();
    let primary = jobs
        .primary
        .iter()
        .find(|p| fields.iter().any(|e| gofmt::base(e) == p.as_str()));
    let exe = match primary {
        Some(p) => p.as_str(),
        None if exe.is_empty() => "?",
        None => exe,
    };
    let key = format!("bash:{exe}");
    if jobs.subcommands.iter().any(|sc| sc == exe)
        && let Some(seg) = parse_command(input)
            .into_iter()
            .find(|s| gofmt::base(&s.exe) == exe)
        && let Some(arg) = seg.args.iter().find(|a| !a.starts_with('-'))
    {
        return format!("{key} {arg}");
    }
    key
}

/// `sorted[ceil(p*n)-1]`, the float steps kept as Go takes them.
fn percentile(sorted: &[i64], p: f64) -> i64 {
    let Some(&first) = sorted.first() else {
        return 0;
    };
    let target = (p * gofmt::to_f64(len_i64(sorted.len()))).ceil();
    let i = (0..sorted.len())
        .find(|&i| gofmt::to_f64(len_i64(i)) >= target - 1.0)
        .unwrap_or(sorted.len() - 1);
    sorted.get(i).copied().unwrap_or(first)
}

/// Percent with one decimal, half away from zero.
pub fn pct(n: i64, d: i64) -> f64 {
    if d == 0 {
        return 0.0;
    }
    (1000.0 * gofmt::to_f64(n) / gofmt::to_f64(d)).round() / 10.0
}

fn stats(key: &str, rows: &[&Row]) -> ToolStat {
    let mut durs: Vec<i64> = rows.iter().filter_map(|r| r.dur_ms).collect();
    let mut outs: Vec<i64> = rows.iter().map(|r| r.out_bytes).collect();
    durs.sort_unstable();
    outs.sort_unstable();
    let n = len_i64(rows.len());
    let count = |f: fn(&Row) -> bool| len_i64(rows.iter().filter(|r| f(r)).count());
    ToolStat {
        key: key.to_owned(),
        calls: rows.len(),
        total_ms: durs.iter().sum(),
        median_ms: percentile(&durs, 0.5),
        p90_ms: percentile(&durs, 0.9),
        fail_pct: pct(count(|r| !r.ok), n),
        retry_pct: pct(count(|r| r.retry), n),
        timeouts: rows.iter().filter(|r| r.timed_out).count(),
        median_out: percentile(&outs, 0.5),
        total_out: outs.iter().sum(),
    }
}

fn by_key(rows: &[Row], keep: impl Fn(&Row) -> bool) -> BTreeMap<&str, Vec<&Row>> {
    let mut m: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for r in rows.iter().filter(|r| keep(r)) {
        m.entry(r.key.as_str()).or_default().push(r);
    }
    m
}

fn total_ms(rows: &[&Row]) -> i64 {
    rows.iter().map(|r| r.dur()).sum()
}

fn total_out(rows: &[&Row]) -> i64 {
    rows.iter().map(|r| r.out_bytes).sum()
}

/// Keys by the metric, largest first, then by name.
fn sorted_by<'a>(m: &BTreeMap<&'a str, Vec<&Row>>, metric: fn(&[&Row]) -> i64) -> Vec<&'a str> {
    let mut keys: Vec<(&str, i64)> = m.iter().map(|(k, v)| (*k, metric(v))).collect();
    keys.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    keys.into_iter().map(|(k, _)| k).collect()
}

fn ts_param<Tz: chrono::TimeZone>(t: &DateTime<Tz>) -> String {
    gofmt::ts(t)
}

fn load_rows(conn: &Connection, from: &Now, to: &Now, jobs: &Jobs) -> Result<Vec<Row>, Fail> {
    let mut q = conn.prepare(
        "SELECT c.session_id, c.agent_id, c.ts, c.duration_ms, c.tool, c.exe, c.exes, c.input,
			c.ok, c.timed_out, c.background, c.out_bytes, COALESCE(s.name, ''), COALESCE(s.repo, '')
		FROM tool_calls c LEFT JOIN tool_sessions s ON s.session_id = c.session_id
		WHERE c.ts >= ? AND c.ts <= ?
		ORDER BY c.session_id, c.agent_id, c.ts",
    )?;
    let mut rows = q.query([ts_param(from), ts_param(to)])?;
    let mut out = Vec::new();
    let mut last_fail: HashMap<(String, String, String), DateTime<Utc>> = HashMap::new();
    while let Some(r) = rows.next()? {
        let ts: String = r.get(2)?;
        let parsed = gofmt::parse_ts(&ts)
            .ok_or_else(|| Fail::from(format!("bad ts {}", gofmt::quote(&ts))))?;
        let (tool, exe, exes, input): (String, String, String, String) =
            (r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?);
        let mut row = Row {
            session: r.get(0)?,
            agent: r.get(1)?,
            ts: parsed,
            dur_ms: r.get(3)?,
            key: group_key(&tool, &exe, &exes, &input, jobs),
            input,
            ok: r.get(8)?,
            timed_out: r.get(9)?,
            background: r.get(10)?,
            out_bytes: r.get(11)?,
            name: r.get(12)?,
            repo: r.get(13)?,
            retry: false,
        };
        let g = (row.session.clone(), row.agent.clone(), row.key.clone());
        if let Some(t) = last_fail.get(&g) {
            row.retry = (row.ts - *t).num_milliseconds() < RETRY_WINDOW_MS;
        }
        if row.ok {
            last_fail.remove(&g);
        } else {
            last_fail.insert(g, row.ts);
        }
        out.push(row);
    }
    Ok(out)
}

/// Writes tool_sessions meta for each session with calls in [from, to] and
/// none yet; the count written.
fn fill_sessions(
    conn: &Connection,
    home: &Path,
    from: &str,
    to: &Now,
    am: &HashMap<String, AmSession>,
) -> Result<usize, Fail> {
    let missing: Vec<(String, String, String)> = {
        let mut q = conn.prepare(
            "SELECT c.session_id, c.cwd, MIN(c.ts), MAX(c.am_session) FROM tool_calls c
		LEFT JOIN tool_sessions s ON s.session_id = c.session_id
		WHERE c.ts >= ? AND c.ts <= ? AND s.session_id IS NULL
		GROUP BY c.session_id",
        )?;
        let rows = q.query_map([from, &ts_param(to)], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(3)?))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // A rotated or resumed session's older Claude ids still carry its am id.
    let by_id: HashMap<&str, &AmSession> = am.values().map(|r| (r.id.as_str(), r)).collect();
    for (id, cwd, am_id) in &missing {
        let mut one = HashMap::new();
        let known = match (am.contains_key(id), by_id.get(am_id.as_str())) {
            (false, Some(r)) if !am_id.is_empty() => {
                one.insert(id.clone(), (*r).clone());
                &one
            }
            _ => am,
        };
        let model = sessions::find_transcript(home, id)
            .map(|p| sessions::last_model(&p))
            .unwrap_or_default();
        sessions::upsert(conn, &sessions::meta_for(id, cwd, &model, known), to)?;
    }
    Ok(missing.len())
}

/// Meta for every session with calls and none, before agent-manager drops
/// its rows; without agent-manager it writes nothing.
pub fn run_fill(home: &Path, out: &mut impl Write, now: Now) -> Result<(), Fail> {
    let rows = sessions::am_rows()?;
    let conn = open_cli(home)?;
    let n = fill_sessions(
        &conn,
        home,
        "0001-01-01T00:00:00.000Z",
        &now,
        &sessions::by_agent_session(rows),
    )?;
    writeln!(out, "filled {n} sessions")?;
    Ok(())
}

fn days_before(t: &Now, days: i64) -> Now {
    TimeDelta::try_days(days)
        .and_then(|d| t.checked_sub_signed(d))
        .unwrap_or(*t)
}

pub fn run(home: &Path, o: &Opts, out: &mut impl Write, now: Now) -> Result<i32, Fail> {
    let jobs = Jobs::load()?;
    let conn = open_cli(home)?;
    report(&conn, home, o, out, now, &jobs, sessions::am_sessions)
}

fn report(
    conn: &Connection,
    home: &Path,
    o: &Opts,
    out: &mut impl Write,
    now: Now,
    jobs: &Jobs,
    am: impl FnOnce() -> HashMap<String, AmSession>,
) -> Result<i32, Fail> {
    let week = iso_week(&now);
    if o.due {
        let done: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM telemetry_weeks WHERE week = ?",
                [&week],
                |r| r.get(0),
            )
            .optional()?;
        if done.is_some() {
            return Ok(10);
        }
    }
    conn.execute(
        "DELETE FROM tool_calls WHERE ts < ?",
        [ts_param(&days_before(&now, RETENTION_DAYS))],
    )?;
    let from = days_before(&now, o.days);
    fill_sessions(conn, home, &ts_param(&from), &now, &am())?;
    let rows = load_rows(conn, &from, &now, jobs)?;
    let mut rep = build(conn, &rows, jobs, o, week, &from, &now)?;
    let prev_rows = load_rows(conn, &days_before(&from, o.days), &from, jobs)?;
    let excluded = |k: &str| jobs.excluded(k);
    rep.checklist = sinks::build(
        conn,
        &rep,
        &sinks::sink_totals(&rows, excluded),
        &sinks::sink_totals(&prev_rows, excluded),
    )?;
    let text = if o.json {
        gofmt::json(&rep.json())
    } else {
        render(&rep)
    };
    out.write_all(text.as_bytes())?;
    Ok(0)
}

fn build(
    conn: &Connection,
    rows: &[Row],
    jobs: &Jobs,
    o: &Opts,
    week: String,
    from: &Now,
    to: &Now,
) -> Result<Report, Fail> {
    let mut rep = Report {
        week,
        from: gofmt::rfc3339(from),
        to: gofmt::rfc3339(to),
        days: o.days,
        slow_ms: o.slow_ms,
        slow_count: 0,
        slow_total: 0,
        slow_groups: Vec::new(),
        tools: Vec::new(),
        jobs: Vec::new(),
        background: Vec::new(),
        sinks: Vec::new(),
        byte_sinks: Vec::new(),
        unmapped: Vec::new(),
        checklist: Checklist::default(),
    };
    let slow = by_key(rows, |r| r.dur_ms.is_some_and(|d| d > o.slow_ms));
    for (i, k) in sorted_by(&slow, total_ms).into_iter().enumerate() {
        let g = &slow[k];
        rep.slow_count += g.len();
        rep.slow_total += total_ms(g);
        if i >= SLOW_GROUP_ROWS {
            continue;
        }
        let mut ex = g[0];
        for r in g {
            if r.dur() > ex.dur() {
                ex = r;
            }
        }
        rep.slow_groups.push(SlowGroup {
            key: k.to_owned(),
            calls: g.len(),
            total_ms: total_ms(g),
            excluded: jobs.excluded(k),
            input: ex.input.clone(),
            session: if ex.name.is_empty() {
                ex.session.clone()
            } else {
                ex.name.clone()
            },
            repo: ex.repo.clone(),
            duration_ms: ex.dur(),
        });
    }

    let all = by_key(rows, |_| true);
    let keys = sorted_by(&all, total_ms);
    let stat_of: HashMap<&str, ToolStat> = keys.iter().map(|k| (*k, stats(k, &all[k]))).collect();
    rep.tools = keys.iter().map(|k| stat_of[k].clone()).collect();

    let mut jobs_of: HashMap<&str, Vec<String>> = HashMap::new();
    for (job, patterns) in &jobs.jobs {
        let tools: Vec<ToolStat> = keys
            .iter()
            .filter(|k| match_any(patterns, k))
            .map(|k| {
                jobs_of.entry(k).or_default().push(job.clone());
                stat_of[k].clone()
            })
            .collect();
        if !tools.is_empty() {
            rep.jobs.push((job.clone(), tools));
        }
    }

    rep.background = by_key(rows, |r| r.background)
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.len()))
        .collect();

    let sinks_by = by_key(rows, |r| !r.background && !jobs.excluded(&r.key));
    let new_sink = |k: &str, title: String| -> Result<Sink, Fail> {
        let g = &sinks_by[k];
        let mut s = Sink {
            key: k.to_owned(),
            title,
            calls: g.len(),
            total_ms: total_ms(g),
            out_bytes: total_out(g),
            jobs: jobs_of.get(k).cloned().unwrap_or_default(),
            filed: sinks::filed_for(conn, k)?,
            markdown: String::new(),
        };
        s.markdown = sink_markdown(&s, &stats(k, g), &rep.jobs);
        Ok(s)
    };
    let mut time_sinks = Vec::new();
    for k in sorted_by(&sinks_by, total_ms) {
        if time_sinks.len() == SINK_COUNT {
            break;
        }
        let g = &sinks_by[k];
        if total_ms(g) == 0 {
            continue;
        }
        let title = format!(
            "Cut agent time in {k}: {} calls, {} over {} days",
            g.len(),
            gofmt::fmt_dur(total_ms(g)),
            o.days
        );
        time_sinks.push(new_sink(k, title)?);
    }
    let mut byte_sinks = Vec::new();
    for k in sorted_by(&sinks_by, total_out) {
        if byte_sinks.len() == SINK_COUNT {
            break;
        }
        let g = &sinks_by[k];
        if total_out(g) == 0 {
            continue;
        }
        let title = format!(
            "Cut agent output in {k}: {} calls, {} out over {} days",
            g.len(),
            gofmt::fmt_bytes(total_out(g)),
            o.days
        );
        byte_sinks.push(new_sink(k, title)?);
    }
    rep.sinks = time_sinks;
    rep.byte_sinks = byte_sinks;

    rep.unmapped = keys
        .iter()
        .filter(|k| !jobs_of.contains_key(**k) && !jobs.excluded(k))
        .take(UNMAPPED_ROWS)
        .map(|k| ((*k).to_owned(), all[k].len(), total_ms(&all[k])))
        .collect();
    Ok(rep)
}

impl Report {
    fn json(&self) -> Value {
        let tools = |ts: &[ToolStat]| ts.iter().map(ToolStat::json).collect::<Vec<_>>();
        let sinks = |ss: &[Sink]| ss.iter().map(Sink::json).collect::<Vec<_>>();
        json!({
            "week": self.week, "from": self.from, "to": self.to, "days": self.days, "note": TOTALS_NOTE,
            "slow": {
                "threshold_ms": self.slow_ms, "count": self.slow_count, "total_ms": self.slow_total,
                "groups": self.slow_groups.iter().map(|g| json!({
                    "key": g.key, "calls": g.calls, "total_ms": g.total_ms, "excluded_from_sinks": g.excluded,
                    "example": {"input": g.input, "session": g.session, "repo": g.repo, "duration_ms": g.duration_ms},
                })).collect::<Vec<_>>(),
            },
            "tools": tools(&self.tools),
            "jobs": self.jobs.iter().map(|(j, ts)| json!({"job": j, "tools": tools(ts)})).collect::<Vec<_>>(),
            "background": self.background.iter().map(|(k, n)| json!({"key": k, "calls": n})).collect::<Vec<_>>(),
            "sinks": sinks(&self.sinks),
            "byte_sinks": sinks(&self.byte_sinks),
            "unmapped": self.unmapped.iter().map(|(k, n, t)| json!({"key": k, "calls": n, "total_ms": t})).collect::<Vec<_>>(),
            "checklist": self.checklist.json(),
        })
    }
}

fn cell(s: &str) -> String {
    truncate(s, 120).replace('\n', " ").replace('|', "\\|")
}

const TOOL_HEADER: &str = "| tool | calls | total | median | p90 | fail % | retry % | timeouts | median out | total out |\n|---|---|---|---|---|---|---|---|---|---|\n";

fn tool_line(s: &ToolStat) -> String {
    format!(
        "| `{}` | {} | {} | {} | {} | {:.1} | {:.1} | {} | {} | {} |\n",
        s.key,
        s.calls,
        gofmt::fmt_dur(s.total_ms),
        gofmt::fmt_dur(s.median_ms),
        gofmt::fmt_dur(s.p90_ms),
        s.fail_pct,
        s.retry_pct,
        s.timeouts,
        gofmt::fmt_bytes(s.median_out),
        gofmt::fmt_bytes(s.total_out)
    )
}

fn sink_markdown(s: &Sink, st: &ToolStat, jobs: &[(String, Vec<ToolStat>)]) -> String {
    let mut b = format!(
        "### `{}`\n\n{}\n\n{TOOL_HEADER}{}",
        s.key,
        s.title,
        tool_line(st)
    );
    for (job, tools) in jobs {
        for jt in tools {
            if jt.key != s.key {
                continue;
            }
            b.push_str(&format!("\nSame job ({job}):\n\n{TOOL_HEADER}"));
            for t in tools {
                b.push_str(&tool_line(t));
            }
        }
    }
    b
}

fn sink_list(b: &mut String, heading: &str, sinks: &[Sink]) {
    b.push_str(&format!("\n## {heading}\n\n"));
    if sinks.is_empty() {
        b.push_str("None.\n");
    }
    for (i, s) in sinks.iter().enumerate() {
        let filed = if s.filed.is_empty() {
            String::new()
        } else {
            let ids: Vec<String> = s.filed.iter().map(|(w, t)| format!("#{t} ({w})")).collect();
            format!(" · filed: {}", ids.join(", "))
        };
        b.push_str(&format!("{}. `{}`: {}{filed}\n", i + 1, s.key, s.title));
    }
}

fn render(r: &Report) -> String {
    let mut b = format!(
        "# Agent tool telemetry {}\n\n{} to {} ({} days). {TOTALS_NOTE}\n\n",
        r.week, r.from, r.to, r.days
    );
    b.push_str(&format!(
        "## Calls over {}\n\n{} calls, {} total.\n\n",
        gofmt::fmt_dur(r.slow_ms),
        r.slow_count,
        gofmt::fmt_dur(r.slow_total)
    ));
    if !r.slow_groups.is_empty() {
        b.push_str("| tool | calls | total | slowest example |\n|---|---|---|---|\n");
        for g in &r.slow_groups {
            let mark = if g.excluded { " (not a sink)" } else { "" };
            b.push_str(&format!(
                "| `{}`{mark} | {} | {} | {}: `{}` · {} · {} |\n",
                g.key,
                g.calls,
                gofmt::fmt_dur(g.total_ms),
                gofmt::fmt_dur(g.duration_ms),
                cell(&g.input),
                cell(&g.session),
                cell(&g.repo)
            ));
        }
        b.push('\n');
    }

    b.push_str("## Time per tool\n\n");
    if r.tools.len() > TOOL_ROWS {
        b.push_str(&format!("Top {TOOL_ROWS} of {}.\n\n", r.tools.len()));
    }
    if r.tools.is_empty() {
        b.push_str("No calls in the window.\n");
    } else {
        b.push_str(TOOL_HEADER);
        for t in r.tools.iter().take(TOOL_ROWS) {
            b.push_str(&tool_line(t));
        }
    }

    b.push_str("\n## Same-job comparisons\n");
    for (job, tools) in &r.jobs {
        b.push_str(&format!("\n### {job}\n\n{TOOL_HEADER}"));
        for t in tools {
            b.push_str(&tool_line(t));
        }
    }

    if !r.background.is_empty() {
        let parts: Vec<String> = r
            .background
            .iter()
            .map(|(k, n)| format!("`{k}` {n}"))
            .collect();
        b.push_str(&format!(
            "\nBackground runs (real runtime not in the payload, not sinks): {}\n",
            parts.join(", ")
        ));
    }

    sink_list(&mut b, "Time-sink candidates", &r.sinks);
    sink_list(
        &mut b,
        "Output-sink candidates (by out bytes)",
        &r.byte_sinks,
    );

    let c = &r.checklist;
    let task = if c.task.is_empty() {
        "not set (zen-telemetry sink-task <id>)".to_owned()
    } else {
        format!("#{}", c.task)
    };
    b.push_str(&format!("\n## Sink checklist\n\nRolling task: {task}\n\n"));
    for a in &c.append {
        b.push_str(&format!("- append: {}\n", a.item));
    }
    for x in &c.close {
        b.push_str(&format!(
            "- close: `{}` {} -> {} (-{:.1}%)\n",
            x.key,
            gofmt::fmt_dur(x.prev_ms),
            gofmt::fmt_dur(x.cur_ms),
            x.drop_pct
        ));
    }
    if c.append.is_empty() && c.close.is_empty() {
        b.push_str("Nothing to change.\n");
    }

    b.push_str("\n## Unmapped tools\n\nNot in any job in jobs.json, by total time.\n\n");
    for (k, n, t) in &r.unmapped {
        b.push_str(&format!("- `{k}`: {n} calls, {}\n", gofmt::fmt_dur(*t)));
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parity case's fixture through the port gives the Go tool's
    /// testdata/report.golden.json byte for byte.
    #[test]
    fn report_matches_go_golden() {
        let case: Value = serde_json::from_str(include_str!(
            "../../../../tests/parity/cases/telemetry-report-json.json"
        ))
        .unwrap_or_default();
        let seed: Vec<&str> = case["db"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        assert!(seed.len() > 10);
        let conn = Connection::open_in_memory().unwrap_or_else(|e| panic!("{e}"));
        conn.execute_batch(zen_flowdb::TELEMETRY_SCHEMA)
            .unwrap_or_else(|e| panic!("{e}"));
        conn.execute_batch(&seed.join("\n"))
            .unwrap_or_else(|e| panic!("{e}"));
        let now =
            DateTime::parse_from_rfc3339("2026-11-10T12:00:00Z").unwrap_or_else(|e| panic!("{e}"));
        let o = Opts {
            days: 7,
            slow_ms: 30_000,
            json: true,
            due: false,
        };
        let jobs = Jobs::load().unwrap_or_else(|e| panic!("{}", e.1));
        let mut out = Vec::new();
        let code = report(
            &conn,
            Path::new("/nonexistent"),
            &o,
            &mut out,
            now,
            &jobs,
            HashMap::new,
        );
        assert!(matches!(code, Ok(0)));
        assert_eq!(
            String::from_utf8_lossy(&out),
            include_str!("../../../../../scripts/telemetry/testdata/report.golden.json")
        );
    }

    #[test]
    fn jobs_json_loads() {
        let j = Jobs::load().ok().unwrap_or_default();
        assert!(j.primary.iter().any(|p| p == "git"));
        assert!(j.jobs.contains_key("waiting"));
    }

    #[test]
    fn group_keys() {
        let j = Jobs::load().ok().unwrap_or_default();
        assert_eq!(group_key("Read", "", "", "", &j), "Read");
        assert_eq!(
            group_key("Bash", "cd", "ls git", "ls; git push", &j),
            "bash:git"
        );
        assert_eq!(group_key("Bash", "", "", "", &j), "bash:?");
        assert_eq!(
            group_key(
                "Bash",
                "agent-manager",
                "agent-manager",
                "agent-manager --json wait w1",
                &j
            ),
            "bash:agent-manager wait"
        );
        assert_eq!(
            group_key("Bash", "rtk", "rtk", "rtk read x", &j),
            "bash:rtk read"
        );
    }

    #[test]
    fn percentiles_and_pct() {
        assert_eq!(percentile(&[], 0.5), 0);
        assert_eq!(percentile(&[1, 2, 3, 4], 0.5), 2);
        assert_eq!(percentile(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10], 0.9), 9);
        assert_eq!(percentile(&[7], 0.9), 7);
        assert!((pct(2, 3) - 66.7).abs() < f64::EPSILON);
        assert!((pct(1, 8) - 12.5).abs() < f64::EPSILON);
        assert!(pct(0, 0).abs() < f64::EPSILON);
    }
}
