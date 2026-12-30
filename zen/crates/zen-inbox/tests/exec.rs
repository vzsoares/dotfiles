//! `client::Exec` against stub commands. Each test runs again in a child whose
//! PATH holds only the stubs and the system tools, so nothing live is reached.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use zen_inbox::am::{STILL_STUCK, SUBMITTED};
use zen_inbox::client::{Client, Exec, Setting};

const AM: &str = r#"
case "$1" in
sessions)
  echo x >>"$STUB/asked"
  n=$(wc -l <"$STUB/asked" | tr -d ' ')
  if [ "$n" -gt 1 ] && [ -f "$STUB/later.json" ]; then cat "$STUB/later.json"
  else cat "$STUB/sessions.json"; fi ;;
options) cat "$STUB/options.json" ;;
revive) [ -f "$STUB/revive" ] && { cat "$STUB/revive" >&2; exit 1; }; echo revived ;;
switch) [ -f "$STUB/slow" ] && exec sleep 40; cat "$STUB/switch.json" ;;
message-status)
  case "$*" in *--from*)
    [ -f "$STUB/refuse_from" ] && { echo "a sender name is for a caller with no session" >&2; exit 1; } ;;
  esac
  echo '{"state":"queued"}' ;;
esac
"#;
const TMUX: &str = r#"
case "$3" in
capture-pane) [ -f "$STUB/capture_rc" ] && exit 1; cat "$STUB/screen" ;;
send-keys) [ -f "$STUB/unstick" ] && : >"$STUB/screen" ;;
list-clients)
  f="$STUB/clients.$(basename "$2")"
  [ -f "$f" ] || f="$STUB/clients"
  cat "$f" 2>/dev/null ;;
display-popup) [ -f "$STUB/popup_fails" ] && { echo "no space" >&2; exit 1; } ;;
esac
exit 0
"#;

const IDLE: &str =
    r#"[{"id":"s1","name":"spec-s1","tool":"claude","status":"idle","running":true}]"#;
const STUCK: &str = "out\n\n──────\n❯ [Pasted text #1 +12 lines]\n──────\n";

fn stub_dir() -> PathBuf {
    std::env::var_os("STUB")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn put(name: &str, text: &str) {
    fs::write(stub_dir().join(name), text).expect("write stub data");
}

/// The logged calls of one stub, arguments joined by `|`.
fn calls(name: &str) -> Vec<String> {
    fs::read_to_string(stub_dir().join(format!("{name}.log")))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// `body` in a child with the stubs on PATH and `env` set.
fn stubbed(test: &str, env: &[(&str, &str)], body: impl FnOnce()) {
    if std::env::var("ZEN_EXEC_CASE").is_ok() {
        body();
        return;
    }
    let dir = std::env::temp_dir().join(format!("zen-exec-{}-{test}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("bin")).expect("create stub dir");
    let stubs = [
        ("agent-manager", AM),
        ("tmux", TMUX),
        (
            "terminal-notifier",
            "[ -f \"$STUB/denied\" ] && exit 3\nexit 0",
        ),
        ("osascript", ""),
        ("zen-bell", ""),
        ("curl", "cat >\"$STUB/curl.stdin\""),
    ];
    for (name, script) in stubs {
        let path = dir.join("bin").join(name);
        let logged = format!(
            "#!/bin/sh\nprintf '%s|' \"$@\" | tr '\\n' ' ' >>\"$STUB/{name}.log\"\n\
             echo >>\"$STUB/{name}.log\"\n{script}\n"
        );
        fs::write(&path, logged).expect("write stub");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod stub");
    }
    fs::write(dir.join("sessions.json"), IDLE).expect("write sessions");
    let exe = std::env::current_exe().expect("test binary");
    let out = Command::new(exe)
        .args([test, "--exact", "--nocapture"])
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", dir.join("bin").display()),
        )
        .env("HOME", &dir)
        .env("STUB", &dir)
        .env("ZEN_EXEC_CASE", "1")
        .envs(env.iter().copied())
        .output()
        .expect("run the case");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_banner_goes_to_the_os_notifier() {
    let app = [("__CFBundleIdentifier", "org.alacritty")];
    stubbed("a_banner_goes_to_the_os_notifier", &app, || {
        Exec::default().notify("T", "[x] y");
        if cfg!(target_os = "macos") {
            assert_eq!(
                calls("terminal-notifier"),
                ["-title|T|-message|\\[x] y|-sound|Ping|-activate|org.alacritty|"]
            );
            assert!(calls("osascript").is_empty());
            put("denied", "");
            Exec::default().notify("T", "body");
            let fallback = calls("osascript");
            assert_eq!(fallback.len(), 1);
            assert!(fallback[0].ends_with("|--|T|body|"), "{fallback:?}");
        } else {
            assert_eq!(calls("zen-bell"), ["window-attention|-n|T|-b|[x] y|"]);
            assert!(calls("terminal-notifier").is_empty());
        }
    });
}

#[test]
fn ssh_posts_no_banner_bell_or_push() {
    let env = [
        ("SSH_CONNECTION", "1.2.3.4 5 6.7.8.9 22"),
        ("ZEN_NTFY_TOPIC", "t"),
    ];
    stubbed("ssh_posts_no_banner_bell_or_push", &env, || {
        put("screen", STUCK);
        Exec::default().notify("T", "body");
        Exec::default().push("x");
        assert_eq!(Exec::default().followup("s1"), STILL_STUCK);
        std::thread::sleep(Duration::from_millis(300));
        for tool in ["terminal-notifier", "osascript", "zen-bell", "curl"] {
            assert!(calls(tool).is_empty(), "{tool}");
        }
    });
}

#[test]
fn a_push_keeps_the_topic_off_the_command_line() {
    let env = [
        ("ZEN_NTFY_TOPIC", "secret-topic"),
        ("ZEN_NTFY_URL", "http://ntfy.test/"),
    ];
    stubbed("a_push_keeps_the_topic_off_the_command_line", &env, || {
        Exec::default().push("2 open");
        assert_eq!(calls("curl"), ["-fsS|-m|5|--config|-|"]);
        let sent = fs::read_to_string(stub_dir().join("curl.stdin")).unwrap_or_default();
        assert_eq!(
            sent,
            "url = \"http://ntfy.test/secret-topic\"\ndata-raw = \"2 open\"\n"
        );
    });
}

#[test]
fn a_push_names_the_click_target_when_set() {
    let env = [("ZEN_NTFY_TOPIC", "t"), ("ZEN_NTFY_CLICK", "blink://open")];
    stubbed("a_push_names_the_click_target_when_set", &env, || {
        Exec::default().push("x");
        let sent = fs::read_to_string(stub_dir().join("curl.stdin")).unwrap_or_default();
        assert!(
            sent.ends_with("header = \"Click: blink://open\"\n"),
            "{sent}"
        );
    });
}

#[test]
fn a_push_without_a_topic_sends_nothing() {
    stubbed("a_push_without_a_topic_sends_nothing", &[], || {
        Exec::default().push("x");
        assert!(calls("curl").is_empty());
    });
}

fn presses() -> usize {
    calls("tmux")
        .iter()
        .filter(|c| c.contains("send-keys"))
        .count()
}

#[test]
fn a_stuck_paste_gets_one_enter() {
    stubbed("a_stuck_paste_gets_one_enter", &[], || {
        put("screen", STUCK);
        put("unstick", "");
        assert_eq!(Exec::default().followup("s1"), SUBMITTED);
        assert_eq!(presses(), 1);
    });
}

#[test]
fn a_paste_still_stuck_after_the_enter_is_reported() {
    stubbed(
        "a_paste_still_stuck_after_the_enter_is_reported",
        &[],
        || {
            put("screen", STUCK);
            assert_eq!(Exec::default().followup("s1"), STILL_STUCK);
            assert_eq!(presses(), 1);
            let bell = if cfg!(target_os = "macos") {
                "terminal-notifier"
            } else {
                "zen-bell"
            };
            for _ in 0..100 {
                if !calls(bell).is_empty() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("no bell");
        },
    );
}

#[test]
fn a_followup_leaves_a_session_that_started_working() {
    stubbed(
        "a_followup_leaves_a_session_that_started_working",
        &[],
        || {
            put("screen", STUCK);
            put("later.json", &IDLE.replace("idle", "working"));
            assert_eq!(Exec::default().followup("s1"), "");
            assert_eq!(presses(), 0);
        },
    );
}

#[test]
fn a_followup_skips_other_tools_and_gone_sessions() {
    stubbed(
        "a_followup_skips_other_tools_and_gone_sessions",
        &[],
        || {
            put("screen", STUCK);
            for sessions in [
                IDLE.replace("claude", "codex"),
                IDLE.replace("\"tool\":\"claude\",", ""),
                IDLE.replace("idle", "dead"),
                "[]".into(),
            ] {
                put("sessions.json", &sessions);
                assert_eq!(Exec::default().followup("s1"), "", "{sessions}");
            }
            assert!(calls("tmux").is_empty());
        },
    );
}

#[test]
fn a_followup_that_cannot_read_the_pane_presses_nothing() {
    stubbed(
        "a_followup_that_cannot_read_the_pane_presses_nothing",
        &[],
        || {
            put("screen", STUCK);
            put("capture_rc", "");
            assert_eq!(Exec::default().followup("s1"), "");
            assert_eq!(presses(), 0);
        },
    );
}

#[test]
fn a_followup_on_an_idle_prompt_presses_nothing() {
    stubbed("a_followup_on_an_idle_prompt_presses_nothing", &[], || {
        put("screen", "──────\n❯ \n──────\n");
        assert_eq!(Exec::default().followup("s1"), "");
        assert_eq!(presses(), 0);
    });
}

#[test]
fn options_and_a_profile_switch_call_agent_manager() {
    stubbed(
        "options_and_a_profile_switch_call_agent_manager",
        &[],
        || {
            put(
                "options.json",
                r#"{"tools":[{"name":"claude","effort":["low"],"model":true,"yolo":true}],"profiles":["alt"]}"#,
            );
            put("switch.json", "{}");
            let got = Exec::default().options().expect("options");
            assert_eq!(
                (got.tools[0].name.as_str(), got.profiles.len()),
                ("claude", 1)
            );
            Exec::default().switch("s1", "", "alt").expect("switch");
            assert_eq!(calls("agent-manager")[1], "switch|s1|--env|alt|--json|");
        },
    );
}

#[test]
fn a_setting_is_applied_only_to_the_expected_conversation() {
    stubbed(
        "a_setting_is_applied_only_to_the_expected_conversation",
        &[],
        || {
            let set = |kind, value: &str| Setting {
                kind,
                value: value.into(),
            };
            put(
                "switch.json",
                r#"{"id":"s1","tool":"claude","agent_session_id":"c1"}"#,
            );
            for (setting, flags) in [
                (set("yolo", "true"), "--yolo=true|"),
                (set("yolo", "false"), "--yolo=false|"),
                (set("model", "opus"), "--model|opus|"),
                (set("effort", "high"), "--effort|high|"),
            ] {
                let got = Exec::default().configure("s1", "c1", &setting);
                assert_eq!(got.as_deref(), Ok("c1"));
                let argv = format!("switch|s1|--expect-conversation|c1|{flags}--json|");
                assert_eq!(calls("agent-manager").last(), Some(&argv));
            }
            let sent = calls("agent-manager").len();
            let flag = Exec::default().configure("s1", "c1", &set("model", "--yolo=true"));
            assert!(flag.is_err());
            assert_eq!(calls("agent-manager").len(), sent);
            put(
                "switch.json",
                r#"{"id":"s1","tool":"claude","agent_session_id":"other"}"#,
            );
            assert!(
                Exec::default()
                    .configure("s1", "c1", &set("yolo", "true"))
                    .is_err()
            );
        },
    );
}

#[test]
fn message_status_asks_as_zen_inbox_else_as_the_session() {
    stubbed(
        "message_status_asks_as_zen_inbox_else_as_the_session",
        &[],
        || {
            let ask = || Exec::default().message_status("42");
            assert_eq!(ask(), ("queued".into(), String::new()));
            put("refuse_from", "");
            assert_eq!(ask(), ("queued".into(), String::new()));
            assert_eq!(
                calls("agent-manager"),
                [
                    "message-status|42|--from|zen-inbox|--json|",
                    "message-status|42|--from|zen-inbox|--json|",
                    "message-status|42|--json|",
                ]
            );
        },
    );
}

#[test]
fn no_popup_outside_tmux() {
    stubbed("no_popup_outside_tmux", &[], || {
        assert!(Exec::default().popup("ab12").is_err());
        assert!(Exec::default().can_popup("ab12").is_err());
    });
}

#[test]
fn a_popup_is_drawn_on_a_terminal_client() {
    let env = [("TMUX", "/tmp/zen-exec/agentmgr,1,2")];
    stubbed("a_popup_is_drawn_on_a_terminal_client", &env, || {
        put("clients", "client-1\t1\t900\n");
        let none = Exec::default().popup("ab12");
        assert!(none.is_err_and(|e| e.contains("no terminal client")));
        // The panel's own server has only control clients: the default one.
        put("clients.default", "/dev/ttys000\t0\t5\n");
        Exec::default().popup("ab12").expect("popup");
        let drawn = calls("tmux").pop().unwrap_or_default();
        assert!(
            drawn.contains("/default|display-popup|-c|/dev/ttys000|"),
            "{drawn}"
        );
        assert!(drawn.ends_with("attach -t am_ab12|"), "{drawn}");
        put("popup_fails", "");
        assert_eq!(Exec::default().popup("ab12"), Err("no space".into()));
    });
}

/// Takes the whole 30 s send timeout.
#[test]
fn a_restart_that_hangs_times_out() {
    stubbed("a_restart_that_hangs_times_out", &[], || {
        put("slow", "");
        let set = Setting {
            kind: "yolo",
            value: "true".into(),
        };
        let got = Exec::default().configure("s1", "c1", &set);
        assert_eq!(got, Err("agent-manager switch timed out".into()));
    });
}

#[test]
fn a_revive_names_one_session_and_keeps_the_refusal() {
    stubbed(
        "a_revive_names_one_session_and_keeps_the_refusal",
        &[],
        || {
            assert_eq!(Exec::default().revive("s1"), Ok(()));
            put("revive", "agent-manager: session s1 is archived\n");
            assert_eq!(
                Exec::default().revive("s1"),
                Err("agent-manager: session s1 is archived".into())
            );
            assert_eq!(calls("agent-manager"), ["revive|s1|", "revive|s1|"]);
        },
    );
}
