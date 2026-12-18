//! `zen-telemetry import`: tool calls and token usage from Claude Code
//! transcripts (port of importer.go).

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use chrono::{DateTime, FixedOffset, TimeDelta};
use rusqlite::Connection;
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

use super::call::{Call, IMPORT_INSERT, effort_string, exec, len_i64, short_host};
use super::hook::{nullable, raw};
use super::sessions::{self, AmSession};
use super::usage::Tally;
use super::{Fail, Now, gofmt, open_cli};

/// Go's time.Time in JSON: null is the zero time, else an RFC 3339 string.
pub fn go_time<'de, D>(d: D) -> Result<Option<DateTime<FixedOffset>>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<String>::deserialize(d)? {
        None => Ok(None),
        Some(s) => DateTime::parse_from_rfc3339(&s)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

/// Go's zero time in tsLayout.
const ZERO_TS: &str = "0001-01-01T00:00:00.000Z";

#[derive(Deserialize, Default)]
#[serde(default)]
struct Entry {
    #[serde(rename = "type", deserialize_with = "nullable")]
    kind: String,
    #[serde(deserialize_with = "go_time")]
    timestamp: Option<DateTime<FixedOffset>>,
    #[serde(rename = "sessionId", deserialize_with = "nullable")]
    session_id: String,
    #[serde(rename = "agentId", deserialize_with = "nullable")]
    agent_id: String,
    #[serde(deserialize_with = "nullable")]
    cwd: String,
    #[serde(rename = "permissionMode", deserialize_with = "nullable")]
    permission_mode: String,
    #[serde(rename = "promptId", deserialize_with = "nullable")]
    prompt_id: String,
    #[serde(deserialize_with = "raw")]
    effort: Option<Box<RawValue>>,
    #[serde(rename = "toolUseResult", deserialize_with = "raw")]
    tool_use_result: Option<Box<RawValue>>,
    #[serde(deserialize_with = "nullable")]
    message: Message,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Message {
    #[serde(deserialize_with = "nullable")]
    model: String,
    #[serde(deserialize_with = "raw")]
    content: Option<Box<RawValue>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Block {
    #[serde(rename = "type", deserialize_with = "nullable")]
    kind: String,
    #[serde(deserialize_with = "nullable")]
    id: String,
    #[serde(deserialize_with = "nullable")]
    name: String,
    #[serde(deserialize_with = "raw")]
    input: Option<Box<RawValue>>,
    #[serde(deserialize_with = "nullable")]
    tool_use_id: String,
    #[serde(deserialize_with = "nullable")]
    is_error: bool,
    #[serde(deserialize_with = "raw")]
    content: Option<Box<RawValue>>,
}

#[derive(Clone, Default)]
pub struct Transcript {
    pub path: String,
    pub session_id: String,
    /// Set for subagent transcripts.
    pub agent_type: String,
    pub agent_id: String,
}

#[derive(Default)]
struct Parsed {
    calls: Vec<Call>,
    model: String,
    cwd: String,
    usage: Tally,
}

struct Pending {
    ts: Option<DateTime<FixedOffset>>,
    name: String,
    input: Option<Box<RawValue>>,
    cwd: String,
    effort: String,
    mode: String,
    prompt_id: String,
}

/// Names in `dir`, as strings, unsorted; nothing when unreadable.
fn names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default()
}

/// `filepath.Glob(dir/*.jsonl)`, sorted as strings.
fn jsonl_in(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = names(dir)
        .into_iter()
        .filter(|n| n.ends_with(".jsonl"))
        .map(|n| dir.join(n).to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

fn mtime(p: &str) -> Option<DateTime<chrono::Utc>> {
    std::fs::metadata(p)
        .ok()?
        .modified()
        .ok()
        .map(DateTime::from)
}

/// Top-level transcripts modified since `cutoff`, each followed by its
/// subagent transcripts.
fn list_transcripts(home: &Path, cutoff: DateTime<chrono::Utc>) -> Vec<Transcript> {
    let projects = sessions::projects_dir(home);
    let mut mains: Vec<String> = names(&projects)
        .into_iter()
        .flat_map(|d| jsonl_in(&projects.join(d)))
        .collect();
    mains.sort();
    let mut out = Vec::new();
    for p in mains {
        if mtime(&p).is_none_or(|t| t < cutoff) {
            continue;
        }
        let id = gofmt::base(&p).trim_end_matches(".jsonl").to_owned();
        let parent = Path::new(&p)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        out.push(Transcript {
            path: p.clone(),
            session_id: id.clone(),
            ..Transcript::default()
        });
        for s in jsonl_in(&parent.join(&id).join("subagents")) {
            let stem = gofmt::base(&s).strip_suffix(".jsonl").unwrap_or_default();
            out.push(Transcript {
                agent_type: subagent_type(&s),
                agent_id: stem.strip_prefix("agent-").unwrap_or(stem).to_owned(),
                path: s,
                session_id: id.clone(),
            });
        }
    }
    out
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SubMeta {
    #[serde(rename = "agentType", deserialize_with = "nullable")]
    agent_type: String,
}

fn subagent_type(path: &str) -> String {
    let meta = format!("{}.meta.json", path.strip_suffix(".jsonl").unwrap_or(path));
    std::fs::read(meta)
        .ok()
        .and_then(|raw| serde_json::from_slice::<SubMeta>(&raw).ok())
        .map(|m| m.agent_type)
        .unwrap_or_default()
}

fn contains(line: &[u8], needle: &[u8]) -> bool {
    line.windows(needle.len()).any(|w| w == needle)
}

/// Whether one of the first five user turns carries the agent-manager banner.
fn has_banner(path: &str) -> bool {
    let Ok(f) = File::open(path) else {
        return false;
    };
    let mut r = BufReader::with_capacity(64 << 10, f);
    let mut users = 0;
    let mut line = Vec::new();
    while users < 5 {
        line.clear();
        let n = r.read_until(b'\n', &mut line);
        if contains(&line, b"\"type\":\"user\"") {
            users += 1;
            if contains(&line, b"[agent-manager]") || contains(&line, b"agent-manager rename") {
                return true;
            }
        }
        if n.is_err() || !line.ends_with(b"\n") {
            return false;
        }
    }
    false
}

/// A transcript, pairing each tool_use with its tool_result.
fn parse_transcript(path: &str, t: &Transcript, am: &str) -> Result<Parsed, Fail> {
    let f = File::open(path)
        .map_err(|e| Fail::from(format!("open {path}: {}", zen_flowdb::os_err(&e))))?;
    let mut r = BufReader::with_capacity(1 << 20, f);
    let mut out = Parsed::default();
    let mut open: HashMap<String, Pending> = HashMap::new();
    let (mut mode, mut prompt_id) = (String::new(), String::new());
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = r
            .read_until(b'\n', &mut line)
            .map_err(|e| Fail::from(format!("{path}: read {path}: {}", zen_flowdb::os_err(&e))))?;
        if n == 0 {
            return Ok(out);
        }
        out.consume(&line, t, am, &mut open, &mut mode, &mut prompt_id);
    }
}

impl Parsed {
    fn consume(
        &mut self,
        line: &[u8],
        t: &Transcript,
        am: &str,
        open: &mut HashMap<String, Pending>,
        mode: &mut String,
        prompt_id: &mut String,
    ) {
        self.usage.add(line);
        if !contains(line, b"\"tool_use\"") && !contains(line, b"\"tool_result\"") {
            let m = sessions::model_of(line);
            if !m.is_empty() {
                self.model = m;
            }
            return;
        }
        let Ok(e) = serde_json::from_slice::<Entry>(line) else {
            return;
        };
        if !e.permission_mode.is_empty() {
            mode.clone_from(&e.permission_mode);
        }
        if !e.prompt_id.is_empty() {
            prompt_id.clone_from(&e.prompt_id);
        }
        if self.cwd.is_empty() {
            self.cwd.clone_from(&e.cwd);
        }
        if e.kind != "assistant" && e.kind != "user" {
            return;
        }
        if e.kind == "assistant" && !e.message.model.is_empty() && !e.message.model.starts_with('<')
        {
            self.model.clone_from(&e.message.model);
        }
        let content = e.message.content.as_deref().map_or("", RawValue::get);
        let Ok(blocks) = serde_json::from_str::<Option<Vec<Option<Block>>>>(content) else {
            return;
        };
        for b in blocks.unwrap_or_default().into_iter().flatten() {
            if e.kind == "assistant" && b.kind == "tool_use" && !b.id.is_empty() {
                open.insert(
                    b.id.clone(),
                    Pending {
                        ts: e.timestamp,
                        name: b.name,
                        input: b.input,
                        cwd: e.cwd.clone(),
                        effort: effort_string(e.effort.as_deref()),
                        mode: mode.clone(),
                        prompt_id: prompt_id.clone(),
                    },
                );
            } else if e.kind == "user" && b.kind == "tool_result" {
                let Some(p) = open.remove(&b.tool_use_id) else {
                    continue;
                };
                self.calls.push(imported_call(p, &b, &e, t, am));
            }
        }
    }
}

fn imported_call(p: Pending, b: &Block, e: &Entry, t: &Transcript, am: &str) -> Call {
    let session_id = if e.session_id.is_empty() {
        t.session_id.clone()
    } else {
        e.session_id.clone()
    };
    let mut c = Call {
        session_id,
        tool_use_id: b.tool_use_id.clone(),
        am_session: am.to_owned(),
        agent_id: e.agent_id.clone(),
        agent_type: t.agent_type.clone(),
        prompt_id: p.prompt_id,
        host: short_host(),
        cwd: p.cwd,
        effort: p.effort,
        permission_mode: p.mode,
        ts: e
            .timestamp
            .as_ref()
            .map_or_else(|| ZERO_TS.to_owned(), gofmt::ts),
        tool: p.name,
        source: "import",
        ..Call::default()
    };
    if let (Some(start), Some(end)) = (p.ts, e.timestamp) {
        c.duration_ms = Some((end - start).num_milliseconds());
    }
    let result = e.tool_use_result.as_deref().map_or("", RawValue::get);
    c.out_bytes = if result.is_empty() {
        len_i64(b.content.as_deref().map_or(0, |r| r.get().len()))
    } else {
        len_i64(result.len())
    };
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Tur {
        #[serde(deserialize_with = "nullable")]
        interrupted: bool,
    }
    c.interrupted = serde_json::from_str::<Option<Tur>>(result)
        .ok()
        .flatten()
        .is_some_and(|t| t.interrupted);
    let err_text = if b.is_error {
        result_text(b.content.as_deref())
    } else {
        String::new()
    };
    c.describe(p.input.as_deref(), b.is_error, &err_text);
    c
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TextPart {
    #[serde(rename = "type", deserialize_with = "nullable")]
    kind: String,
    #[serde(deserialize_with = "nullable")]
    text: String,
}

/// A tool_result's content: a string, or the text blocks of a list.
fn result_text(raw: Option<&RawValue>) -> String {
    let raw = raw.map_or("", RawValue::get);
    if let Ok(s) = serde_json::from_str::<Option<String>>(raw) {
        return s.unwrap_or_default();
    }
    match serde_json::from_str::<Option<Vec<Option<TextPart>>>>(raw) {
        Ok(parts) => parts
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .filter(|p| p.kind == "text")
            .map(|p| p.text)
            .collect::<Vec<_>>()
            .join("\n"),
        Err(_) => String::new(),
    }
}

fn insert_imported(conn: &mut Connection, calls: &[Call]) -> rusqlite::Result<usize> {
    // IMMEDIATE: a deferred read-then-write cannot wait out a WAL writer.
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut added = 0;
    {
        let mut stmt = tx.prepare(IMPORT_INSERT)?;
        for c in calls {
            added += exec(&mut stmt, c)?;
        }
    }
    tx.commit()?;
    Ok(added)
}

pub fn run(home: &Path, days: i64, dry: bool, out: &mut impl Write, now: Now) -> Result<(), Fail> {
    let cutoff = TimeDelta::try_days(days)
        .and_then(|d| now.to_utc().checked_sub_signed(d))
        .unwrap_or(DateTime::<chrono::Utc>::MIN_UTC);
    let am = sessions::am_sessions();
    let mut conn = if dry { None } else { Some(open_cli(home)?) };
    let mut selected: HashMap<String, bool> = HashMap::new();
    let mut infos: Vec<(String, String, String)> = Vec::new();
    let (mut transcripts, mut parsed, mut added, mut usage_added) = (0, 0, 0, 0);
    for t in list_transcripts(home, cutoff) {
        let main = Path::new(&t.path)
            .parent()
            .map(|d| d.join(format!("{}.jsonl", t.session_id)))
            .unwrap_or_default();
        if Path::new(&t.path) == main {
            let pick = am.contains_key(&t.session_id) || has_banner(&t.path);
            selected.insert(t.session_id.clone(), pick);
        }
        if !selected.get(&t.session_id).copied().unwrap_or(false) {
            continue;
        }
        let am_id = am
            .get(&t.session_id)
            .map_or("", |s: &AmSession| s.id.as_str());
        let p = parse_transcript(&t.path, &t, am_id)?;
        transcripts += 1;
        parsed += p.calls.len();
        let at = match infos.iter().position(|(id, _, _)| *id == t.session_id) {
            Some(i) => i,
            None => {
                infos.push((t.session_id.clone(), String::new(), String::new()));
                infos.len() - 1
            }
        };
        if t.agent_type.is_empty() {
            infos[at].1.clone_from(&p.cwd);
            infos[at].2.clone_from(&p.model);
        }
        let Some(conn) = conn.as_mut() else {
            continue;
        };
        added += insert_imported(conn, &p.calls)?;
        usage_added += super::usage::insert(conn, &t, &p.usage)?;
    }
    if let Some(conn) = &conn {
        for (id, cwd, model) in &infos {
            sessions::upsert(conn, &sessions::meta_for(id, cwd, model, &am), &now)?;
        }
    }
    write!(
        out,
        "import: {} sessions, {transcripts} transcripts, {parsed} calls parsed",
        infos.len()
    )?;
    if dry {
        writeln!(out, " (dry run, nothing written)")?;
    } else {
        writeln!(out, ", {added} added, {usage_added} usage rows added")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(lines: &str) -> Parsed {
        let t = Transcript {
            session_id: "s".into(),
            ..Transcript::default()
        };
        let mut p = Parsed::default();
        let mut open = HashMap::new();
        let (mut mode, mut prompt) = (String::new(), String::new());
        for l in lines.lines() {
            p.consume(l.as_bytes(), &t, "am", &mut open, &mut mode, &mut prompt);
        }
        p
    }

    #[test]
    fn pairs_use_with_result() {
        let p = parse(concat!(
            r#"{"type":"assistant","timestamp":"2026-11-10T12:00:00Z","permissionMode":"auto","cwd":"/w","message":{"model":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"git push"}}]}}"#,
            "\n",
            r#"{"type":"user","timestamp":"2026-11-10T12:00:01.500Z","toolUseResult":"Error: Exit code 1","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"Exit code 1"}]}]}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"orphan"}]}}"#,
        ));
        assert_eq!(p.calls.len(), 1);
        let c = &p.calls[0];
        assert_eq!((c.exe.as_str(), c.exit_code, c.ok), ("git", Some(1), false));
        assert_eq!(
            (c.duration_ms, c.permission_mode.as_str()),
            (Some(1500), "auto")
        );
        assert_eq!(
            (c.session_id.as_str(), c.ts.as_str()),
            ("s", "2026-11-10T12:00:01.500Z")
        );
        assert_eq!(c.out_bytes, 20);
        assert_eq!((p.model.as_str(), p.cwd.as_str()), ("m1", "/w"));
    }

    #[test]
    fn result_text_forms() {
        let raw = |s: &str| RawValue::from_string(s.to_owned()).ok();
        assert_eq!(result_text(raw(r#""plain""#).as_deref()), "plain");
        assert_eq!(
            result_text(
                raw(r#"[{"type":"text","text":"a"},{"type":"image"},{"type":"text","text":"b"}]"#)
                    .as_deref()
            ),
            "a\nb"
        );
        assert_eq!(result_text(raw("5").as_deref()), "");
        assert_eq!(result_text(None), "");
    }
}

#[cfg(test)]
mod concurrency {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDb(std::path::PathBuf);

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn call(session: &str, id: usize) -> Call {
        Call {
            session_id: session.into(),
            tool_use_id: format!("toolu_{id}"),
            ts: format!("2026-11-10T10:{:02}:{:02}.000Z", (id / 60) % 60, id % 60),
            tool: "Bash".into(),
            exe: "git".into(),
            exes: vec!["git".into()],
            ok: true,
            duration_ms: Some(10),
            source: "hook",
            ..Call::default()
        }
    }

    /// Hook processes, an import and a report share one WAL file: no write is
    /// lost to "database is locked" and every row lands.
    #[test]
    fn concurrent_writers_on_wal() {
        let dir = std::env::temp_dir().join(format!("zen-telemetry-wal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let guard = TempDb(dir.clone());
        let path = Arc::new(dir.join("zen-flow.db"));
        {
            let c = rusqlite::Connection::open(&*path).unwrap_or_else(|e| panic!("{e}"));
            c.pragma_update(None, "journal_mode", "WAL")
                .unwrap_or_else(|e| panic!("{e}"));
            c.execute_batch(zen_flowdb::TELEMETRY_SCHEMA)
                .unwrap_or_else(|e| panic!("{e}"));
        }
        const HOOKS: usize = 8;
        const PER_HOOK: usize = 40;
        const IMPORT_TX: usize = 6;
        const PER_TX: usize = 50;
        let errors = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let reads = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for h in 0..HOOKS {
            let (path, errors) = (Arc::clone(&path), Arc::clone(&errors));
            threads.push(std::thread::spawn(move || {
                for i in 0..PER_HOOK {
                    // A hook opens, inserts and closes per payload.
                    let r = zen_flowdb::open(&path, 1000).and_then(|c| {
                        super::super::call::insert_hook(&c, &call(&format!("h{h}"), i))
                            .map_err(|e| e.to_string())
                    });
                    if let Err(e) = r {
                        errors
                            .lock()
                            .map(|mut v| v.push(format!("hook: {e}")))
                            .unwrap_or_default();
                    }
                }
            }));
        }
        {
            let (path, errors) = (Arc::clone(&path), Arc::clone(&errors));
            threads.push(std::thread::spawn(move || {
                let mut conn = match zen_flowdb::open(&path, 5000) {
                    Ok(c) => c,
                    Err(e) => return errors.lock().map(|mut v| v.push(e)).unwrap_or_default(),
                };
                for t in 0..IMPORT_TX {
                    let calls: Vec<Call> = (0..PER_TX).map(|i| call("imp", t * PER_TX + i)).collect();
                    let tr = Transcript {
                        session_id: format!("imp{t}"),
                        ..Transcript::default()
                    };
                    let mut tally = Tally::default();
                    tally.add(br#"{"type":"assistant","timestamp":"2026-11-10T10:00:00Z","message":{"id":"m","model":"x","usage":{"input_tokens":1}}}"#);
                    let r = insert_imported(&mut conn, &calls)
                        .and_then(|_| super::super::usage::insert(&mut conn, &tr, &tally));
                    if let Err(e) = r {
                        errors.lock().map(|mut v| v.push(format!("import: {e}"))).unwrap_or_default();
                    }
                }
            }));
        }
        {
            let (path, errors, reads) =
                (Arc::clone(&path), Arc::clone(&errors), Arc::clone(&reads));
            threads.push(std::thread::spawn(move || {
                for _ in 0..30 {
                    let r = zen_flowdb::open(&path, 5000).and_then(|c| {
                        c.query_row("SELECT COUNT(*) FROM tool_calls c LEFT JOIN tool_sessions s ON s.session_id = c.session_id", [], |r| r.get::<_, i64>(0))
                            .map_err(|e| e.to_string())
                    });
                    match r {
                        Ok(_) => {
                            reads.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(e) => errors.lock().map(|mut v| v.push(format!("report: {e}"))).unwrap_or_default(),
                    }
                }
            }));
        }
        for t in threads {
            let _ = t.join();
        }
        let errors = errors.lock().map(|v| v.clone()).unwrap_or_default();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(reads.load(Ordering::Relaxed), 30);
        let c = zen_flowdb::open(&path, 5000).unwrap_or_else(|e| panic!("{e}"));
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM tool_calls", [], |r| r.get(0))
            .unwrap_or(-1);
        assert_eq!(n, len_i64(HOOKS * PER_HOOK + IMPORT_TX * PER_TX));
        let u: i64 = c
            .query_row("SELECT COUNT(*) FROM tool_usage", [], |r| r.get(0))
            .unwrap_or(-1);
        assert_eq!(u, len_i64(IMPORT_TX));
        drop(guard);
    }
}
