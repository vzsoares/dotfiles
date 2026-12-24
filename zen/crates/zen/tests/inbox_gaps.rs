//! zen-inbox behaviour the one-process-at-a-time parity cases cannot reach:
//! races between processes, and delivery and attachment edges. Every run is on
//! a temp HOME and db, with stub `agent-manager` and `zen-chief`.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};

use rusqlite::Connection;
use zen_flowdb::INBOX_MIGRATIONS;

const AM: &str = r#"#!/bin/sh
case "$1" in
sessions) cat "$STUB/sessions.json" ;;
send)
  printf '%s\n' "$2" >>"$STUB/sends"
  printf '%s\n' "$3" >>"$STUB/bodies"
  sleep 0.2
  [ -f "$STUB/refuse" ] && { cat "$STUB/refuse"; exit 1; }
  echo '{"message_id":"m-1"}' ;;
limits) cat "$STUB/limits" 2>/dev/null || exit 1 ;;
*) exit 1 ;;
esac
"#;
const CHIEF: &str = r#"#!/bin/sh
printf 'chief\n' >>"$STUB/sends"
printf '%s\n' "$*" >>"$STUB/chiefs"
sleep 0.2
[ -f "$STUB/refuse" ] && { cat "$STUB/refuse" >&2; exit 1; }
echo '{"id":"q-1"}'
"#;
const SESSIONS: &str = r#"[{"id":"s1","name":"spec-s1","status":"idle","running":true},
{"id":"c1","name":"chief","status":"idle","running":true}]"#;
const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const NOW: &str = "2026-11-10T12:00:00Z";
const T1: &str = "2026-11-10T11:00:00+00:00";

struct Sandbox(PathBuf);

impl Sandbox {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("zen-gaps-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["bin", "home"] {
            fs::create_dir_all(root.join(d)).expect("create sandbox dir");
        }
        for (script, body) in [("agent-manager", AM), ("zen-chief", CHIEF)] {
            let p = root.join("bin").join(script);
            fs::write(&p, body).expect("write stub");
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).expect("chmod stub");
        }
        fs::write(root.join("sessions.json"), SESSIONS).expect("write sessions");
        symlink(env!("CARGO_BIN_EXE_zen"), root.join("bin/zen-inbox")).expect("link binary");
        Sandbox(root)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn command(&self, session: &str, now: &str, args: &[&str]) -> Command {
        let mut c = Command::new(self.path("bin/zen-inbox"));
        c.args(args)
            .current_dir(&self.0)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("HOME", self.path("home"))
            .env("XDG_CACHE_HOME", self.path("home/.cache"))
            .env("STUB", &self.0)
            .env("TZ", "UTC")
            .env("ZEN_FLOW_DB", self.path("zen-flow.db"))
            .env("ZEN_AM_STATE_DB", self.path("state.db"))
            .env("ZEN_CLAUDE_PROJECTS", self.path("projects"))
            .env("ZEN_INBOX_NOW", now)
            .env("ZEN_INBOX_NO_SPAWN", "1")
            .env("AGENT_MANAGER_SESSION_ID", session)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    fn run_at(&self, session: &str, now: &str, args: &[&str]) -> Output {
        self.command(session, now, args)
            .output()
            .expect("run zen-inbox")
    }

    fn run(&self, session: &str, args: &[&str]) -> String {
        let out = self.run_at(session, NOW, args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// Starts every command before waiting on any.
    fn race(&self, runs: &[(String, Vec<String>)]) -> Vec<Output> {
        let children: Vec<Child> = runs
            .iter()
            .map(|(session, args)| {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                self.command(session, NOW, &args)
                    .spawn()
                    .expect("spawn zen-inbox")
            })
            .collect();
        children
            .into_iter()
            .map(|c| c.wait_with_output().expect("wait for zen-inbox"))
            .collect()
    }

    fn db(&self) -> Connection {
        Connection::open(self.path("zen-flow.db")).expect("open db")
    }

    fn sql(&self, sql: &str) {
        self.db().execute_batch(sql).expect(sql);
    }

    fn rows(&self, sql: &str) -> Vec<String> {
        let db = self.db();
        let mut q = db.prepare(sql).expect(sql);
        let rows = q.query_map([], |r| r.get::<_, String>(0)).expect(sql);
        rows.map(|r| r.expect(sql)).collect()
    }

    fn lines(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.path(name))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn ask(&self, task: &str) -> String {
        self.run(
            "s1",
            &["ask", task, "-q", "Ship it?", "-o", "Yes", "-o", "No"],
        )
    }

    /// A prod ask answered Approve the way the panel writes it.
    fn approved(&self, action: &str) -> String {
        self.approved_ask("796", action)
    }

    fn approved_ask(&self, task: &str, action: &str) -> String {
        let id = self.run(
            "s1",
            &[
                "ask", task, "--prod", action, "--repo", "r", "--branch", "main", "--sha", SHA,
            ],
        );
        self.sql(&format!(
            "UPDATE decisions SET status = 'answered', answer_kind = 'pick', answer_option = 'a', \
             delivery = 'sent', answered_at = '{T1}' WHERE id = '{id}'"
        ));
        id
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn codes(outs: &[Output]) -> Vec<i32> {
    outs.iter().filter_map(|o| o.status.code()).collect()
}

fn won(outs: &[Output], refusal: &str) {
    assert_eq!(codes(outs).iter().filter(|c| **c == 0).count(), 1);
    for o in outs.iter().filter(|o| !o.status.success()) {
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{err}");
        assert!(err.contains(refusal), "{err}");
    }
}

const BOUND: [&str; 8] = [
    "--action", "push", "--repo", "r", "--branch", "main", "--sha", SHA,
];

#[test]
fn one_of_many_racing_calls_consumes_an_approval() {
    let s = Sandbox::new("consume");
    for by_id in [false, true] {
        let id = s.approved("push");
        let mut call = vec!["approval", "use"];
        call.push(if by_id { &id } else { "--match" });
        call.extend(BOUND);
        let runs: Vec<_> = (0..8).map(|i| (format!("w{i}"), args(&call))).collect();
        let refusal = if by_id {
            "already used"
        } else {
            "no approved unused ask"
        };
        won(&s.race(&runs), refusal);
    }
}

#[test]
fn one_of_many_racing_calls_records_a_release_push() {
    let s = Sandbox::new("push");
    let id = s.approved("release");
    let mut used = BOUND;
    used[1] = "release";
    let mut call = vec!["approval", "use", &id];
    call.extend(used);
    s.run("rel", &call);
    let push = [
        "approval", "push", &id, "--repo", "r", "--branch", "main", "--sha", SHA,
    ];
    let runs: Vec<_> = (0..6).map(|i| (format!("w{i}"), args(&push))).collect();
    won(&s.race(&runs), "already pushed");
}

#[test]
fn a_locked_db_refuses_a_push_with_exit_4() {
    let s = Sandbox::new("locked");
    let id = s.approved("release");
    let mut used = BOUND;
    used[1] = "release";
    let mut call = vec!["approval", "use", &id];
    call.extend(used);
    s.run("rel", &call);
    let push = [
        "approval", "push", &id, "--repo", "r", "--branch", "main", "--sha", SHA,
    ];
    let holder = s.db();
    holder.execute_batch("BEGIN EXCLUSIVE").expect("lock");
    assert_eq!(s.run_at("w1", NOW, &push).status.code(), Some(4));
    holder.execute_batch("ROLLBACK").expect("unlock");
    s.run("w1", &push);
}

#[test]
fn an_approval_used_before_pushes_were_recorded_counts_as_pushed() {
    let s = Sandbox::new("v7");
    for step in &INBOX_MIGRATIONS[..7] {
        s.sql(step);
    }
    s.sql(&format!(
        "PRAGMA user_version = 7;
         INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, status, created_at, updated_at)
           VALUES ('9.1', '9', 1, 0, 's1', 'spec-s1', 'Q?', 'answered', '{T1}', '{T1}');
         INSERT INTO prod_actions (decision_id, action, repo, branch, sha, used_at, used_by)
           VALUES ('9.1', 'release', 'r', 'main', '{SHA}', '{T1}', 'rel');"
    ));
    s.run("s1", &["list"]);
    assert_eq!(
        s.rows("SELECT pushed_at || ' ' || pushed_by FROM prod_actions"),
        [format!("{T1} schema v8")]
    );
}

#[test]
fn two_answers_at_once_flush_one_message() {
    let s = Sandbox::new("answers");
    let (a, b) = (s.ask("7"), s.ask("7"));
    let runs = [
        ("w1".to_owned(), args(&["answer", &a, "a"])),
        ("w2".to_owned(), args(&["answer", &b, "b"])),
    ];
    assert_eq!(codes(&s.race(&runs)), [0, 0]);
    assert_eq!(s.lines("sends"), ["s1"]);
    let body = s.lines("bodies").join("\n");
    assert!(body.contains(&a) && body.contains(&b), "{body}");
}

#[test]
fn passes_at_once_send_what_waits_once() {
    let s = Sandbox::new("passes");
    let id = s.ask("7");
    s.sql(&format!(
        "UPDATE decisions SET status = 'answered', answer_kind = 'pick', answer_option = 'a', \
           delivery = 'waiting', answered_at = '{T1}' WHERE id = '{id}';
         INSERT INTO notes (id, session_id, session_name, title, created_at, delivery, replied_at, reply) \
           VALUES (1, 's2', 'worker-2', 'Heads up', '{T1}', 'waiting', '{T1}', 'r');
         INSERT INTO note_replies (note_id, text, replied_at) VALUES (1, 'r', '{T1}');
         INSERT INTO chats (text, sent_at, status) VALUES ('hello', '{T1}', 'waiting');"
    ));
    fs::write(
        s.path("sessions.json"),
        SESSIONS.replace(
            "[{",
            r#"[{"id":"s2","name":"worker-2","status":"idle","running":true},{"#,
        ),
    )
    .expect("write sessions");
    let runs: Vec<_> = (0..4)
        .map(|i| (format!("w{i}"), args(&["retry", "--waiting"])))
        .collect();
    s.race(&runs);
    let mut sends = s.lines("sends");
    sends.sort();
    assert_eq!(sends, ["chief", "s1", "s2"]);
}

fn chat(s: &Sandbox, text: &str) {
    s.sql(&format!(
        "INSERT INTO chats (text, sent_at, status) VALUES ('{text}', '{T1}', 'waiting')"
    ));
}

const REFUSALS: &str = "SELECT substr(source_id, 1, instr(source_id, ':') - 1) || ' ' || state || ' ' || resolution \
     FROM delivery_log ORDER BY id";

#[test]
fn a_chat_that_lands_closes_the_refused_ones() {
    let s = Sandbox::new("chat-closes");
    s.run("s1", &["list"]);
    fs::write(s.path("refuse"), "message is too long").expect("write");
    chat(&s, "first");
    s.run_at("w1", NOW, &["retry", "--waiting"]);
    assert_eq!(s.rows(REFUSALS), ["chat open "]);
    fs::remove_file(s.path("refuse")).expect("remove");
    chat(&s, "second");
    s.run("w1", &["retry", "--waiting"]);
    assert_eq!(s.rows(REFUSALS), ["chat resolved retried"]);
}

#[test]
fn a_chat_refused_twice_stays_one_entry() {
    let s = Sandbox::new("chat-twice");
    s.run("s1", &["list"]);
    fs::write(s.path("refuse"), "too many messages").expect("write");
    chat(&s, "hello");
    s.run_at("w1", NOW, &["retry", "--waiting"]);
    let first = s.rows("SELECT reason FROM delivery_log");
    s.run_at("w1", "2026-11-10T12:00:20Z", &["retry", "--waiting"]);
    s.run_at("w1", "2026-11-10T12:01:00Z", &["retry", "--waiting"]);
    let second = s.rows("SELECT reason FROM delivery_log");
    assert_eq!((first.len(), second.len()), (1, 1), "{first:?} {second:?}");
    assert_ne!(first, second);
}

#[test]
fn two_messages_refused_in_one_chain_keep_their_own_entries() {
    let s = Sandbox::new("chain");
    let (a, b) = (s.ask("7"), s.ask("8"));
    fs::write(s.path("refuse"), "too many messages").expect("write");
    s.run_at("w1", NOW, &["answer", &a, "a"]);
    s.run_at("w1", "2026-11-10T12:01:00Z", &["answer", &b, "a"]);
    let bodies = s.rows("SELECT body FROM delivery_log ORDER BY id");
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(
        bodies[0].contains(&a) && bodies[1].contains(&b),
        "{bodies:?}"
    );
}

/// agent-manager's state: sessions `(id, name, agent id, archived)` in one cwd
/// and messages `(id, recipient, body)` sent ten minutes ago and dropped.
fn state(s: &Sandbox, sessions: &[(&str, &str, &str, u8)], messages: &[(i64, &str, &str)]) {
    let db = Connection::open(s.path("state.db")).expect("open state");
    db.execute_batch(
        "CREATE TABLE sessions (id TEXT PRIMARY KEY, name TEXT, tool TEXT, cwd TEXT, status TEXT, \
           archived INTEGER, agent_session_id TEXT, retired_agent_session_id TEXT, released_agent_session_id TEXT);
         CREATE TABLE session_inbox (id INTEGER PRIMARY KEY, session_id TEXT, sender_id TEXT, sender_name TEXT, \
           body TEXT, sent_at INTEGER, delivered_at INTEGER, dropped_at INTEGER);",
    )
    .expect("state schema");
    for (id, name, agent, archived) in sessions {
        db.execute(
            "INSERT INTO sessions VALUES (?1, ?2, 'claude', '/w/repo', 'idle', ?3, ?4, '', '')",
            rusqlite::params![id, name, archived, agent],
        )
        .expect("session");
    }
    for (id, to, body) in messages {
        db.execute(
            "INSERT INTO session_inbox VALUES (?1, ?2, 'w1', 'w', ?3, 1794311400, 0, 1)",
            rusqlite::params![id, to, body],
        )
        .expect("message");
    }
}

fn transcript(s: &Sandbox, agent: &str, body: &str) {
    let dir = s.path("projects/-w-repo");
    fs::create_dir_all(&dir).expect("projects");
    let line = format!(
        r#"{{"type":"user","timestamp":"2026-11-10T11:55:00+00:00","message":{{"content":[{{"type":"text","text":"[agent-manager] Message from w: {body}"}}]}}}}"#
    );
    fs::write(dir.join(format!("{agent}.jsonl")), line + "\n").expect("transcript");
}

#[test]
fn a_siblings_transcript_is_not_the_recipients() {
    let s = Sandbox::new("sibling");
    state(
        &s,
        &[("A", "wa", "aa", 0), ("B", "wb", "bb", 0)],
        &[
            (1, "A", "for sibling"),
            (2, "A", "in own file"),
            (3, "A", "in rotated file"),
        ],
    );
    transcript(&s, "bb", "for sibling");
    transcript(&s, "aa", "in own file");
    transcript(&s, "rotated", "in rotated file");
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(
        s.rows("SELECT source_id || ' ' || kind FROM delivery_log ORDER BY source_id"),
        ["1 lost", "2 false_drop", "3 false_drop"]
    );
}

#[test]
fn a_routine_reply_stays_lost_while_chief_is_down() {
    let s = Sandbox::new("routine");
    state(
        &s,
        &[("r1", "digest-1217", "ar", 1)],
        &[(1, "r1", "synthetic reply")],
    );
    // Never marked dropped: lost by where it was sent, not by its transcript.
    Connection::open(s.path("state.db"))
        .and_then(|db| db.execute("UPDATE session_inbox SET dropped_at = 0", []))
        .expect("state");
    fs::write(s.path("sessions.json"), "[]").expect("write sessions");
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(
        s.rows("SELECT kind || ' ' || state FROM delivery_log"),
        ["lost open"]
    );
    assert_eq!(s.lines("sends"), [""; 0]);
}

#[test]
fn scans_at_once_keep_one_entry_a_message() {
    let s = Sandbox::new("scans");
    let messages: Vec<(i64, &str, &str)> = (1..=40).map(|i| (i, "gone", "synthetic")).collect();
    state(&s, &[], &messages);
    s.run("s1", &["list"]);
    let runs: Vec<_> = (0..4)
        .map(|i| (format!("w{i}"), args(&["delivery", "scan"])))
        .collect();
    assert_eq!(codes(&s.race(&runs)), [0; 4]);
    assert_eq!(
        s.rows("SELECT COUNT(*) || ' ' || COUNT(DISTINCT source_id) FROM delivery_log"),
        ["40 40"]
    );
}

#[test]
fn a_refused_call_is_retried_only_by_its_sender_within_ten_minutes() {
    let s = Sandbox::new("telemetry");
    s.run("s1", &["list"]);
    s.sql(zen_flowdb::TELEMETRY_SCHEMA);
    // (sender, ok, time)
    let calls = [
        ("w1", 0, "11:00"),
        ("w1", 1, "11:05"),
        ("w2", 0, "11:00"),
        ("w2", 1, "11:11"),
        ("w3", 0, "11:00"),
        ("w1", 1, "11:01"),
    ];
    for (i, (sender, ok, at)) in calls.iter().enumerate() {
        s.sql(&format!(
            "INSERT INTO tool_calls (id, session_id, tool_use_id, am_session, ts, tool, mcp_server, ok, error, source) \
             VALUES ({i}, 'c', 'u{i}', '{sender}', '2026-11-10T{at}:00.000Z', 'send_session', 'agent-manager', {ok}, \
             'refused', 'hook')"
        ));
    }
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(
        s.rows("SELECT sender || ' ' || state FROM delivery_log ORDER BY sender"),
        ["w1 resolved", "w2 open", "w3 open"]
    );
}

fn picture(s: &Sandbox, name: &str) -> String {
    let p = s.path(name);
    fs::write(&p, "x").expect("write picture");
    p.display().to_string()
}

#[test]
fn purge_finds_copies_made_under_another_home() {
    let s = Sandbox::new("home");
    let pic = picture(&s, "a.png");
    let id = s.run(
        "s1",
        &[
            "ask", "5", "-q", "Q?", "-o", "a", "-o", "b", "--attach", &pic,
        ],
    );
    let copy = PathBuf::from(s.rows("SELECT path FROM attachments").remove(0));
    assert!(copy.is_file());
    s.run("w1", &["answer", &id, "a"]);
    let other = s.path("other-home");
    let out = s
        .command("w1", NOW, &["delete", &id, "--purge"])
        .env("HOME", &other)
        .env("XDG_CACHE_HOME", other.join(".cache"))
        .output()
        .expect("run delete");
    assert!(out.status.success(), "{out:?}");
    assert!(!copy.exists());
    assert!(copy.parent().is_some_and(|d| !d.exists()));
}

#[test]
fn a_write_that_fails_removes_only_its_own_copies() {
    let s = Sandbox::new("rollback");
    let (keep, new) = (picture(&s, "keep.png"), picture(&s, "new.png"));
    let id = s.run(
        "s1",
        &[
            "ask", "5", "-q", "Q?", "-o", "a", "-o", "b", "--attach", &keep,
        ],
    );
    let folder = PathBuf::from(s.rows("SELECT path FROM attachments").remove(0));
    let folder = folder.parent().expect("owner folder");
    s.sql("CREATE TRIGGER boom BEFORE UPDATE ON decisions BEGIN SELECT RAISE(ABORT, 'boom'); END");
    let out = s.run_at("s1", NOW, &["attach", &id, &new]);
    assert!(!out.status.success());
    assert!(!folder.join("new.png").exists());
    assert!(folder.join("keep.png").is_file());
    assert_eq!(s.rows("SELECT name FROM attachments"), ["keep.png"]);
}

/// Returns `screen0`, `screen1`, ... to successive captures and logs key presses.
const TMUX: &str = r#"#!/bin/sh
case "$3" in
capture-pane)
  n=$(cat "$STUB/captures" 2>/dev/null || echo 0)
  echo $((n + 1)) >"$STUB/captures"
  cat "$STUB/screen$n" ;;
send-keys) echo "$*" >>"$STUB/keys" ;;
esac
"#;

/// Answers one ask whose session's pane shows `screens` in turn.
fn answered_over(name: &str, screens: &[&str]) -> Vec<String> {
    let s = Sandbox::new(name);
    let tmux = s.path("bin/tmux");
    fs::write(&tmux, TMUX).expect("write stub");
    fs::set_permissions(&tmux, fs::Permissions::from_mode(0o755)).expect("chmod stub");
    for (i, line) in screens.iter().enumerate() {
        let rule = "──────────";
        let screen = format!("output\n{rule}\n{line}\n{rule}\n");
        fs::write(s.path(&format!("screen{i}")), screen).expect("write screen");
    }
    fs::write(
        s.path("sessions.json"),
        SESSIONS.replace(r#""name":"spec-s1""#, r#""name":"spec-s1","tool":"claude""#),
    )
    .expect("write sessions");
    let id = s.ask("7");
    s.run("w1", &["answer", &id, "a"]);
    s.lines("keys")
}

const STUCK: &str = "❯ [Pasted text #1 +12 lines]";

#[test]
fn a_paste_stuck_twice_is_submitted_once() {
    assert_eq!(
        answered_over("stuck", &[STUCK, STUCK, "❯ "]),
        ["-L agentmgr send-keys -t am_s1 Enter"]
    );
}

#[test]
fn a_paste_stuck_once_is_left_alone() {
    assert_eq!(answered_over("cleared", &[STUCK, "❯ "]), [""; 0]);
}

#[test]
fn no_cli_call_closes_a_prod_ask() {
    let s = Sandbox::new("cli-close");
    let id = s.run(
        "s1",
        &[
            "ask", "796", "--prod", "push", "--repo", "r", "--branch", "main", "--sha", SHA,
        ],
    );
    let calls: [&[&str]; 4] = [
        &["answer", &id, "a"],
        &["answer", &id, "b"],
        &["answer", &id, "--text", "Approve"],
        &["resolve", &id],
    ];
    for session in ["s1", "s2", ""] {
        for call in calls {
            let out = s.run_at(session, NOW, call);
            assert_eq!(out.status.code(), Some(1), "{session} {call:?}");
            assert_eq!(
                String::from_utf8_lossy(&out.stderr),
                format!("zen-inbox: {id} is a prod-action ask; answer it in the decisions panel\n")
            );
        }
    }
    assert_eq!(
        s.rows("SELECT status || ' ' || rev FROM decisions"),
        ["open 0"]
    );
    assert!(s.lines("sends").is_empty());
}

#[test]
fn a_prod_ask_is_withdrawn_by_its_asker_or_by_force() {
    let s = Sandbox::new("withdraw");
    let ask = |task| {
        s.run(
            "s1",
            &[
                "ask", task, "--prod", "push", "--repo", "r", "--branch", "main", "--sha", SHA,
            ],
        )
    };
    let (own, other) = (ask("796"), ask("797"));
    s.run("s1", &["withdraw", &own]);
    let out = s.run_at("chief", NOW, &["withdraw", &other]);
    assert_eq!(out.status.code(), Some(1));
    s.run("chief", &["withdraw", &other, "--force"]);
    assert_eq!(
        s.rows("SELECT status FROM decisions"),
        ["withdrawn", "withdrawn"]
    );
    let mut check = vec!["approval", "check", &own];
    check.extend(BOUND);
    assert_eq!(s.run_at("s1", NOW, &check).status.code(), Some(1));
}

#[test]
fn a_match_takes_the_oldest_approved_ask_and_no_other_row() {
    let s = Sandbox::new("match");
    let ids: Vec<String> = (800..808)
        .map(|task| s.approved_ask(&task.to_string(), "push"))
        .collect();
    // Older than the two that match: hold, free text, talk, open, withdrawn, used.
    for (i, set) in [
        "answer_option = 'b'",
        "answer_kind = 'text', answer_option = ''",
        "answer_kind = 'talk', answer_option = ''",
        "status = 'open', answer_kind = '', answer_option = ''",
        "status = 'withdrawn'",
    ]
    .iter()
    .enumerate()
    {
        s.sql(&format!(
            "UPDATE decisions SET {set} WHERE id = '{}'",
            ids[i]
        ));
    }
    s.sql(&format!(
        "UPDATE prod_actions SET used_at = '{T1}', used_by = 'earlier' WHERE decision_id = '{}'",
        ids[5]
    ));
    let mut call = vec!["approval", "use", "--match"];
    call.extend(BOUND);
    assert_eq!(s.run("hook", &call), format!("used {} by hook", ids[6]));
    assert_eq!(s.run("hook", &call), format!("used {} by hook", ids[7]));
    assert_eq!(s.run_at("hook", NOW, &call).status.code(), Some(1));
    assert_eq!(
        s.rows("SELECT used_by FROM prod_actions ORDER BY rowid"),
        ["", "", "", "", "", "earlier", "hook", "hook"]
    );
    let mut short = call.clone();
    let last = short.len() - 1;
    short[last] = &SHA[..12];
    assert_eq!(s.run_at("hook", NOW, &short).status.code(), Some(2));
}

#[test]
fn a_run_approval_covers_only_its_exact_command() {
    let s = Sandbox::new("run-exact");
    let cmd = "uv run publish.py --apply  --so prod";
    let id = s.run(
        "s1",
        &["ask", "796", "--prod", "run", "--repo", "r", "--cmd", cmd],
    );
    s.sql(&format!(
        "UPDATE decisions SET status = 'answered', answer_kind = 'pick', answer_option = 'a' \
         WHERE id = '{id}'"
    ));
    for near in [
        format!("{cmd} "),
        cmd.replacen("  ", " ", 1),
        cmd.replace("prod", "dev"),
        cmd.to_uppercase(),
    ] {
        for target in [id.as_str(), "--match"] {
            let call = [
                "approval", "use", target, "--action", "run", "--repo", "r", "--cmd", &near,
            ];
            assert_eq!(s.run_at("s1", NOW, &call).status.code(), Some(1), "{near}");
        }
    }
    assert_eq!(s.rows("SELECT used_at FROM prod_actions"), [""]);
}

#[test]
fn an_approval_stays_listed_for_twelve_hours_exactly() {
    let s = Sandbox::new("open-window");
    let id = s.approved_ask("796", "deploy");
    let at = |now| {
        let out = s.run_at("s1", now, &["approval", "open"]);
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(at("2026-11-10T23:00:00Z").starts_with(&id));
    assert_eq!(at("2026-11-10T23:00:01Z"), "");
    // A consumed action that is not a release has no push to wait for.
    let mut used = BOUND;
    used[1] = "deploy";
    let mut call = vec!["approval", "use", &id];
    call.extend(used);
    s.run("s1", &call);
    assert_eq!(at(NOW), "");
}

#[test]
fn asks_and_notes_filed_at_once_get_consecutive_ids() {
    let s = Sandbox::new("ids");
    s.run("s1", &["list"]);
    let sorted = |outs: Vec<Output>| {
        assert_eq!(codes(&outs), [0; 6]);
        let mut ids: Vec<String> = outs
            .iter()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .collect();
        ids.sort();
        ids
    };
    let asks: Vec<_> = (0..6)
        .map(|_| ("s1".into(), args(&["ask", "9", "-q", "Q?"])))
        .collect();
    assert_eq!(
        sorted(s.race(&asks)),
        ["9.1", "9.2", "9.3", "9.4", "9.5", "9.6"]
    );
    let notes: Vec<_> = (0..6)
        .map(|_| ("c1".into(), args(&["note", "--title", "n"])))
        .collect();
    assert_eq!(sorted(s.race(&notes)), ["n1", "n2", "n3", "n4", "n5", "n6"]);
}

#[test]
fn deletes_at_once_hide_a_row_once() {
    let s = Sandbox::new("delete-race");
    let id = s.ask("7");
    s.run("s1", &["answer", &id, "a"]);
    let runs: Vec<_> = (0..6)
        .map(|_| (String::new(), args(&["delete", &id])))
        .collect();
    let mut got = codes(&s.race(&runs));
    got.sort_unstable();
    assert_eq!(got, [0, 1, 1, 1, 1, 1]);
}

#[test]
fn a_delete_racing_the_flush_never_loses_the_answer() {
    for round in 0..6 {
        let s = Sandbox::new(&format!("delete-flush-{round}"));
        let (first, second) = (s.ask("7"), s.ask("7"));
        s.run("u", &["answer", &first, "a"]);
        let mut runs = [
            (String::new(), args(&["answer", &second, "a"])),
            (String::new(), args(&["delete", &first])),
        ];
        if round % 2 == 1 {
            runs.reverse();
        }
        let mut outs = s.race(&runs);
        if round % 2 == 1 {
            outs.reverse();
        }
        assert!(outs[0].status.success());
        let body = s.lines("bodies").join("\n");
        assert!(body.contains(&first) && body.contains(&second), "{body}");
        assert_eq!(s.lines("sends").len(), 1);
        let row = s.rows(&format!(
            "SELECT delivery || ' ' || (deleted_at != '') FROM decisions WHERE id = '{first}'"
        ));
        match outs[1].status.code() {
            Some(0) => assert_eq!(row, ["sent 1"]),
            Some(1) => assert_eq!(row, ["sent 0"]),
            code => panic!("delete exited {code:?}"),
        }
    }
}

#[test]
fn only_a_delivered_user_turn_counts_as_received() {
    let s = Sandbox::new("turns");
    let long = format!("synthetic {}", "lorem ".repeat(60));
    let bodies = [
        "echoed by a tool",
        "no marker here",
        "from an earlier turn",
        "say \"hi\" to\nthe \\ team\twith tabs",
        &format!("{long}tail B"),
        "only in a stale file",
        "in a retired file",
    ];
    let messages: Vec<(i64, &str, &str)> = (1..)
        .zip(bodies)
        .map(|(id, body)| (id, "A", body))
        .collect();
    state(&s, &[("A", "wa", "aa", 0)], &messages);
    Connection::open(s.path("state.db"))
        .expect("state db")
        .execute("UPDATE sessions SET retired_agent_session_id = 'old'", [])
        .expect("retire");
    let dir = s.path("projects/-w-repo");
    fs::create_dir_all(&dir).expect("projects");
    let turn = |at: &str, content: serde_json::Value| {
        serde_json::json!({"type": "user", "timestamp": at, "message": {"content": content}})
            .to_string()
    };
    let delivered = |body: &str| format!("[agent-manager] Message from w:\n\n{body}");
    let now = "2026-11-10T11:55:00+00:00";
    let lines = [
        turn(
            now,
            serde_json::json!([{"type": "tool_result", "content": delivered(bodies[0])}]),
        ),
        turn(now, bodies[1].into()),
        turn("2026-11-10T09:00:00+00:00", delivered(bodies[2]).into()),
        turn(now, delivered("say \"hi\" to the \\ team with tabs").into()),
        turn(now, delivered(&format!("{long}tail A")).into()),
    ];
    fs::write(dir.join("aa.jsonl"), lines.join("\n")).expect("transcript");
    for (name, body) in [("stale", bodies[5]), ("old", bodies[6])] {
        let path = dir.join(format!("{name}.jsonl"));
        fs::write(&path, turn(now, delivered(body).into())).expect("transcript");
        let file = fs::File::options().write(true).open(&path).expect("open");
        file.set_modified(std::time::UNIX_EPOCH).expect("age");
    }
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(
        s.rows("SELECT source_id || ' ' || kind FROM delivery_log ORDER BY source_id"),
        [
            "1 lost",
            "2 lost",
            "3 lost",
            "4 false_drop",
            "5 false_drop",
            "6 lost",
            "7 false_drop"
        ]
    );
}

#[test]
fn state_db_follows_the_manager_on_path() {
    let s = Sandbox::new("state-path");
    let support = if cfg!(target_os = "macos") {
        "home/Library/Application Support"
    } else {
        "home/.config"
    };
    let looked_for = |nanduti_home: &str| {
        let mut c = s.command("s1", NOW, &["delivery", "scan"]);
        c.env_remove("ZEN_AM_STATE_DB")
            .env("NANDUTI_HOME", nanduti_home);
        let out = c.output().expect("run zen-inbox");
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout)
    };
    let under = |dir: &str| format!("{}/{dir}/state.db", s.path(support).display());
    let plain = looked_for("");
    assert!(plain.contains(&under("agent-manager")), "{plain}");
    fs::rename(s.path("bin/agent-manager"), s.path("bin/nanduti")).expect("rename");
    symlink(s.path("bin/nanduti"), s.path("bin/agent-manager")).expect("alias");
    let aliased = looked_for("");
    assert!(aliased.contains(&under("nanduti")), "{aliased}");
    let moved = looked_for("/n/home");
    assert!(moved.contains("/n/home/state.db"), "{moved}");
}

/// A chat row as the panel leaves it, `ago` seconds before `NOW`.
fn chat_row(s: &Sandbox, text: &str, status: &str, error: &str, ago: i64) {
    let at = format!("datetime('2026-11-10 12:00:00', '-{ago} seconds')");
    let at = format!("replace({at}, ' ', 'T') || '+00:00'");
    s.sql(&format!(
        "INSERT INTO chats (task, text, sent_at, status, error, claimed_at) \
         VALUES ('', '{text}', {at}, '{status}', '{error}', {at})"
    ));
}

fn chiefs(s: &Sandbox) -> String {
    s.lines("chiefs").join("\n")
}

#[test]
fn a_chat_claim_is_taken_over_only_after_a_minute() {
    let s = Sandbox::new("stale-chat");
    s.run("s1", &["list"]);
    chat_row(&s, "lost", "sending", "", 60);
    s.run("", &["retry", "--waiting"]);
    assert!(s.lines("chiefs").is_empty());
    s.sql("DELETE FROM chats");
    chat_row(&s, "lost", "sending", "", 61);
    s.run("", &["retry", "--waiting"]);
    assert!(chiefs(&s).ends_with("lost"), "{}", chiefs(&s));
}

#[test]
fn a_chat_says_how_late_it_is_from_ten_minutes() {
    for (ago, error, want) in [
        (599, "no live session named chief", "-- ping"),
        (
            600,
            "no live session named chief",
            "-- (written 10m ago, queued while chief was down) ping",
        ),
        (10_800, "queued behind c9", "-- (written 3h ago) ping"),
    ] {
        let s = Sandbox::new(&format!("late-{ago}"));
        s.run("s1", &["list"]);
        chat_row(&s, "ping", "waiting", error, ago);
        s.run("", &["retry", "--waiting"]);
        assert!(chiefs(&s).ends_with(want), "{}", chiefs(&s));
    }
}

#[test]
fn a_stored_project_is_asked_again_after_a_day() {
    let s = Sandbox::new("project-ttl");
    s.ask("41");
    s.sql(
        "INSERT INTO task_projects (task, project, checked_at) \
         VALUES ('41', 'Alpha', '2026-11-10T12:00:00+00:00')",
    );
    // No board on PATH: every task asked for again counts as failed.
    let asked = |now| {
        let out = s.run_at("s1", now, &["projects"]);
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    assert_eq!(asked("2026-11-11T11:59:00Z"), "resolved 0, failed 0");
    assert_eq!(asked("2026-11-11T12:01:00Z"), "resolved 0, failed 1");
    assert_eq!(s.rows("SELECT project FROM task_projects"), ["Alpha"]);
}

#[test]
fn a_long_reply_redirected_to_chief_is_cut_inside_the_limit() {
    let s = Sandbox::new("long-reply");
    s.run("s1", &["list"]);
    fs::write(s.path("limits"), r#"{"max_message_bytes":1000}"#).expect("limits");
    fs::write(
        s.path("sessions.json"),
        r#"[{"id":"s1","name":"spec-s1","running":true,"archived":true},
        {"id":"c1","name":"chief","status":"idle","running":true}]"#,
    )
    .expect("sessions");
    let reply = "é".repeat(800);
    s.sql(&format!(
        "INSERT INTO notes (id, task, session_id, session_name, title, body, created_at, reply, replied_at, delivery) \
           VALUES (1, '7', 's1', 'spec-s1', 'Done', '', '{T1}', '{reply}', '{T1}', 'failed'); \
         INSERT INTO note_replies (note_id, text, replied_at) VALUES (1, '{reply}', '{T1}');"
    ));
    s.run("w1", &["retry", "s1", "--to-chief"]);
    // The stub logs one line per argument line.
    let sent = s.lines("bodies").join("\n");
    assert!(
        sent.starts_with("[zen-inbox] This reply was meant for"),
        "{sent}"
    );
    assert!(sent.len() < 1000 && sent.ends_with('é'), "{}", sent.len());
}

/// Ten minutes before [`NOW`], and the minute after it, in nanduti's ns.
const SENT: i64 = 1_794_311_400_000_000_000;
const GONE: i64 = SENT + 60_000_000_000;

/// nanduti's state with cancel columns: recipients s1 (live) and d1
/// (archived), sender w1, and messages `(id, recipient)` queued by w1.
fn cancellable(s: &Sandbox, messages: &[(i64, &str)]) -> Connection {
    let db = Connection::open(s.path("state.db")).expect("open state");
    db.execute_batch(
        "CREATE TABLE sessions (id TEXT PRIMARY KEY, name TEXT, tool TEXT, cwd TEXT, status TEXT, \
           archived INTEGER, agent_session_id TEXT, retired_agent_session_id TEXT, released_agent_session_id TEXT);
         CREATE TABLE session_inbox (id INTEGER PRIMARY KEY, session_id TEXT, sender_id TEXT, sender_name TEXT, \
           body TEXT, fingerprint TEXT DEFAULT '', sent_at INTEGER, delivered_at INTEGER DEFAULT 0, \
           dropped_at INTEGER DEFAULT 0, cancelled_at INTEGER DEFAULT 0, replaced_by INTEGER DEFAULT 0, \
           auto INTEGER DEFAULT 0);
         INSERT INTO sessions VALUES ('s1', 'spec-s1', 'claude', '/w', 'idle', 0, 'a1', '', ''),
           ('d1', 'spec-d1', 'claude', '/w', 'dead', 1, 'a2', '', ''),
           ('w1', 'w', 'claude', '/w', 'working', 0, 'a3', '', '');",
    )
    .expect("state schema");
    for (id, to) in messages {
        db.execute(
            "INSERT INTO session_inbox (id, session_id, sender_id, sender_name, body, sent_at) \
             VALUES (?1, ?2, 'w1', 'w', 'made-up text', ?3)",
            rusqlite::params![id, to, SENT],
        )
        .expect("message");
    }
    db
}

fn cancel(db: &Connection, id: i64, replaced_by: i64) {
    db.execute(
        "UPDATE session_inbox SET cancelled_at = ?2, delivered_at = ?2, replaced_by = ?3 WHERE id = ?1",
        rusqlite::params![id, GONE, replaced_by],
    )
    .expect("cancel");
}

/// What nanduti does when `id`'s recipient ends first: a notice to the sender.
fn bounce(db: &Connection, id: i64, from: &str) {
    cancel(db, id, 0);
    db.execute(
        "INSERT INTO session_inbox (session_id, sender_id, sender_name, body, fingerprint, sent_at, auto) \
         VALUES ('w1', ?1, 'spec-d1', 'returned: made-up text', 'bounce ' || ?1, ?2, 1)",
        rusqlite::params![from, GONE],
    )
    .expect("notice");
}

const LOG: &str = "SELECT source_id || ' ' || kind || ' ' || state || ' ' || resolution \
                   FROM delivery_log ORDER BY CAST(source_id AS INTEGER)";

fn refused(s: &Sandbox, entry: &str, why: &str) {
    let out = s.run_at("s1", NOW, &["delivery", "resend", entry]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains(why), "{err}");
}

#[test]
fn a_message_withdrawn_between_scan_and_resend_is_not_sent() {
    let s = Sandbox::new("withdrawn");
    let state = cancellable(&s, &[(6479, "s1"), (6491, "s1")]);
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(s.rows(LOG), ["6479 held open ", "6491 held open "]);
    cancel(&state, 6479, 0);
    cancel(&state, 6491, 0);
    let ids = s.rows("SELECT CAST(id AS TEXT) FROM delivery_log ORDER BY id");
    for id in &ids {
        refused(&s, id, "withdrawn by w at 11:51");
        // The entry is closed by the refusal, and still says why.
        refused(&s, id, "withdrawn by w at 11:51");
    }
    assert_eq!(s.lines("sends"), [""; 0]);
    assert_eq!(
        s.rows(LOG),
        [
            "6479 held resolved withdrawn by w",
            "6491 held resolved withdrawn by w"
        ]
    );
    let listed = s.run("s1", &["delivery", "list", "--all"]);
    assert!(
        listed.contains("withdrawn by w at 11:51 · w → spec-s1"),
        "{listed}"
    );
}

#[test]
fn a_scan_closes_cancelled_and_replaced_entries_and_opens_none() {
    let s = Sandbox::new("cancelled");
    let state = cancellable(&s, &[(1, "s1"), (2, "s1"), (3, "s1"), (4, "d1")]);
    // Withdrawn before the first scan, even towards an archived session.
    cancel(&state, 4, 0);
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(
        s.rows(LOG),
        ["1 held open ", "2 held open ", "3 held open "]
    );
    cancel(&state, 1, 0);
    cancel(&state, 2, 9);
    // Dropped, then replaced: never cancelled, still superseded.
    state
        .execute_batch("UPDATE session_inbox SET dropped_at = 1, delivered_at = 1, replaced_by = 9 WHERE id = 3")
        .expect("drop");
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(
        s.rows(LOG),
        [
            "1 held resolved withdrawn by w",
            "2 held resolved replaced by a newer message from w",
            "3 held resolved replaced by a newer message from w"
        ]
    );
    assert_eq!(
        s.run("s1", &["delivery", "check", "2"]),
        "replaced by a newer message from w at 11:51"
    );
    assert_eq!(
        s.run("s1", &["delivery", "check", "4"]),
        "withdrawn by w at 11:51"
    );
    state
        .execute_batch("DELETE FROM session_inbox")
        .expect("age out");
    assert_eq!(
        s.run("s1", &["delivery", "check", "1"]),
        "withdrawn by w at 11:51"
    );
}

#[test]
fn a_returned_message_is_neither_failed_nor_resent() {
    let s = Sandbox::new("returned");
    let state = cancellable(&s, &[(1, "d1")]);
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(s.rows(LOG), ["1 lost open "]);
    bounce(&state, 1, "d1");
    let id = s
        .rows("SELECT CAST(id AS TEXT) FROM delivery_log")
        .remove(0);
    // Its recipient is down, and it still says it was returned.
    refused(&s, &id, "returned to w at 11:51, never typed in");
    assert_eq!(s.rows(LOG), ["1 lost resolved returned to w"]);
    // The notice waiting for its busy sender is no problem either.
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(s.rows(LOG), ["1 lost resolved returned to w"]);
    assert_eq!(s.lines("sends"), [""; 0]);
    // The sender ended before reading the notice: that one is lost.
    state
        .execute_batch("UPDATE sessions SET archived = 1 WHERE id = 'w1'")
        .expect("archive");
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(
        s.rows(LOG),
        ["1 lost resolved returned to w", "2 lost open "]
    );
}

#[test]
fn a_message_still_queued_is_never_sent_a_second_time() {
    let s = Sandbox::new("queued");
    let state = cancellable(&s, &[(1, "s1")]);
    s.run("s1", &["delivery", "scan"]);
    assert_eq!(s.rows(LOG), ["1 held open "]);
    let id = s
        .rows("SELECT CAST(id AS TEXT) FROM delivery_log")
        .remove(0);
    let why = "message 1 is still queued for spec-s1, which is at rest: it arrives by itself in \
               a moment, or something on its screen (a typed draft) holds it; look at its screen; \
               nothing sent";
    refused(&s, &id, why);
    let out = s.run_at("s1", NOW, &["delivery", "resend", "--to-chief", &id]);
    assert_eq!(out.status.code(), Some(1));
    // Being typed in counts as queued still.
    state
        .execute_batch("ALTER TABLE session_inbox ADD COLUMN claimed_at INTEGER DEFAULT 0")
        .and_then(|()| state.execute_batch("UPDATE session_inbox SET claimed_at = 1"))
        .expect("claim");
    refused(&s, &id, why);
    assert_eq!(s.lines("sends"), [""; 0]);
    assert!(s.lines("chiefs").is_empty());
    assert_eq!(s.rows(LOG), ["1 held open "]);
}

#[test]
fn a_queued_message_is_listed_and_refused_by_the_same_cause() {
    let s = Sandbox::new("queuedwhy");
    let state = cancellable(&s, &[(1, "s1")]);
    let closed = "which is closed: it does not arrive until you open spec-s1 again; nothing sent";
    let rest = "which is at rest: it arrives by itself in a moment, or something on its screen";
    // (status, running, archived, listed, refused with)
    for (status, running, archived, listed, why) in [
        ("finished", true, 0, "not delivered yet (finished)", rest),
        ("finished", false, 0, "not running", closed),
        ("idle", true, 0, "not delivered yet (idle)", rest),
        ("dead", false, 0, "not running", closed),
        (
            "working",
            true,
            0,
            "not delivered yet (working)",
            "it arrives when spec-s1 is free",
        ),
        (
            "waiting",
            true,
            0,
            "a dialog on screen",
            "which needs an answer on its screen first",
        ),
        (
            "errored",
            true,
            0,
            "stopped on an error",
            "which stopped on an error; look at its screen",
        ),
        ("idle", false, 1, "recipient is archived", closed),
    ] {
        state
            .execute(
                "UPDATE sessions SET status = ?1, archived = ?2 WHERE id = 's1'",
                rusqlite::params![status, archived],
            )
            .expect("status");
        let live =
            format!(r#"[{{"id":"s1","name":"spec-s1","status":"{status}","running":{running}}}]"#);
        fs::write(s.path("sessions.json"), live).expect("sessions");
        s.run("s1", &["delivery", "scan"]);
        let shown = s.run("s1", &["delivery", "list"]);
        assert!(shown.contains(listed), "{status} {running}: {shown}");
        let id = s
            .rows("SELECT CAST(id AS TEXT) FROM delivery_log")
            .remove(0);
        refused(&s, &id, why);
    }
    assert_eq!(s.lines("sends"), [""; 0]);
}

#[test]
fn a_message_that_cannot_be_checked_is_not_sent() {
    for gone in ["row", "file"] {
        let s = Sandbox::new(&format!("uncheckable-{gone}"));
        let state = cancellable(&s, &[(1, "s1")]);
        s.run("s1", &["delivery", "scan"]);
        let id = s
            .rows("SELECT CAST(id AS TEXT) FROM delivery_log")
            .remove(0);
        let why = if gone == "row" {
            state
                .execute_batch("DELETE FROM session_inbox")
                .expect("age out");
            "message 1 can no longer be checked (nanduti has dropped it from its log): \
             nothing sent"
        } else {
            drop(state);
            fs::remove_file(s.path("state.db")).expect("remove state");
            "could not check where message 1 stands"
        };
        for chief in [&[][..], &["--to-chief"]] {
            let args = [&["delivery", "resend"], chief, &[id.as_str()]].concat();
            let out = s.run_at("s1", NOW, &args);
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(3), "{gone}: {err}");
            assert!(err.contains(why), "{gone}: {err}");
            let out = "look at spec-s1's screen and send the text yourself if it is missing; \
                       x dismisses the entry";
            assert!(err.contains(out), "{gone}: {err}");
        }
        assert_eq!(s.lines("sends"), [""; 0]);
        assert_eq!(s.rows(LOG), ["1 held open "]);
    }
}

#[test]
fn a_lost_message_is_still_resent_once_it_cannot_be_checked() {
    for gone in ["row", "file"] {
        let s = Sandbox::new(&format!("lost-{gone}"));
        let state = cancellable(&s, &[(1, "s1"), (2, "d1")]);
        // Dropped and in no transcript, and waiting for an archived session.
        state
            .execute_batch("UPDATE session_inbox SET dropped_at = 1 WHERE id = 1")
            .expect("drop");
        s.run("s1", &["delivery", "scan"]);
        let kinds = s.rows("SELECT kind FROM delivery_log ORDER BY source_id");
        assert!(!kinds.contains(&"held".to_string()), "{kinds:?}");
        let ids = s.rows("SELECT CAST(id AS TEXT) FROM delivery_log ORDER BY source_id");
        // What zen-inbox logs when message-status says dropped.
        s.sql(
            "INSERT INTO delivery_log (kind, source, source_id, sender, recipient_name, body, reason, \
             first_seen, last_seen) VALUES ('unverified', 'status_poll', '7', 'zen-inbox', 'spec-s1', \
             'made-up text', 'dropped', '2026-11-10T11:50:00+00:00', '2026-11-10T11:50:00+00:00')",
        );
        let polled =
            s.rows("SELECT CAST(id AS TEXT) FROM delivery_log WHERE source = 'status_poll'");
        if gone == "row" {
            state
                .execute_batch("DELETE FROM session_inbox")
                .expect("age out");
        } else {
            drop(state);
            fs::remove_file(s.path("state.db")).expect("remove state");
        }
        s.run("s1", &["delivery", "resend", &ids[0]]);
        s.run("s1", &["delivery", "resend", "--to-chief", &ids[1]]);
        s.run("s1", &["delivery", "resend", &polled[0]]);
        assert_eq!(s.lines("sends"), ["s1", "c1", "s1"], "{gone}");
    }
}

#[test]
fn a_message_delivered_before_the_resend_is_not_sent() {
    let s = Sandbox::new("delivered");
    let state = cancellable(&s, &[(1, "s1")]);
    s.run("s1", &["delivery", "scan"]);
    let id = s
        .rows("SELECT CAST(id AS TEXT) FROM delivery_log")
        .remove(0);
    state
        .execute_batch("UPDATE session_inbox SET delivered_at = 1")
        .expect("deliver");
    refused(
        &s,
        &id,
        "message 1 was delivered to spec-s1 meanwhile: nothing sent",
    );
    assert_eq!(s.lines("sends"), [""; 0]);
    assert_eq!(s.rows(LOG), ["1 held resolved delivered_late"]);
}

#[test]
fn a_state_db_without_cancel_columns_still_resends() {
    let s = Sandbox::new("oldstate");
    state(
        &s,
        &[("s1", "spec-s1", "a1", 0)],
        &[(1, "s1", "made-up text")],
    );
    s.run("s1", &["delivery", "scan"]);
    let id = s
        .rows("SELECT CAST(id AS TEXT) FROM delivery_log")
        .remove(0);
    s.run("s1", &["delivery", "resend", &id]);
    assert_eq!(s.lines("sends"), ["s1"]);
}
