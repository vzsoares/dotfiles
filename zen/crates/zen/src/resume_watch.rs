//! zen-resume-watch: revives chief, resumes sessions a Claude usage limit
//! stopped, runs `zen-rotate tick` and backs up the cockpit's delivery scan
//! (port of scripts/resume-watch.sh).

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::thread;
use std::time::{Duration, Instant};

use chrono::Local;
use regex::Regex;
use serde_json::Value;
use zen_am::{Session, agent_manager, field};
use zen_core::out::print;
use zen_core::{paths, py};

mod switch;

const USAGE: &str = "usage: zen-resume-watch [--once]
       zen-resume-watch switch <session>

  every minute   a session named chief that is not archived and not running
                 gets `agent-manager revive` (at most once per 5 min);
                 `zen-rotate tick` runs (not while a confirmed usage limit
                 is waited out)
  every 5 min    running claude sessions whose screen tail shows a usage limit
                 are resumed once a `claude -p --model haiku` probe passes
                 (re-probed every 10 min); a failed send is retried at the
                 next 3 scans without a new probe;
                 `zen-inbox delivery scan` logs agent-manager's delivery
                 problems before its rows age out (the cockpit scans every
                 minute; this covers the cockpit being closed)

  switch <id>    move a session a usage limit stopped to Codex. Needs
                 `resume.limit_switch` true in zen.json (off by default); only
                 you, outside any agent session. The watcher prints the command
                 for each session that qualifies. The shell fallback has no
                 switch
  --once         one pass of each check, then exit
  -h, --help     show this help

Env: ZEN_RESUME_PROBE_WAIT  seconds between probes (default 600)
     ZEN_RESUME_STATE       dir for the seen/pending files, kept on exit
                            (default: a temp dir removed on exit)
";

const MAX_RETRIES: i64 = 3;
const CONTINUE_MSG: &str = "The Claude usage limit has reset. Continue exactly where you left off.";

static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(usage|claude|5-hour|weekly|session) limit (reached|hit)|hit your (\S+ ){0,3}limit|limit will reset at|limit reached.{0,40}reset",
    )
    .expect("static pattern")
});

/// The seen keys and the pending retries; files under ZEN_RESUME_STATE when
/// set, memory otherwise.
struct Store {
    dir: Option<PathBuf>,
    seen: Vec<String>,
    pending: Vec<String>,
}

impl Store {
    fn read(&self, name: &str) -> Vec<String> {
        match &self.dir {
            Some(d) => fs::read_to_string(d.join(name))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect(),
            None => match name {
                "seen" => self.seen.clone(),
                _ => self.pending.clone(),
            },
        }
    }

    fn write(&mut self, name: &str, lines: &[String]) {
        match &self.dir {
            Some(d) => {
                let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
                let _ = fs::write(d.join(name), text);
            }
            None => match name {
                "seen" => self.seen = lines.to_vec(),
                _ => self.pending = lines.to_vec(),
            },
        }
    }

    fn append(&mut self, name: &str, line: String) {
        let mut lines = self.read(name);
        lines.push(line);
        match &self.dir {
            Some(d) => {
                let f = OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(d.join(name));
                if let Ok(mut f) = f {
                    let _ = writeln!(f, "{}", lines.last().map_or("", String::as_str));
                }
            }
            None => self.write(name, &lines),
        }
    }
}

struct Watch {
    started: Instant,
    last_revive: i64,
    probe_wait: String,
    store: Store,
}

fn stamp() -> String {
    Local::now().format("%H:%M").to_string()
}

fn say(msg: &str) {
    print(&format!("{} {msg}\n", stamp()));
}

/// POSIX `cksum` of `data`.
fn cksum(data: &[u8]) -> u32 {
    let table: Vec<u32> = (0..256u32)
        .map(|i| {
            (0..8).fold(i << 24, |c, _| {
                if c & 0x8000_0000 != 0 {
                    (c << 1) ^ 0x04c1_1db7
                } else {
                    c << 1
                }
            })
        })
        .collect();
    let step = |crc: u32, b: u8| (crc << 8) ^ table[((crc >> 24) ^ u32::from(b)) as usize & 0xff];
    let mut crc = data.iter().fold(0, |c, &b| step(c, b));
    let mut n = data.len();
    while n != 0 {
        crc = step(crc, (n & 0xff) as u8);
        n >>= 8;
    }
    !crc
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Mode {
    Running,
    DeadChief,
}

/// The session list, or `{"sessions": [...]}`; None for anything else.
fn session_rows(out: &str) -> Option<Vec<Session>> {
    let rows = match serde_json::from_str::<Value>(out).ok()? {
        Value::Array(a) => a,
        Value::Object(mut o) => match o.remove("sessions") {
            Some(Value::Array(a)) => a,
            _ => return None,
        },
        _ => return None,
    };
    Some(
        rows.into_iter()
            .filter_map(|v| match v {
                Value::Object(o) => Some(o),
                _ => None,
            })
            .collect(),
    )
}

fn sessions_where(mode: Mode) -> Vec<String> {
    let (_, out) = agent_manager(&["sessions", "--json"]);
    let rows = session_rows(&out).unwrap_or_default();
    rows.iter()
        .filter(|s| !py::truthy(s.get("archived")) && field(s, "tool") == "claude")
        .filter(|s| match mode {
            Mode::Running => py::truthy(s.get("running")),
            Mode::DeadChief => field(s, "name") == "chief" && !py::truthy(s.get("running")),
        })
        .map(|s| s.get("id").map(py::str_of).unwrap_or_default())
        .collect()
}

/// stdout and stderr of a command merged, as `cmd 2>&1` gives them.
fn run_merged(program: &str, args: &[&str]) -> Option<(i32, String)> {
    let (mut reader, writer) = std::io::pipe().ok()?;
    let writer2 = writer.try_clone().ok()?;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::from(writer))
        .stderr(Stdio::from(writer2));
    let mut child = cmd.spawn().ok()?;
    drop(cmd);
    let mut buf = Vec::new();
    let _ = reader.read_to_end(&mut buf);
    let status = child.wait().ok()?;
    Some((
        zen_am::run::exit_code(&status),
        String::from_utf8_lossy(&buf).into_owned(),
    ))
}

fn limit_cleared() -> bool {
    run_merged(
        "claude",
        &["-p", "--model", "haiku", "Reply with the single word OK."],
    )
    .is_some_and(|(_, out)| out.lines().any(|l| l == "OK" || l == "OK."))
}

fn screen_tail(id: &str) -> String {
    let (_, out) = agent_manager(&["read", id]);
    let all: Vec<&str> = out.lines().collect();
    let tail = all[all.len().saturating_sub(15)..].join("\n");
    tail.trim_end_matches('\n').to_string()
}

/// Whether the session has a transcript that does not end on a limit stop: its
/// screen then only quotes the text.
fn only_quotes_limit(id: &str) -> bool {
    let (_, out) = agent_manager(&["sessions", "--json"]);
    let rows = session_rows(&out).unwrap_or_default();
    let Some(conversation) = rows
        .iter()
        .find(|s| field(s, "id") == id)
        .map(|s| field(s, "agent_session_id"))
        .filter(|c| !c.is_empty())
    else {
        return false;
    };
    let root = std::env::var_os("ZEN_CLAUDE_PROJECTS")
        .filter(|v| !v.is_empty())
        .map_or_else(|| paths::home().join(".claude/projects"), PathBuf::from);
    let file = format!("{conversation}.jsonl");
    let mut found = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|dir| fs::read(dir.path().join(&file)).ok())
        .peekable();
    found.peek().is_some() && !found.any(|bytes| ends_on_limit(&String::from_utf8_lossy(&bytes)))
}

fn ends_on_limit(transcript: &str) -> bool {
    transcript
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|row| {
            matches!(row["type"].as_str(), Some("user" | "assistant"))
                && row["isSidechain"] != true
                && row["isMeta"] != true
        })
        .is_some_and(|row| row["isApiErrorMessage"] == true && row["error"] == "rate_limit")
}

fn send_continue(id: &str) -> bool {
    let mut cmd = Command::new("agent-manager");
    cmd.args(["send", id, CONTINUE_MSG])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.status().is_ok_and(|s| s.success())
}

fn last_line(s: &str) -> &str {
    s.trim_end_matches('\n').lines().last().unwrap_or("")
}

fn offer_all(offers: bool, ids: &[String], tails: &[String]) {
    if offers && let Some(sessions) = switch::all_sessions() {
        for (id, tail) in ids.iter().zip(tails) {
            switch::offer(&sessions, id, tail);
        }
    }
}

impl Watch {
    fn revive_chief(&mut self) {
        let Some(id) = sessions_where(Mode::DeadChief).into_iter().next() else {
            return;
        };
        let secs = i64::try_from(self.started.elapsed().as_secs()).unwrap_or(i64::MAX);
        if secs - self.last_revive < 300 {
            return;
        }
        self.last_revive = secs;
        let mut cmd = Command::new("agent-manager");
        cmd.args(["revive", &id])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if cmd.status().is_ok_and(|s| s.success()) {
            say(&format!("chief {id} was dead: revived"));
        } else {
            say(&format!(
                "chief {id} is dead and revive failed; retrying in 5 min"
            ));
        }
    }

    /// A failing or missing zen-rotate never stops the watcher.
    fn rotate_tick(&self) {
        match run_merged("zen-rotate", &["tick"]) {
            None => say("zen-rotate tick failed (exit 127): zen-rotate: command not found"),
            Some((0, out)) => {
                let out = out.trim_end_matches('\n');
                if !out.is_empty() {
                    print(&format!("{out}\n"));
                }
            }
            Some((rc, out)) => say(&format!(
                "zen-rotate tick failed (exit {rc}): {}",
                last_line(&out)
            )),
        }
    }

    /// A failing or missing zen-inbox never stops the watcher.
    fn delivery_scan(&self) {
        match run_merged("zen-inbox", &["delivery", "scan"]) {
            None => say("zen-inbox delivery scan failed (exit 127): zen-inbox: command not found"),
            Some((0, _)) => {}
            Some((rc, out)) => say(&format!(
                "zen-inbox delivery scan failed (exit {rc}): {}",
                last_line(&out)
            )),
        }
    }

    /// Pending lines are `<id> <failed retries>`; the limit was already
    /// confirmed cleared, so retries skip the probe.
    fn retry_pending(&mut self) {
        let lines = self.store.read("pending");
        if lines.is_empty() {
            return;
        }
        let running = sessions_where(Mode::Running);
        if running.is_empty() {
            return;
        }
        let mut next = Vec::new();
        for line in &lines {
            let mut words = line.split_whitespace();
            let Some(id) = words.next() else { continue };
            let n: i64 = words.collect::<Vec<_>>().join(" ").parse().unwrap_or(0);
            if !running.iter().any(|r| r == id) {
                say(&format!("dropped {id}: not running"));
            } else if send_continue(id) {
                say(&format!("resumed {id}"));
            } else if n + 1 >= MAX_RETRIES {
                say(&format!("giving up on {id}"));
            } else {
                next.push(format!("{id} {}", n + 1));
            }
        }
        self.store.write("pending", &next);
    }

    fn scan_limits(&mut self) {
        self.retry_pending();
        let mut limited: Vec<String> = Vec::new();
        let mut tails: Vec<String> = Vec::new();
        let offers = switch::enabled();
        self.find_limited(offers, &mut limited, &mut tails);
        if limited.is_empty() {
            return;
        }
        if limit_cleared() {
            // An offered session was confirmed limited by an earlier run.
            let (due, ignored): (Vec<String>, Vec<String>) = limited
                .into_iter()
                .partition(|id| offers && switch::offered(id).is_some());
            if !ignored.is_empty() {
                say(&format!(
                    "limit text in {}, but the probe passed: ignored",
                    ignored.join(" ")
                ));
            }
            for id in due {
                self.resume_unless_moved(&id);
            }
            return;
        }
        let ids = limited.join(" ");
        say(&format!(
            "limit confirmed for {ids}; probing every {}s",
            self.probe_wait
        ));
        offer_all(offers, &limited, &tails);
        while !limit_cleared() {
            thread::sleep(Duration::from_secs_f64(
                self.probe_wait
                    .parse::<f64>()
                    .unwrap_or(0.0)
                    .clamp(0.0, 86400.0),
            ));
            self.revive_chief();
            self.find_added(offers, &mut limited, &mut tails);
        }
        say("limit cleared");
        self.find_added(offers, &mut limited, &mut tails);
        for id in limited {
            if offers {
                self.resume_unless_moved(&id);
            } else {
                self.resume(&id);
            }
        }
    }

    /// Appends each running session newly showing a limit, and its screen tail.
    fn find_limited(&mut self, offers: bool, limited: &mut Vec<String>, tails: &mut Vec<String>) {
        for id in sessions_where(Mode::Running) {
            if limited.contains(&id) {
                continue;
            }
            let tail = screen_tail(&id);
            if !LIMIT.is_match(&tail) || only_quotes_limit(&id) {
                // A leftover offer must not count for a later limit.
                if offers && !tail.is_empty() {
                    switch::withdraw(&id);
                }
                continue;
            }
            let key = format!("{id} {}", cksum(tail.as_bytes()));
            // A restart mid-wait must pick an offered session up again.
            if self.store.read("seen").contains(&key) && !(offers && switch::offered(&id).is_some())
            {
                continue;
            }
            self.store.append("seen", key);
            limited.push(id);
            tails.push(tail);
        }
    }

    /// [`Self::find_limited`] during a wait: the limit is already confirmed.
    fn find_added(&mut self, offers: bool, limited: &mut Vec<String>, tails: &mut Vec<String>) {
        let known = limited.len();
        self.find_limited(offers, limited, tails);
        if limited.len() > known {
            say(&format!(
                "limit confirmed for {}",
                limited[known..].join(" ")
            ));
            offer_all(offers, &limited[known..], &tails[known..]);
        }
    }

    /// Resumes `id` unless it moved off Claude, holding the lock `switch` takes.
    fn resume_unless_moved(&mut self, id: &str) {
        let _held = switch::lock(id);
        switch::withdraw(id);
        let Some(sessions) = switch::all_sessions() else {
            // The retry only messages running Claude sessions.
            self.queue(id);
            return;
        };
        match switch::by_id(&sessions, id) {
            Some(s) if field(s, "tool") != "claude" => {
                let (name, tool) = (field(s, "name"), field(s, "tool"));
                if py::truthy(s.get("running")) {
                    say(&format!("{name} ({id}) moved to {tool}: not messaged"));
                } else {
                    say(&format!(
                        "{name} ({id}) is on {tool} but not running: agent-manager revive {id}"
                    ));
                }
            }
            _ => self.resume(id),
        }
    }

    fn resume(&mut self, id: &str) {
        if send_continue(id) {
            say(&format!("resumed {id}"));
        } else {
            say(&format!("could not message {id}"));
            self.queue(id);
        }
    }

    fn queue(&mut self, id: &str) {
        let prefix = format!("{id} ");
        if !self
            .store
            .read("pending")
            .iter()
            .any(|l| l.starts_with(&prefix))
        {
            self.store.append("pending", format!("{id} 0"));
        }
    }
}

/// INT and TERM end the watcher with exit 0, as the script's `trap 'exit 0'` did.
fn exit_zero_on_signals() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    if let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGINT, SIGTERM]) {
        thread::spawn(move || {
            if signals.forever().next().is_some() {
                std::process::exit(0);
            }
        });
    }
}

pub fn run(args: Vec<OsString>) -> i32 {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let once = match args.first().map(String::as_str) {
        Some("-h" | "--help") => {
            print(USAGE);
            return 0;
        }
        None | Some("") => false,
        Some("switch") => match args.get(1..) {
            Some([flag]) if flag == "-h" || flag == "--help" => {
                print(USAGE);
                return 0;
            }
            Some([id]) if !id.is_empty() => return switch::run(id),
            _ => {
                eprint!("{USAGE}");
                return 2;
            }
        },
        Some("--once") => true,
        Some(_) => {
            eprint!("{USAGE}");
            return 2;
        }
    };
    let state = std::env::var("ZEN_RESUME_STATE")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    if let Some(dir) = &state {
        let _ = fs::create_dir_all(dir);
        for f in ["seen", "pending"] {
            let _ = OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(f));
        }
    }
    let mut w = Watch {
        started: Instant::now(),
        last_revive: -300,
        probe_wait: std::env::var("ZEN_RESUME_PROBE_WAIT").unwrap_or_else(|_| "600".into()),
        store: Store {
            dir: state,
            seen: vec![],
            pending: vec![],
        },
    };
    if once {
        w.revive_chief();
        w.scan_limits();
        w.rotate_tick();
        w.delivery_scan();
        return 0;
    }
    exit_zero_on_signals();
    print(&format!(
        "{} resume-watch started: chief revive check every minute, limit scan and delivery scan every 5\n",
        Local::now().format("%F %H:%M")
    ));
    let mut tick: u64 = 0;
    loop {
        w.revive_chief();
        if tick.is_multiple_of(5) {
            w.scan_limits();
        }
        w.rotate_tick();
        if tick.is_multiple_of(5) {
            w.delivery_scan();
        }
        tick += 1;
        thread::sleep(Duration::from_secs(60));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cksum_matches_posix() {
        // `printf '%s' hello | cksum` -> 3287646509
        assert_eq!(cksum(b"hello"), 3_287_646_509);
        assert_eq!(cksum(b""), 4_294_967_295);
    }

    #[test]
    fn only_a_conversation_ending_on_a_limit_stop_counts() {
        let stop = r#"{"type":"assistant","isApiErrorMessage":true,"error":"rate_limit"}"#;
        let quoted = r#"{"type":"assistant","message":{"content":"usage limit reached"}}"#;
        let other = r#"{"type":"assistant","isApiErrorMessage":true,"error":"server_error"}"#;
        let moved = r#"{"type":"user","message":{"content":"never mind"}}"#;
        let aside = r#"{"type":"user","isMeta":true}"#;
        let note = r#"{"type":"system"}"#;
        assert!(ends_on_limit(&format!(
            "{quoted}\n{stop}\n{aside}\n{note}\nnot json\n"
        )));
        for left in [quoted, other, "", &format!("{stop}\n{moved}")] {
            assert!(!ends_on_limit(left), "{left}");
        }
    }

    #[test]
    fn limit_pattern() {
        assert!(LIMIT.is_match("Claude usage limit reached"));
        assert!(LIMIT.is_match("You hit your limit"));
        assert!(LIMIT.is_match("5-hour limit hit"));
        for text in [
            "You've hit your 5-hour limit · resets 4pm (America/Sao_Paulo)",
            "You've hit your session limit · resets 12:20pm (America/Sao_Paulo)",
            "You've hit your Opus 5.6 limit · resets Nov 24 at 4pm (America/Sao_Paulo)",
            "You've hit your limit",
        ] {
            assert!(LIMIT.is_match(text), "{text}");
        }
        assert!(!LIMIT.is_match("all fine"));
        assert!(!LIMIT.is_match("hit your head on the upper shelf, no limit"));
    }
}
