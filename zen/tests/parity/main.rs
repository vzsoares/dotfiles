//! Parity runner: each case in cases/*.json runs against the old tool (the
//! fallback script that link-bin's LINKS entry names) and against the zen
//! binary, in a fresh temp root each, and both must match the golden for
//! this OS in golden/<os>/. Without a golden, old and new must match each
//! other.
//!
//!   cargo test --test parity                 check
//!   cargo test --test parity -- --record     rewrite this OS's goldens from the old tool
//!   cargo test --test parity -- NAME...      only cases whose name contains NAME
//!   cargo test --test parity -- --shard I/N  every Nth case, from the Ith (0..N)
//!
//! Cases run on PARITY_JOBS threads (default min(4, cores), 1 with --record)
//! and print in case order. PARITY_DIR points at another cases/ and golden/.
//!
//! A case with `db` (SQL statements) starts from a zen-flow.db holding the
//! Go zen-telemetry's schema plus those rows; the result then carries every
//! table's rows in place of the database files. An unswitched LINKS entry
//! (`"zen-telemetry:scripts/telemetry/bin/zen-telemetry"`) is the old tool
//! itself; build it with `go build -o bin/zen-telemetry .` before recording.
//! A case with `"schema": "inbox"` also seeds zen-inbox's current schema.
//! zen-inbox has no old tool: its cases check against their goldens only.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, mpsc};
use std::thread;

use serde_json::{Map, Value, json};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const OS: &str = if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};
/// Real commands the tools may run; everything else is absent unless stubbed.
const REAL: &[&str] = &[
    "awk",
    "basename",
    "bash",
    "cat",
    "cksum",
    "cp",
    "cut",
    "dirname",
    "env",
    "find",
    "date",
    "grep",
    "head",
    "hostname",
    "jq",
    "ls",
    "mkdir",
    "mktemp",
    "mv",
    "ps",
    "python3",
    "readlink",
    "rm",
    "sed",
    "sha256sum",
    "sleep",
    "sort",
    "tail",
    "tee",
    "touch",
    "tr",
    "uname",
    "uv",
    "xargs",
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut args = args.get(1..).unwrap_or_default().to_vec();
    let record = args.iter().any(|a| a == "--record");
    let (shard, jobs) = match take_shard(&mut args).and_then(|s| Ok((s, parity_jobs(record)?))) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let filters: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    let other_dir = std::env::var_os("PARITY_DIR").map(PathBuf::from);
    let dir = other_dir
        .clone()
        .unwrap_or_else(|| Path::new(ROOT).join("tests/parity"));
    let mut cases: Vec<PathBuf> = fs::read_dir(dir.join("cases"))
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect()
        })
        .unwrap_or_default();
    cases.sort();
    if let Some((i, n)) = shard {
        cases = cases
            .into_iter()
            .enumerate()
            .filter(|(at, _)| at % n == i)
            .map(|(_, path)| path)
            .collect();
    }
    cases.retain(|p| filters.is_empty() || filters.iter().any(|f| stem(p).contains(f.as_str())));
    let mut failed = 0;
    let mut ran = 0;
    if let Err(e) = self_test_http() {
        println!("FAIL {e}");
        failed += 1;
    }
    if other_dir.is_none()
        && let Err(e) = self_test_threads()
    {
        println!("FAIL {e}");
        failed += 1;
    }
    in_order(
        &cases,
        jobs,
        |path| run_one(&dir, path, record),
        |done| {
            println!("{}", done.line);
            ran += usize::from(done.ran);
            failed += usize::from(done.failed);
        },
    );
    let of = shard.map_or(String::new(), |(i, n)| format!(" (shard {i}/{n})"));
    println!("\n{ran} cases, {failed} failed{of}");
    if failed > 0 || ran == 0 {
        std::process::exit(1);
    }
}

fn parity_jobs(record: bool) -> Result<usize, String> {
    if record {
        return Ok(1);
    }
    match std::env::var("PARITY_JOBS") {
        Err(_) => Ok(thread::available_parallelism().map_or(1, |n| n.get().min(4))),
        Ok(v) => v
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("PARITY_JOBS wants a number above 0, got {v:?}")),
    }
}

/// Runs `work` over `items` on `jobs` threads; `emit` gets the results in item order.
fn in_order<T: Sync, R: Send>(
    items: &[T],
    jobs: usize,
    work: impl Fn(&T) -> R + Sync,
    mut emit: impl FnMut(R),
) {
    let next = AtomicUsize::new(0);
    let (next, work) = (&next, &work);
    thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        for _ in 0..jobs {
            let tx = tx.clone();
            scope.spawn(move || {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(at) else { break };
                    if tx.send((at, work(item))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut early = BTreeMap::new();
        let mut at = 0;
        for (i, result) in rx {
            early.insert(i, result);
            while let Some(result) = early.remove(&at) {
                emit(result);
                at += 1;
            }
        }
    });
}

struct Done {
    line: String,
    ran: bool,
    failed: bool,
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn run_one(dir: &Path, path: &Path, record: bool) -> Done {
    let name = stem(path);
    let done = |line, ran, failed| Done { line, ran, failed };
    let case: Value = match fs::read_to_string(path).map(|t| serde_json::from_str(&t)) {
        Ok(Ok(c)) => c,
        _ => return done(format!("FAIL {name}: unreadable case"), false, true),
    };
    if let Some(oses) = case.get("os").and_then(Value::as_array)
        && !oses.iter().any(|o| o == OS)
    {
        return done(format!("skip {name} (not on {OS})"), false, false);
    }
    match check(dir, &name, &case, record) {
        Ok(note) => done(format!("ok   {name}{note}"), true, false),
        Err(e) => done(format!("FAIL {name}\n{e}"), true, true),
    }
}

/// Held shared while an executable is open for writing and exclusively while
/// spawning: a fork in between leaks the descriptor (ETXTBSY, or on macOS a
/// pipe end that keeps another case waiting for EOF).
static FORK: RwLock<()> = RwLock::new(());

fn writing<T>(write: impl FnOnce() -> T) -> T {
    let _guard = FORK.read().unwrap_or_else(PoisonError::into_inner);
    write()
}

fn spawn(cmd: &mut Command) -> io::Result<Child> {
    let _guard = FORK.write().unwrap_or_else(PoisonError::into_inner);
    cmd.spawn()
}

fn output(cmd: &mut Command) -> io::Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn(cmd)?.wait_with_output()
}

/// A slow first case, a broken one and an unreadable one, through this binary.
fn self_test_threads() -> Result<(), String> {
    let tmp = TempDir::new()?;
    let dir = &tmp.0;
    let golden = dir.join("golden").join(OS);
    let cases = dir.join("cases");
    fs::create_dir_all(&golden).map_err(|e| e.to_string())?;
    fs::create_dir_all(&cases).map_err(|e| e.to_string())?;
    let write = |path: PathBuf, text: &str| fs::write(path, text).map_err(|e| e.to_string());
    // zen-inbox has no old tool, so a case checks against its golden alone.
    let case = |setup: &str| {
        json!({"tool": "zen-inbox", "args": ["--no-such-flag"], "setup": setup,
               "compare": {"stdout": "ignore", "stderr": "ignore", "files": "ignore"}})
        .to_string()
    };
    let want = |exit: i32| {
        json!({"exit": exit, "stdout": "", "stderr": "", "files": {}, "calls": [],
               "http": [], "db": null})
        .to_string()
    };
    write(cases.join("a-slow.json"), &case("sleep 1"))?;
    write(cases.join("b-broken.json"), &case("true"))?;
    write(cases.join("c-unreadable.json"), "{")?;
    write(cases.join("d-last.json"), &case("true"))?;
    write(golden.join("a-slow.json"), &want(2))?;
    write(golden.join("b-broken.json"), &want(99))?;
    write(golden.join("d-last.json"), &want(2))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let done = output(
        Command::new(exe)
            .env("PARITY_DIR", dir)
            .env("PARITY_JOBS", "4"),
    )
    .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&done.stdout);
    let names: Vec<&str> = out
        .lines()
        .filter_map(|l| l.strip_prefix("ok   ").or_else(|| l.strip_prefix("FAIL ")))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    if done.status.code() == Some(1)
        && names == ["a-slow", "b-broken", "c-unreadable:", "d-last"]
        && out.ends_with("\n3 cases, 2 failed\n")
    {
        Ok(())
    } else {
        Err(format!("threads: exit {:?}\n{out}", done.status.code()))
    }
}

fn check(dir: &Path, name: &str, case: &Value, record: bool) -> Result<String, String> {
    let tool = str_of(case, "tool");
    let golden_path = dir.join("golden").join(OS).join(format!("{name}.json"));
    let old = old_source(&tool)?;
    let old_result = match &old {
        Some(src) => Some(run_case(case, Impl::Old(src))?),
        None => None,
    };
    if record {
        let Some(result) = old_result else {
            return Err(format!("{tool}: no old tool to record from"));
        };
        fs::create_dir_all(golden_path.parent().unwrap_or(dir)).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(&result).unwrap_or_default() + "\n";
        fs::write(&golden_path, text).map_err(|e| e.to_string())?;
        return Ok(" (recorded)".into());
    }
    let new_result = run_case(case, Impl::New)?;
    let golden: Option<Value> = fs::read_to_string(&golden_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    let mode = case.get("compare").unwrap_or(&Value::Null);
    let mut errs = Vec::new();
    match (&golden, &old_result) {
        (Some(g), old) => {
            if let Some(o) = old {
                diff("old vs golden", g, o, mode, &mut errs);
            }
            diff("new vs golden", g, &new_result, mode, &mut errs);
        }
        (None, Some(o)) => diff("new vs old", o, &new_result, mode, &mut errs),
        (None, None) => {
            return Err(format!(
                "no golden at {} and no old tool",
                golden_path.display()
            ));
        }
    }
    if !errs.is_empty() {
        return Err(errs.join("\n"));
    }
    Ok(match (golden.is_some(), old.is_some()) {
        (true, true) => String::new(),
        (true, false) => " (new only: old tool gone)".into(),
        _ => format!(" (no {OS} golden: old vs new live)"),
    })
}

/// Removes `--shard I/N` from `args`, so its value is not read as a name filter.
fn take_shard(args: &mut Vec<String>) -> Result<Option<(usize, usize)>, String> {
    let Some(at) = args.iter().position(|a| a == "--shard") else {
        return Ok(None);
    };
    let value = args.get(at + 1).cloned().unwrap_or_default();
    let parsed = value
        .split_once('/')
        .and_then(|(i, n)| Some((i.parse().ok()?, n.parse().ok()?)))
        .filter(|(i, n)| i < n);
    let Some(shard) = parsed else {
        return Err(format!("--shard wants I/N with I below N, got {value:?}"));
    };
    args.drain(at..at + 2);
    Ok(Some(shard))
}

/// `compare` maps stdout or stderr to "ignore" or "nonempty"; the rest is exact.
fn diff(label: &str, want: &Value, got: &Value, compare: &Value, errs: &mut Vec<String>) {
    for key in ["exit", "stdout", "stderr", "files", "calls", "http", "db"] {
        let (w, g) = (&want[key], &got[key]);
        let same = match compare.get(key).and_then(Value::as_str).unwrap_or("exact") {
            "ignore" => true,
            "nonempty" => {
                w.as_str().is_some_and(|s| !s.is_empty())
                    == g.as_str().is_some_and(|s| !s.is_empty())
            }
            _ => w == g,
        };
        if !same {
            errs.push(format!(
                "  {label}: {key} differs\n    want: {w}\n    got:  {g}"
            ));
        }
    }
}

/// The fallback script of `"zen-<tool>:zen:<script>"` in link-bin's LINKS, if it still exists.
fn old_source(tool: &str) -> Result<Option<PathBuf>, String> {
    let link_bin = Path::new(ROOT).join("../link-bin");
    let text = fs::read_to_string(&link_bin).map_err(|e| format!("{}: {e}", link_bin.display()))?;
    let prefix = format!("\"{tool}:");
    for line in text.lines().map(str::trim) {
        if let Some(entry) = line.strip_prefix(&prefix).and_then(|l| l.strip_suffix('"')) {
            let mut parts = entry.splitn(2, ':');
            return Ok(match (parts.next(), parts.next()) {
                (Some("zen"), Some(old)) => {
                    Some(Path::new(ROOT).join("..").join(old)).filter(|p| p.is_file())
                }
                (Some("zen"), None) => None,
                (Some(old), None) if !old.is_empty() => {
                    Some(Path::new(ROOT).join("..").join(old)).filter(|p| p.is_file())
                }
                _ => return Err(format!("{tool}: LINKS entry {entry:?} is malformed")),
            });
        }
    }
    Err(format!("{tool}: not in link-bin LINKS"))
}

enum Impl<'a> {
    Old(&'a Path),
    New,
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn run_case(case: &Value, which: Impl) -> Result<Value, String> {
    let tmp = TempDir::new()?;
    let root = tmp.0.clone();
    let tool = str_of(case, "tool");
    for d in ["home", "repo", "tools", "stubs", "bin"] {
        fs::create_dir_all(root.join(d)).map_err(|e| e.to_string())?;
    }
    let exe = match which {
        Impl::Old(src) => {
            // The script finds its siblings and zen.json from its own path, so it runs from a copy.
            let scripts = root.join("repo/scripts");
            fs::create_dir_all(&scripts).map_err(|e| e.to_string())?;
            let real_scripts = src.parent().unwrap_or(Path::new("."));
            for entry in fs::read_dir(real_scripts)
                .map_err(|e| e.to_string())?
                .flatten()
            {
                if entry.path().is_file() {
                    writing(|| fs::copy(entry.path(), scripts.join(entry.file_name())))
                        .map_err(|e| e.to_string())?;
                }
            }
            let lib = real_scripts.join("lib");
            if lib.is_dir() {
                copy_dir(&lib, &scripts.join("lib"))?;
            }
            scripts.join(src.file_name().unwrap_or_default())
        }
        Impl::New => PathBuf::from(env!("CARGO_BIN_EXE_zen")),
    };
    let entry = root.join("bin").join(&tool);
    symlink(&exe, &entry).map_err(|e| e.to_string())?;

    if let Some(files) = case.get("files").and_then(Value::as_object) {
        for (rel, content) in files {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap_or(&root)).map_err(|e| e.to_string())?;
            let content = content
                .as_str()
                .unwrap_or_default()
                .replace("$TMP", &root.to_string_lossy());
            writing(|| fs::write(&p, content)).map_err(|e| e.to_string())?;
            if rel.starts_with("stubs/") {
                fs::set_permissions(&p, fs::Permissions::from_mode(0o755))
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    let hidden: Vec<&str> = case
        .get("hide")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for name in REAL.iter().filter(|n| !hidden.contains(n)) {
        if let Some(real) = which_real(name) {
            symlink(real, root.join("tools").join(name)).map_err(|e| e.to_string())?;
        }
    }
    // Real tools a case opts into, beyond REAL.
    for name in case["real"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if let Some(real) = which_real(name) {
            symlink(real, root.join("tools").join(name)).map_err(|e| e.to_string())?;
        }
    }
    // `sqlite`: {path: SQL} databases the tool reads; left out of the snapshot.
    let dbs = case["sqlite"].as_object().cloned().unwrap_or_default();
    for (rel, sql) in &dbs {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap_or(&root)).map_err(|e| e.to_string())?;
        zen_flowdb::rusqlite::Connection::open(&p)
            .and_then(|c| c.execute_batch(sql.as_str().unwrap_or_default()))
            .map_err(|e| format!("sqlite {rel}: {e}"))?;
    }
    if let Some(script) = case["setup"].as_str() {
        run_setup(&root, &script.replace("$TMP", &root.to_string_lossy()))?;
    }
    // zen-lock is not ported: both impls reach the real script by name.
    let lock = Path::new(ROOT).join("../scripts/lock.sh");
    symlink(&lock, root.join("tools/zen-lock")).map_err(|e| e.to_string())?;
    let db_seed = case.get("db").map(|v| match v {
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.as_str().unwrap_or_default().to_owned(),
    });
    if let Some(sql) = &db_seed {
        seed_db(
            &root.join("home/zen-flow.db"),
            &sql.replace("$TMP", &root.to_string_lossy()),
            case.get("schema").and_then(Value::as_str) == Some("inbox"),
        )?;
    }
    let log = root.join("calls.log");
    if let Some(stubs) = case.get("stubs").and_then(Value::as_object) {
        for (name, rules) in stubs {
            write_stub(&root, name, rules, &log)?;
        }
    }

    if tool == "zen-report" {
        let route = Path::new(ROOT).join("../scripts/route.py");
        symlink(route, root.join("tools/zen-route")).map_err(|e| e.to_string())?;
        let am = root.join("stubs/agent-manager");
        if am.exists() {
            symlink(am, root.join("stubs/nanduti")).map_err(|e| e.to_string())?;
        }
        let omitted: Vec<&str> = case
            .get("omit_tools")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        for provider in ["claude", "codex"] {
            if !omitted.contains(&provider) {
                symlink("/usr/bin/true", root.join("tools").join(provider))
                    .map_err(|e| e.to_string())?;
            }
        }
        let catalog = root.join("catalog");
        fs::create_dir_all(&catalog).map_err(|e| e.to_string())?;
        fs::write(
            catalog.join("models_cache.json"),
            r#"{"models":[{"slug":"gpt-6-luna","supported_reasoning_levels":[{"effort":"low"}]}]}"#,
        )
        .map_err(|e| e.to_string())?;
    }

    let server = match case.get("http").and_then(Value::as_array) {
        Some(routes) => Some(FakeHttp::start(routes.clone())?),
        None => None,
    };
    let home = root.join("home");
    let mut cmd = Command::new(&entry);
    let args = case
        .get("args")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    cmd.args(args.iter().map(|a| {
        a.as_str()
            .unwrap_or_default()
            .replace("$TMP", &root.to_string_lossy())
    }))
    .env_clear()
    .env(
        "PATH",
        format!(
            "{}:{}",
            root.join("stubs").display(),
            root.join("tools").display()
        ),
    )
    .env("HOME", &home)
    .env("XDG_CONFIG_HOME", home.join(".config"))
    .env("XDG_CACHE_HOME", home.join(".cache"))
    .env("XDG_DATA_HOME", home.join(".local/share"))
    .env("XDG_RUNTIME_DIR", home.join("run"))
    .env("ZEN_FLOW_DB", home.join("zen-flow.db"))
    .env("ZEN_REPO", root.join("repo"))
    .env("CODEX_HOME", root.join("catalog"))
    .env("LC_ALL", "C")
    .env("UV_CACHE_DIR", case_uv_cache(&root)?)
    .env("TMPDIR", root.join("tmp"))
    .current_dir(root.join(case.get("cwd").and_then(Value::as_str).unwrap_or("")))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    fs::create_dir_all(root.join("tmp")).map_err(|e| e.to_string())?;
    if let Some(s) = &server {
        cmd.env("ZEN_NOTION_API", format!("http://{}", s.addr));
    }
    if let Some(env) = case.get("env").and_then(Value::as_object) {
        for (k, v) in env {
            match v.as_str() {
                Some(v) => cmd.env(k, v.replace("$TMP", &root.to_string_lossy())),
                None => cmd.env_remove(k),
            };
        }
    }
    let mut child = spawn(&mut cmd).map_err(|e| format!("spawn {}: {e}", entry.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(str_of(case, "stdin").as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let http = server.map(FakeHttp::stop).unwrap_or_default();

    let stamps = case.pointer("/compare/stamps").and_then(Value::as_bool) == Some(true);
    let dates = case.pointer("/compare/dates").and_then(Value::as_bool) == Some(true);
    let norm = |s: &str| {
        let s = normalize(s, &root);
        let s = if stamps { scrub_stamps(&s) } else { s };
        if dates { scrub_dates(&s) } else { s }
    };
    let calls = fs::read_to_string(&log).unwrap_or_default();
    let mut files = Map::new();
    snapshot(&root, &root.join("home"), &mut files);
    snapshot(&root, &root.join("repo"), &mut files);
    files.retain(|k, _| !dbs.contains_key(k) && !k.contains("/.git/"));
    let db = match db_seed {
        Some(_) => {
            files.retain(|k, _| !k.starts_with("home/zen-flow.db"));
            dump_db(&root.join("home/zen-flow.db"))?
                .into_iter()
                .map(|(table, rows)| {
                    let rows = rows.iter().map(|r| Value::String(norm(r))).collect();
                    (table, Value::Array(rows))
                })
                .collect::<Map<_, _>>()
                .into()
        }
        None => Value::Null,
    };
    let files = files
        .into_iter()
        .map(|(k, v)| {
            let v = v.as_str().unwrap_or_default();
            // zen-role writes the pid it execs as into its run set.
            let v = if k.starts_with("home/.cache/zen/roles/run/") && k.ends_with("/pid") {
                "N\n".to_string()
            } else {
                norm(v)
            };
            let k = if dates { scrub_dates(&k) } else { k };
            (scrub_pid_dirs(&k), Value::String(v))
        })
        .collect();
    Ok(json!({
        "exit": out.status.code().unwrap_or(-1),
        "stdout": norm(&String::from_utf8_lossy(&out.stdout)),
        "stderr": strip_uv_noise(&norm(&String::from_utf8_lossy(&out.stderr))),
        "files": Value::Object(files),
        "calls": norm(&calls).lines().collect::<Vec<_>>(),
        "http": http,
        "db": db,
    }))
}

/// A case's `setup` shell script, run in the temp root with a fixed git identity.
fn run_setup(root: &Path, script: &str) -> Result<(), String> {
    let done = output(
        Command::new("bash")
            .args(["-ec", script])
            .current_dir(root)
            .env("HOME", root.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com"),
    )
    .map_err(|e| format!("setup: {e}"))?;
    if done.status.success() {
        Ok(())
    } else {
        Err(format!("setup: {}", String::from_utf8_lossy(&done.stderr)))
    }
}

fn seed_db(path: &Path, sql: &str, inbox: bool) -> Result<(), String> {
    let conn = zen_flowdb::rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| e.to_string())?;
    let inbox_schema = if inbox { zen_flowdb::INBOX_SCHEMA } else { "" };
    conn.execute_batch(zen_flowdb::TELEMETRY_SCHEMA)
        .and_then(|()| conn.execute_batch(inbox_schema))
        .and_then(|()| conn.execute_batch(sql))
        .map_err(|e| format!("seed: {e}"))
}

/// Every table's rows as sorted JSON arrays, the short hostname as $HOST.
fn dump_db(path: &Path) -> Result<Vec<(String, Vec<String>)>, String> {
    use zen_flowdb::rusqlite::types::ValueRef;
    let conn = zen_flowdb::rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
    let host = host_short();
    let mut tables: Vec<String> = {
        let mut q = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .map_err(|e| e.to_string())?;
        let names = q.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?;
        names.collect::<Result<_, _>>().map_err(|e| e.to_string())?
    };
    tables.sort();
    let mut out = Vec::new();
    for t in tables {
        let mut q = conn
            .prepare(&format!("SELECT * FROM \"{t}\""))
            .map_err(|e| e.to_string())?;
        let n = q.column_count();
        let mut rows = q.query([]).map_err(|e| e.to_string())?;
        let mut dumped = Vec::new();
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let mut cells = Vec::new();
            for i in 0..n {
                cells.push(match r.get_ref(i).map_err(|e| e.to_string())? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(v) => json!(v),
                    ValueRef::Real(v) => json!(v),
                    ValueRef::Text(b) | ValueRef::Blob(b) => {
                        let s = String::from_utf8_lossy(b);
                        Value::String(if !host.is_empty() && s == host {
                            "$HOST".into()
                        } else {
                            s.into_owned()
                        })
                    }
                });
            }
            dumped.push(Value::Array(cells).to_string());
        }
        dumped.sort();
        out.push((t, dumped));
    }
    Ok(out)
}

fn host_short() -> String {
    output(&mut Command::new("hostname"))
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
        .split('.')
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn normalize(s: &str, root: &Path) -> String {
    let mut s = s.to_string();
    if let Ok(canon) = root.canonicalize() {
        s = s.replace(&*canon.to_string_lossy(), "$TMP");
    }
    let s = scrub_mkdtemp(&scrub_pid_dirs(
        &s.replace(&*root.to_string_lossy(), "$TMP"),
    ));
    s.split_inclusive('\n').map(scrub_lock_line).collect()
}

/// A `YYYY-MM-DD` date, for tools that stamp today's date into names and files.
fn scrub_dates(s: &str) -> String {
    static DATE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\d{4}-\d{2}-\d{2}").expect("a valid pattern")
    });
    DATE.replace_all(s, "DATE").into_owned()
}

/// Temp names differ per run: `zen-ytdl-` plus 8 characters, and `mktemp -d`'s
/// `tmp.` plus 10 under a directory that depends on the OS and the user.
fn scrub_mkdtemp(s: &str) -> String {
    static YTDL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"zen-ytdl-[A-Za-z0-9_]{8}").expect("a valid pattern")
    });
    static MKTEMP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"[^\s\[\]]*/tmp\.[A-Za-z0-9]{10}").expect("a valid pattern")
    });
    let s = YTDL.replace_all(s, "zen-ytdl-XXXXXXXX");
    MKTEMP.replace_all(&s, "$$MKTEMP").into_owned()
}

/// `pid-<n>` names a zen-role run set.
fn scrub_pid_dirs(s: &str) -> String {
    let mut parts = s.split("run/pid-");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
        out.push_str(if rest.len() < part.len() {
            "run/pid-N"
        } else {
            "run/pid-"
        });
        out.push_str(rest);
    }
    out
}

/// zen-lock's summary line carries timings and a timestamped log name.
fn scrub_lock_line(line: &str) -> String {
    let Some((head, tail)) = line.split_once(" · waited ") else {
        return line.to_string();
    };
    if !head.starts_with("zen-lock: ") {
        return line.to_string();
    }
    let log = tail.split_once(" · log ").map_or("", |(_, l)| l.trim_end());
    let name = log.rsplit('/').next().unwrap_or("");
    let stem = name.split('-').next().unwrap_or("");
    let dir = log.rsplit_once('/').map_or("", |(d, _)| d);
    format!("{head} · waited Ns · ran Ns · log {dir}/{stem}-STAMP.log\n")
}

fn snapshot(root: &Path, dir: &Path, out: &mut Map<String, Value>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p == root.join("repo/scripts")
            || p == root.join("home/.cache/zen/lock-logs")
            || p == root.join("home/.cache/zen/lock-stats.tsv")
        {
            continue;
        }
        if p.is_dir() {
            snapshot(root, &p, out);
        } else if let Ok(rel) = p.strip_prefix(root) {
            let content = fs::read(&p)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            out.insert(rel.to_string_lossy().into_owned(), Value::String(content));
        }
    }
}

fn which_real(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

/// A recording stub: logs `name [arg]...` (and stdin when asked), then answers
/// with the first rule whose `match` is a substring of its arguments.
fn write_stub(root: &Path, name: &str, rules: &Value, log: &Path) -> Result<(), String> {
    let data = root.join("stubdata").join(name);
    fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    let rules = rules.as_array().cloned().unwrap_or_default();
    let read_stdin = rules
        .iter()
        .any(|r| r.get("stdin").and_then(Value::as_bool).unwrap_or(false));
    let mut script = format!(
        "#!/bin/bash\n{{ printf '%s' {name}; for a in \"$@\"; do printf ' [%s]' \"$a\"; done; printf '\\n'; }} >>'{log}'\n",
        log = log.display()
    );
    if read_stdin {
        script += &format!(
            "{{ printf 'stdin: '; cat; printf '\\n'; }} >>'{}'\n",
            log.display()
        );
    }
    script += "args=\"$*\"\n";
    for (i, rule) in rules.iter().enumerate() {
        fs::write(data.join(format!("{i}.match")), str_of(rule, "match"))
            .map_err(|e| e.to_string())?;
        let stdout = str_of(rule, "stdout").replace("$TMP", &root.to_string_lossy());
        fs::write(data.join(format!("{i}.out")), stdout).map_err(|e| e.to_string())?;
        fs::write(data.join(format!("{i}.err")), str_of(rule, "stderr"))
            .map_err(|e| e.to_string())?;
        let code = rule.get("exit").and_then(Value::as_i64).unwrap_or(0);
        let d = data.display();
        let sleep = rule
            .get("sleep")
            .and_then(Value::as_u64)
            .map_or_else(String::new, |n| format!("sleep {n}; "));
        // `count` limits a rule to its first N matching calls.
        let (open, close) = match rule.get("count").and_then(Value::as_u64) {
            Some(n) => (
                format!(
                    "n=$(cat '{d}/{i}.n' 2>/dev/null || echo 0); if [ \"$n\" -lt {n} ]; then echo $((n + 1)) >'{d}/{i}.n'; "
                ),
                "fi; ",
            ),
            None => (String::new(), ""),
        };
        script += &format!(
            "m=$(cat '{d}/{i}.match'); if [[ $args == *\"$m\"* ]]; then {open}{sleep}cat '{d}/{i}.out'; cat '{d}/{i}.err' >&2; exit {code}; {close}fi\n",
        );
    }
    script += "exit 0\n";
    let path = root.join("stubs").join(name);
    writing(|| fs::write(&path, script)).map_err(|e| e.to_string())?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self, String> {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("zen-parity-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).map_err(|e| e.to_string())?;
        Ok(Self(p.canonicalize().unwrap_or(p)))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A local stand-in for the Notion API: canned `{method, path, status, body}`
/// routes (first match wins); every request is recorded as `METHOD PATH BODY`.
struct FakeHttp {
    addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<Value>>>,
    handle: thread::JoinHandle<()>,
}

impl FakeHttp {
    fn start(routes: Vec<Value>) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (stop2, seen2) = (stop.clone(), seen.clone());
        let used = Mutex::new(Vec::new());
        let handle = thread::spawn(move || {
            for stream in listener.incoming() {
                if stop2.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(s) = stream {
                    serve(s, &routes, &seen2, &used);
                }
            }
        });
        Ok(Self {
            addr,
            stop,
            seen,
            handle,
        })
    }

    fn stop(self) -> Vec<Value> {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        let _ = self.handle.join();
        self.seen.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

fn serve(stream: TcpStream, routes: &[Value], seen: &Mutex<Vec<Value>>, used: &Mutex<Vec<usize>>) {
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let (method, path) = (
        parts.next().unwrap_or("").to_string(),
        parts.next().unwrap_or("").to_string(),
    );
    let mut len = 0;
    let mut header = String::new();
    while reader.read_line(&mut header).unwrap_or(0) > 0 && header.trim() != "" {
        if let Some((k, v)) = header.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().unwrap_or(0);
        }
        header.clear();
    }
    let mut body = vec![0; len];
    let _ = reader.read_exact(&mut body);
    let body = String::from_utf8_lossy(&body).into_owned();
    if let Ok(mut s) = seen.lock() {
        s.push(Value::String(
            format!("{method} {path} {body}").trim_end().to_string(),
        ));
    }
    // `match` narrows a route to bodies containing it; `once` retires it after use.
    let index = routes.iter().enumerate().position(|(i, r)| {
        str_of(r, "method") == method
            && str_of(r, "path") == path
            && body.contains(&str_of(r, "match"))
            && !used.lock().is_ok_and(|u| u.contains(&i))
    });
    if let Some(i) = index
        && routes[i]["once"] == true
        && let Ok(mut u) = used.lock()
    {
        u.push(i);
    }
    let (status, reply) = match index.map(|i| &routes[i]) {
        Some(r) => (
            r.get("status").and_then(Value::as_u64).unwrap_or(200),
            str_of(r, "body"),
        ),
        None => (404, r#"{"object":"error","status":404}"#.to_string()),
    };
    let mut stream = &stream;
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
        reply.len()
    );
}

/// The fake server answers a route, 404s the rest and records both.
fn self_test_http() -> Result<(), String> {
    let server = FakeHttp::start(vec![
        json!({"method": "POST", "path": "/v1/x", "status": 201, "body": "{}"}),
    ])?;
    let ask = |req: &str| -> String {
        let mut reply = String::new();
        if let Ok(mut s) = TcpStream::connect(server.addr) {
            let _ = s.write_all(req.as_bytes());
            let _ = s.read_to_string(&mut reply);
        }
        reply
    };
    let created = ask("POST /v1/x HTTP/1.1\r\ncontent-length: 2\r\n\r\nhi");
    let missing = ask("GET /v1/y HTTP/1.1\r\n\r\n");
    let seen = server.stop();
    if created.starts_with("HTTP/1.1 201")
        && created.ends_with("{}")
        && missing.starts_with("HTTP/1.1 404")
        && seen == vec![json!("POST /v1/x hi"), json!("GET /v1/y")]
    {
        Ok(())
    } else {
        Err(format!("fake http: {created:?} {missing:?} {seen:?}"))
    }
}

/// uv's real cache, so `uv run --script` tools resolve offline under a temp HOME.
fn uv_cache() -> String {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        output(Command::new("uv").args(["cache", "dir"]))
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    })
    .clone()
}

/// uv keys a script's environment by the script's path, so every temp root adds one.
/// Links the real cache's buckets but keeps environments inside the temp root.
fn case_uv_cache(root: &Path) -> Result<PathBuf, String> {
    let dir = root.join("uv-cache");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(uv_cache()).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let shared = !name.to_string_lossy().starts_with('.')
            && !name.to_string_lossy().starts_with("environments-");
        if shared && entry.path().is_dir() {
            symlink(entry.path(), dir.join(&name)).map_err(|e| e.to_string())?;
        }
    }
    Ok(dir)
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            writing(|| fs::copy(entry.path(), &target)).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// `uv run --script` reports its ephemeral environment on stderr.
fn strip_uv_noise(s: &str) -> String {
    let noise = |l: &str| {
        let words: Vec<&str> = l.split_whitespace().collect();
        let download = matches!(words.as_slice(), ["Downloading" | "Downloaded", _])
            || matches!(words.as_slice(), ["Downloading", _, size] if size.starts_with('('));
        let mut w = l.split_whitespace();
        download
            || matches!(
                (
                    w.next(),
                    w.next().and_then(|n| n.parse::<u32>().ok()),
                    w.next()
                ),
                (
                    Some("Installed" | "Resolved" | "Prepared" | "Audited" | "Uninstalled"),
                    Some(_),
                    Some("package" | "packages")
                )
            )
    };
    s.split_inclusive('\n').filter(|l| !noise(l)).collect()
}

/// Replaces a leading `HH:MM ` on each line, for tools that stamp their log lines.
fn scrub_stamps(s: &str) -> String {
    s.split_inclusive('\n')
        .map(|l| {
            let b = l.as_bytes();
            let stamp = b.len() > 5
                && b[2] == b':'
                && b[5] == b' '
                && [0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit());
            if stamp {
                format!("HH:MM{}", &l[5..])
            } else {
                l.to_string()
            }
        })
        .collect()
}
