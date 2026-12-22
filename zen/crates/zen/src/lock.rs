//! zen-lock: run a command holding `<base>/<name>.lock`, waiting FIFO.
//!
//! The lock is a directory taken with mkdir holding an `owner` file whose first
//! line is "<session> <date>". A lock without a pid line (hand-made) is never
//! stale. Waiters drop a ticket `<arrival>.<pid>` in `<name>.queue/` and only
//! the oldest live ticket may take the lock. Formats are shared with lock.sh.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::process::{Pid, Signal, kill_process_group, test_kill_process};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

const DEFAULT_WAIT: u64 = 1800;
const EX_TIMEOUT: i32 = 75;
const TAIL_LINES: usize = 40;
const TAIL_CHUNK: u64 = 64 * 1024;
const LOG_KEEP: Duration = Duration::from_secs(8 * 86_400);
const GUARD_TTL: i64 = 60;

const USAGE: &str = "usage: zen-lock <name> [--wait SECS] -- <cmd...>
       zen-lock status <name>
       zen-lock break <name>

  --wait SECS  give up after SECS seconds (default 1800); exit 75 on timeout
";

fn usage() -> i32 {
    eprint!("{USAGE}");
    2
}

fn say(line: &str) {
    zen_core::out::print(&format!("{line}\n"));
}

fn base() -> PathBuf {
    std::env::var_os("ZEN_LOCK_DIR")
        .filter(|d| !d.is_empty())
        .map_or_else(|| zen_core::paths::home().join(".cache/zen"), PathBuf::from)
}

fn session() -> String {
    std::env::var("AGENT_MANAGER_SESSION_ID").unwrap_or_default()
}

fn hostname() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

fn epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// The first `name=` line of a file.
fn field(file: &Path, name: &str) -> String {
    let text = fs::read_to_string(file).unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or("")
        .to_string()
}

fn owner_field(dir: &Path, name: &str) -> String {
    field(&dir.join("owner"), name)
}

fn describe(lock: &Path) -> String {
    let text = fs::read_to_string(lock.join("owner")).unwrap_or_default();
    match text.lines().next() {
        Some(l) if !l.is_empty() => l.to_string(),
        _ => "unknown owner".into(),
    }
}

fn alive(pid: &str) -> bool {
    pid.parse::<i32>()
        .ok()
        .and_then(Pid::from_raw)
        .is_some_and(|p| test_kill_process(p).is_ok())
}

/// Owner pid on this host that no longer exists.
fn is_stale(dir: &Path) -> bool {
    let pid = owner_field(dir, "pid");
    !pid.is_empty() && owner_field(dir, "host") == hostname() && !alive(&pid)
}

/// A reap guard is stale when its owner is gone or it outlived the reap section.
fn guard_stale(guard: &Path) -> bool {
    if is_stale(guard) {
        return true;
    }
    let started = owner_field(guard, "started");
    if !started.is_empty() && started.bytes().all(|b| b.is_ascii_digit()) {
        return started
            .parse::<i64>()
            .is_ok_and(|s| epoch().as_secs() as i64 - s > GUARD_TTL);
    }
    owner_field(guard, "pid").is_empty()
        && fs::metadata(guard)
            .and_then(|m| m.modified())
            .is_ok_and(|m| m.elapsed().is_ok_and(|a| a.as_secs() > GUARD_TTL as u64))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Serialised by a second mkdir lock so two waiters cannot remove a fresh lock.
fn reap_stale(lock: &Path) -> bool {
    let guard = with_suffix(lock, ".reap");
    if fs::create_dir(&guard).is_err() {
        if !guard_stale(&guard) {
            return false;
        }
        let _ = fs::remove_dir_all(&guard);
        if fs::create_dir(&guard).is_err() {
            return false;
        }
    }
    let _ = fs::write(
        guard.join("owner"),
        format!(
            "pid={}\nhost={}\nstarted={}\n",
            std::process::id(),
            hostname(),
            epoch().as_secs()
        ),
    );
    let mut reaped = false;
    if lock.is_dir() && is_stale(lock) {
        eprintln!(
            "zen-lock: taking over stale lock: {} (pid {} gone)",
            describe(lock),
            owner_field(lock, "pid")
        );
        let _ = fs::remove_dir_all(lock);
        reaped = true;
    }
    let _ = fs::remove_dir_all(&guard);
    reaped
}

/// A ticket is stale when its pid is gone on this host, or it is unreadable.
fn ticket_stale(ticket: &Path) -> bool {
    let pid = field(ticket, "pid");
    pid.is_empty() || (field(ticket, "host") == hostname() && !alive(&pid))
}

/// Tickets in arrival order.
fn tickets(queue: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(queue)
        .map(|d| {
            d.flatten()
                .filter(|e| {
                    e.file_name()
                        .as_encoded_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_digit)
                })
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

/// One line of at most 200 characters.
fn one_line(cmd: &str) -> String {
    cmd.replace(['\t', '\n'], " ").chars().take(200).collect()
}

fn hidden(ticket: &Path) -> PathBuf {
    let name = ticket.file_name().unwrap_or_default();
    let mut dot = OsString::from(".");
    dot.push(name);
    ticket.with_file_name(dot)
}

fn enqueue(queue: &Path, cmdline: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(queue)?;
    let pid = std::process::id();
    let ticket = queue.join(format!("{:016}.{pid}", epoch().as_micros()));
    let tmp = hidden(&ticket);
    fs::write(
        &tmp,
        format!(
            "session={}\npid={pid}\nhost={}\nstarted={}\ncmd={}\n",
            session(),
            hostname(),
            epoch().as_secs(),
            one_line(cmdline)
        ),
    )?;
    fs::rename(&tmp, &ticket)?;
    Ok(ticket)
}

/// True when `mine` is the oldest live ticket; prunes dead ones on the way.
fn is_head(queue: &Path, mine: &Path) -> bool {
    for t in tickets(queue) {
        if t == mine {
            return true;
        }
        if !t.exists() {
            continue;
        }
        if ticket_stale(&t) {
            let _ = fs::remove_file(&t);
            continue;
        }
        return false;
    }
    false
}

/// What this run holds; dropped on every exit path.
struct Holding {
    lock: Option<PathBuf>,
    ticket: Option<PathBuf>,
}

impl Holding {
    fn drop_ticket(&mut self) {
        if let Some(t) = self.ticket.take() {
            let _ = fs::remove_file(&t);
            let _ = fs::remove_file(hidden(&t));
        }
    }
}

impl Drop for Holding {
    fn drop(&mut self) {
        // Never remove a lock someone else holds; an owner file not yet written is ours.
        if let Some(lock) = self.lock.take() {
            let pid = owner_field(&lock, "pid");
            if pid.is_empty() || pid == std::process::id().to_string() {
                let _ = fs::remove_dir_all(&lock);
            }
        }
        self.drop_ticket();
    }
}

#[derive(Default)]
struct Signalled {
    signal: Option<i32>,
    group: Option<Pid>,
}

fn forward(group: Pid, signal: i32) {
    let signal = match signal {
        SIGINT => Signal::INT,
        SIGHUP => Signal::HUP,
        _ => Signal::TERM,
    };
    let _ = kill_process_group(group, signal);
}

type Shared = Arc<Mutex<Signalled>>;

fn locked(shared: &Shared) -> std::sync::MutexGuard<'_, Signalled> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records INT, TERM and HUP and passes them on to the command's process group.
fn watch_signals() -> io::Result<Shared> {
    let shared = Shared::default();
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    let theirs = shared.clone();
    std::thread::spawn(move || {
        for signal in signals.forever() {
            let mut state = locked(&theirs);
            state.signal = Some(signal);
            if let Some(group) = state.group {
                forward(group, signal);
            }
        }
    });
    Ok(shared)
}

fn status_of(name: &str) -> i32 {
    let lock = base().join(format!("{name}.lock"));
    if lock.is_dir() {
        match fs::read(lock.join("owner")) {
            Ok(owner) => zen_core::out::print(&String::from_utf8_lossy(&owner)),
            Err(_) => say("held, no owner file"),
        }
        if is_stale(&lock) {
            say(&format!("stale: pid {} is gone", owner_field(&lock, "pid")));
        }
    } else {
        say("free");
    }
    let mut n = 0;
    for t in tickets(&base().join(format!("{name}.queue"))) {
        if !t.exists() || ticket_stale(&t) {
            continue;
        }
        n += 1;
        if n == 1 {
            say("queue:");
        }
        let started: i64 = field(&t, "started").parse().unwrap_or(0);
        let who = field(&t, "session");
        say(&format!(
            "  {n}. {} waiting {}s: {}",
            if who.is_empty() { "-" } else { &who },
            epoch().as_secs() as i64 - started,
            field(&t, "cmd")
        ));
    }
    let guard = with_suffix(&lock, ".reap");
    if guard.is_dir() {
        let stale = if guard_stale(&guard) { " (stale)" } else { "" };
        say(&format!("reap guard present{stale}"));
    }
    0
}

fn break_lock(name: &str) -> i32 {
    let lock = base().join(format!("{name}.lock"));
    if lock.is_dir() {
        say(&format!(
            "zen-lock: breaking {name} held by: {}",
            describe(&lock)
        ));
    } else {
        say(&format!("zen-lock: {name} is not held"));
    }
    let _ = fs::remove_dir_all(with_suffix(&lock, ".reap"));
    let _ = fs::remove_dir_all(&lock);
    0
}

fn prune_logs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let old = e.metadata().is_ok_and(|m| {
            m.is_file()
                && m.modified()
                    .is_ok_and(|t| t.elapsed().is_ok_and(|a| a >= LOG_KEEP))
        });
        if old && e.file_name().as_encoded_bytes().ends_with(b".log") {
            let _ = fs::remove_file(e.path());
        }
    }
}

fn new_log(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut seed = epoch().as_nanos() as u64 ^ (u64::from(std::process::id()) << 32);
    for _ in 0..100 {
        let tag = format!("{:06x}", seed & 0xff_ffff);
        let path = dir.join(format!("{name}-{stamp}.{tag}.log"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => seed += 1,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("no free log name"))
}

/// `date`'s default output, the first line of the hand-made locks.
fn date_line() -> String {
    Command::new("date")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
        .unwrap_or_default()
}

/// The last `TAIL_LINES` lines, reading the log backwards so a huge one costs little.
fn tail(log: &Path) -> io::Result<Vec<u8>> {
    let mut file = File::open(log)?;
    let mut start = file.seek(SeekFrom::End(0))?;
    let mut data = Vec::new();
    loop {
        let body = data.strip_suffix(b"\n").unwrap_or(&data);
        let cut = body
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, b)| **b == b'\n')
            .nth(TAIL_LINES - 1)
            .map(|(i, _)| i + 1);
        if let Some(cut) = cut {
            return Ok(data.split_off(cut));
        }
        if start == 0 {
            return Ok(data);
        }
        let step = start.min(TAIL_CHUNK);
        start -= step;
        file.seek(SeekFrom::Start(start))?;
        let mut chunk = vec![0; step as usize];
        file.read_exact(&mut chunk)?;
        chunk.append(&mut data);
        data = chunk;
    }
}

struct Run<'a> {
    name: &'a str,
    cmdline: String,
    waited: u64,
    log: PathBuf,
}

impl Run<'_> {
    /// Prints the log's tail and the summary line, and records the run.
    fn finish(&self, status: i32, ran: u64) {
        let data = tail(&self.log).unwrap_or_default();
        let mut out = io::stdout().lock();
        let _ = out.write_all(&data);
        if data.last().is_some_and(|b| *b != b'\n') {
            let _ = out.write_all(b"\n");
        }
        let _ = writeln!(
            out,
            "zen-lock: {} exit {status} · waited {}s · ran {ran}s · log {}",
            self.name,
            self.waited,
            self.log.display()
        );
        let _ = out.flush();
        // One write under PIPE_BUF, so concurrent writers never interleave.
        let line = format!(
            "{}\t{}\t{}\t{}\t{ran}\t{status}\t{}\n",
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
            self.name,
            session(),
            self.waited,
            one_line(&self.cmdline)
        );
        let _ = OpenOptions::new()
            .create(true)
            .append(true)
            .open(base().join("lock-stats.tsv"))
            .and_then(|mut f| f.write_all(line.as_bytes()));
    }
}

fn execute(name: &str, wait: u64, cmd: &[OsString]) -> io::Result<i32> {
    let base = base();
    fs::create_dir_all(base.join("lock-logs"))?;
    let cmdline = cmd.join(OsStr::new(" ")).to_string_lossy().into_owned();
    let lock = base.join(format!("{name}.lock"));
    let queue = base.join(format!("{name}.queue"));
    let poll = std::env::var("ZEN_LOCK_POLL")
        .ok()
        .and_then(|p| Duration::try_from_secs_f64(p.parse().ok()?).ok())
        .unwrap_or(Duration::from_secs(5));
    let signals = watch_signals()?;
    let mut holding = Holding {
        lock: None,
        ticket: None,
    };
    let ticket = enqueue(&queue, &cmdline)?;
    holding.ticket = Some(ticket.clone());
    let start = Instant::now();
    let mut last = String::new();
    while !(is_head(&queue, &ticket) && fs::create_dir(&lock).is_ok()) {
        if let Some(signal) = locked(&signals).signal {
            return Ok(128 + signal);
        }
        if reap_stale(&lock) {
            continue;
        }
        let holder = describe(&lock);
        if holder != last {
            eprintln!("zen-lock: waiting for {name}, held by: {holder}");
            last = holder;
        }
        if start.elapsed().as_secs() >= wait {
            eprintln!("zen-lock: timed out after {wait}s waiting for {name}");
            return Ok(EX_TIMEOUT);
        }
        // Short naps so a signal ends the wait at once.
        let until = Instant::now() + poll;
        while locked(&signals).signal.is_none() && Instant::now() < until {
            std::thread::sleep(poll.min(Duration::from_millis(100)));
        }
    }

    holding.lock = Some(lock.clone());
    holding.drop_ticket();
    let waited = start.elapsed().as_secs();
    prune_logs(&base.join("lock-logs"));
    let (log, file) = new_log(&base.join("lock-logs"), name)?;
    let who = match session() {
        s if s.is_empty() => "zen-lock".into(),
        s => s,
    };
    fs::write(
        lock.join("owner"),
        format!(
            "{who} {}\nsession={}\npid={}\nhost={}\nstarted={}\ncmd={cmdline}\n",
            date_line(),
            session(),
            std::process::id(),
            hostname(),
            epoch().as_secs()
        ),
    )?;
    if let Some(signal) = locked(&signals).signal {
        return Ok(128 + signal);
    }

    let run = Run {
        name,
        cmdline,
        waited,
        log,
    };
    let began = Instant::now();
    // Its own process group, so a forwarded signal reaches the whole command tree.
    let spawned = Command::new(&cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::inherit())
        .stdout(file.try_clone()?)
        .stderr(file.try_clone()?)
        .process_group(0)
        .spawn();
    let status = match spawned {
        Ok(mut child) => {
            let group = Pid::from_raw(child.id() as i32);
            {
                let mut state = locked(&signals);
                state.group = group;
                if let (Some(signal), Some(group)) = (state.signal, group) {
                    forward(group, signal);
                }
            }
            let exit = child.wait()?;
            let mut state = locked(&signals);
            state.group = None;
            match state.signal {
                Some(signal) => 128 + signal,
                None => exit
                    .code()
                    .unwrap_or_else(|| 128 + exit.signal().unwrap_or(0)),
            }
        }
        Err(e) => {
            let (status, why) = if e.kind() == io::ErrorKind::NotFound {
                (127, "command not found".to_string())
            } else {
                (126, e.to_string())
            };
            let _ = writeln!(&file, "zen-lock: {}: {why}", cmd[0].to_string_lossy());
            status
        }
    };
    run.finish(status, began.elapsed().as_secs());
    Ok(status)
}

fn run_args(name: &str, rest: &[OsString]) -> i32 {
    let mut wait = Some(DEFAULT_WAIT);
    let mut i = 0;
    while i < rest.len() {
        match rest[i].to_str() {
            Some("--wait") if i + 1 < rest.len() => {
                wait = rest[i + 1]
                    .to_str()
                    .filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()))
                    .map(|w| w.parse().unwrap_or(u64::MAX));
                i += 2;
            }
            Some("--") => {
                i += 1;
                break;
            }
            _ => return usage(),
        }
    }
    let cmd = &rest[i..];
    let Some(wait) = wait.filter(|_| !cmd.is_empty()) else {
        return usage();
    };
    if !valid_name(name) {
        return bad_name(name);
    }
    execute(name, wait, cmd).unwrap_or_else(|e| {
        eprintln!("zen-lock: {e}");
        1
    })
}

fn bad_name(name: &str) -> i32 {
    eprintln!("zen-lock: invalid lock name '{name}'");
    2
}

pub fn run(args: Vec<OsString>) -> i32 {
    let Some(first) = args.first().map(|a| a.to_string_lossy().into_owned()) else {
        return usage();
    };
    match first.as_str() {
        "-h" | "--help" => usage(),
        "status" | "break" => {
            if args.len() != 2 {
                return usage();
            }
            let name = args[1].to_string_lossy();
            if !valid_name(&name) {
                bad_name(&name)
            } else if first == "status" {
                status_of(&name)
            } else {
                break_lock(&name)
            }
        }
        _ => run_args(&first, &args[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_crosses_chunks() {
        let path = std::env::temp_dir().join(format!("zen-tail-{}", std::process::id()));
        // Lines long enough that 40 of them span several chunks.
        let line = |i: usize| format!("{i} {}\n", "x".repeat(5000));
        for count in [0, 39, 40, 41, 100] {
            let all: String = (0..count).map(line).collect();
            let want: String = (count.saturating_sub(40)..count).map(line).collect();
            assert!(fs::write(&path, &all).is_ok());
            assert_eq!(tail(&path).unwrap_or_default(), want.as_bytes(), "{count}");
        }
        let _ = fs::remove_file(&path);
    }
}
