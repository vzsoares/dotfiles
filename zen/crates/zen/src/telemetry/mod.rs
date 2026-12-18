//! zen-telemetry: logs every agent-manager agent's tool calls into
//! zen-flow.db and reports the biggest time sinks. Port of scripts/telemetry
//! (Go). Exit codes: 0 ok, 1 error, 2 usage, 3 zen-flow.db lacks the
//! telemetry tables (this port runs no DDL), 10 `report --due` and this ISO
//! week is done.

mod call;
mod exe;
mod flags;
mod gofmt;
mod hook;
mod import;
mod redact;
mod report;
mod sessions;
mod sinks;
mod usage;

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;

use chrono::{DateTime, FixedOffset};
use rusqlite::Connection;

use flags::{FlagSet, Val};

pub type Now = DateTime<FixedOffset>;

/// An error with its exit code.
pub struct Fail(pub i32, pub String);

impl From<String> for Fail {
    fn from(s: String) -> Self {
        Fail(1, s)
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Fail(1, e.to_string())
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Fail(1, e.to_string())
    }
}

const USAGE: &str = "usage: zen-telemetry <hook | import | fill | report | filed | mark-done | sink-task | entry> [flags]
  hook                                   record one hook payload from stdin; always exits 0
  fill                                   write session meta (role, name, group, repo) for every
                                         session with calls and none; needs agent-manager
  import [--days 31] [--dry-run]         one-time import from ~/.claude/projects transcripts
  report [--days 7] [--slow 30s] [--json] [--due]
                                         time-sink report; --due exits 10 if this week is done
  report --by-model [--days 7] [--json]  tokens by role, agent and model, this window and the last
  filed <week> <sink-key> <task-id>      record a task filed for a sink
  mark-done <week>                       close the week's review
  sink-task [<task-id> [--fold <id>]...] print or set the rolling sink task; --fold
                                         opens entries for the sinks filed as <id>
  entry add|close <sink-key>             mark a sink's checklist item open or ticked
";

/// Now, or `$ZEN_TELEMETRY_NOW` (RFC 3339) for tests.
fn clock() -> Now {
    std::env::var("ZEN_TELEMETRY_NOW")
        .ok()
        .and_then(|v| DateTime::parse_from_rfc3339(&v).ok())
        .unwrap_or_else(|| chrono::Local::now().fixed_offset())
}

pub fn run(args: Vec<OsString>) -> i32 {
    let args: Vec<String> = args
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let mut out = std::io::stdout().lock();
    let code = main(&args, &mut out, clock());
    let _ = out.flush();
    code
}

fn home() -> PathBuf {
    zen_core::paths::home()
}

fn usage_err() -> i32 {
    eprint!("{USAGE}");
    2
}

fn is_week(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 8
        && b[..4].iter().all(u8::is_ascii_digit)
        && &b[4..6] == b"-W"
        && b[6..].iter().all(u8::is_ascii_digit)
}

fn main(args: &[String], out: &mut impl Write, now: Now) -> i32 {
    let Some(cmd) = args.first() else {
        return usage_err();
    };
    let rest = &args[1..];
    let result = match cmd.as_str() {
        "hook" => {
            let mut raw = Vec::new();
            if std::io::stdin().read_to_end(&mut raw).is_ok() {
                hook::run(&raw, &home(), now);
            }
            return 0;
        }
        "import" => {
            let mut fs = FlagSet::new("import");
            fs.add(
                "days",
                Val::Int(31),
                "import transcripts modified in the last N days",
            );
            fs.add(
                "dry-run",
                Val::Bool(false),
                "parse and count, write nothing",
            );
            let Some(f) = fs.parse(rest).filter(|f| f.args.is_empty()) else {
                return 2;
            };
            let days = f.int("days");
            if days < 1 {
                return 2;
            }
            import::run(&home(), days, f.bool("dry-run"), out, now)
        }
        "fill" => {
            if !rest.is_empty() {
                return usage_err();
            }
            report::run_fill(&home(), out, now)
        }
        "report" => {
            let mut fs = FlagSet::new("report");
            fs.add("days", Val::Int(7), "window in days before now");
            fs.add("slow", Val::Duration(30_000), "slow-call threshold");
            fs.add("json", Val::Bool(false), "print JSON");
            fs.add(
                "due",
                Val::Bool(false),
                "exit 10, printing nothing, if this ISO week is marked done",
            );
            fs.add(
                "by-model",
                Val::Bool(false),
                "tokens by role, agent type and model instead of the time-sink report",
            );
            let Some(f) = fs.parse(rest).filter(|f| f.args.is_empty()) else {
                return 2;
            };
            let days = f.int("days");
            if days < 1 {
                return 2;
            }
            if f.bool("by-model") {
                usage::run_by_model(&home(), days, f.bool("json"), out, now)
            } else {
                let o = report::Opts {
                    days,
                    slow_ms: f.duration_ms("slow"),
                    json: f.bool("json"),
                    due: f.bool("due"),
                };
                match report::run(&home(), &o, out, now) {
                    Ok(code) => return code,
                    Err(e) => Err(e),
                }
            }
        }
        "filed" => {
            if rest.len() != 3 || !is_week(&rest[0]) || rest[1].is_empty() || rest[2].is_empty() {
                return usage_err();
            }
            sinks::run_filed(&home(), &rest[0], &rest[1], &rest[2], now)
        }
        "mark-done" => {
            if rest.len() != 1 || !is_week(&rest[0]) {
                return usage_err();
            }
            sinks::run_mark_done(&home(), &rest[0], now)
        }
        "sink-task" => match rest.first() {
            Some(task) if !task.starts_with('-') => {
                let mut fs = FlagSet::new("sink-task");
                fs.add(
                    "fold",
                    Val::Multi(Vec::new()),
                    "fold the sinks filed as this task id (repeatable)",
                );
                let Some(f) = fs.parse(&rest[1..]).filter(|f| f.args.is_empty()) else {
                    return 2;
                };
                let fold: Vec<String> = f
                    .multi("fold")
                    .iter()
                    .map(|v| v.strip_prefix('#').unwrap_or(v).to_owned())
                    .collect();
                let task = task.strip_prefix('#').unwrap_or(task);
                sinks::run_sink_task(&home(), task, &fold, out, now)
            }
            Some(_) => return usage_err(),
            None => sinks::run_sink_task(&home(), "", &[], out, now),
        },
        "entry" => {
            if rest.len() != 2 || !matches!(rest[0].as_str(), "add" | "close") || rest[1].is_empty()
            {
                return usage_err();
            }
            sinks::run_entry(&home(), &rest[0], &rest[1], out, now)
        }
        "-h" | "--help" | "help" => {
            let _ = out.write_all(USAGE.as_bytes());
            return 0;
        }
        _ => return usage_err(),
    };
    match result {
        Ok(()) => 0,
        Err(Fail(code, msg)) => {
            eprintln!("zen-telemetry: {msg}");
            code
        }
    }
}

/// zen-flow.db opened for a CLI command (5 s busy timeout), exit 3 when it
/// lacks a telemetry table or column.
fn open_cli(home: &std::path::Path) -> Result<Connection, Fail> {
    let path = zen_flowdb::path(home)?;
    let dir_ok = path.parent().is_some_and(std::path::Path::is_dir);
    if dir_ok && !path.exists() {
        return Err(Fail(
            3,
            format!(
                "{} missing: zen-inbox or the Go zen-telemetry creates it",
                path.display()
            ),
        ));
    }
    let conn = zen_flowdb::open(&path, 5000)?;
    let gone = zen_flowdb::missing(&conn, zen_flowdb::TELEMETRY_TABLES)?;
    if !gone.is_empty() {
        return Err(Fail(
            3,
            format!(
                "{} lacks {}: the Go zen-telemetry creates the telemetry tables",
                path.display(),
                gone.join(", ")
            ),
        ));
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Golden {
        #[serde(rename = "in")]
        input: String,
        main: String,
        all: Vec<String>,
        segs: Vec<Vec<String>>,
        redact: String,
        trunc: String,
    }

    /// testdata/corpus.golden.json is the Go tool's output for corpus.json.
    #[test]
    fn shell_parsing_and_redaction_match_go() {
        let golden: Vec<Golden> =
            serde_json::from_str(include_str!("testdata/corpus.golden.json")).unwrap_or_default();
        assert!(golden.len() > 100);
        let mut bad = Vec::new();
        for g in &golden {
            let (main, all) = super::exe::command_exes(&g.input);
            let segs: Vec<Vec<String>> = super::exe::parse_command(&g.input)
                .into_iter()
                .map(|s| std::iter::once(s.exe).chain(s.args).collect())
                .collect();
            let got = (
                main,
                all,
                segs,
                super::redact::redact(&g.input),
                super::redact::truncate(&g.input, 7),
            );
            let want = (
                g.main.clone(),
                g.all.clone(),
                g.segs.clone(),
                g.redact.clone(),
                g.trunc.as_str(),
            );
            if got != want {
                bad.push(format!("{:?}\n  got  {got:?}\n  want {want:?}", g.input));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
