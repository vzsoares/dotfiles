//! zen quota: `collect` writes ~/.cache/zen/quota.json, the usage and reset
//! time of each enabled subscription in agents/routing.json that has a
//! collector. Local files only: no network, no provider process.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local};
use serde_json::{Value, json};
use zen_core::out::{fail, print_json};
use zen_core::paths;

const TOOL: &str = "zen-quota";
/// Rollouts are scanned from this many local-date directories back.
const DATE_DIRS: i64 = 7;
/// Only rollouts modified within this window count.
const MAX_AGE: Duration = Duration::from_secs(2 * 86_400);
const TAIL_BYTES: u64 = 256 * 1024;

struct Window {
    name: String,
    used_pct: f64,
    resets_at: Option<i64>,
    window_minutes: Option<i64>,
}

struct Provider {
    id: String,
    /// "ok", "missing" (nothing to read) or "none" (no collector registered).
    source: &'static str,
    updated_at: Option<i64>,
    windows: Vec<Window>,
    limit_reached: bool,
}

impl Provider {
    fn new(id: &str, source: &'static str) -> Self {
        Provider {
            id: id.to_string(),
            source,
            updated_at: None,
            windows: Vec::new(),
            limit_reached: false,
        }
    }

    fn json(&self) -> Value {
        let windows: Vec<Value> = self
            .windows
            .iter()
            .map(|w| {
                json!({
                    "name": w.name,
                    "used_pct": w.used_pct,
                    "resets_at": w.resets_at,
                    "window_minutes": w.window_minutes,
                })
            })
            .collect();
        json!({
            "id": self.id,
            "source": self.source,
            "updated_at": self.updated_at,
            "windows": windows,
            "limit_reached": self.limit_reached,
        })
    }
}

struct Env {
    cache: PathBuf,
    codex_sessions: PathBuf,
    routing: PathBuf,
    now: SystemTime,
}

impl Env {
    fn real() -> Self {
        Env {
            cache: paths::home().join(".cache/zen"),
            codex_sessions: paths::home().join(".codex/sessions"),
            routing: paths::repo().join("agents/routing.json"),
            now: SystemTime::now(),
        }
    }
}

type Collector = fn(&Env) -> Provider;

/// One collector per provider id of agents/routing.json.
const COLLECTORS: &[(&str, Collector)] = &[("claude", claude), ("codex", codex)];

pub fn run(args: Vec<OsString>) -> i32 {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    match args.first().map(String::as_str) {
        Some("collect") if args[1..].iter().all(|a| a == "--json") => match collect(&Env::real()) {
            Ok(doc) => {
                if args.len() > 1 {
                    print_json(&doc);
                }
                0
            }
            Err(e) => fail(TOOL, &e, 1),
        },
        _ => {
            eprintln!("usage: zen quota collect [--json]");
            2
        }
    }
}

/// Whether the newest Codex rollouts show a limit that has not reset yet.
pub fn codex_at_limit() -> bool {
    let env = Env::real();
    still_limited(&codex(&env), unix(env.now))
}

/// A rollout keeps a full window after its reset until Codex runs again.
fn still_limited(p: &Provider, now: i64) -> bool {
    let mut full = p.windows.iter().filter(|w| w.used_pct >= 100.0).peekable();
    p.limit_reached && (full.peek().is_none() || full.any(|w| w.resets_at.is_none_or(|t| t > now)))
}

/// Rewrites quota.json for the cockpit; a failure leaves the old file.
pub fn refresh() {
    let _ = collect(&Env::real());
}

fn collect(env: &Env) -> Result<Value, String> {
    let mut providers = Vec::new();
    for id in enabled_providers(&env.routing)? {
        providers.push(match COLLECTORS.iter().find(|(n, _)| *n == id) {
            Some((_, f)) => f(env),
            None => Provider::new(&id, "none"),
        });
    }
    let doc = json!({
        "updated_at": unix(env.now),
        "providers": providers.iter().map(Provider::json).collect::<Vec<_>>(),
    });
    write_atomic(&env.cache.join("quota.json"), &doc)?;
    Ok(doc)
}

/// Ids with `enabled: true`, in file order.
fn enabled_providers(routing: &Path) -> Result<Vec<String>, String> {
    let raw = fs::read_to_string(routing).map_err(|e| format!("{}: {e}", routing.display()))?;
    let doc: Value =
        serde_json::from_str(&raw).map_err(|e| format!("{}: {e}", routing.display()))?;
    let providers = doc
        .get("providers")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{}: no providers object", routing.display()))?;
    Ok(providers
        .iter()
        .filter(|(_, v)| v.get("enabled").and_then(Value::as_bool) == Some(true))
        .map(|(k, _)| k.clone())
        .collect())
}

fn unix(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Temp file in the same directory, then rename: readers never see a partial file.
fn write_atomic(path: &Path, doc: &Value) -> Result<(), String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = dir.join(format!(
        ".quota.json.{}.{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let body = serde_json::to_string(doc).map_err(|e| e.to_string())?;
    let written = fs::write(&tmp, body).and_then(|()| fs::rename(&tmp, path));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

fn window_name(minutes: i64) -> String {
    match minutes {
        300 => "5h".to_string(),
        10080 => "week".to_string(),
        n => format!("{n}m"),
    }
}

/// The statusline's claude-quota.json; a null percentage means no value seen.
fn claude(env: &Env) -> Provider {
    let mut p = Provider::new("claude", "missing");
    let Some(doc) = fs::read_to_string(env.cache.join("claude-quota.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .filter(Value::is_object)
    else {
        return p;
    };
    p.source = "ok";
    p.updated_at = doc.get("updated_at").and_then(Value::as_i64);
    for (key, minutes) in [("five_hour", 300), ("seven_day", 10080)] {
        let Some(w) = doc.get(key) else { continue };
        let Some(used) = w.get("used_percentage").and_then(Value::as_f64) else {
            continue;
        };
        p.windows.push(Window {
            name: window_name(minutes),
            used_pct: used,
            resets_at: w.get("resets_at").and_then(Value::as_i64),
            window_minutes: Some(minutes),
        });
    }
    p.limit_reached = p.windows.iter().any(|w| w.used_pct >= 100.0);
    p
}

/// The newest `codex` rate_limits event across recent Codex rollouts.
fn codex(env: &Env) -> Provider {
    let mut best: Option<(i64, Value)> = None;
    for file in rollouts(env) {
        if let Some((ts, limits)) = newest_limits(&file)
            && best.as_ref().is_none_or(|(t, _)| ts > *t)
        {
            best = Some((ts, limits));
        }
    }
    let Some((ts, limits)) = best else {
        return Provider::new("codex", "missing");
    };
    let mut p = Provider::new("codex", "ok");
    p.updated_at = Some(ts);
    for key in ["primary", "secondary"] {
        let w = &limits[key];
        let Some(used) = w.get("used_percent").and_then(Value::as_f64) else {
            continue;
        };
        let minutes = w.get("window_minutes").and_then(Value::as_i64);
        p.windows.push(Window {
            name: minutes.map_or_else(|| key.to_string(), window_name),
            used_pct: used,
            resets_at: w.get("resets_at").and_then(Value::as_i64),
            window_minutes: minutes,
        });
    }
    p.limit_reached = !limits["rate_limit_reached_type"].is_null()
        || p.windows.iter().any(|w| w.used_pct >= 100.0);
    p
}

/// Rollout files modified within MAX_AGE, from the last DATE_DIRS day directories.
fn rollouts(env: &Env) -> Vec<PathBuf> {
    let today = DateTime::<Local>::from(env.now).date_naive();
    let mut out = Vec::new();
    for back in 0..DATE_DIRS {
        let Some(day) = today.checked_sub_days(chrono::Days::new(back.unsigned_abs())) else {
            continue;
        };
        let dir = env.codex_sessions.join(day.format("%Y/%m/%d").to_string());
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let fresh = e
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| env.now.duration_since(t).is_ok_and(|age| age <= MAX_AGE));
            if name.starts_with("rollout-") && name.ends_with(".jsonl") && fresh {
                out.push(e.path());
            }
        }
    }
    out
}

/// Newest (timestamp, rate_limits) with limit_id "codex" in the file's last 256 KB.
fn newest_limits(path: &Path) -> Option<(i64, Value)> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.take(TAIL_BYTES).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines();
    if start > 0 {
        lines.next(); // starts mid-line
    }
    let mut best: Option<(i64, Value)> = None;
    for line in lines.filter(|l| l.contains("\"rate_limits\"")) {
        // A truncated or foreign line is skipped.
        let Ok(mut v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ts) = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.timestamp())
        else {
            continue;
        };
        let Some(payload) = v.get_mut("payload") else {
            continue;
        };
        if payload.get("type").and_then(Value::as_str) != Some("token_count") {
            continue;
        }
        let limits = payload["rate_limits"].take();
        let has_window = limits["primary"].is_object() || limits["secondary"].is_object();
        if limits["limit_id"] == "codex"
            && has_window
            && best.as_ref().is_none_or(|(t, _)| ts >= *t)
        {
            best = Some((ts, limits));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn a_window_past_its_reset_is_not_a_limit() {
        let provider = |used_pct, resets_at| {
            let mut p = Provider::new("codex", "ok");
            p.limit_reached = true;
            p.windows.push(Window {
                name: "5h".into(),
                used_pct,
                resets_at,
                window_minutes: None,
            });
            p
        };
        assert!(still_limited(&provider(100.0, Some(101)), 100));
        assert!(!still_limited(&provider(100.0, Some(100)), 100));
        assert!(still_limited(&provider(100.0, None), 100));
        // Reached by type, with no full window to date it.
        assert!(still_limited(&provider(50.0, Some(1)), 100));
    }

    fn tmp(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "zen-quota-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn now() -> SystemTime {
        Local
            .with_ymd_and_hms(2026, 12, 21, 15, 0, 0)
            .unwrap()
            .into()
    }

    fn env(root: &Path) -> Env {
        Env {
            cache: root.join("cache"),
            codex_sessions: root.join("sessions"),
            routing: root.join("routing.json"),
            now: SystemTime::now(),
        }
        .with_now(now())
    }

    impl Env {
        fn with_now(mut self, t: SystemTime) -> Self {
            self.now = t;
            self
        }
    }

    fn event(ts: &str, limit_id: &str, primary: Option<(f64, i64)>, reached: &str) -> String {
        let p = primary.map_or("null".to_string(), |(u, r)| {
            format!(r#"{{"used_percent":{u},"window_minutes":300,"resets_at":{r}}}"#)
        });
        format!(
            r#"{{"timestamp":"{ts}","payload":{{"type":"token_count","rate_limits":{{"limit_id":"{limit_id}","primary":{p},"secondary":{{"used_percent":4.0,"window_minutes":10080,"resets_at":2000}},"rate_limit_reached_type":{reached}}}}}}}"#
        )
    }

    fn rollout(e: &Env, name: &str, lines: &[String]) -> PathBuf {
        let day = DateTime::<Local>::from(e.now)
            .format("%Y/%m/%d")
            .to_string();
        let dir = e.codex_sessions.join(day);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        // The fixture's mtime must read as recent against the pinned clock.
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(e.now)
            .unwrap();
        path
    }

    #[test]
    fn newest_timestamp_wins_across_files() {
        let e = env(&tmp("newest"));
        rollout(
            &e,
            "rollout-a.jsonl",
            &[event(
                "2026-12-21T10:00:00Z",
                "codex",
                Some((10.0, 1000)),
                "null",
            )],
        );
        rollout(
            &e,
            "rollout-b.jsonl",
            &[event(
                "2026-12-21T12:00:00Z",
                "codex",
                Some((42.0, 1100)),
                "null",
            )],
        );
        rollout(
            &e,
            "rollout-c.jsonl",
            &[event(
                "2026-12-21T11:00:00Z",
                "codex",
                Some((30.0, 1200)),
                "null",
            )],
        );
        let p = codex(&e);
        assert_eq!(p.source, "ok");
        assert_eq!(p.windows[0].used_pct, 42.0);
        assert_eq!(p.windows[0].resets_at, Some(1100));
        assert_eq!(p.updated_at, Some(1_797_854_400));
    }

    #[test]
    fn skips_files_without_limits_and_other_limit_ids_and_truncated_lines() {
        let e = env(&tmp("skip"));
        rollout(
            &e,
            "rollout-a.jsonl",
            &[
                r#"{"timestamp":"2026-12-21T12:00:00Z","payload":{"type":"agent_message"}}"#
                    .to_string(),
            ],
        );
        rollout(
            &e,
            "rollout-b.jsonl",
            &[event(
                "2026-12-21T13:00:00Z",
                "premium",
                Some((99.0, 5)),
                "null",
            )],
        );
        rollout(
            &e,
            "rollout-d.jsonl",
            &[
                event("2026-12-21T10:00:00Z", "codex", Some((3.0, 800)), "null"),
                r#"{"timestamp":"2026-12-21T08:30:00Z","note":"rate_limits"}"#.to_string(),
            ],
        );
        let mut good = event("2026-12-21T09:00:00Z", "codex", Some((7.0, 900)), "null");
        let cut = event("2026-12-21T14:00:00Z", "codex", Some((88.0, 5)), "null");
        good.push('\n');
        good.push_str(&cut[..cut.len() / 2]);
        rollout(&e, "rollout-c.jsonl", &[good]);
        let p = codex(&e);
        assert_eq!(p.windows[0].used_pct, 3.0);
    }

    #[test]
    fn reached_type_sets_limit_reached() {
        let e = env(&tmp("reached"));
        rollout(
            &e,
            "rollout-a.jsonl",
            &[event(
                "2026-12-21T12:00:00Z",
                "codex",
                Some((60.0, 1100)),
                r#""primary""#,
            )],
        );
        assert!(codex(&e).limit_reached);
        let e = env(&tmp("notreached"));
        rollout(
            &e,
            "rollout-a.jsonl",
            &[event(
                "2026-12-21T12:00:00Z",
                "codex",
                Some((60.0, 1100)),
                "null",
            )],
        );
        assert!(!codex(&e).limit_reached);
    }

    #[test]
    fn missing_codex_dir_is_source_missing() {
        let e = env(&tmp("nocodex"));
        let p = codex(&e);
        assert_eq!(p.source, "missing");
        assert!(p.windows.is_empty());
    }

    #[test]
    fn old_rollouts_are_ignored() {
        let e = env(&tmp("old"));
        let path = rollout(
            &e,
            "rollout-a.jsonl",
            &[event(
                "2026-12-21T12:00:00Z",
                "codex",
                Some((60.0, 1)),
                "null",
            )],
        );
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(e.now - Duration::from_secs(3 * 86_400))
            .unwrap();
        assert_eq!(codex(&e).source, "missing");
    }

    #[test]
    fn only_the_last_256kb_is_read() {
        let e = env(&tmp("tail"));
        let old = event("2026-12-21T12:00:00Z", "codex", Some((11.0, 1)), "null");
        let pad = "x".repeat(1000);
        let mut lines = vec![old];
        lines.extend((0..400).map(|_| pad.clone()));
        rollout(&e, "rollout-a.jsonl", &lines);
        assert_eq!(codex(&e).source, "missing");
    }

    #[test]
    fn window_minutes_name_the_window() {
        assert_eq!(window_name(300), "5h");
        assert_eq!(window_name(10080), "week");
        assert_eq!(window_name(60), "60m");
        let e = env(&tmp("names"));
        let line = r#"{"timestamp":"2026-12-21T12:00:00Z","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":5.0,"window_minutes":60,"resets_at":1},"secondary":null,"rate_limit_reached_type":null}}}"#;
        rollout(&e, "rollout-a.jsonl", &[line.to_string()]);
        assert_eq!(codex(&e).windows[0].name, "60m");
    }

    fn claude_with(body: Option<&str>) -> Provider {
        let e = env(&tmp("claude"));
        fs::create_dir_all(&e.cache).unwrap();
        if let Some(b) = body {
            fs::write(e.cache.join("claude-quota.json"), b).unwrap();
        }
        claude(&e)
    }

    #[test]
    fn claude_reads_the_statusline_file() {
        let p = claude_with(Some(
            r#"{"five_hour":{"used_percentage":33,"resets_at":100},"seven_day":{"used_percentage":4,"resets_at":200},"updated_at":50}"#,
        ));
        assert_eq!(p.source, "ok");
        assert_eq!(p.updated_at, Some(50));
        assert_eq!(p.windows.len(), 2);
        assert_eq!(p.windows[1].name, "week");
        assert!(!p.limit_reached);
    }

    #[test]
    fn claude_missing_malformed_and_null() {
        assert_eq!(claude_with(None).source, "missing");
        assert_eq!(claude_with(Some("{not json")).source, "missing");
        let p = claude_with(Some(
            r#"{"five_hour":{"used_percentage":null,"resets_at":null},"seven_day":{"used_percentage":100,"resets_at":9},"updated_at":3}"#,
        ));
        assert_eq!(p.source, "ok");
        assert_eq!(p.windows.len(), 1);
        assert!(p.limit_reached);
        assert_eq!(p.updated_at, Some(3));
    }

    #[test]
    fn providers_come_from_routing_json() {
        let root = tmp("routing");
        let e = env(&root);
        fs::write(
            &e.routing,
            r#"{"providers":{"claude":{"enabled":true},"pi":{"enabled":false},"codex":{"enabled":true},"zed":{"enabled":true}}}"#,
        )
        .unwrap();
        fs::create_dir_all(&e.cache).unwrap();
        let doc = collect(&e).unwrap();
        let ids: Vec<&str> = doc["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["claude", "codex", "zed"]);
        assert_eq!(doc["providers"][2]["source"], "none");
        let written: Value =
            serde_json::from_str(&fs::read_to_string(e.cache.join("quota.json")).unwrap()).unwrap();
        assert_eq!(written, doc);
    }

    #[test]
    fn unreadable_routing_json_writes_nothing() {
        let e = env(&tmp("noroute"));
        assert!(collect(&e).is_err());
        assert!(!e.cache.join("quota.json").exists());
    }

    #[test]
    fn concurrent_collectors_leave_valid_json() {
        let root = tmp("race");
        let target = root.join("quota.json");
        let readers: Vec<_> = (0..4)
            .map(|i| {
                let t = target.clone();
                std::thread::spawn(move || {
                    let doc = json!({"updated_at": i, "pad": "x".repeat(200_000)});
                    for _ in 0..50 {
                        write_atomic(&t, &doc).unwrap();
                    }
                })
            })
            .collect();
        for _ in 0..200 {
            if let Ok(raw) = fs::read_to_string(&target) {
                serde_json::from_str::<Value>(&raw).expect("partial file seen");
            }
        }
        for r in readers {
            r.join().unwrap();
        }
        let leftovers = fs::read_dir(&root).unwrap().count();
        assert_eq!(leftovers, 1);
    }
}
