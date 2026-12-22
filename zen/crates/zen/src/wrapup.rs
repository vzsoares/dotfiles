//! zen-wrapup: end-of-session wrap-up for Claude Code (port of
//! scripts/wrapup.sh). Digests a session transcript and runs the `wrapup`
//! skill headless on it.

use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Deserializer, Value};
use zen_core::out::print;
use zen_core::paths::{self, which};
use zen_core::{config, jq};

const USAGE: &str = "usage: zen-wrapup hook
       zen-wrapup run <transcript.jsonl> [cwd]
       zen-wrapup digest <transcript.jsonl>

  hook     read the SessionEnd JSON on stdin, then wrap up in the background
  run      wrap up one transcript in the foreground (cwd defaults to $PWD)
  digest   print the condensed transcript the skill reads

  model: $ZEN_WRAPUP_MODEL, else zen.json wrapup.model, else sonnet
  skips sessions under $ZEN_WRAPUP_MIN_TURNS / wrapup.minUserTurns (3) turns,
  and a /clear typed by zen-rotate (reason clear plus its clearing-<id> marker)
";
/// jq's exit codes: a file it cannot open, and a parse or runtime error.
const JQ_NO_FILE: i32 = 2;
const JQ_ERROR: i32 = 5;

static REMINDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<system-reminder>.*?</system-reminder>").expect("a valid built-in pattern")
});

fn state_dir() -> std::path::PathBuf {
    paths::home().join(".cache/zen-wrapup")
}

/// `$ENV` when set and non-empty, else zen.json's `wrapup.<key>`, else `default`.
fn setting(var: &str, key: &str, default: &str) -> String {
    env::var(var)
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| {
            let lines = config::get_lines(&config::load().ok()?, &format!("wrapup.{key}")).ok()?;
            Some(lines.join("\n")).filter(|v| !v.is_empty())
        })
        .unwrap_or_else(|| default.to_string())
}

/// jq's `//`: neither null nor false.
fn alt(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| !matches!(v, Value::Null | Value::Bool(false)))
}

/// jq's `tostring`.
fn tostr(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{} …", s.chars().take(n).collect::<String>())
    } else {
        s.to_string()
    }
}

fn runtime(what: &str) -> Result<(), String> {
    Err(what.to_string())
}

/// The members `.[]` yields.
fn each(v: &Value) -> Result<Vec<&Value>, String> {
    match v {
        Value::Array(a) => Ok(a.iter().collect()),
        Value::Object(o) => Ok(o.values().collect()),
        other => Err(format!("Cannot iterate over {}", jq::type_name(other))),
    }
}

/// An element's field as jq's `.key` reads it: null for null, an error for non-objects.
fn field<'a>(v: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    match v {
        Value::Object(o) => Ok(o.get(key)),
        Value::Null => Ok(None),
        other => Err(format!(
            "Cannot index {} with \"{key}\"",
            jq::type_name(other)
        )),
    }
}

/// `.message.content` of a transcript line.
fn content_of(entry: &Value) -> Result<Option<&Value>, String> {
    match field(entry, "message")? {
        Some(m) => field(m, "content"),
        None => Ok(None),
    }
}

fn digest_entry(entry: &Value, out: &mut String) -> Result<(), String> {
    let kind = match field(entry, "type")? {
        Some(Value::String(k)) if k == "user" || k == "assistant" => k.as_str(),
        _ => return Ok(()),
    };
    if field(entry, "isMeta")? == Some(&Value::Bool(true)) {
        return Ok(());
    }
    let role = kind.to_ascii_uppercase();
    let content = content_of(entry)?;
    let wrapped;
    let items: Vec<&Value> = match content {
        Some(Value::String(s)) => {
            wrapped = serde_json::json!({"type": "text", "text": s});
            vec![&wrapped]
        }
        Some(v) => each(v)?,
        None => return runtime("Cannot iterate over null"),
    };
    for item in items {
        match field(item, "type")?.and_then(Value::as_str) {
            Some("text") => {
                let Some(Value::String(text)) = field(item, "text")? else {
                    return runtime("text cannot be matched, as it is not a string");
                };
                let text = REMINDER.replace_all(text, "");
                let text = text.trim();
                if !text.is_empty() {
                    out.push_str(&format!("\n{role}: {}\n", clip(text, 2000)));
                }
            }
            Some("tool_use") => {
                let name = field(item, "name")?.map_or_else(|| "null".into(), tostr);
                let input = field(item, "input")?;
                let mut detail = String::new();
                if let Some(input) = input {
                    for key in ["description", "command", "file_path", "skill", "query"] {
                        if let Some(v) = alt(field(input, key)?) {
                            detail = tostr(v);
                            break;
                        }
                    }
                }
                out.push_str(&format!(
                    "  [tool] {name}: {}\n",
                    clip(&detail.replace('\n', " "), 160)
                ));
            }
            Some("tool_result") if field(item, "is_error")? == Some(&Value::Bool(true)) => {
                let text = match field(item, "content")? {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Array(parts)) => {
                        let mut texts = Vec::new();
                        for part in parts {
                            let text = match part {
                                Value::Object(o) => alt(o.get("text")),
                                _ => None,
                            };
                            texts.push(match text {
                                None => String::new(),
                                Some(Value::String(s)) => s.clone(),
                                Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
                                Some(_) => return runtime("Cannot join an array or object"),
                            });
                        }
                        texts.join(" ")
                    }
                    _ => return runtime("Cannot iterate over the tool result"),
                };
                out.push_str(&format!(
                    "  [tool error] {}\n",
                    clip(&text.replace('\n', " "), 300)
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Every JSON value of `text` as jq reads its input: the values before a
/// parse error, then the error.
fn values(text: &str) -> (Vec<Value>, Option<String>) {
    let mut out = Vec::new();
    for v in Deserializer::from_str(text).into_iter::<Value>() {
        match v {
            Ok(v) => out.push(v),
            Err(e) => return (out, Some(format!("jq: parse error: {e}"))),
        }
    }
    (out, None)
}

/// The condensed transcript and jq's exit code. A runtime error skips that
/// line only, and the code is that of the last line processed, as in jq.
fn digest(text: &str, file: &str) -> (String, i32) {
    let mut out = String::new();
    let (entries, parse_error) = values(text);
    let mut code = 0;
    for (i, entry) in entries.iter().enumerate() {
        code = match digest_entry(entry, &mut out) {
            Ok(()) => 0,
            Err(msg) => {
                eprintln!("jq: error (at {file}:{}): {msg}", i + 1);
                JQ_ERROR
            }
        };
    }
    if let Some(msg) = parse_error {
        eprintln!("{msg}");
        code = JQ_ERROR;
    }
    (out, code)
}

/// Whether one user line carries text, as `user_turns` counts it.
fn has_text(entry: &Value) -> Result<bool, String> {
    let content = content_of(entry)?;
    if matches!(content, Some(Value::String(_))) {
        return Ok(true);
    }
    for item in each(content.unwrap_or(&Value::Null))? {
        if field(item, "type")?.and_then(Value::as_str) == Some("text") {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Lines from the user with text; `None` where jq would fail.
fn user_turns(text: &str) -> Option<usize> {
    let mut count = 0;
    for entry in Deserializer::from_str(text).into_iter::<Value>() {
        let entry = entry.ok()?;
        let user = field(&entry, "type").ok()?.and_then(Value::as_str) == Some("user");
        if user
            && field(&entry, "isMeta").ok()? != Some(&Value::Bool(true))
            && has_text(&entry).ok()?
        {
            count += 1;
        }
    }
    Some(count)
}

fn die(msg: &str) -> i32 {
    eprintln!("zen-wrapup: {msg}");
    1
}

fn run_wrapup(transcript: &str, cwd: &str) -> i32 {
    if !Path::new(transcript).is_file() {
        return die(&format!("no transcript at {transcript}"));
    }
    let home = paths::home();
    let brain = home.join(".claude/second-brain.json");
    if !brain.is_file() {
        return die(&format!("missing {}", brain.display()));
    }
    if which("claude").is_none() {
        return die("claude not on PATH");
    }
    let vault = match fs::read_to_string(&brain)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    {
        Some(cfg) => cfg.get("vault").map_or_else(|| "null".into(), jq::raw),
        None => return JQ_NO_FILE,
    };
    let id = Path::new(transcript)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let id = id.strip_suffix(".jsonl").unwrap_or(&id);
    let memory_root = home.join(".claude/projects");
    let state = state_dir();
    if let Err(e) = fs::create_dir_all(&state) {
        return die(&format!("{}: {e}", state.display()));
    }
    let digest_file = state.join(format!("{id}.md"));
    let text = match fs::read(transcript) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            eprintln!("jq: error: Could not open {transcript}: {e}");
            return JQ_NO_FILE;
        }
    };
    let (body, code) = digest(&text, transcript);
    if let Err(e) = fs::write(&digest_file, body) {
        return die(&format!("{}: {e}", digest_file.display()));
    }
    if code != 0 {
        return code;
    }
    let model = setting("ZEN_WRAPUP_MODEL", "model", "sonnet");
    let state = state.to_string_lossy();
    let allowed = format!(
        "Skill Read Write Edit Glob Grep Bash(zen-doc reindex) Bash(git -C {vault} *) Bash(git -C {cwd} status *) Bash(git -C {cwd} log *) Bash(ls *) Bash(date *)"
    );
    let prompt = format!(
        "Run the wrapup skill in headless mode. Session id: {id}. Project cwd: {cwd}. Transcript digest: {}. Vault: {vault}.",
        digest_file.display()
    );
    match Command::new("claude")
        .args(["-p", &prompt, "--model", &model])
        .args(["--permission-mode", "acceptEdits"])
        .args(["--add-dir", &vault])
        .args(["--add-dir", &memory_root.to_string_lossy()])
        .args(["--add-dir", &state])
        .args(["--allowedTools", &allowed])
        .env("ZEN_WRAPUP", "1")
        .current_dir(cwd)
        .status()
    {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => die(&format!("cannot run claude in {cwd}: {e}")),
    }
}

/// `jq -r '.key // empty'` over the hook payload: its output, and jq's exit code.
fn hook_field(payload: &[Value], parse_error: &Option<String>, key: &str) -> (String, i32) {
    let mut found = Vec::new();
    let mut code = 0;
    for (i, v) in payload.iter().enumerate() {
        code = match field(v, key) {
            Ok(v) => {
                found.extend(alt(v).map(jq::raw));
                0
            }
            Err(e) => {
                eprintln!("jq: error (at <stdin>:{}): {e}", i + 1);
                JQ_ERROR
            }
        };
    }
    if let Some(msg) = parse_error {
        eprintln!("{msg}");
        code = JQ_ERROR;
    }
    (found.join("\n"), code)
}

fn hook() -> i32 {
    if env::var_os("ZEN_WRAPUP").is_some_and(|v| !v.is_empty()) {
        return 0;
    }
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let (payload, parse_error) = values(&input);
    let rotate_state = env::var_os("ZEN_ROTATE_STATE")
        .filter(|v| !v.is_empty())
        .map_or_else(|| paths::home().join(".cache/zen/rotate"), Into::into);
    let session = env::var("AGENT_MANAGER_SESSION_ID").unwrap_or_default();
    if hook_field(&payload, &parse_error, "reason").0 == "clear"
        && !session.is_empty()
        && rotate_state.join(format!("clearing-{session}")).exists()
    {
        return 0;
    }
    let (transcript, code) = hook_field(&payload, &parse_error, "transcript_path");
    if code != 0 {
        return code;
    }
    let (cwd, code) = hook_field(&payload, &parse_error, "cwd");
    if code != 0 {
        return code;
    }
    if transcript.is_empty() || !Path::new(&transcript).is_file() {
        return 0;
    }
    let min_turns = setting("ZEN_WRAPUP_MIN_TURNS", "minUserTurns", "3");
    let turns = fs::read(&transcript)
        .ok()
        .and_then(|b| user_turns(&String::from_utf8_lossy(&b)));
    match (turns, min_turns.trim().parse::<i64>()) {
        (Some(t), Ok(min)) if t as i64 >= min => {}
        _ => return 0,
    }
    let state = state_dir();
    if fs::create_dir_all(&state).is_err() {
        return 1;
    }
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join("hook.log"));
    let (Ok(log), Ok(exe)) = (log, env::current_exe()) else {
        return 1;
    };
    let cwd = if cwd.is_empty() {
        paths::home().to_string_lossy().into_owned()
    } else {
        cwd
    };
    let Ok(err_log) = log.try_clone() else {
        return 1;
    };
    // Run as `zen-wrapup` when that link started this process, else as `zen wrapup`.
    let linked = exe
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("zen-"));
    let subcommand: &[&str] = if linked { &["run"] } else { &["wrapup", "run"] };
    // nohup outlives the exiting Claude Code process.
    let spawned = Command::new("nohup")
        .arg(exe)
        .args(subcommand)
        .args([&transcript, &cwd])
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err_log)
        .spawn();
    i32::from(spawned.is_err())
}

fn current_dir() -> String {
    env::var("PWD")
        .ok()
        .filter(|p| Path::new(p).is_dir())
        .or_else(|| {
            env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

pub fn run(argv: Vec<OsString>) -> i32 {
    let args = zen_core::args::text(argv);
    let usage = |code: i32| {
        print(USAGE);
        code
    };
    match args.first().map(String::as_str) {
        Some("hook") => hook(),
        Some("run") => match args.get(1).filter(|t| !t.is_empty()) {
            None => usage(1),
            Some(t) => {
                let cwd = args.get(2).filter(|c| !c.is_empty()).cloned();
                run_wrapup(t, &cwd.unwrap_or_else(current_dir))
            }
        },
        Some("digest") => match args.get(1).filter(|t| !t.is_empty()) {
            None => usage(1),
            Some(t) => match fs::read(t) {
                Ok(b) => {
                    let (body, code) = digest(&String::from_utf8_lossy(&b), t);
                    print(&body);
                    code
                }
                Err(e) => {
                    eprintln!("jq: error: Could not open {t}: {e}");
                    JQ_NO_FILE
                }
            },
        },
        Some("-h" | "--help") => usage(0),
        _ => usage(1),
    }
}
