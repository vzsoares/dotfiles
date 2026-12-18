//! One tool_calls row and the fields derived from a tool's input (port of
//! call.go).

use std::sync::OnceLock;

use regex::Regex;
use rusqlite::{Connection, Statement, ToSql};
use serde_json::Value;
use serde_json::value::RawValue;

use super::Now;
use super::exe::command_exes;
use super::gofmt;
use super::redact::{redact, truncate};

const INPUT_MAX: usize = 500;
const ERROR_MAX: usize = 300;

#[derive(Debug, Default, Clone)]
pub struct Call {
    pub session_id: String,
    pub tool_use_id: String,
    pub am_session: String,
    pub agent_id: String,
    pub agent_type: String,
    pub prompt_id: String,
    pub host: String,
    pub cwd: String,
    pub effort: String,
    pub permission_mode: String,
    pub ts: String,
    pub duration_ms: Option<i64>,
    pub tool: String,
    pub mcp_server: String,
    pub exe: String,
    pub exes: Vec<String>,
    pub input: String,
    pub ok: bool,
    pub exit_code: Option<i64>,
    pub error: String,
    pub interrupted: bool,
    pub timed_out: bool,
    pub background: bool,
    pub out_bytes: i64,
    pub in_bytes: i64,
    pub source: &'static str,
}

/// The short hostname (up to its first dot), read once per process.
pub fn short_host() -> String {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| {
        let name = rustix::system::uname();
        let full = name.nodename().to_string_lossy();
        full.split('.').next().unwrap_or_default().to_owned()
    })
    .clone()
}

pub fn stamp(now: &Now) -> String {
    gofmt::ts(now)
}

/// A byte count as i64 (lengths never reach i64::MAX).
pub fn len_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// Go's `json.Unmarshal(raw, &s)` into a string: "" unless a JSON string.
fn str_field(obj: Option<&serde_json::Map<String, Value>>, key: &str) -> String {
    obj.and_then(|o| o.get(key))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn join_non_empty(sep: &str, parts: &[String]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(sep)
}

fn exit_code_re() -> Option<&'static Regex> {
    static R: OnceLock<Option<Regex>> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"Exit code (-?[0-9]+)").ok())
        .as_ref()
}

/// The host of a URL as Go's `url.Parse(...).Hostname()` gives it; "" when
/// it has no authority.
fn url_host(raw: &str) -> String {
    let Some((scheme, rest)) = raw.split_once("://") else {
        return String::new();
    };
    let scheme_ok = scheme
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !scheme_ok {
        return String::new();
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if let Some(v6) = host.strip_prefix('[') {
        return v6.split(']').next().unwrap_or_default().to_owned();
    }
    match host.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h.to_owned(),
        _ => host.to_owned(),
    }
}

impl Call {
    /// Fills the fields derived from the tool name, its raw input and the
    /// failure text (empty for a success).
    pub fn describe(&mut self, input: Option<&RawValue>, failed: bool, err_text: &str) {
        let raw = input.map_or("", RawValue::get);
        self.in_bytes = len_i64(raw.len());
        self.ok = !failed;
        if let Some(rest) = self.tool.strip_prefix("mcp__") {
            let parts: Vec<&str> = rest.splitn(2, "__").collect();
            if parts.len() == 2 {
                self.mcp_server = parts[0].to_owned();
            }
        }
        let parsed: Option<serde_json::Map<String, Value>> = serde_json::from_str(raw).ok();
        let obj = parsed.as_ref();
        let s = |k: &str| str_field(obj, k);
        self.background = obj
            .and_then(|o| o.get("run_in_background"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let clip = |v: &str| truncate(&redact(v), INPUT_MAX).to_owned();
        match self.tool.as_str() {
            "Bash" => {
                let cmd = s("command");
                let (exe, exes) = command_exes(&cmd);
                self.exe = redact(&exe);
                self.exes = exes.iter().map(|e| redact(e)).collect();
                self.input = clip(&cmd);
                if failed {
                    self.exit_code = exit_code_re()
                        .and_then(|re| re.captures(err_text))
                        .and_then(|m| m.get(1))
                        .and_then(|m| m.as_str().parse::<i64>().ok());
                    self.timed_out = err_text.to_lowercase().contains("timed out");
                } else {
                    self.exit_code = Some(0);
                }
            }
            "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                let mut p = s("file_path");
                if p.is_empty() {
                    p = s("notebook_path");
                }
                self.input = clip(&p);
            }
            "Grep" | "Glob" => self.input = clip(&join_non_empty(" ", &[s("pattern"), s("path")])),
            "WebFetch" => self.input = url_host(&s("url")),
            "WebSearch" => self.input = clip(&s("query")),
            "Agent" | "Task" => {
                self.input = clip(&join_non_empty(
                    ": ",
                    &[s("subagent_type"), s("description")],
                ));
            }
            "Skill" => self.input = clip(&s("skill")),
            _ => {
                // MCP and unknown tools: key names only, values may carry private content.
                let mut keys: Vec<&String> = obj.map(|o| o.keys().collect()).unwrap_or_default();
                keys.sort();
                let joined = keys
                    .iter()
                    .map(|k| k.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                self.input = clip(&joined);
            }
        }
        if failed {
            self.error = truncate(&redact(err_text), ERROR_MAX).to_owned();
        }
    }

    fn params<'a>(&'a self, exes: &'a dyn ToSql) -> [&'a dyn ToSql; 26] {
        [
            &self.session_id,
            &self.tool_use_id,
            &self.am_session,
            &self.agent_id,
            &self.agent_type,
            &self.prompt_id,
            &self.host,
            &self.cwd,
            &self.effort,
            &self.permission_mode,
            &self.ts,
            &self.duration_ms,
            &self.tool,
            &self.mcp_server,
            &self.exe,
            exes,
            &self.input,
            &self.ok,
            &self.exit_code,
            &self.error,
            &self.interrupted,
            &self.timed_out,
            &self.background,
            &self.out_bytes,
            &self.in_bytes,
            &self.source,
        ]
    }
}

macro_rules! insert_sql {
    () => {
        "INSERT INTO tool_calls (session_id, tool_use_id, am_session, agent_id, agent_type, prompt_id, host, cwd,
	effort, permission_mode, ts, duration_ms, tool, mcp_server, exe, exes, input, ok, exit_code,
	error, interrupted, timed_out, background, out_bytes, in_bytes, source)
	VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    };
}

/// A hook row replaces an import row for the same call.
const HOOK_INSERT: &str = concat!(
    insert_sql!(),
    " ON CONFLICT (session_id, tool_use_id) DO UPDATE SET
	am_session = excluded.am_session, agent_id = excluded.agent_id, agent_type = excluded.agent_type,
	prompt_id = excluded.prompt_id, host = excluded.host, cwd = excluded.cwd, effort = excluded.effort,
	permission_mode = excluded.permission_mode, ts = excluded.ts, duration_ms = excluded.duration_ms,
	tool = excluded.tool, mcp_server = excluded.mcp_server, exe = excluded.exe, exes = excluded.exes,
	input = excluded.input, ok = excluded.ok, exit_code = excluded.exit_code, error = excluded.error,
	interrupted = excluded.interrupted, timed_out = excluded.timed_out, background = excluded.background,
	out_bytes = excluded.out_bytes, in_bytes = excluded.in_bytes, source = excluded.source"
);

/// An import never overwrites a row.
pub const IMPORT_INSERT: &str = concat!(
    insert_sql!(),
    " ON CONFLICT (session_id, tool_use_id) DO NOTHING"
);

/// Runs a prepared insert for `c`; the rows it changed.
pub fn exec(stmt: &mut Statement<'_>, c: &Call) -> rusqlite::Result<usize> {
    let exes = c.exes.join(" ");
    stmt.execute(&c.params(&exes)[..])
}

pub fn insert_hook(conn: &Connection, c: &Call) -> rusqlite::Result<usize> {
    let exes = c.exes.join(" ");
    conn.execute(HOOK_INSERT, &c.params(&exes)[..])
}

/// `effortString`: "high" or {"level": "high"}.
pub fn effort_string(raw: Option<&RawValue>) -> String {
    let Some(raw) = raw else {
        return String::new();
    };
    match serde_json::from_str::<Value>(raw.get()) {
        Ok(Value::String(s)) => s,
        Ok(Value::Object(o)) => o
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(s: &str) -> Box<RawValue> {
        RawValue::from_string(s.to_owned())
            .unwrap_or_else(|_| RawValue::from_string("null".into()).unwrap_or_default())
    }

    #[test]
    fn describe_bash_failure() {
        let mut c = Call {
            tool: "Bash".into(),
            ..Call::default()
        };
        let input = raw(r#"{"command":"cd x && TOKEN=abc git push","run_in_background":true}"#);
        c.describe(Some(&input), true, "Exit code 128\nCommand Timed Out");
        assert_eq!(c.exe, "git");
        assert_eq!(c.exes, ["git"]);
        assert_eq!(c.input, "cd x && TOKEN=[REDACTED] git push");
        assert_eq!(c.exit_code, Some(128));
        assert!(c.timed_out && c.background && !c.ok);
        assert_eq!(c.in_bytes, len_i64(input.get().len()));
    }

    #[test]
    fn describe_other_tools() {
        let mut c = Call {
            tool: "mcp__claude_ai_Notion__notion-fetch".into(),
            ..Call::default()
        };
        c.describe(Some(&raw(r#"{"z":1,"id":"secret"}"#)), false, "");
        assert_eq!(
            (c.mcp_server.as_str(), c.input.as_str()),
            ("claude_ai_Notion", "id,z")
        );
        let mut w = Call {
            tool: "WebFetch".into(),
            ..Call::default()
        };
        w.describe(
            Some(&raw(r#"{"url":"https://u:p@Example.com:8080/a?b"}"#)),
            false,
            "",
        );
        assert_eq!(w.input, "Example.com");
        assert_eq!(url_host("not a url"), "");
        assert_eq!(url_host("http://[::1]:80/x"), "::1");
    }

    #[test]
    fn effort_forms() {
        assert_eq!(effort_string(Some(&raw(r#""high""#))), "high");
        assert_eq!(effort_string(Some(&raw(r#"{"level":"low"}"#))), "low");
        assert_eq!(effort_string(Some(&raw("3"))), "");
        assert_eq!(effort_string(None), "");
    }
}
