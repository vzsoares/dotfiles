//! What the inbox needs from the outside world. `Exec` runs the real
//! commands; the panel's tests pass a fake.

use std::process::{Command, Stdio};
use std::sync::OnceLock;

use serde_json::Value;
use zen_core::py;

use super::am::{self, Kept, Ran, SOCKET, Sessions, attach_command, exec};
use super::text::strip;

/// One launch setting a restart changes: kind is yolo ("true" or "false"),
/// model or effort.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub kind: &'static str,
    pub value: String,
}

#[derive(Clone, Debug, Default)]
pub struct ToolOption {
    pub name: String,
    pub effort: Vec<String>,
    pub model: bool,
    pub yolo: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SwitchOptions {
    pub tools: Vec<ToolOption>,
    pub profiles: Vec<String>,
}

/// What `agent-manager user-terminal` says about this terminal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cockpit {
    /// The check itself failed; it says nothing either way.
    Unknown,
    Verified,
    Refused,
}

pub trait Client: Send + Sync {
    fn sessions(&self) -> Sessions;
    /// `(ok, message id, error)`.
    fn send(&self, sid: &str, message: &str) -> (bool, String, String);
    /// Queues `message` for the live chief: `(message id, error, chief is down)`.
    fn chief(&self, message: &str) -> (String, String, bool);
    /// agent-manager's status of a message to chief: `(status, error)`.
    fn chief_status(&self, mid: &str) -> (String, String);
    fn message_status(&self, mid: &str) -> (String, String);
    /// Withdraws a message agent-manager has not started to type.
    fn take_back(&self, mid: i64) -> Result<(), Kept>;
    /// Relaunches a session whose agent ended.
    fn revive(&self, sid: &str) -> Result<(), String>;
    /// Submits a paste a send left stuck: "", `SUBMITTED` or `STILL_STUCK`.
    fn followup(&self, sid: &str) -> String;
    /// agent-manager's message cap in bytes.
    fn send_limit(&self) -> usize;
    /// Why `popup` cannot open for the session.
    fn can_popup(&self, sid: &str) -> Result<(), String>;
    /// Opens the session's pane in a tmux popup and blocks until it closes.
    fn popup(&self, sid: &str) -> Result<(), String>;
    /// Posts one banner.
    fn notify(&self, title: &str, body: &str);
    /// Sends the content-free ntfy alert when ZEN_NTFY_TOPIC is set.
    fn push(&self, body: &str);
    fn options(&self) -> Result<SwitchOptions, String>;
    /// Moves the session to another CLI or account profile ("" keeps either).
    fn switch(&self, sid: &str, tool: &str, profile: &str) -> Result<(), String>;
    /// Restarts the session with one changed setting on the conversation it
    /// was shown with; returns the resumed conversation id.
    fn configure(&self, sid: &str, conversation: &str, set: &Setting) -> Result<String, String>;
    fn verify_cockpit(&self) -> (Cockpit, String);
}

/// An SSH session: a second panel whose alerts belong to the desk cockpit.
pub fn remote() -> bool {
    std::env::var_os("SSH_CONNECTION").is_some_and(|v| !v.is_empty())
}

/// Whether a switch error is Nanduti's retryable busy refusal.
pub fn busy(error: &str) -> bool {
    error.contains(" is busy: ")
}

/// The real client; the message cap is asked once.
#[derive(Default)]
pub struct Exec {
    limit: OnceLock<usize>,
}

impl Client for Exec {
    fn sessions(&self) -> Sessions {
        am::sessions()
    }

    fn send(&self, sid: &str, message: &str) -> (bool, String, String) {
        am::send(sid, message)
    }

    fn chief(&self, message: &str) -> (String, String, bool) {
        am::chief(message)
    }

    fn chief_status(&self, mid: &str) -> (String, String) {
        match am::zen_chief(&["--status", mid]) {
            Ok(m) => (
                m.get("status").map(py::str_of).unwrap_or_default(),
                String::new(),
            ),
            Err((e, _)) => (String::new(), e),
        }
    }

    fn message_status(&self, mid: &str) -> (String, String) {
        am::message_status(mid)
    }

    fn take_back(&self, mid: i64) -> Result<(), Kept> {
        am::take_back(mid)
    }

    fn revive(&self, sid: &str) -> Result<(), String> {
        am::revive(sid)
    }

    fn followup(&self, sid: &str) -> String {
        am::followup(sid)
    }

    fn send_limit(&self) -> usize {
        if let Some(n) = self.limit.get() {
            return *n;
        }
        // An error is not kept: the next send asks again.
        zen_am::ask_max_message_bytes().map_or(zen_am::LEGACY_MAX_MESSAGE, |n| {
            *self.limit.get_or_init(|| n)
        })
    }

    fn can_popup(&self, sid: &str) -> Result<(), String> {
        popup_target()?;
        let target = format!("am_{sid}");
        match exec(&["tmux", "-L", SOCKET, "has-session", "-t", &target]) {
            Ran::Done(out) if out.code == 0 => Ok(()),
            _ => Err(format!("agent session {target} is not running")),
        }
    }

    fn popup(&self, sid: &str) -> Result<(), String> {
        let (socket, client) = popup_target()?;
        let argv = popup_argv(sid, &socket, &client);
        // No timeout: it lasts as long as the talk does.
        let out = zen_am::run(
            Command::new(&argv[0]).args(&argv[1..]).stdin(Stdio::null()),
            None,
        )
        .map_err(|_| "tmux not found".to_owned())?;
        if out.code == 0 {
            return Ok(());
        }
        Err(match strip(&out.stderr).lines().next() {
            Some(line) => line.to_owned(),
            None => format!("exit status {}", out.code),
        })
    }

    fn notify(&self, title: &str, body: &str) {
        if !remote() {
            banner(title, body);
        }
    }

    fn push(&self, body: &str) {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let Some(topic) = env("ZEN_NTFY_TOPIC").filter(|_| !remote()) else {
            return;
        };
        let base = env("ZEN_NTFY_URL").unwrap_or_else(|| "https://ntfy.sh".into());
        let mut config = format!(
            "url = {}\ndata-raw = {}\n",
            curl_quote(&format!("{}/{topic}", base.trim_end_matches('/'))),
            curl_quote(body)
        );
        if let Some(click) = env("ZEN_NTFY_CLICK") {
            config += &format!("header = {}\n", curl_quote(&format!("Click: {click}")));
        }
        // On stdin: the topic is a secret and argv is world-readable.
        let child = Command::new("curl")
            .args(["-fsS", "-m", "5", "--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = std::io::Write::write_all(&mut stdin, config.as_bytes());
            }
            let _ = child.wait();
        }
    }

    fn options(&self) -> Result<SwitchOptions, String> {
        let Ran::Done(out) = exec(&["agent-manager", "options", "--json"]) else {
            return Err("agent-manager options failed".into());
        };
        if out.code != 0 {
            return Err(command_error("agent-manager options", &out));
        }
        parse_options(&out.stdout)
            .ok_or_else(|| "agent-manager options returned invalid JSON".into())
    }

    fn switch(&self, sid: &str, tool: &str, profile: &str) -> Result<(), String> {
        let mut argv = vec!["agent-manager", "switch", sid];
        if !tool.is_empty() {
            argv.extend(["--tool", tool]);
        }
        if !profile.is_empty() {
            argv.extend(["--env", profile]);
        }
        run_switch(argv).map(drop)
    }

    fn configure(&self, sid: &str, conversation: &str, set: &Setting) -> Result<String, String> {
        if set.value.starts_with('-') {
            return Err(format!("a {} value cannot start with -", set.kind));
        }
        let flag = match set.kind {
            "yolo" => format!("--yolo={}", set.value),
            kind => format!("--{kind}"),
        };
        let mut argv = vec![
            "agent-manager",
            "switch",
            sid,
            "--expect-conversation",
            conversation,
            &flag,
        ];
        if set.kind != "yolo" {
            argv.push(&set.value);
        }
        let raw = run_switch(argv)?;
        resumed(&raw, sid, conversation)
            .ok_or_else(|| "Could not verify restarted conversation".into())
    }

    fn verify_cockpit(&self) -> (Cockpit, String) {
        let out = match exec(&["agent-manager", "user-terminal", "--json"]) {
            Ran::Done(out) => out,
            Ran::TimedOut => {
                return (
                    Cockpit::Unknown,
                    "cockpit verification failed: timeout".into(),
                );
            }
            Ran::Missing => {
                return (
                    Cockpit::Unknown,
                    "cockpit verification failed: agent-manager not found".into(),
                );
            }
        };
        if out.code != 0 {
            return (
                Cockpit::Unknown,
                command_error("agent-manager user-terminal", &out),
            );
        }
        parse_verification(&out.stdout)
    }
}

fn parse_verification(raw: &str) -> (Cockpit, String) {
    let Ok(Value::Object(m)) = serde_json::from_str::<Value>(raw) else {
        return (Cockpit::Unknown, "invalid user-terminal response".into());
    };
    let reason = match m.get("reason") {
        None | Some(Value::Null) => "",
        Some(Value::String(s)) => s,
        Some(_) => return (Cockpit::Unknown, "invalid user-terminal response".into()),
    };
    match m.get("verified") {
        None | Some(Value::Null) => (
            Cockpit::Unknown,
            "missing verified field in user-terminal response".into(),
        ),
        Some(Value::Bool(true)) => (Cockpit::Verified, reason.into()),
        Some(Value::Bool(false)) if reason.is_empty() => {
            (Cockpit::Refused, "unverified cockpit terminal".into())
        }
        Some(Value::Bool(false)) => (Cockpit::Refused, reason.into()),
        Some(_) => (Cockpit::Unknown, "invalid user-terminal response".into()),
    }
}

fn parse_options(raw: &str) -> Option<SwitchOptions> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let strings = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect()
    };
    let flag = |t: &Value, k: &str| t.get(k).and_then(Value::as_bool).unwrap_or(false);
    Some(SwitchOptions {
        tools: v
            .get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|t| ToolOption {
                name: t
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                effort: strings(t.get("effort")),
                model: flag(t, "model"),
                yolo: flag(t, "yolo"),
            })
            .collect(),
        profiles: strings(v.get("profiles")),
    })
}

/// The conversation a restart resumed. Codex reports its real thread and
/// names the one it was asked for as the previous one.
fn resumed(raw: &str, sid: &str, conversation: &str) -> Option<String> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let field = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    let now = field("agent_session_id");
    let same = now == conversation
        || (field("tool") == "codex" && field("previous_agent_session_id") == conversation);
    (field("id") == sid && !now.is_empty() && same).then(|| now.to_owned())
}

fn run_switch(mut argv: Vec<&str>) -> Result<String, String> {
    argv.push("--json");
    match exec(&argv) {
        Ran::Done(out) if out.code == 0 => Ok(out.stdout),
        Ran::Done(out) => Err(command_error("agent-manager switch", &out)),
        Ran::TimedOut => Err("agent-manager switch timed out".into()),
        Ran::Missing => Err("agent-manager not found".into()),
    }
}

fn command_error(command: &str, out: &zen_am::Out) -> String {
    let text = if out.stderr.is_empty() {
        &out.stdout
    } else {
        &out.stderr
    };
    match strip(text) {
        "" => format!("{command} exited {}", out.code),
        t => t.to_owned(),
    }
}

fn curl_quote(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// macOS posts directly: zen-bell would hide terminal-notifier refusing to
/// post, so a failed post falls back to osascript.
fn banner(title: &str, body: &str) {
    if !cfg!(target_os = "macos") {
        exec(&["zen-bell", "window-attention", "-n", title, "-b", body]);
        return;
    }
    // terminal-notifier reads a leading "[" as markup.
    let msg = if body.starts_with('[') {
        format!("\\{body}")
    } else {
        body.to_owned()
    };
    let mut argv = vec![
        "terminal-notifier",
        "-title",
        title,
        "-message",
        &msg,
        "-sound",
        "Ping",
    ];
    let id = std::env::var("__CFBundleIdentifier").unwrap_or_default();
    if !id.is_empty() {
        argv.extend(["-activate", &id]);
    }
    if matches!(exec(&argv), Ran::Done(out) if out.code == 0) {
        return;
    }
    exec(&[
        "osascript",
        "-e",
        "on run argv",
        "-e",
        "display notification (item 2 of argv) with title (item 1 of argv) sound name \"Ping\"",
        "-e",
        "end run",
        "--",
        title,
        body,
    ]);
}

fn popup_argv(sid: &str, socket: &str, client: &str) -> Vec<String> {
    let attach = format!("env -u TMUX {}", attach_command(sid));
    popup_around(&[attach], socket, client)
}

/// The tmux call that runs `command` in a popup on the user's terminal and
/// waits for it.
pub fn popup_command(command: &[String]) -> Result<Vec<String>, String> {
    let (socket, client) = popup_target()?;
    Ok(popup_around(command, &socket, &client))
}

/// `client` must be a terminal client: display-popup on a control-mode one
/// exits 0 and draws nothing.
fn popup_around(command: &[String], socket: &str, client: &str) -> Vec<String> {
    let mut argv: Vec<String> = [
        "tmux",
        "-S",
        socket,
        "display-popup",
        "-c",
        client,
        "-E",
        "-w",
        "90%",
        "-h",
        "90%",
    ]
    .map(str::to_owned)
    .to_vec();
    argv.extend_from_slice(command);
    argv
}

/// The tmux server a plain `tmux` in a terminal uses.
fn default_socket() -> String {
    let dir = std::env::var("TMUX_TMPDIR")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/tmp".into());
    format!("{dir}/tmux-{}/default", rustix::process::getuid().as_raw())
}

/// The most recently active non-control client of `tmux list-clients`.
fn pick_client(out: &str) -> Option<String> {
    let mut best: Option<(i64, &str)> = None;
    for line in out.lines() {
        let f: Vec<&str> = line.trim().split('\t').collect();
        let [name, control, activity] = f[..] else {
            continue;
        };
        if name.is_empty() || control != "0" {
            continue;
        }
        let at = activity.parse().unwrap_or(0);
        if best.is_none_or(|(b, _)| at > b) {
            best = Some((at, name));
        }
    }
    best.map(|(_, n)| n.to_owned())
}

/// The server and terminal client to draw the popup on. A panel inside
/// agent-manager's server sees only its control-mode client, so the terminal
/// attached to the default server is the fallback.
fn popup_target() -> Result<(String, String), String> {
    let env = std::env::var("TMUX").unwrap_or_default();
    let own = env.split(',').next().unwrap_or_default().to_owned();
    if own.is_empty() {
        return Err("not running inside tmux".into());
    }
    for socket in [own, default_socket()] {
        let listed = exec(&[
            "tmux",
            "-S",
            &socket,
            "list-clients",
            "-F",
            "#{client_name}\t#{client_control_mode}\t#{client_activity}",
        ]);
        if let Ran::Done(out) = listed
            && out.code == 0
            && let Some(client) = pick_client(&out.stdout)
        {
            return Ok((socket, client));
        }
    }
    Err("no terminal client attached to the tmux server".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_attaches_on_the_agent_server_from_a_terminal_client() {
        let clients = "/dev/ttys001\t0\t100\nctl\t1\t900\n/dev/ttys002\t0\t200\nbad\t0\n";
        assert_eq!(pick_client(clients).as_deref(), Some("/dev/ttys002"));
        assert_eq!(pick_client("ctl\t1\t900\n"), None);
        assert_eq!(
            popup_argv("ab12", "/tmp/s", "/dev/ttys002").join(" "),
            "tmux -S /tmp/s display-popup -c /dev/ttys002 -E -w 90% -h 90% \
             env -u TMUX tmux -L agentmgr attach -t am_ab12"
        );
    }

    #[test]
    fn verification_needs_an_explicit_answer() {
        let v = |raw: &str| parse_verification(raw);
        assert_eq!(v(r#"{"verified": true}"#).0, Cockpit::Verified);
        assert_eq!(
            v(r#"{"verified": false}"#),
            (Cockpit::Refused, "unverified cockpit terminal".into())
        );
        for bad in [
            "",
            "[]",
            "{}",
            r#"{"verified": "yes"}"#,
            r#"{"verified": true, "reason": 1}"#,
        ] {
            assert_eq!(v(bad).0, Cockpit::Unknown, "{bad}");
        }
    }

    #[test]
    fn a_restart_must_resume_the_same_conversation() {
        let reply = |id: &str, tool: &str, now: &str, prev: &str| {
            format!(
                r#"{{"id":"{id}","tool":"{tool}","agent_session_id":"{now}","previous_agent_session_id":"{prev}"}}"#
            )
        };
        let got = |raw: String| resumed(&raw, "s1", "c1");
        assert_eq!(got(reply("s1", "claude", "c1", "")).as_deref(), Some("c1"));
        assert_eq!(got(reply("s1", "codex", "c2", "c1")).as_deref(), Some("c2"));
        assert_eq!(got(reply("s1", "claude", "c2", "c1")), None);
        assert_eq!(got(reply("s2", "claude", "c1", "")), None);
        assert_eq!(got(reply("s1", "claude", "", "")), None);
        assert_eq!(got("nope".into()), None);
    }

    #[test]
    fn curl_config_values_cannot_break_out() {
        assert_eq!(curl_quote("a\"b\\c\nurl = x"), r#""a\"b\\c\nurl = x""#);
    }
}
