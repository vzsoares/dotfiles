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

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone};
use regex::Regex;
use serde_json::Value;
use zen_am::{Session, agent_manager, field};
use zen_core::out::print;
use zen_core::{paths, py};

mod switch;

const USAGE: &str = "usage: zen-resume-watch [--once]
       zen-resume-watch switch <session>

  every minute   a session named chief that is not archived gets
                 `agent-manager revive` (at most once per 5 min) when two
                 readings some seconds apart say it is dead and tmux says it
                 has no pane;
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
     ZEN_RESUME_RECHECK_WAIT  seconds between the two readings before a
                            revive (default 10)
";

const MAX_RETRIES: i64 = 3;
/// A stop whose reset is further back than this is not resumed.
const STALE: TimeDelta = TimeDelta::hours(12);
/// Between two revives of chief, and between two equal lines on why not.
const REVIVE_EVERY: Duration = Duration::from_secs(300);
const TMUX_TIMEOUT: Duration = Duration::from_secs(30);
const CONTINUE_MSG: &str = "The Claude usage limit has reset. Continue exactly where you left off.";

static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(usage|claude|5-hour|weekly|session) limit (reached|hit)|hit your (\S+ ){0,3}limit|limit will reset at|limit reached.{0,40}reset",
    )
    .expect("static pattern")
});

static RESET_AT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bresets?(?:\s+at)?\s+(?:([A-Z][a-z]{2}) (\d{1,2}) at )?(\d{1,2})(?::(\d{2}))?\s*([ap])m(?:\s*\(([^)]+)\))?",
    )
    .expect("static pattern")
});

static MODEL_LIMIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)hit your ((?:\S+ ){0,3})limit").expect("static pattern"));

/// The seen keys, the pending retries and the waits for a reset time; files under ZEN_RESUME_STATE when
/// set, memory otherwise.
struct Store {
    dir: Option<PathBuf>,
    seen: Vec<String>,
    pending: Vec<String>,
    waiting: Vec<String>,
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
                "waiting" => self.waiting.clone(),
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
                "waiting" => self.waiting = lines.to_vec(),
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
    last_revive: Option<Instant>,
    /// The last line on why chief was not revived.
    left_alone: Option<(String, Instant)>,
    recheck_wait: Duration,
    probe_wait: String,
    store: Store,
}

/// The seconds `var` holds; `default` when it is unset or no number.
fn seconds(var: &str, default: f64) -> Duration {
    let set = std::env::var(var).ok().and_then(|v| v.parse::<f64>().ok());
    Duration::from_secs_f64(set.unwrap_or(default).clamp(0.0, 86400.0))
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

fn unarchived_sessions() -> Vec<Session> {
    let (_, out) = agent_manager(&["sessions", "--json"]);
    let mut rows = session_rows(&out).unwrap_or_default();
    rows.retain(|s| !py::truthy(s.get("archived")));
    rows
}

fn is_claude(s: &Session) -> bool {
    field(s, "tool") == "claude"
}

fn id_of(s: &Session) -> String {
    s.get("id").map(py::str_of).unwrap_or_default()
}

fn running_sessions() -> Vec<String> {
    let rows = unarchived_sessions();
    let running = rows
        .iter()
        .filter(|s| is_claude(s) && py::truthy(s.get("running")));
    running.map(id_of).collect()
}

/// The ids and statuses of the sessions named chief that are listed with no
/// pane; none while another chief runs, since a second one would stop every
/// message to chief. A sleeping one counts as dead: zen-chief does not wake it.
fn stopped_chiefs() -> Vec<(String, String)> {
    let mut chiefs = unarchived_sessions();
    chiefs.retain(|s| field(s, "name") == "chief");
    if chiefs.iter().any(|s| py::truthy(s.get("running"))) {
        return Vec::new();
    }
    let status = |s: &Session| {
        let asleep = py::truthy(s.get("sleeping"));
        if asleep { "dead" } else { field(s, "status") }.to_owned()
    };
    let stopped = chiefs.iter().filter(|s| is_claude(s));
    stopped.map(|s| (id_of(s), status(s))).collect()
}

/// Asks tmux itself whether the session has a pane: agent-manager's list comes
/// from a cached one. `Err` when tmux gives no clear answer.
fn has_pane(id: &str) -> Result<bool, String> {
    let socket = std::env::var("NANDUTI_TMUX_SOCKET").ok();
    let socket = socket.filter(|s| !s.is_empty());
    let mut cmd = Command::new("tmux");
    cmd.args(["-L", socket.as_deref().unwrap_or("agentmgr")])
        .args(["has-session", "-t", &format!("=am_{id}")])
        .stdin(Stdio::null());
    match zen_am::run(&mut cmd, Some(TMUX_TIMEOUT)) {
        Ok(out) if out.code == 0 => Ok(true),
        Ok(out) if tmux_says_gone(&out.stderr) => Ok(false),
        Ok(out) if out.stderr.trim().is_empty() => Err(format!("exit {}", out.code)),
        Ok(out) => Err(one_line(&out.stderr)),
        Err(zen_am::RunError::TimedOut) => Err(format!("no answer in {}s", TMUX_TIMEOUT.as_secs())),
        Err(zen_am::RunError::NotFound) => Err("tmux not found".into()),
    }
}

/// The session, or the whole server, is not there.
fn tmux_says_gone(stderr: &str) -> bool {
    stderr.contains("can't find session")
        || stderr.contains("no server running on ")
        || (stderr.contains("error connecting to ") && stderr.contains("No such file or directory"))
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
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

/// What a session's transcript says.
enum Stop {
    NoTranscript,
    /// It does not end on a limit stop: its screen only quotes the text.
    Moved,
    Limit(Limit),
}

struct Limit {
    /// The stop's own timestamp, and the same as a time.
    at: String,
    since: Option<DateTime<Local>>,
    /// One model's limit, which the probe does not see.
    model: bool,
    /// The reset time the error names, unless it is in another machine's zone.
    reset: Option<DateTime<Local>>,
    zone: Option<String>,
}

fn limit_stop(id: &str) -> Stop {
    let (_, out) = agent_manager(&["sessions", "--json"]);
    let rows = session_rows(&out).unwrap_or_default();
    let Some(conversation) = rows
        .iter()
        .find(|s| field(s, "id") == id)
        .map(|s| field(s, "agent_session_id"))
        .filter(|c| !c.is_empty())
    else {
        return Stop::NoTranscript;
    };
    let root = std::env::var_os("ZEN_CLAUDE_PROJECTS")
        .filter(|v| !v.is_empty())
        .map_or_else(|| paths::home().join(".claude/projects"), PathBuf::from);
    let file = format!("{conversation}.jsonl");
    let mut found = false;
    let mut stop = None;
    for dir in fs::read_dir(root).into_iter().flatten().flatten() {
        if let Ok(bytes) = fs::read(dir.path().join(&file)) {
            found = true;
            stop = ending_stop(&String::from_utf8_lossy(&bytes)).or(stop);
        }
    }
    let Some(row) = stop else {
        return if found {
            Stop::Moved
        } else {
            Stop::NoTranscript
        };
    };
    let content = &row["message"]["content"];
    let text = content.as_str().or_else(|| content[0]["text"].as_str());
    let at = row["timestamp"].as_str().unwrap_or("-");
    Stop::Limit(read_limit(text.unwrap_or(""), at))
}

fn read_limit(text: &str, at: &str) -> Limit {
    let since = DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|t| t.with_timezone(&Local));
    let model = MODEL_LIMIT.captures(text).is_some_and(|c| {
        let words = c[1].trim().to_lowercase();
        !["", "5-hour", "session", "weekly", "usage"].contains(&words.as_str())
    });
    let zone = RESET_AT
        .captures(text)
        .and_then(|c| c.get(6))
        .map(|z| z.as_str().to_string())
        .filter(|z| local_zone().as_ref() != Some(z));
    let reset = since.filter(|_| zone.is_none()).and_then(|t| {
        let found = reset_at(text, t.naive_local())?;
        // A time daylight saving skips lands an hour on.
        let on = |t| Local.from_local_datetime(&t).earliest();
        on(found).or_else(|| on(found + TimeDelta::hours(1)))
    });
    Limit {
        at: at.into(),
        since,
        model,
        reset,
        zone,
    }
}

/// This machine's zone name, as `TZ` or /etc/localtime give it.
fn local_zone() -> Option<String> {
    let set = std::env::var("TZ").ok();
    let set = set.map(|z| z.trim_start_matches(':').to_string());
    set.filter(|z| !z.is_empty()).or_else(|| {
        let file = fs::canonicalize("/etc/localtime").ok()?;
        let file = file.to_string_lossy().into_owned();
        file.split_once("zoneinfo/").map(|(_, z)| z.to_string())
    })
}

/// The transcript's last message when it is a limit stop.
fn ending_stop(transcript: &str) -> Option<Value> {
    transcript
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|row| {
            matches!(row["type"].as_str(), Some("user" | "assistant"))
                && row["isSidechain"] != true
                && row["isMeta"] != true
        })
        .filter(|row| row["isApiErrorMessage"] == true && row["error"] == "rate_limit")
}

/// The "resets [Nov 24 at] 4[:30]pm" that follows a stop at `stopped`.
fn reset_at(text: &str, stopped: NaiveDateTime) -> Option<NaiveDateTime> {
    let found = RESET_AT.captures(text)?;
    let number = |i| {
        found
            .get(i)
            .map_or(Some(0), |m| m.as_str().parse::<u32>().ok())
    };
    let half = if &found[5] == "p" { 12 } else { 0 };
    let time = NaiveTime::from_hms_opt(number(3)? % 12 + half, number(4)?, 0)?;
    if let Some(month) = found.get(1) {
        let months = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec";
        let month = months.split(' ').position(|m| m == month.as_str())?;
        let month = u32::try_from(month).ok()? + 1;
        let on = |year| NaiveDate::from_ymd_opt(year, month, number(2)?).map(|d| d.and_time(time));
        let at = on(stopped.year())?;
        if at < stopped - TimeDelta::days(1) {
            on(stopped.year() + 1)
        } else {
            Some(at)
        }
    } else {
        let at = stopped.date().and_time(time);
        // The stop may be stamped just after its own reset minute.
        if stopped - at > TimeDelta::minutes(5) {
            Some(at + TimeDelta::days(1))
        } else {
            Some(at)
        }
    }
}

fn only_quotes_limit(id: &str) -> bool {
    matches!(limit_stop(id), Stop::Moved)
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
    /// Revives chief only when nothing speaks for a live one: a revive types
    /// into the pane it finds.
    fn revive_chief(&mut self) {
        if self.last_revive.is_some_and(|t| t.elapsed() < REVIVE_EVERY) {
            return;
        }
        let Some((id, _)) = stopped_chiefs().into_iter().next() else {
            return;
        };
        thread::sleep(self.recheck_wait);
        let again = stopped_chiefs().into_iter().find(|(i, _)| *i == id);
        let why = match again.as_ref().map(|(_, status)| status.as_str()) {
            None => "the next reading did not say so".to_string(),
            Some("" | "dead") => match has_pane(&id) {
                Ok(false) => String::new(),
                Ok(true) => "tmux still has its pane".into(),
                Err(e) => format!("tmux does not say whether its pane is gone ({e})"),
            },
            Some(status) => format!("its status is {status}"),
        };
        if !why.is_empty() {
            return self.leave_chief(format!(
                "chief {id} read as not running, but {why}: left alone"
            ));
        }
        self.last_revive = Some(Instant::now());
        match run_merged("agent-manager", &["revive", &id]) {
            Some((0, _)) => say(&format!("chief {id} was dead: revived")),
            failed => {
                let why = match failed {
                    None => "agent-manager not found".into(),
                    Some((rc, out)) if out.trim().is_empty() => format!("exit {rc}"),
                    Some((_, out)) => one_line(&out),
                };
                say(&format!(
                    "chief {id} read as dead twice, and revive failed: {why}; trying again in 5 min"
                ));
            }
        }
    }

    /// Says why chief was not revived, the same line at most once per 5 min.
    fn leave_chief(&mut self, line: String) {
        let said = self.left_alone.as_ref();
        if said.is_some_and(|(l, at)| *l == line && at.elapsed() < REVIVE_EVERY) {
            return;
        }
        say(&line);
        self.left_alone = Some((line, Instant::now()));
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
        let running = running_sessions();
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
            } else if self.attempt(id) {
                // Sent, or nothing left to send.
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
        self.resume_waiting();
        let mut limited: Vec<String> = Vec::new();
        let mut tails: Vec<String> = Vec::new();
        let offers = switch::enabled();
        self.find_limited(offers, &mut limited, &mut tails);
        if limited.is_empty() {
            return;
        }
        if limit_cleared() {
            let mut ignored = Vec::new();
            for id in limited {
                // An offered session was confirmed limited by an earlier run.
                let waited = offers && switch::offered(&id).is_some();
                self.dispose(&id, offers, waited, &mut ignored);
            }
            if !ignored.is_empty() {
                say(&format!(
                    "limit text in {}, but the probe passed: ignored",
                    ignored.join(" ")
                ));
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
            self.dispose(&id, offers, true, &mut Vec::new());
        }
    }

    /// What to do about one limited session; `waited` after a confirmed limit.
    fn dispose(&mut self, id: &str, offers: bool, waited: bool, ignored: &mut Vec<String>) {
        let limit = match limit_stop(id) {
            Stop::Limit(limit) => limit,
            Stop::Moved => {
                say(&format!("{id} moved on since the limit: not messaged"));
                return;
            }
            Stop::NoTranscript if waited => return self.resume_now(id, offers),
            Stop::NoTranscript => return ignored.push(id.into()),
        };
        if self.answered(id, &limit.at) {
            return;
        }
        let now = Local::now();
        let stale = limit.reset.or(limit.since).is_some_and(|t| now - t > STALE);
        let due = limit.reset.map(|t| t + TimeDelta::seconds(60));
        if let Some(since) = limit.since.filter(|_| stale) {
            let hours = (now - since).num_hours();
            let line = format!("stopped {hours}h ago, not resumed: it needs you");
            self.tell(id, &limit.at, &line);
        } else if waited && !limit.model {
            self.resume_now(id, offers);
        } else if let Some(zone) = &limit.zone {
            let line = format!(
                "stopped on a limit that resets on {zone} time, not this machine's: it needs you"
            );
            self.tell(id, &limit.at, &line);
        } else if let (Some(due), Some(reset)) = (due, limit.reset) {
            if due > now {
                self.defer(id, due, reset);
            } else {
                self.resume_now(id, offers);
            }
        } else {
            let line =
                "stopped on a limit the probe does not see and shows no reset time: it needs you";
            self.tell(id, &limit.at, line);
        }
    }

    /// Says a line about a stop once.
    fn tell(&mut self, id: &str, at: &str, line: &str) {
        let key = format!("told {id} {at}");
        if !self.store.read("seen").contains(&key) {
            self.store.append("seen", key);
            say(&format!("{id} {line}"));
        }
    }

    /// Whether this stop already got its "Continue".
    fn answered(&self, id: &str, at: &str) -> bool {
        at != "-" && self.store.read("seen").contains(&format!("sent {id} {at}"))
    }

    fn resume_now(&mut self, id: &str, offers: bool) {
        if offers {
            self.resume_unless_moved(id);
        } else {
            self.resume(id);
        }
    }

    /// Waiting lines are `<id> <due epoch>`.
    fn defer(&mut self, id: &str, due: DateTime<Local>, reset: DateTime<Local>) {
        let line = format!("{id} {}", due.timestamp());
        let mut lines = self.store.read("waiting");
        if lines.contains(&line) {
            return;
        }
        lines.retain(|l| !l.starts_with(&format!("{id} ")));
        lines.push(line);
        self.store.write("waiting", &lines);
        let shown = if reset.date_naive() == Local::now().date_naive() {
            reset.format("%H:%M")
        } else {
            reset.format("%b %d %H:%M")
        };
        say(&format!(
            "{id} stopped on a limit the probe does not see; it resets at {shown}: resuming then"
        ));
    }

    fn resume_waiting(&mut self) {
        let lines = self.store.read("waiting");
        if lines.is_empty() {
            return;
        }
        let running = running_sessions();
        if running.is_empty() {
            return;
        }
        let now = Local::now().timestamp();
        let offers = switch::enabled();
        let due = |line: &&String| {
            let at = line.split_whitespace().nth(1);
            at.and_then(|t| t.parse::<i64>().ok())
                .is_none_or(|t| t <= now)
        };
        for line in lines.iter().filter(due) {
            let Some(id) = line.split_whitespace().next() else {
                continue;
            };
            let mut left = self.store.read("waiting");
            left.retain(|l| l != line);
            self.store.write("waiting", &left);
            if !running.iter().any(|r| r == id) {
                say(&format!("dropped {id}: not running"));
                continue;
            }
            // Looked at again: a newer stop is waited for.
            let mut ignored = Vec::new();
            self.dispose(id, offers, false, &mut ignored);
            // Its transcript is gone: the wait was for a confirmed stop.
            if !ignored.is_empty() {
                self.resume_now(id, offers);
            }
        }
    }

    /// Appends each running session newly showing a limit, and its screen tail.
    fn find_limited(&mut self, offers: bool, limited: &mut Vec<String>, tails: &mut Vec<String>) {
        for id in running_sessions() {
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

    /// Sends once for a stop, and not once the session has moved on; false
    /// when the send failed.
    fn attempt(&mut self, id: &str) -> bool {
        let at = match limit_stop(id) {
            Stop::Moved => {
                say(&format!("{id} moved on since the limit: not messaged"));
                return true;
            }
            Stop::Limit(limit) => limit.at,
            Stop::NoTranscript => "-".into(),
        };
        if self.answered(id, &at) {
            return true;
        }
        if !send_continue(id) {
            return false;
        }
        say(&format!("resumed {id}"));
        if at != "-" {
            self.store.append("seen", format!("sent {id} {at}"));
        }
        true
    }

    fn resume(&mut self, id: &str) {
        if !self.attempt(id) {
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
        for f in ["seen", "pending", "waiting"] {
            let _ = OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(f));
        }
    }
    let mut w = Watch {
        last_revive: None,
        left_alone: None,
        recheck_wait: seconds("ZEN_RESUME_RECHECK_WAIT", 10.0),
        probe_wait: std::env::var("ZEN_RESUME_PROBE_WAIT").unwrap_or_else(|_| "600".into()),
        store: Store {
            dir: state,
            seen: vec![],
            pending: vec![],
            waiting: vec![],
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
        let ends = |t: &str| ending_stop(t).is_some();
        assert!(ends(&format!(
            "{quoted}\n{stop}\n{aside}\n{note}\nnot json\n"
        )));
        for left in [quoted, other, "", &format!("{stop}\n{moved}")] {
            assert!(!ends(left), "{left}");
        }
    }

    #[test]
    fn a_reset_time_is_the_first_one_after_the_stop() {
        let at = |s: &str| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").ok();
        let Some(stopped) = at("2026-12-24 15:00") else {
            panic!("stamp")
        };
        for (text, due) in [
            ("resets 4pm (America/Sao_Paulo)", "2026-12-24 16:00"),
            ("resets 2:30pm", "2026-12-25 14:30"),
            // Stamped just after its own reset minute, and longer after.
            ("resets 2:55pm", "2026-12-24 14:55"),
            ("resets 2:54pm", "2026-12-25 14:54"),
            ("resets 12:20am", "2026-12-25 00:20"),
            ("resets Dec 26 at 4pm", "2026-12-26 16:00"),
            ("resets Jan 2 at 9am", "2027-01-02 09:00"),
        ] {
            assert_eq!(reset_at(text, stopped), at(due), "{text}");
        }
        assert_eq!(reset_at("You've hit your Opus limit", stopped), None);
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
