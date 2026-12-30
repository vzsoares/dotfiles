//! Messages lost to a closed recipient: who gets them, and that they leave
//! once. Each test runs again in a child whose PATH holds a stand-in
//! agent-manager, on a made-up state.db and inbox db.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use rusqlite::{Connection, params};
use zen_inbox::delivery::{self, Entry};
use zen_inbox::store::Inbox;

/// `send` logs `<target> <text>` as one line and answers with a message id.
/// `cancel-message` withdraws as a caller outside every session does; `cancel`
/// holds the refusal it prints instead.
/// `queue_then_fail` queues the copy and then reports a timeout.
const AM: &str = r#"#!/bin/sh
case "$1" in
sessions) cat "$STUB/sessions.json" ;;
send)
  [ -f "$STUB/slow" ] && sleep 1
  printf '%s %s\n' "$2" "$3" | tr '\n' ' ' >>"$STUB/sends"
  echo >>"$STUB/sends"
  if [ -f "$STUB/fail" ]; then echo "pane is wedged" >&2; exit 1; fi
  if [ -f "$STUB/queue_then_fail" ]; then
    rm "$STUB/queue_then_fail"
    body=$(printf '%s' "$3" | sed "s/'/''/g")
    sqlite3 "$STUB/state.db" "INSERT INTO session_inbox (id, session_id, sender_id, sender_name, body, sent_at, delivered_at) VALUES (900, '$2', '', 'zen-inbox', '$body', 1, 1)"
    echo "timed out" >&2; exit 1
  fi
  if [ -f "$STUB/withdraw" ]; then
    sqlite3 "$STUB/state.db" "UPDATE session_inbox SET delivered_at = 1 WHERE id = 2"
  fi
  n=$(wc -l <"$STUB/sends" | tr -d ' ')
  echo "{\"message_id\": $((100 + n))}" ;;
cancel-message)
  echo "$2" >>"$STUB/cancels"
  [ -f "$STUB/cancel_hits" ] && sqlite3 "$STUB/state.db" "$(cat "$STUB/cancel_hits")"
  if [ -f "$STUB/cancel" ]; then cat "$STUB/cancel" >&2; exit 1; fi
  sqlite3 "$STUB/state.db" "UPDATE session_inbox SET cancelled_at = strftime('%s', 'now'), delivered_at = strftime('%s', 'now'), taken_back = 1 WHERE id = $2 AND delivered_at = 0"
  echo "{\"message_id\": $2}" ;;
esac
"#;

/// Sends through the agent-manager stand-in as the real one does; `exited`
/// holds the refusal of a chief whose agent ended.
const CHIEF: &str = r#"#!/bin/sh
for m; do :; done
echo x >>"$STUB/tries"
[ -f "$STUB/slow" ] && case "$m" in *one) sleep 0.8 ;; *) sleep 0.1 ;; esac
if [ -f "$STUB/exited" ]; then echo "zen-chief: $(cat "$STUB/exited")" >&2; exit 1; fi
printf '%s\n' "$m" >>"$STUB/chief"
echo "{\"id\": \"$(wc -l <"$STUB/chief" | tr -d ' ')\"}"
"#;

const NOBODY_LIVE: &[(&str, &str)] = &[];
/// Recipient `w1` was started by `boss`; `peer` is the usual sender.
const EVERYONE: &[(&str, &str)] = &[
    ("b1", "boss"),
    ("p1", "peer"),
    ("o1", "orchestrator"),
    ("c1", "chief"),
];

struct World {
    dir: PathBuf,
}

impl World {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn state(&self) -> Connection {
        Connection::open(self.path("state.db")).expect("state.db")
    }

    fn inbox(&self) -> Inbox {
        Inbox::open(&self.path("zen-flow.db")).expect("inbox db")
    }

    fn session(&self, id: &str, name: &str, archived: bool, spawned_by: &str) {
        self.state()
            .execute(
                "INSERT INTO sessions (id, name, tool, archived, spawned_by) VALUES (?1, ?2, 'claude', ?3, ?4)",
                params![id, name, archived, spawned_by],
            )
            .expect("session");
    }

    fn live(&self, sessions: &[(&str, &str)]) {
        let list: Vec<_> = sessions
            .iter()
            .map(|(id, name)| {
                serde_json::json!({"id": id, "name": name, "status": "idle", "running": true})
            })
            .collect();
        fs::write(
            self.path("sessions.json"),
            serde_json::Value::from(list).to_string(),
        )
        .expect("sessions");
    }

    /// An undelivered message `id`, sent ten minutes ago.
    fn message(&self, id: i64, to: &str, from: &str, body: &str) {
        let sent = chrono::Utc::now() - chrono::Duration::minutes(10);
        self.state()
            .execute(
                "INSERT INTO session_inbox (id, session_id, sender_id, sender_name, body, sent_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, to, from, "peer", body, sent.timestamp()],
            )
            .expect("message");
    }

    /// The usual case: `peer` wrote to `w1`, which `boss` started and is now archived.
    fn lost(&self) {
        self.session("b1", "boss", false, "");
        self.session("p1", "peer", false, "");
        self.session("w1", "spec-w1", true, "b1");
        self.message(1, "w1", "p1", "the port is ready");
        self.live(EVERYONE);
    }

    fn scan(&self) {
        delivery::scan(&self.inbox()).expect("scan");
    }

    fn entries(&self) -> Vec<Entry> {
        delivery::list(&self.inbox(), true).expect("list")
    }

    fn single(&self) -> Entry {
        let mut es = self.entries();
        assert_eq!(es.len(), 1, "{es:?}");
        es.remove(0)
    }

    fn sends(&self) -> Vec<String> {
        fs::read_to_string(self.path("sends"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn cancels(&self) -> String {
        fs::read_to_string(self.path("cancels")).unwrap_or_default()
    }

    /// `peer` wrote to `w1`, which runs and is busy.
    fn held(&self) -> Entry {
        self.session("p1", "peer", false, "");
        self.session("w1", "spec-w1", false, "");
        self.state()
            .execute("UPDATE sessions SET status = 'working'", [])
            .expect("busy");
        self.message(1, "w1", "p1", "use port B");
        self.live(&[("p1", "peer"), ("w1", "spec-w1"), ("c1", "chief")]);
        self.scan();
        let e = self.single();
        assert_eq!((e.kind.as_str(), e.is_open()), ("held", true));
        e
    }

    fn targets(&self) -> Vec<String> {
        self.sends()
            .iter()
            .filter_map(|l| l.split(' ').next().map(str::to_owned))
            .collect()
    }

    fn sql(&self, sql: &str) {
        self.inbox().conn.execute_batch(sql).expect("inbox sql");
    }
}

/// `body` in a child with the stand-in on PATH.
fn world(test: &str, body: impl FnOnce(World)) {
    if let Some(dir) = std::env::var_os("STUB") {
        body(World { dir: dir.into() });
        return;
    }
    let dir = std::env::temp_dir().join(format!("zen-forward-{}-{test}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("bin")).expect("stub dir");
    let quiet = "#!/bin/sh\nexit 0\n";
    for (name, script) in [
        ("agent-manager", AM),
        ("zen-chief", CHIEF),
        ("terminal-notifier", quiet),
        ("osascript", quiet),
        ("zen-bell", quiet),
    ] {
        let path = dir.join("bin").join(name);
        fs::write(&path, script).expect("stub");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    Connection::open(dir.join("state.db"))
        .and_then(|c| {
            c.execute_batch(
                "CREATE TABLE sessions (id TEXT PRIMARY KEY, name TEXT, tool TEXT, cwd TEXT DEFAULT '', \
                 status TEXT DEFAULT 'idle', archived INTEGER, agent_session_id TEXT DEFAULT '', \
                 retired_agent_session_id TEXT DEFAULT '', released_agent_session_id TEXT DEFAULT '', \
                 spawned_by TEXT DEFAULT ''); \
                 CREATE TABLE session_inbox (id INTEGER PRIMARY KEY, session_id TEXT, sender_id TEXT, \
                 sender_name TEXT, body TEXT, sent_at INTEGER, delivered_at INTEGER DEFAULT 0, \
                 dropped_at INTEGER DEFAULT 0, cancelled_at INTEGER DEFAULT 0, \
                 taken_back INTEGER DEFAULT 0);",
            )
        })
        .expect("schema");
    let out = Command::new(std::env::current_exe().expect("test binary"))
        .args([test, "--exact", "--nocapture"])
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", dir.join("bin").display()),
        )
        .env("HOME", &dir)
        .env("STUB", &dir)
        .env("ZEN_AM_STATE_DB", dir.join("state.db"))
        .env("ZEN_FLOW_DB", dir.join("zen-flow.db"))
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
fn a_message_to_an_archived_session_goes_to_its_starter_once() {
    world(
        "a_message_to_an_archived_session_goes_to_its_starter_once",
        |w| {
            w.lost();
            w.scan();
            w.scan();
            let sends = w.sends();
            assert_eq!(sends.len(), 1, "{sends:?}");
            assert!(
                sends[0].starts_with(
                    "b1 (forwarded automatically, recipient closed: message 1: from peer (p1), \
                     meant for spec-w1 (w1), sent at "
                ),
                "{sends:?}"
            );
            assert!(sends[0].trim_end().ends_with(") the port is ready"));
            let e = w.single();
            assert_eq!(e.state, "resolved");
            assert_eq!(
                e.resolution,
                "forwarded, recipient closed: to boss as message 101"
            );
        },
    );
}

#[test]
fn a_gone_recipient_or_starter_falls_to_the_orchestrator_then_chief() {
    world(
        "a_gone_recipient_or_starter_falls_to_the_orchestrator_then_chief",
        |w| {
            w.session("p1", "peer", false, "");
            // No row at all, then a starter that is no longer live.
            w.message(1, "gone", "p1", "one");
            w.session("w2", "spec-w2", true, "dead");
            w.message(2, "w2", "p1", "two");
            // The orchestrator wrote it, and started the recipient.
            w.session("o1", "orchestrator", false, "");
            w.session("w3", "spec-w3", true, "o1");
            w.message(3, "w3", "o1", "three");
            w.live(EVERYONE);
            w.scan();
            assert_eq!(w.targets(), ["o1", "o1", "c1"]);
        },
    );
}

#[test]
fn a_recipient_with_a_live_namesake_or_only_stopped_keeps_resend() {
    world(
        "a_recipient_with_a_live_namesake_or_only_stopped_keeps_resend",
        |w| {
            w.lost();
            w.live(&[("b1", "boss"), ("w9", "spec-w1")]);
            // Stopped: listed as open, not running.
            w.session("w2", "spec-w2", false, "b1");
            w.message(2, "w2", "p1", "later");
            w.scan();
            assert!(w.sends().is_empty());
            let lost = w.entries().into_iter().find(|e| e.source_id == "1");
            let lost = lost.expect("entry");
            assert!(lost.is_open());
            let ib = w.inbox();
            assert!(delivery::shut(&ib, &w.entries()).expect("shut").is_empty());
            delivery::resend(&ib, lost.id, false).expect("resend");
            assert_eq!(w.targets(), ["w9"]);
        },
    );
}

#[test]
fn with_nobody_live_the_entry_waits_for_the_next_scan() {
    world("with_nobody_live_the_entry_waits_for_the_next_scan", |w| {
        w.lost();
        w.live(NOBODY_LIVE);
        w.scan();
        assert!(w.sends().is_empty());
        let e = w.single();
        assert!(e.is_open());
        assert!(
            e.reason.ends_with("; nobody live to forward it to"),
            "{e:?}"
        );
        // However long it waited, it is not closed unsent.
        w.sql("UPDATE delivery_log SET first_seen = '2000-01-01T00:00:00+00:00'");
        w.scan();
        assert!(w.single().is_open());
        w.live(&[("c1", "chief")]);
        w.scan();
        assert_eq!(w.targets(), ["c1"]);
        assert!(!w.single().is_open());
    });
}

#[test]
fn the_users_words_stay_until_the_user_forwards_them() {
    world("the_users_words_stay_until_the_user_forwards_them", |w| {
        w.lost();
        w.session("t1", "cockpit", false, "");
        w.state()
            .execute("UPDATE sessions SET tool = 'terminal' WHERE id = 't1'", [])
            .expect("terminal");
        w.state()
            .execute("DELETE FROM session_inbox", [])
            .expect("clear");
        // From the cockpit's terminal, from outside any session, from an
        // unknown one, and two that zen-inbox sent from an agent's session.
        w.message(1, "w1", "t1", "typed in the cockpit");
        w.message(2, "w1", "", "from a shell");
        w.message(3, "w1", "zz", "from an unknown session");
        w.message(
            4,
            "w1",
            "p1",
            "[zen-inbox] Answers to your decisions:\n7.1 a",
        );
        w.message(5, "w1", "p1", "an answer zen-inbox recorded");
        // nanduti returned an answer to the session that sent it, since closed.
        w.session("x1", "spec-x1", true, "b1");
        w.message(
            6,
            "x1",
            "p1",
            "Returned to you:\n[zen-inbox] Answers to your decisions:\n8.1 b",
        );
        w.state()
            .execute_batch(
                "ALTER TABLE session_inbox ADD COLUMN auto INTEGER DEFAULT 0; \
                 ALTER TABLE session_inbox ADD COLUMN fingerprint TEXT DEFAULT ''; \
                 UPDATE session_inbox SET auto = 1, fingerprint = 'bounce c 1' WHERE id = 6",
            )
            .expect("notice");
        w.sql(
            "INSERT INTO decisions (id, task, seq, session_id, session_name, question, status, created_at, \
             updated_at, message_id) VALUES ('7.1', '7', 1, 'w1', 'spec-w1', 'q', 'answered', 't', 't', '5')",
        );
        w.scan();
        w.scan();
        assert!(w.sends().is_empty(), "{:?}", w.sends());
        let es = w.entries();
        assert!(es.len() == 6 && es.iter().all(Entry::is_open), "{es:?}");
        let ib = w.inbox();
        let shut = delivery::shut(&ib, &es).expect("shut");
        let of = |mid: &str| {
            let e = es.iter().find(|e| e.source_id == mid).expect("entry");
            (e.id, shut.get(&e.id).expect("shut").clone())
        };
        let words = ["1", "2", "3", "4", "5", "6"].map(|m| of(m).1.words);
        assert_eq!(
            words,
            [
                "message", "message", "message", "answer", "answer", "message"
            ]
        );
        let (id, info) = of("5");
        assert_eq!(info.to, Some(("b1".into(), "boss".into())));
        assert!(delivery::forward(&ib, id, "c1").is_err());
        assert!(w.sends().is_empty());
        // Two presses, one copy.
        delivery::forward(&ib, id, "b1").expect("forward");
        assert!(delivery::forward(&ib, id, "b1").is_err());
        assert_eq!(w.targets(), ["b1"]);
        assert!(
            w.sends()[0].contains("(forwarded from the cockpit, recipient closed: message 5: ")
        );
    });
}

#[test]
fn a_copy_lost_again_goes_to_chief_once_then_stays() {
    world("a_copy_lost_again_goes_to_chief_once_then_stays", |w| {
        w.lost();
        w.scan();
        // The starter closes before the copy is typed in; its own scan sent it
        // from the cockpit's terminal.
        w.state()
            .execute("UPDATE sessions SET archived = 1 WHERE id = 'b1'", [])
            .expect("archive");
        w.live(&[("o1", "orchestrator"), ("c1", "chief"), ("p1", "peer")]);
        let copy = w.sends()[0].clone();
        let copy = copy.strip_prefix("b1 ").expect("to boss");
        w.message(101, "b1", "", copy);
        w.scan();
        w.scan();
        assert_eq!(w.targets(), ["b1", "c1"]);
        let second = w.sends()[1].clone();
        assert!(
            second.starts_with("c1 (forwarded again, recipient closed: message 101: meant for "),
            "{second}"
        );
        assert!(second.contains("the port is ready"));
        let closed = w.entries().into_iter().find(|e| e.source_id == "101");
        assert_eq!(
            closed.expect("entry").resolution,
            "forwarded again, recipient closed: to chief as message 102"
        );
        // Lost a third time: it stays for the user to see.
        w.session("c1", "chief", true, "");
        w.live(&[("o1", "orchestrator")]);
        w.message(102, "c1", "", second.strip_prefix("c1 ").expect("to chief"));
        w.scan();
        w.scan();
        assert_eq!(w.sends().len(), 2);
        let open: Vec<_> = w.entries().into_iter().filter(Entry::is_open).collect();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].source_id, "102");
    });
}

#[test]
fn two_scans_at_once_send_one_copy() {
    world("two_scans_at_once_send_one_copy", |w| {
        w.lost();
        fs::write(w.path("slow"), "").expect("slow");
        // Both dbs are open before either scans.
        let dbs = [w.inbox(), w.inbox()];
        std::thread::scope(|s| {
            for ib in dbs {
                s.spawn(move || delivery::scan(&ib).expect("scan"));
            }
        });
        assert_eq!(w.targets(), ["b1"]);
        assert!(!w.single().is_open());
    });
}

#[test]
fn a_failed_send_stays_open_with_the_reason_and_stops_at_three() {
    world(
        "a_failed_send_stays_open_with_the_reason_and_stops_at_three",
        |w| {
            w.lost();
            fs::write(w.path("fail"), "").expect("fail");
            w.scan();
            let e = w.single();
            assert!(e.is_open());
            assert!(
                e.reason
                    .ends_with("; forwarding to boss failed: pane is wedged"),
                "{e:?}"
            );
            for _ in 0..4 {
                w.scan();
            }
            assert_eq!(w.sends().len(), 3);
            let e = w.single();
            assert!(e.is_open());
            assert!(e.reason.ends_with("(gave up after 3 tries)"), "{e:?}");
            assert_eq!(e.reason.matches("forwarding to").count(), 1, "{e:?}");
        },
    );
}

#[test]
fn a_restart_in_the_middle_sends_no_second_copy() {
    world("a_restart_in_the_middle_sends_no_second_copy", |w| {
        w.lost();
        w.live(NOBODY_LIVE);
        w.scan();
        w.live(EVERYONE);
        let ago =
            |mins| zen_inbox::store::stamp_of(chrono::Utc::now() - chrono::Duration::minutes(mins));
        // Claimed just now: another process is sending it.
        w.sql(&format!(
            "UPDATE delivery_log SET resolution = 'sending {} 0'",
            ago(0)
        ));
        w.scan();
        assert!(w.sends().is_empty());
        let id = w.single().id;
        assert!(delivery::resend(&w.inbox(), id, true).is_err());
        assert!(w.sends().is_empty());
        // Cut off after the copy left.
        w.sql(&format!(
            "UPDATE delivery_log SET resolution = 'sending {} 0'",
            ago(20)
        ));
        w.message(
            55,
            "b1",
            "",
            "(forwarded automatically, recipient closed: message 1: from peer (p1)) x",
        );
        w.state()
            .execute(
                "UPDATE session_inbox SET delivered_at = 1 WHERE id = 55",
                [],
            )
            .expect("delivered");
        w.scan();
        assert!(w.sends().is_empty());
        assert_eq!(
            w.single().resolution,
            "forwarded, recipient closed: to boss as message 55"
        );
    });
}

#[test]
fn a_cut_off_send_with_no_copy_goes_out_once_unless_it_is_too_old_to_check() {
    world(
        "a_cut_off_send_with_no_copy_goes_out_once_unless_it_is_too_old_to_check",
        |w| {
            w.lost();
            w.session("w2", "spec-w2", true, "b1");
            w.message(2, "w2", "p1", "other");
            w.live(NOBODY_LIVE);
            w.scan();
            w.live(EVERYONE);
            let ago = |hours| {
                zen_inbox::store::stamp_of(chrono::Utc::now() - chrono::Duration::hours(hours))
            };
            w.sql(&format!(
                "UPDATE delivery_log SET resolution = 'sending {} 0' WHERE source_id = '1'; \
                 UPDATE delivery_log SET resolution = 'sending {} 0' WHERE source_id = '2'",
                ago(1),
                ago(7)
            ));
            w.scan();
            w.scan();
            assert_eq!(w.sends().len(), 1, "{:?}", w.sends());
            assert!(w.sends()[0].contains("the port is ready"));
            let old = w.entries().into_iter().find(|e| e.source_id == "2");
            let old = old.expect("entry");
            assert!(old.is_open());
            assert!(old.reason.ends_with("may have left"), "{old:?}");
        },
    );
}

#[test]
fn an_old_open_entry_closes_with_a_word_and_the_users_stays() {
    world(
        "an_old_open_entry_closes_with_a_word_and_the_users_stays",
        |w| {
            w.lost();
            w.message(2, "w1", "", "from the user");
            for (mid, body) in [(1, "the port is ready"), (2, "from the user")] {
                w.sql(&format!(
                    "INSERT INTO delivery_log (kind, source, source_id, sender, recipient_id, recipient_name, \
                     body, reason, first_seen, last_seen) VALUES ('lost', 'am_inbox', '{mid}', 'peer', 'w1', \
                     'spec-w1', '{body}', 'undelivered; recipient is archived', \
                     '2000-01-01T00:00:00+00:00', '2000-01-01T00:00:00+00:00')"
                ));
            }
            // One that chief refused is as old.
            w.message(3, "w1", "p1", "chief said no");
            w.sql(
                "INSERT INTO delivery_log (kind, source, source_id, sender, recipient_id, \
                 recipient_name, body, reason, first_seen, last_seen, resolution) VALUES ('lost', \
                 'am_inbox', '3', 'peer', 'w1', 'spec-w1', 'chief said no', 'x', \
                 '2000-01-01T00:00:00+00:00', '2000-01-01T00:00:00+00:00', 'refused')",
            );
            w.scan();
            assert!(w.sends().is_empty());
            assert!(
                w.entries()
                    .iter()
                    .any(|e| e.source_id == "3" && !e.is_open())
            );
            let es = w.entries();
            let of = |mid: &str| es.iter().find(|e| e.source_id == mid).expect("entry");
            assert!(of("2").is_open());
            assert_eq!(
                of("1").resolution,
                "closed: recipient gone, over a day old, not forwarded"
            );
        },
    );
}

#[test]
fn a_routine_sessions_fallback_leaves_the_users_words_and_chiefs_own() {
    world(
        "a_routine_sessions_fallback_leaves_the_users_words_and_chiefs_own",
        |w| {
            w.session("p1", "peer", false, "");
            w.session("c1", "chief", false, "");
            w.session("o1", "orchestrator", false, "");
            w.session("r1", "morning-1226", true, "");
            w.message(1, "r1", "p1", "an agent's");
            w.message(2, "r1", "", "[zen-inbox] Answers to your decisions:\n7.1 b");
            w.message(3, "r1", "c1", "from chief");
            w.live(EVERYONE);
            w.scan();
            w.scan();
            let sends = w.sends();
            assert_eq!(w.targets(), ["c1", "o1"], "{sends:?}");
            assert!(sends[0].contains("an agent's"), "{sends:?}");
            assert!(sends[1].contains("from chief"), "{sends:?}");
            let user = w.entries().into_iter().find(|e| e.source_id == "2");
            assert!(user.expect("entry").is_open());
        },
    );
}

#[test]
fn a_scan_leaves_a_routine_sessions_message_kept_for_chief_to_the_pass() {
    world(
        "a_scan_leaves_a_routine_sessions_message_kept_for_chief_to_the_pass",
        |w| {
            w.session("p1", "peer", false, "");
            w.session("c1", "chief", false, "");
            w.session("r1", "morning-1226", true, "");
            w.message(1, "r1", "p1", "an agent's");
            w.live(NOBODY_LIVE);
            w.scan();
            w.sql(
                "UPDATE delivery_log SET resolution = \
                 ' for chief 2026-01-01T00:00:00+00:00 chief''s agent has exited'",
            );
            w.live(EVERYONE);
            w.scan();
            w.scan();
            assert!(w.sends().is_empty(), "{:?}", w.sends());
            assert!(w.single().is_open());
            let (_, done) = w.inbox().pass();
            done.expect("pass");
            assert_eq!(w.targets()[0], "c1");
            assert!(!w.single().is_open());
        },
    );
}

#[test]
fn a_send_that_timed_out_after_queueing_is_not_sent_again() {
    world(
        "a_send_that_timed_out_after_queueing_is_not_sent_again",
        |w| {
            w.lost();
            w.live(NOBODY_LIVE);
            w.scan();
            w.live(EVERYONE);
            fs::write(w.path("queue_then_fail"), "").expect("flag");
            let id = w.single().id;
            assert!(delivery::forward(&w.inbox(), id, "b1").is_err());
            // No refusal line beside the entry.
            assert_eq!(w.entries().len(), 1);
            w.scan();
            assert_eq!(w.sends().len(), 1, "{:?}", w.sends());
            assert_eq!(
                w.single().resolution,
                "forwarded, already sent: to boss as message 900"
            );
        },
    );
}

#[test]
fn a_return_notice_quoting_a_cockpit_resend_stays() {
    world("a_return_notice_quoting_a_cockpit_resend_stays", |w| {
        w.lost();
        w.state()
            .execute_batch(
                "ALTER TABLE session_inbox ADD COLUMN auto INTEGER DEFAULT 0; \
                 ALTER TABLE session_inbox ADD COLUMN fingerprint TEXT DEFAULT ''; \
                 UPDATE session_inbox SET auto = 1, fingerprint = 'bounce c 1', \
                 body = 'Returned: (resent from the cockpit: peer''s message 9 of 10:00) use port B'",
            )
            .expect("notice");
        w.scan();
        assert!(w.sends().is_empty(), "{:?}", w.sends());
        assert!(w.single().is_open());
    });
}

#[test]
fn forward_never_offers_the_first_sender_of_a_copy_or_of_a_pruned_message() {
    world(
        "forward_never_offers_the_first_sender_of_a_copy_or_of_a_pruned_message",
        |w| {
            w.session("o1", "orchestrator", false, "");
            w.session("b1", "boss", false, "");
            w.session("w1", "spec-w1", true, "b1");
            w.message(1, "w1", "o1", "do it");
            w.state()
                .execute("UPDATE session_inbox SET sender_name = 'orchestrator'", [])
                .expect("name");
            w.live(EVERYONE);
            w.scan();
            w.state()
                .execute("UPDATE sessions SET archived = 1 WHERE id = 'b1'", [])
                .expect("archive");
            w.live(&[("o1", "orchestrator")]);
            let copy = w.sends()[0].clone();
            w.message(101, "b1", "", copy.strip_prefix("b1 ").expect("to boss"));
            w.scan();
            let es: Vec<_> = w.entries().into_iter().filter(Entry::is_open).collect();
            let shut = delivery::shut(&w.inbox(), &es).expect("shut");
            assert_eq!(shut.get(&es[0].id).expect("shut").to, None);
            // The row is gone: the entry's own sender is left out by name.
            w.state()
                .execute("DELETE FROM session_inbox", [])
                .expect("prune");
            w.sql("UPDATE delivery_log SET sender = 'orchestrator' WHERE source_id = '101'");
            let shut = delivery::shut(&w.inbox(), &es[..]).expect("shut");
            assert_eq!(shut.get(&es[0].id).expect("shut").words, "message");
        },
    );
}

#[test]
fn a_copy_found_after_a_restart_still_counts_as_one_forward() {
    world(
        "a_copy_found_after_a_restart_still_counts_as_one_forward",
        |w| {
            w.lost();
            w.scan();
            let copy = w.sends()[0].clone();
            w.message(101, "b1", "", copy.strip_prefix("b1 ").expect("to boss"));
            w.sql("UPDATE delivery_log SET state = 'open', resolution = 'taken 1', closed_at = ''");
            w.scan();
            let first = w.entries().into_iter().find(|e| e.source_id == "1");
            assert_eq!(
                first.expect("entry").resolution,
                "forwarded, recipient closed: to boss as message 101"
            );
            w.state()
                .execute("UPDATE sessions SET archived = 1 WHERE id = 'b1'", [])
                .expect("archive");
            w.live(&[("c1", "chief")]);
            w.scan();
            assert_eq!(w.targets(), ["b1", "c1"]);
        },
    );
}

#[test]
fn a_message_delivered_while_another_goes_out_is_not_forwarded() {
    world(
        "a_message_delivered_while_another_goes_out_is_not_forwarded",
        |w| {
            w.lost();
            w.message(2, "w1", "p1", "second");
            fs::write(w.path("withdraw"), "").expect("flag");
            w.scan();
            assert_eq!(w.sends().len(), 1, "{:?}", w.sends());
        },
    );
}

#[test]
fn a_reused_message_id_does_not_make_the_users_words_a_copy() {
    world(
        "a_reused_message_id_does_not_make_the_users_words_a_copy",
        |w| {
            w.lost();
            w.scan();
            // state.db recreated: the copy's number now names the user's text.
            w.message(101, "w1", "", "keep port B");
            w.scan();
            assert_eq!(w.sends().len(), 1, "{:?}", w.sends());
            let user = w.entries().into_iter().find(|e| e.source_id == "101");
            assert!(user.expect("entry").is_open());
        },
    );
}

const OLD: &str =
    "agent-manager: not inside an Agent Manager session or terminal (this process ...)";

#[test]
fn a_queued_message_is_taken_back_then_sent_to_chief_and_its_sender_told() {
    world(
        "a_queued_message_is_taken_back_then_sent_to_chief_and_its_sender_told",
        |w| {
            let e = w.held();
            let ib = w.inbox();
            let refused = delivery::resend(&ib, e.id, false).expect_err("still queued");
            assert!(refused.msg.contains("R in the panel takes it back"));
            assert_eq!((w.cancels().as_str(), w.sends().len()), ("", 0));
            let (_, text) = delivery::resend(&ib, e.id, true).expect("take back");
            assert_eq!(
                text,
                "took message 1 back from spec-w1 and sent it to chief as message 101; told peer"
            );
            assert_eq!(w.cancels(), "1\n");
            let sends = w.sends();
            assert_eq!(w.targets(), ["c1", "p1"]);
            assert!(sends[0].trim_end().ends_with("use port B"), "{sends:?}");
            assert!(
                sends[1].contains(
                    "The user took back your message 1 to spec-w1 before it was typed in \
                     and sent it to chief as message 101"
                ),
                "{sends:?}"
            );
            w.scan();
            let e = w.single();
            assert!(!e.is_open());
            assert_eq!(
                e.resolution,
                "taken back from spec-w1, sent to chief as message 101"
            );
            assert!(delivery::resend(&ib, e.id, true).is_err());
            assert_eq!(w.sends().len(), 2);
        },
    );
}

#[test]
fn a_message_that_cannot_be_taken_back_is_not_copied() {
    world("a_message_that_cannot_be_taken_back_is_not_copied", |w| {
        let e = w.held();
        let ib = w.inbox();
        for (says, shown) in [
            (
                "agent-manager: message 1 is already being typed in, so it cannot be cancelled",
                "already started typing message 1 into spec-w1",
            ),
            (OLD, "the running nanduti is too old to take message 1 back"),
            (
                "agent-manager: message 1 was not sent by this session, or has aged out of the log",
                "runs inside a nanduti session",
            ),
        ] {
            fs::write(w.path("cancel"), says).expect("refusal");
            let refused = delivery::resend(&ib, e.id, true).expect_err("kept");
            assert!(refused.msg.contains(shown), "{}", refused.msg);
            assert!(refused.msg.ends_with("nothing sent"), "{}", refused.msg);
            assert!(w.single().is_open());
        }
        // The desk cockpit is a session to an older nanduti.
        w.state()
            .execute("ALTER TABLE session_inbox DROP COLUMN taken_back", [])
            .expect("older schema");
        let refused = delivery::resend(&ib, e.id, true).expect_err("kept");
        assert!(refused.msg.contains("too old"), "{}", refused.msg);
        // Typed in while the take-back ran.
        fs::write(
            w.path("cancel_hits"),
            "UPDATE session_inbox SET delivered_at = 5 WHERE id = 1",
        )
        .expect("race");
        let refused = delivery::resend(&ib, e.id, true).expect_err("delivered");
        assert_eq!(
            refused.msg,
            "message 1 was delivered meanwhile: nothing sent"
        );
        assert!(w.sends().is_empty(), "{:?}", w.sends());
        assert_eq!(w.single().resolution, "delivered_late");
    });
}

#[test]
fn a_message_queued_for_chief_is_not_moved_to_chief() {
    world("a_message_queued_for_chief_is_not_moved_to_chief", |w| {
        w.session("c1", "chief", false, "");
        w.session("p1", "peer", false, "");
        w.message(1, "c1", "p1", "for chief");
        w.live(EVERYONE);
        w.scan();
        let refused = delivery::resend(&w.inbox(), w.single().id, true).expect_err("for chief");
        assert_eq!(
            refused.msg,
            "message 1 already waits for chief: nothing sent"
        );
        assert_eq!((w.cancels().as_str(), w.sends().len()), ("", 0));
    });
}

#[test]
fn a_message_taken_back_whose_copy_failed_stays_and_can_be_sent() {
    world(
        "a_message_taken_back_whose_copy_failed_stays_and_can_be_sent",
        |w| {
            let e = w.held();
            let ib = w.inbox();
            fs::write(w.path("fail"), "").expect("fail");
            assert!(delivery::resend(&ib, e.id, true).is_err());
            w.scan();
            let lost = w.single();
            assert!(lost.is_open());
            assert_eq!(lost.kind, "lost");
            assert_eq!(
                lost.reason,
                "taken back from spec-w1; its copy was not sent"
            );
            fs::remove_file(w.path("fail")).expect("mend");
            // To the recipient too: the original can no longer arrive.
            delivery::resend(&ib, e.id, false).expect("resend");
            assert_eq!(w.targets(), ["c1", "w1"]);
            assert_eq!(w.cancels(), "1\n");
            assert!(!w.single().is_open());
        },
    );
}

#[test]
fn a_take_back_that_failed_after_it_worked_still_sends_one_copy() {
    world(
        "a_take_back_that_failed_after_it_worked_still_sends_one_copy",
        |w| {
            let e = w.held();
            fs::write(w.path("cancel"), "connection reset").expect("refusal");
            fs::write(
                w.path("cancel_hits"),
                "UPDATE session_inbox SET delivered_at = 5, cancelled_at = 5, taken_back = 1 WHERE id = 1",
            )
            .expect("race");
            delivery::resend(&w.inbox(), e.id, true).expect("take back");
            assert_eq!(w.targets(), ["c1", "p1"]);
        },
    );
}

#[test]
fn a_sender_that_takes_its_own_message_back_does_not_lose_it() {
    world(
        "a_sender_that_takes_its_own_message_back_does_not_lose_it",
        |w| {
            let e = w.held();
            let own = "UPDATE session_inbox SET delivered_at = 5, cancelled_at = 5 WHERE id = 1";
            // Cut off between the withdrawal and the copy.
            w.state().execute(own, []).expect("withdraw");
            w.sql(&format!(
                "UPDATE delivery_log SET resolution = 'sending {} 0'",
                zen_inbox::store::stamp_of(chrono::Utc::now())
            ));
            w.scan();
            assert!(w.single().is_open());
            // The call fails after it worked.
            w.sql("UPDATE delivery_log SET resolution = ''");
            w.state()
                .execute(
                    "UPDATE session_inbox SET delivered_at = 0, cancelled_at = 0",
                    [],
                )
                .expect("queued");
            fs::write(w.path("cancel"), "connection reset").expect("refusal");
            fs::write(w.path("cancel_hits"), own).expect("race");
            delivery::resend(&w.inbox(), e.id, true).expect("take back");
            assert_eq!(w.targets()[0], "c1");
            assert!(!w.single().is_open());
        },
    );
}

#[test]
fn a_scan_does_not_close_what_another_process_is_sending() {
    world(
        "a_scan_does_not_close_what_another_process_is_sending",
        |w| {
            w.lost();
            w.message(2, "w1", "p1", "second");
            // While the scan is at the first, the user sends the second.
            fs::write(
                w.path("cancel_hits"),
                format!(
                    "ATTACH '{}' AS f; \
                     UPDATE f.delivery_log SET resolution = 'sending {} 0' WHERE source_id = '2'; \
                     UPDATE session_inbox SET delivered_at = 5, cancelled_at = 5, taken_back = 1 WHERE id = 2",
                    w.path("zen-flow.db").display(),
                    zen_inbox::store::stamp_of(chrono::Utc::now())
                ),
            )
            .expect("race");
            w.scan();
            assert_eq!(w.sends().len(), 1, "{:?}", w.sends());
            let second = w.entries().into_iter().find(|e| e.source_id == "2");
            let second = second.expect("entry");
            assert!(second.is_open(), "{second:?}");
            assert!(second.resolution.starts_with("sending "), "{second:?}");
        },
    );
}

#[test]
fn a_lost_message_goes_out_even_when_its_original_cannot_be_taken_back() {
    world(
        "a_lost_message_goes_out_even_when_its_original_cannot_be_taken_back",
        |w| {
            w.session("b1", "boss", false, "");
            w.session("p1", "peer", false, "");
            w.session("c1", "chief", false, "");
            w.session("w1", "spec-w1", true, "b1");
            w.session("r1", "morning-1226", true, "");
            w.live(EVERYONE);
            let inside = "agent-manager: message 1 was not sent by this session";
            for (n, refusal) in [OLD, inside, "connection reset"].iter().enumerate() {
                fs::write(w.path("cancel"), refusal).expect("refusal");
                let id = 10 * (i64::try_from(n).expect("small") + 1);
                w.message(id, "w1", "p1", &format!("lost {n}"));
                w.message(id + 1, "r1", "p1", &format!("routine {n}"));
                w.scan();
                w.scan();
            }
            let sends = w.sends();
            let mut targets = w.targets();
            targets.sort();
            assert_eq!(targets, ["b1", "b1", "b1", "c1", "c1", "c1"], "{sends:?}");
            assert!(w.entries().iter().all(|e| !e.is_open()));
        },
    );
}

#[test]
fn a_lost_message_being_typed_in_or_whose_copy_failed_is_kept() {
    world(
        "a_lost_message_being_typed_in_or_whose_copy_failed_is_kept",
        |w| {
            w.lost();
            fs::write(
                w.path("cancel"),
                "agent-manager: message 1 is already being typed in, so it cannot be cancelled",
            )
            .expect("typing");
            w.scan();
            assert!(w.sends().is_empty() && w.single().is_open());
            // The take-back lands after its call failed, and the copy did not leave.
            fs::write(w.path("cancel"), "connection reset").expect("unclear");
            fs::write(w.path("fail"), "").expect("fail");
            w.scan();
            w.state()
                .execute(
                    "UPDATE session_inbox SET delivered_at = 5, cancelled_at = 5, taken_back = 1",
                    [],
                )
                .expect("late");
            fs::remove_file(w.path("fail")).expect("mend");
            w.scan();
            assert_eq!(w.targets(), ["b1", "b1"]);
            assert!(!w.single().is_open());
        },
    );
}

#[test]
fn a_forward_takes_the_original_back_so_a_restore_cannot_deliver_it() {
    world(
        "a_forward_takes_the_original_back_so_a_restore_cannot_deliver_it",
        |w| {
            w.lost();
            w.scan();
            assert_eq!(w.targets(), ["b1"]);
            let left: i64 = w
                .state()
                .query_row(
                    "SELECT COUNT(*) FROM session_inbox WHERE delivered_at = 0",
                    [],
                    |r| r.get(0),
                )
                .expect("count");
            assert_eq!(left, 0);
            assert!(!w.single().is_open());
        },
    );
}

#[test]
fn two_panels_send_what_waited_for_a_stopped_chief_once_and_in_order() {
    world(
        "two_panels_send_what_waited_for_a_stopped_chief_once_and_in_order",
        |w| {
            w.live(EVERYONE);
            fs::write(
                w.path("exited"),
                "session c1 is not running (its agent has exited); revive it with \
                 `agent-manager revive c1` first",
            )
            .expect("exited");
            let ib = w.inbox();
            for text in ["one", "two", "three"] {
                assert_eq!(ib.send_chat("", text).expect("chat").status, "waiting");
            }
            for _ in 0..5 {
                ib.pass().1.expect("pass");
            }
            let waiting = ib.waiting_chats().expect("chats");
            assert_eq!(waiting.len(), 3);
            assert_eq!(waiting[0].error, "chief's agent has exited");
            let count = |sql: &str| {
                let n: i64 = ib.conn.query_row(sql, [], |r| r.get(0)).expect("count");
                n
            };
            assert_eq!(count("SELECT COUNT(*) FROM delivery_log"), 0);
            assert_eq!(count("SELECT COUNT(*) FROM send_log"), 0);

            fs::remove_file(w.path("exited")).expect("back");
            fs::write(w.path("slow"), "").expect("slow");
            // One panel's timer passes while the other's R sends all.
            let (a, b) = (w.inbox(), w.inbox());
            std::thread::scope(|s| {
                s.spawn(move || a.pass_chats().expect("R"));
                s.spawn(move || {
                    for _ in 0..6 {
                        b.pass().1.expect("pass");
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                });
            });
            ib.pass_chats().expect("rest");
            let sent = fs::read_to_string(w.path("chief")).expect("sent");
            let texts: Vec<_> = sent
                .lines()
                .filter_map(|l| l.split(' ').next_back())
                .collect();
            assert_eq!(texts, ["one", "two", "three"], "{sent}");
        },
    );
}
