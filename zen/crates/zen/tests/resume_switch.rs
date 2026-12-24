//! `resume.limit_switch` with stub commands only: no real agent-manager,
//! claude, codex or zen-route ever runs.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const SCREEN: &str = "You've hit your usage limit. Your limit will reset at 3pm.";
const SEND: &str =
    "agent-manager send w1 The Claude usage limit has reset. Continue exactly where you left off.";
const SWITCH: &str = "agent-manager switch w1 --tool codex --model gpt-test --effort medium";
const OFFER: &str = "to move it to Codex instead: zen-resume-watch switch w1";

const AGENT_MANAGER: &str = r#"case "$1" in
sessions)
  if [ -e "$T/no-list" ] && [ "$2" = --all ]; then exit 1; fi
  cat "$T/sessions.json" ;;
read) cat "$T/screen" ;;
switch)
  touch "$T/switching"
  if [ -e "$T/hold" ]; then until [ -e "$T/release" ] || [ ! -d "$T" ]; do sleep 0.02; done; fi
  if [ -e "$T/after.json" ]; then cp "$T/after.json" "$T/sessions.json"; fi
  if [ -e "$T/refuse" ]; then cat "$T/refuse" >&2; exit 1; fi
  ;;
esac"#;
const CLAUDE: &str = r#"n=$(cat "$T/probes" 2>/dev/null || echo 0)
echo $((n + 1)) >"$T/probes"
if [ -e "$T/cleared" ]; then echo OK; else echo "usage limit reached"; fi"#;
const ZEN_ROUTE: &str = r#"if [ -e "$T/no-codex" ]; then cat "$T/no-codex" >&2; exit 2; fi
echo "--tool codex --model gpt-test --effort medium""#;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Killed on drop: a failed test must not leave a process waiting for ever.
struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn session(id: &str, name: &str, tool: &str, running: bool, env: &str) -> String {
    format!(
        r#"{{"id":"{id}","name":"{name}","tool":"{tool}","running":{running},"model":"claude-sonnet-5-6","environment":"{env}"}}"#
    )
}

fn worker(tool: &str, running: bool) -> String {
    format!(
        "[{}]",
        session("w1", "worker", tool, running, "role-worker")
    )
}

impl Fixture {
    fn new(tag: &str, config: &str) -> Self {
        let t = std::env::temp_dir().join(format!("zen-rw-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        for d in ["bin", "home", "repo/agents"] {
            fs::create_dir_all(t.join(d)).expect("dirs");
        }
        let f = Fixture(t);
        for (name, body) in [
            ("agent-manager", AGENT_MANAGER),
            ("claude", CLAUDE),
            ("zen-route", ZEN_ROUTE),
            ("zen-rotate", ""),
            ("zen-inbox", ""),
            ("nanduti", ""),
            ("codex", ""),
        ] {
            let path = f.0.join("bin").join(name);
            let script = format!("#!/bin/bash\necho \"{name} $*\" >>\"$T/calls\"\n{body}\n");
            fs::write(&path, script).expect("stub");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        f.write("repo/zen.json", config);
        f.write(
            "repo/agents/routing.json",
            r#"{"read_only_roles":["explorer","reviewer"],"providers":{"claude":{"tiers":{
                "normal":{"model":"claude-sonnet-5-6","effort":"medium"}}}}}"#,
        );
        f.write("sessions.json", &worker("claude", true));
        f.write("screen", SCREEN);
        f
    }

    fn on(tag: &str) -> Self {
        Self::new(tag, r#"{"resume":{"limit_switch":true}}"#)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).expect("write");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zen"));
        cmd.arg("resume-watch")
            .args(args)
            .env_clear()
            .env("T", &self.0)
            .env("HOME", self.0.join("home"))
            .env("ZEN_REPO", self.0.join("repo"))
            .env("ZEN_RESUME_PROBE_WAIT", "0.05")
            // A user terminal carries an id that is not in the session list.
            .env("AGENT_MANAGER_SESSION_ID", "term1")
            .env(
                "PATH",
                format!("{}:/bin:/usr/bin", self.0.join("bin").display()),
            );
        cmd
    }

    /// Starts `--once` with its output in the file `name`.
    fn watch(&self, name: &str) -> Proc {
        let out = fs::File::create(self.0.join(name)).expect("out");
        let child = self
            .command(&["--once"])
            .stdout(out)
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn");
        Proc(child)
    }

    fn switch(&self) -> (i32, String) {
        self.outcome(&mut self.command(&["switch", "w1"]))
    }

    fn outcome(&self, cmd: &mut Command) -> (i32, String) {
        let out = cmd.output().expect("switch");
        let text = [out.stdout, out.stderr].concat();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&text).into_owned(),
        )
    }

    fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(
                Instant::now() < end,
                "no {what}; calls:\n{}",
                self.read("calls")
            );
            sleep(Duration::from_millis(20));
        }
    }

    /// Runs the watcher until it has offered and is waiting for the reset.
    fn waiting(&self) -> Proc {
        let child = self.watch("out");
        self.until("offer", |f| f.read("out").contains(OFFER));
        child
    }

    /// Lets the probe pass and returns the finished watcher's output.
    fn reset(&self, mut watcher: Proc) -> String {
        self.write("cleared", "");
        assert!(watcher.0.wait().expect("wait").success());
        self.read("out")
    }

    fn calls(&self, prefix: &str) -> Vec<String> {
        self.read("calls")
            .lines()
            .filter(|l| l.starts_with(prefix))
            .map(str::to_string)
            .collect()
    }

    fn sends(&self) -> Vec<String> {
        self.calls("agent-manager send ")
    }

    fn switches(&self) -> Vec<String> {
        self.calls("agent-manager switch ")
    }
}

#[test]
fn off_runs_exactly_todays_commands() {
    let today = [
        "agent-manager sessions --json",
        "agent-manager sessions --json",
        "agent-manager read w1",
        // Its transcript is looked up.
        "agent-manager sessions --json",
        "claude -p --model haiku Reply with the single word OK.",
        "claude -p --model haiku Reply with the single word OK.",
        "agent-manager sessions --json",
        // The rescans, during the wait and after it.
        "agent-manager sessions --json",
        "claude -p --model haiku Reply with the single word OK.",
        "agent-manager sessions --json",
        // What the transcript says, then the last look before sending.
        "agent-manager sessions --json",
        "agent-manager sessions --json",
        SEND,
        "zen-rotate tick",
        "zen-inbox delivery scan",
    ];
    for (tag, config) in [
        ("missing", "{}"),
        ("false", r#"{"resume":{"limit_switch":false}}"#),
        ("string", r#"{"resume":{"limit_switch":"true"}}"#),
    ] {
        let f = Fixture::new(tag, config);
        // Fail the first two probes, so the wait loop runs once.
        let stub = f
            .read("bin/claude")
            .replace(r#"[ -e "$T/cleared" ]"#, r#"[ "$n" -ge 2 ]"#);
        f.write("bin/claude", &stub);
        assert!(f.watch("out").0.wait().expect("wait").success());
        assert_eq!(f.read("calls").lines().collect::<Vec<_>>(), today, "{tag}");
        assert!(!f.read("out").contains("Codex"));
        assert!(!f.0.join("home/.cache/zen/resume-watch").exists(), "{tag}");

        let (code, text) = f.switch();
        assert_eq!(code, 1);
        assert!(text.contains("resume.limit_switch is off"), "{text}");
        assert_eq!(f.read("calls").lines().count(), today.len(), "{tag}");
    }
}

#[test]
fn offers_once_across_a_restart() {
    let f = Fixture::on("restart");
    let first = f.waiting();
    drop(first);
    assert!(f.read("out").contains("waits for the limit to reset (3pm)"));

    let probes = |f: &Fixture| f.read("probes").trim().parse::<u32>().unwrap_or(0);
    let seen = probes(&f);
    let second = f.watch("out");
    f.until("second wait", |f| probes(f) > seen + 2);
    let out = f.reset(second);
    assert!(!out.contains(OFFER), "{out}");
    assert_eq!(f.sends(), [SEND]);
}

#[test]
fn restart_after_the_reset_still_resumes_an_offered_session() {
    let f = Fixture::on("restart-reset");
    let first = f.waiting();
    drop(first);
    let out = f.reset(f.watch("out"));
    assert!(out.contains("resumed w1"), "{out}");
    assert_eq!(f.sends(), [SEND]);
}

#[test]
fn a_switched_session_is_not_resumed() {
    let f = Fixture::on("switched");
    let child = f.waiting();
    f.write("after.json", &worker("codex", true));
    let (code, text) = f.switch();
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("moved worker to Codex"), "{text}");
    let (code, text) = f.switch();
    assert_eq!(code, 1);
    assert!(text.contains("already on codex"), "{text}");
    let out = f.reset(child);
    assert!(
        out.contains("worker (w1) moved to codex: not messaged"),
        "{out}"
    );
    assert_eq!(f.switches(), [SWITCH]);
    assert!(f.sends().is_empty());
}

#[test]
fn a_reset_during_the_switch_waits_for_it() {
    let f = Fixture::on("race");
    let child = f.waiting();
    f.write("after.json", &worker("codex", true));
    f.write("hold", "");
    let mut switch = Proc(
        f.command(&["switch", "w1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("switch"),
    );
    f.until("switch", |f| f.0.join("switching").exists());
    f.write("cleared", "");
    f.until("reset", |f| f.read("out").contains("limit cleared"));
    sleep(Duration::from_millis(300));
    assert!(f.sends().is_empty(), "resumed while the switch ran");
    f.write("release", "");
    assert!(switch.0.wait().expect("wait").success());
    let out = f.reset(child);
    assert!(out.contains("not messaged"), "{out}");
    assert!(f.sends().is_empty());
}

#[test]
fn a_switch_after_the_reset_does_nothing() {
    let f = Fixture::on("late");
    // The probe passes but the watcher has not seen it yet.
    drop(f.waiting());
    f.write("cleared", "");
    let (code, text) = f.switch();
    assert_eq!(code, 1);
    assert!(text.contains("the limit has reset"), "{text}");
    assert!(f.switches().is_empty());

    f.reset(f.watch("out"));
    assert_eq!(f.sends(), [SEND]);
    let (code, text) = f.switch();
    assert_eq!(code, 1);
    assert!(text.contains("no open limit"), "{text}");
    assert!(f.switches().is_empty());
}

#[test]
fn a_session_that_closed_or_moved_on_is_not_switched() {
    let f = Fixture::on("gone");
    let child = f.waiting();
    f.write("screen", "all done");
    let (_, text) = f.switch();
    assert!(text.contains("no longer shows a usage limit"), "{text}");
    f.write("sessions.json", &worker("claude", false));
    let (_, text) = f.switch();
    assert!(text.contains("is not running"), "{text}");
    f.write("sessions.json", "[]");
    let (_, text) = f.switch();
    assert!(text.contains("no session w1"), "{text}");
    assert!(f.switches().is_empty());
    f.reset(child);
}

#[test]
fn a_refused_switch_still_resumes() {
    let f = Fixture::on("refused");
    let child = f.waiting();
    f.write("refuse", "yolo needs the user\nask from your shell\n");
    let (code, text) = f.switch();
    assert_eq!(code, 1);
    assert!(
        text.contains("yolo needs the user ask from your shell; worker stays on Claude"),
        "{text}"
    );
    let out = f.reset(child);
    assert!(out.contains("resumed w1"), "{out}");
    assert_eq!(f.sends(), [SEND]);
}

#[test]
fn a_switch_that_fails_halfway_is_named_not_silent() {
    let f = Fixture::on("halfway");
    let child = f.waiting();
    f.write("after.json", &worker("codex", false));
    f.write("refuse", "relaunch failed\n");
    let (code, text) = f.switch();
    assert_eq!(code, 1);
    assert!(text.contains("is on Codex now"), "{text}");
    let out = f.reset(child);
    assert!(
        out.contains("worker (w1) is on codex but not running: agent-manager revive w1"),
        "{out}"
    );
    assert!(f.sends().is_empty());
}

#[test]
fn only_the_user_switches() {
    let f = Fixture::on("guard");
    let child = f.waiting();
    for (key, value) in [("CLAUDECODE", "1"), ("AGENT_MANAGER_SESSION_ID", "w1")] {
        let (code, text) = f.outcome(f.command(&["switch", "w1"]).env(key, value));
        assert_eq!(code, 1);
        assert!(text.contains("only you run this"), "{key}: {text}");
    }
    assert!(f.switches().is_empty());
    f.reset(child);
}

fn offers_nothing(f: &Fixture) {
    let mut watcher = f.watch("out");
    f.until("wait", |f| {
        f.read("probes").trim().parse::<u32>().unwrap_or(0) > 2
    });
    f.write("cleared", "");
    assert!(watcher.0.wait().expect("wait").success());
    let out = f.read("out");
    assert!(!out.contains("Codex"), "{out}");
    assert!(out.contains("resumed w1"), "{out}");
    let (code, text) = f.switch();
    assert_eq!(code, 1);
    assert!(!text.contains("no open limit"), "no reason: {text}");
    assert!(f.switches().is_empty());
}

#[test]
fn exempt_roles_are_not_offered() {
    for (tag, name, env) in [
        ("chief", "chief", "role-worker"),
        ("orch", "x", "role-orchestrator"),
        ("reviewer", "x", "role-reviewer"),
        ("explorer", "x", "role-explorer"),
    ] {
        let f = Fixture::on(tag);
        f.write(
            "sessions.json",
            &format!("[{}]", session("w1", name, "claude", true, env)),
        );
        offers_nothing(&f);
    }
}

#[test]
fn no_offer_when_codex_cannot_take_it() {
    let disabled = Fixture::on("disabled");
    disabled.write("no-codex", "zen-route: provider codex is disabled\n");
    offers_nothing(&disabled);
    let (_, text) = disabled.switch();
    assert!(text.contains("provider codex is disabled"), "{text}");

    let full = Fixture::on("full");
    let day = chrono::Local::now().format("%Y/%m/%d");
    let dir = full.0.join(format!("home/.codex/sessions/{day}"));
    fs::create_dir_all(&dir).expect("dir");
    let at = chrono::Utc::now().to_rfc3339();
    fs::write(
        dir.join("rollout-a.jsonl"),
        format!(
            r#"{{"timestamp":"{at}","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","primary":{{"used_percent":100.0,"window_minutes":300}}}}}}}}
"#
        ),
    )
    .expect("rollout");
    offers_nothing(&full);
    let (_, text) = full.switch();
    assert!(text.contains("Codex is at its own usage limit"), "{text}");
}

fn put_offer(f: &Fixture, age_secs: u64) {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs()
        - age_secs;
    fs::create_dir_all(f.0.join("home/.cache/zen/resume-watch")).expect("dir");
    f.write(
        "home/.cache/zen/resume-watch/offer-w1",
        &format!("{at}\t3pm\n"),
    );
}

#[test]
fn an_offer_expires_after_eight_days() {
    let f = Fixture::on("ttl");
    put_offer(&f, 8 * 86_400 + 60);
    let (_, text) = f.switch();
    assert!(text.contains("no open limit"), "{text}");
    put_offer(&f, 8 * 86_400 - 60);
    f.write("after.json", &worker("codex", true));
    let (code, text) = f.switch();
    assert_eq!(code, 0, "{text}");
}

#[test]
fn a_leftover_offer_is_dropped_once_the_screen_moves_on() {
    let f = Fixture::on("leftover");
    put_offer(&f, 60);
    f.write("screen", "all done");
    assert!(f.watch("out").0.wait().expect("wait").success());
    assert!(!f.0.join("home/.cache/zen/resume-watch/offer-w1").exists());
}

#[test]
fn a_restart_with_saved_state_still_resumes() {
    let f = Fixture::on("saved");
    let state = f.0.join("state");
    let watch = |name: &str| {
        let out = fs::File::create(f.0.join(name)).expect("out");
        let mut cmd = f.command(&["--once"]);
        cmd.env("ZEN_RESUME_STATE", &state)
            .stdout(out)
            .stderr(Stdio::null());
        Proc(cmd.spawn().expect("spawn"))
    };
    let first = watch("out");
    f.until("offer", |f| f.read("out").contains(OFFER));
    drop(first);
    f.write("cleared", "");
    assert!(watch("out").0.wait().expect("wait").success());
    assert_eq!(f.sends(), [SEND]);
}

#[test]
fn no_session_list_at_the_reset_queues_the_message() {
    let f = Fixture::on("no-list");
    let out = fs::File::create(f.0.join("out")).expect("out");
    let mut cmd = f.command(&["--once"]);
    cmd.env("ZEN_RESUME_STATE", f.0.join("state")).stdout(out);
    let watcher = Proc(cmd.spawn().expect("spawn"));
    f.until("offer", |f| f.read("out").contains(OFFER));
    f.write("no-list", "");
    f.reset(watcher);
    assert!(f.sends().is_empty());
    assert_eq!(f.read("state/pending"), "w1 0\n");
}

#[test]
fn a_shared_name_needs_the_id() {
    let f = Fixture::on("twins");
    let two = [
        session("w1", "worker", "claude", true, "role-worker"),
        session("w2", "worker", "claude", true, "role-worker"),
    ];
    f.write("sessions.json", &format!("[{}]", two.join(",")));
    let (code, text) = f.outcome(&mut f.command(&["switch", "worker"]));
    assert_eq!(code, 1);
    assert!(text.contains("several sessions are named worker"), "{text}");
    assert!(f.switches().is_empty());
}

#[test]
fn switch_help_is_the_usage() {
    let f = Fixture::on("help");
    let (code, text) = f.outcome(&mut f.command(&["switch", "--help"]));
    assert_eq!(code, 0);
    assert!(text.starts_with("usage: zen-resume-watch"), "{text}");
    assert!(f.read("calls").is_empty());
}

#[test]
fn a_model_without_a_codex_match_is_said_plainly() {
    let f = Fixture::on("model");
    for (model, want) in [
        ("", "no model is recorded"),
        ("fable", "fable has no Codex match"),
    ] {
        let row = session("w1", "worker", "claude", true, "role-worker")
            .replace("claude-sonnet-5-6", model);
        f.write("sessions.json", &format!("[{row}]"));
        let (code, text) = f.switch();
        assert_eq!(code, 1);
        assert!(text.contains(want), "{text}");
    }
}
