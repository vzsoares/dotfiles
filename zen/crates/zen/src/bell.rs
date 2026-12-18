//! zen-bell: a feedback sound and notification unless the terminal that
//! triggered it is focused (port of scripts/bell.sh). Players, notifiers and
//! the focus probes stay external commands.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value;
use zen_core::config;
use zen_core::out::{fail, print};
use zen_core::paths::which;

const TOOL: &str = "zen-bell";
const MACOS: bool = cfg!(target_os = "macos");

#[derive(Default)]
struct Opts {
    volume: String,
    /// "1" plays while focused; any other non-empty value skips the config.
    force: String,
    notify_always: bool,
    chief: bool,
    sound: String,
    summary: String,
    body: String,
    urgency: String,
    timeout_ms: String,
}

pub fn run(args: Vec<OsString>) -> i32 {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let mut o = Opts {
        volume: env("ZEN_BELL_VOLUME"),
        force: env("ZEN_BELL_WHEN_FOCUSED"),
        ..Opts::default()
    };
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let slot = match arg {
            "-f" | "--force" => {
                o.force = "1".into();
                None
            }
            "-N" | "--notify-always" => {
                o.notify_always = true;
                None
            }
            "--chief" => {
                o.chief = true;
                None
            }
            "-v" | "--volume" => Some(&mut o.volume),
            "-n" | "--notify" => Some(&mut o.summary),
            "-b" | "--body" => Some(&mut o.body),
            "-u" | "--urgency" => Some(&mut o.urgency),
            "-t" | "--timeout" => Some(&mut o.timeout_ms),
            "-h" | "--help" => {
                print(include_str!("bell_help.txt"));
                return 0;
            }
            a if a.starts_with('-') => return fail(TOOL, &format!("unknown option {a}"), 2),
            a => {
                o.sound = a.into();
                None
            }
        };
        if let Some(slot) = slot {
            let Some(value) = args.get(i + 1) else {
                return fail(TOOL, &format!("{arg} needs a value"), 2);
            };
            *slot = value.clone();
            i += 1;
        }
        i += 1;
    }
    bell(o)
}

fn bell(mut o: Opts) -> i32 {
    if o.chief && !is_chief() {
        return 0;
    }
    let cfg = config::load().ok();
    let cfg = |key: &str| {
        cfg.as_ref()
            .and_then(|c| config::get_lines(c, &format!("bell.{key}")).ok())
            .unwrap_or_default()
            .join("\n")
    };
    let mut mute = false;
    let off = env("ZEN_BELL_OFF");
    if !off.is_empty() {
        if off == "1" {
            return 0;
        }
    } else if cfg("enabled") == "false" {
        if !o.chief {
            return 0;
        }
        mute = true;
    }
    if o.volume.is_empty() {
        o.volume = cfg("volume");
    }
    if o.volume.is_empty() {
        o.volume = "0.4".into();
    }
    if o.force.is_empty() {
        o.force = if cfg("whenFocused") == "true" {
            "1"
        } else {
            "0"
        }
        .into();
    }
    if o.sound.is_empty() {
        return fail(TOOL, "no sound given (try: zen-bell complete)", 2);
    }
    let sound = sound_path(&o.sound);

    // Inside tmux the bell flags the window; tmux keeps it from the emulator.
    if !env("TMUX").is_empty()
        && let Ok(mut tty) = OpenOptions::new().write(true).open("/dev/tty")
    {
        let _ = tty.write_all(b"\x07");
    }

    let is_focused = o.force != "1" && focused();
    if !o.summary.is_empty() && (!is_focused || o.notify_always) {
        notify(&o);
    }
    if is_focused || mute {
        return 0;
    }
    play(&o.volume, &sound);
    0
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// Bare names resolve against the platform theme; absolute paths stay.
fn sound_path(sound: &str) -> String {
    if sound.starts_with('/') {
        return sound.into();
    }
    if MACOS {
        let name = match sound {
            "complete" => "Glass",
            "dialog-error" => "Basso",
            "window-attention" => "Ping",
            other => other,
        };
        let path = format!("/System/Library/Sounds/{name}");
        if path.ends_with(".aiff") {
            path
        } else {
            path + ".aiff"
        }
    } else {
        let path = format!("/usr/share/sounds/freedesktop/stereo/{sound}");
        if path.ends_with(".oga") {
            path
        } else {
            path + ".oga"
        }
    }
}

/// stdout of a successful command, trailing newlines trimmed as `$(...)` does.
fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .trim_end_matches('\n')
            .to_string()
    })
}

/// True when $AGENT_MANAGER_SESSION_ID is the live, unarchived session "chief".
fn is_chief() -> bool {
    let sid = env("AGENT_MANAGER_SESSION_ID");
    if sid.is_empty() || which("agent-manager").is_none() {
        return false;
    }
    output("agent-manager", &["sessions", "--json"])
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .is_some_and(|data| chief_in(&data, &sid))
}

/// Python's `any(...)` over the rows: a non-object row before a match fails it.
fn chief_in(data: &Value, sid: &str) -> bool {
    let rows = match data {
        Value::Array(rows) => rows,
        Value::Object(m) => match m.get("sessions") {
            None => return false,
            Some(Value::Array(rows)) => rows,
            Some(_) => return false,
        },
        _ => return false,
    };
    for row in rows {
        let Value::Object(s) = row else { return false };
        if s.get("id").and_then(Value::as_str) == Some(sid)
            && s.get("name").and_then(Value::as_str) == Some("chief")
            && !s.get("archived").is_some_and(truthy)
        {
            return true;
        }
    }
    false
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

// --- focus detection: any uncertainty means "not focused", so the sound plays.

fn focused() -> bool {
    let Some(anchor) = anchor_pid() else {
        return false;
    };
    if MACOS {
        // lsappinfo needs no Automation permission, unlike System Events.
        let asn = output("lsappinfo", &["front"]).unwrap_or_default();
        let Some(front) = output("lsappinfo", &["info", "-only", "name", &asn]) else {
            return false;
        };
        let front = front
            .split_once('=')
            .map_or(front.as_str(), |(_, v)| v)
            .replace('"', "");
        let Some(mine) = app_of(&anchor) else {
            return false;
        };
        return front.eq_ignore_ascii_case(&mine);
    }
    if env("DISPLAY").is_empty() || which("xdotool").is_none() {
        return false;
    }
    match output("xdotool", &["getactivewindow", "getwindowpid"]) {
        Some(fpid) if is_number(&fpid) => is_ancestor(&anchor, &fpid),
        _ => false,
    }
}

fn is_number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The pid inside the terminal window: this process, or inside tmux the tmux
/// client; `None` when the tmux pane is not the visible one.
fn anchor_pid() -> Option<String> {
    if env("TMUX").is_empty() {
        return Some(std::process::id().to_string());
    }
    let pane = env("TMUX_PANE");
    let visible = output(
        "tmux",
        &[
            "display-message",
            "-p",
            "-t",
            &pane,
            "#{&&:#{pane_active},#{window_active}}",
        ],
    )?;
    if visible != "1" {
        return None;
    }
    let anchor = output(
        "tmux",
        &["display-message", "-p", "-t", &pane, "#{client_pid}"],
    )?;
    is_number(&anchor).then_some(anchor)
}

fn ppid_of(pid: &str) -> Option<String> {
    if MACOS {
        return output("ps", &["-o", "ppid=", "-p", pid]).map(|o| o.replace(' ', ""));
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    ppid_from_stat(&stat)
}

/// "pid (comm) state ppid ...": comm may hold spaces and parens.
fn ppid_from_stat(stat: &str) -> Option<String> {
    let rest = stat.rsplit_once(") ").map_or(stat, |(_, r)| r);
    rest.split_whitespace().nth(1).map(str::to_string)
}

/// Is `target` the pid itself or one of its first 12 ancestors?
fn is_ancestor(pid: &str, target: &str) -> bool {
    let mut pid = pid.to_string();
    for _ in 0..12 {
        if pid.is_empty() || pid == "0" {
            return false;
        }
        if pid == target {
            return true;
        }
        match ppid_of(&pid) {
            Some(p) => pid = p,
            None => return false,
        }
    }
    false
}

/// The .app bundle name of the first ancestor running out of a bundle.
fn app_of(pid: &str) -> Option<String> {
    let mut pid = pid.to_string();
    for _ in 0..12 {
        if pid.is_empty() || pid == "0" || pid == "1" {
            return None;
        }
        let comm = output("ps", &["-o", "comm=", "-p", &pid])?;
        if let Some((bundle, _)) = comm.split_once(".app/Contents/MacOS/") {
            return Some(bundle.rsplit('/').next().unwrap_or(bundle).to_string());
        }
        pid = ppid_of(&pid)?;
    }
    None
}

// --- notify and play

fn notify(o: &Opts) {
    if MACOS {
        if which("terminal-notifier").is_some() {
            let body = if o.body.is_empty() {
                &o.summary
            } else {
                &o.body
            };
            quiet(
                "terminal-notifier",
                &["-title", &o.summary, "-message", body, "-group", "zen-bell"],
            );
        } else {
            // Sent as "Script Editor" in Notification Center; allow it there once.
            quiet(
                "osascript",
                &[
                    "-e",
                    "on run argv",
                    "-e",
                    "display notification (item 2 of argv) with title (item 1 of argv)",
                    "-e",
                    "end run",
                    "--",
                    &o.summary,
                    &o.body,
                ],
            );
        }
        return;
    }
    if which("notify-send").is_none() {
        return;
    }
    let mut args = Vec::new();
    if !o.urgency.is_empty() {
        args.push(format!("--urgency={}", o.urgency));
    }
    if !o.timeout_ms.is_empty() {
        args.push(format!("--expire-time={}", o.timeout_ms));
    }
    args.push(o.summary.clone());
    if !o.body.is_empty() {
        args.push(o.body.clone());
    }
    let _ = Command::new("notify-send").args(&args).status();
}

fn quiet(cmd: &str, args: &[&str]) {
    let _ = Command::new(cmd)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn play(volume: &str, sound: &str) {
    if MACOS {
        quiet("afplay", &["-v", volume, sound]);
        return;
    }
    let (player, volume) = if which("pw-play").is_some() {
        ("pw-play", volume.to_string())
    } else if which("paplay").is_some() {
        // paplay wants an integer 0-65536, pw-play a 0.0-1.0 float.
        (
            "paplay",
            ((awk_number(volume) * 65536.0) as i64).to_string(),
        )
    } else {
        return;
    };
    quiet(player, &[&format!("--volume={volume}"), sound]);
}

/// awk's string-to-number: the longest numeric prefix, else 0.
fn awk_number(s: &str) -> f64 {
    let s = s.trim_start();
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let mut end = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    end = digits(end);
    if b.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let mut exp = end + 1;
        if matches!(b.get(exp), Some(b'+' | b'-')) {
            exp += 1;
        }
        let after = digits(exp);
        if after > exp {
            end = after;
        }
    }
    s[..end].parse().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn awk_number_takes_the_numeric_prefix() {
        assert_eq!(awk_number("0.4"), 0.4);
        assert_eq!(awk_number(" 1e-1x"), 0.1);
        assert_eq!(awk_number(".5"), 0.5);
        assert_eq!(awk_number("2e"), 2.0);
        assert_eq!(awk_number("abc"), 0.0);
        assert_eq!((awk_number("0.4") * 65536.0) as i64, 26214);
    }

    #[test]
    fn ppid_survives_parens_in_comm() {
        assert_eq!(ppid_from_stat("42 (a) (b) c) S 7 42 42"), Some("7".into()));
    }

    #[test]
    fn chief_matching_follows_python_any() {
        let rows = json!([{"id": "c1", "name": "chief", "archived": 0}]);
        assert!(chief_in(&rows, "c1"));
        assert!(!chief_in(
            &json!({"sessions": [{"id": "c1", "name": "chief", "archived": "y"}]}),
            "c1"
        ));
        assert!(!chief_in(
            &json!(["x", {"id": "c1", "name": "chief"}]),
            "c1"
        ));
        assert!(chief_in(&json!([{"id": "c1", "name": "chief"}, "x"]), "c1"));
    }

    #[test]
    fn help_has_no_comment_markers() {
        assert!(
            include_str!("bell_help.txt")
                .lines()
                .all(|l| !l.starts_with('#'))
        );
    }
}
