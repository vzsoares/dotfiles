//! Entries that close by themselves while the user is on them.

use super::*;
use zen_inbox::am::Kept;

/// Messages 1 and 2, `orchestrator` to `spec-s1`, queued ten minutes before
/// [`NOW`]; message 1 is the bottom row.
const SEED: &str = "
CREATE TABLE session_inbox (id INTEGER, session_id, sender_id, sender_name, body, fingerprint DEFAULT '', sent_at, delivered_at DEFAULT 0, dropped_at DEFAULT 0, cancelled_at DEFAULT 0, replaced_by DEFAULT 0, auto DEFAULT 0);
CREATE TABLE sessions (id, name, tool, cwd, status, archived, agent_session_id, retired_agent_session_id, released_agent_session_id);
INSERT INTO session_inbox (id, session_id, sender_id, sender_name, body, sent_at) VALUES
  (1, 's1', 'o1', 'orchestrator', 'Start the second part now.', 1796125800),
  (2, 's1', 'o1', 'orchestrator', 'Skip the old branch.', 1796125860);
INSERT INTO sessions VALUES ('s1', 'spec-s1', 'claude', '/w', 'working', 0, 'a1', '', '');";

/// Runs `test` in a child with its own state.db; that child gets its path.
fn child(test: &str) -> Option<PathBuf> {
    if let Some(db) = std::env::var_os("ZEN_CLOSING_DB") {
        return Some(db.into());
    }
    let dir = std::env::temp_dir().join(format!("zen-closing-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(std::fs::create_dir_all(&dir).is_ok());
    let db = dir.join("state.db");
    let made = zen_flowdb::rusqlite::Connection::open(&db).and_then(|c| c.execute_batch(SEED));
    assert!(made.is_ok(), "{made:?}");
    let out = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .args([
                &format!("app::tests::closing::{test}"),
                "--exact",
                "--nocapture",
            ])
            .env("ZEN_AM_STATE_DB", &db)
            .env("ZEN_CLOSING_DB", &db)
            .env("ZEN_INBOX_NOW", NOW)
            .env("ZEN_FLOW_DB", "/nonexistent/zen-flow.db")
            .env("TZ", "UTC")
            .output()
    });
    let ok = out.as_ref().is_ok_and(|o| {
        o.status.success() && String::from_utf8_lossy(&o.stdout).contains("1 passed")
    });
    assert!(ok, "{out:?}");
    let _ = std::fs::remove_dir_all(&dir);
    None
}

/// The Delivery list with the cursor on the bottom row, message 1.
fn on_message_one(name: &str) -> Drv {
    let mut d = Drv::open(name, "");
    d.pass(61);
    d.focus_on("Delivery · 2 open");
    d.keys(&["enter", "down"]);
    d
}

/// Changes nanduti's rows, then lets the panel scan and reload, keyless.
fn nanduti(d: &mut Drv, state: &Path, sql: &str) {
    let made = zen_flowdb::rusqlite::Connection::open(state).and_then(|c| c.execute_batch(sql));
    assert!(made.is_ok(), "{made:?}");
    d.pass(61);
    d.send(Msg::DbChanged);
}

const WITHDRAW_1: &str =
    "UPDATE session_inbox SET cancelled_at = 1796126400, delivered_at = 1796126400 WHERE id = 1";

fn selected(d: &Drv) -> String {
    let view = d.view();
    view.lines()
        .find(|l| l.starts_with("› "))
        .unwrap_or_default()
        .to_owned()
}

fn sent_nothing(d: &Drv) {
    let w = d.fake.w();
    assert!(w.sends.is_empty() && w.chiefs.is_empty(), "{:?}", w.sends);
}

#[test]
fn the_cursor_stays_on_the_message_that_closed() {
    let Some(state) = child("the_cursor_stays_on_the_message_that_closed") else {
        return;
    };
    let mut d = on_message_one("stays");
    nanduti(&mut d, &state, WITHDRAW_1);
    d.key("r");
    sent_nothing(&d);
    d.shows("» withdrawn by orchestrator at 12:00");
    let on = selected(&d);
    assert!(
        on.starts_with("› withdrawn by orchestrator at 12:00 ·"),
        "{on}"
    );
    // A newer one arrives above it.
    nanduti(
        &mut d,
        &state,
        "INSERT INTO session_inbox (id, session_id, sender_id, sender_name, body, sent_at) VALUES (3, 's1', 'o1', 'orchestrator', 'Third.', 1796125900)",
    );
    d.shows("Third.");
    let after = selected(&d);
    assert!(after.starts_with("› withdrawn by orchestrator"), "{after}");
    assert!(after.contains("Start the second"), "{after}");
    d.key("R");
    sent_nothing(&d);
    d.shows("» withdrawn by orchestrator at 12:00");
    // Moving away lets it go.
    d.key("up");
    d.hides("withdrawn by orchestrator at 12:00 ·");
    assert!(
        selected(&d).contains("Skip the old branch."),
        "{}",
        d.view()
    );
}

#[test]
fn an_open_entry_that_closes_keeps_its_text() {
    let Some(state) = child("an_open_entry_that_closes_keeps_its_text") else {
        return;
    };
    let mut d = on_message_one("text");
    d.key("enter");
    d.shows("reason");
    nanduti(&mut d, &state, WITHDRAW_1);
    d.shows("closed withdrawn by orchestrator at 12:00");
    d.shows("kind held");
    d.shows("Start the second part now.");
    d.hides("reason");
    d.key("r");
    sent_nothing(&d);
    d.shows("» withdrawn by orchestrator at 12:00");
    d.shows("Start the second part now.");
}

#[test]
fn leaving_a_closed_entry_returns_to_its_message() {
    let Some(state) = child("leaving_a_closed_entry_returns_to_its_message") else {
        return;
    };
    let mut d = on_message_one("leaving");
    d.key("enter");
    nanduti(&mut d, &state, WITHDRAW_1);
    d.key("esc");
    let on = selected(&d);
    assert!(
        on.starts_with("› withdrawn by orchestrator at 12:00 ·"),
        "{on}"
    );
    d.hides("not delivered yet (working) · “Start");
    // Leaving the list lets it go.
    d.keys(&["esc", "enter"]);
    d.hides("withdrawn by orchestrator");
}

#[test]
fn a_narrow_closed_row_leads_with_the_word_and_time() {
    let Some(state) = child("a_narrow_closed_row_leads_with_the_word_and_time") else {
        return;
    };
    let mut d = on_message_one("narrow");
    d.resize(44, 24);
    nanduti(
        &mut d,
        &state,
        "UPDATE session_inbox SET cancelled_at = 1796126400, delivered_at = 1796126400, replaced_by = 9 WHERE id = 1",
    );
    let on = selected(&d);
    assert!(
        on.starts_with("› replaced 12:00 · orchestrator → spec-s1"),
        "{on}"
    );
    d.fits("closed row");
    d.key("enter");
    d.shows("closed replaced by a newer message from orchestrator at 12:00");
    d.resize(100, 24);
    d.key("esc");
    d.shows("› replaced by a newer message from orchestrator at 12:00 ·");
}

#[test]
fn a_closed_row_or_entry_offers_no_dead_key() {
    let Some(state) = child("a_closed_row_or_entry_offers_no_dead_key") else {
        return;
    };
    let mut d = on_message_one("keys");
    nanduti(&mut d, &state, WITHDRAW_1);
    for open in [false, true] {
        if open {
            d.key("enter");
        }
        for text in ["r resend", "R to chief", "x dismiss"] {
            d.hides(text);
        }
        d.key("?");
        for text in ["r resends", "R sends", "x dismisses"] {
            d.hides(text);
        }
        d.key("?");
    }
}

#[test]
fn r_leaves_a_queued_message_alone_and_one_typed_in_closes() {
    let Some(state) = child("r_leaves_a_queued_message_alone_and_one_typed_in_closes") else {
        return;
    };
    let mut d = on_message_one("queued");
    d.key("r");
    d.shows("message 1 is still queued for spec-s1");
    d.shows("R in the panel takes it back and sends it to chief");
    sent_nothing(&d);
    // Typed in since: the key says so and the entry closes.
    let made = zen_flowdb::rusqlite::Connection::open(&state).and_then(|c| {
        c.execute_batch("UPDATE session_inbox SET delivered_at = 1796126400 WHERE id = 1")
    });
    assert!(made.is_ok(), "{made:?}");
    d.key("r");
    d.shows("message 1 was delivered to spec-s1 meanwhile: nothing sent");
    sent_nothing(&d);
    d.shows("delivered late");
}

#[test]
fn a_message_taken_back_goes_to_chief_and_leaves_the_screen() {
    if child("a_message_taken_back_goes_to_chief_and_leaves_the_screen").is_none() {
        return;
    }
    let mut d = on_message_one("taken");
    d.keys(&["enter", "R"]);
    d.shows("took message 1 back from spec-s1 and sent it to chief as message 42");
    let w = d.fake.w();
    assert_eq!(w.taken_back, [1]);
    assert_eq!(w.sends[0].0, "c1", "{:?}", w.sends);
}

#[test]
fn one_press_sends_a_message_that_cannot_be_taken_back_and_says_so() {
    let Some(state) = child("one_press_sends_a_message_that_cannot_be_taken_back_and_says_so")
    else {
        return;
    };
    for (n, (kept, why)) in [
        (Kept::Typing, "was already being typed into spec-s1"),
        (Kept::TooOld, "could not be taken back from spec-s1"),
        (Kept::Inside, "could not be taken back from spec-s1"),
        (Kept::TimedOut, "could not be taken back from spec-s1"),
        (
            Kept::Other("odd".into()),
            "could not be taken back from spec-s1",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        for entry in [false, true] {
            let mut d = on_message_one(&format!("twice-{n}-{entry}"));
            if entry {
                d.key("enter");
            }
            d.fake.w().keeps_queued = Some(kept.clone());
            d.key("R");
            d.shows(&format!(
                "sent to chief as message 42; it may arrive twice: message 1 {why}"
            ));
            let sends = d.fake.w().sends.clone();
            assert_eq!(sends.len(), 1, "{sends:?}");
            assert!(sends[0].0 == "c1" && sends[0].1.ends_with("Start the second part now."));
            // Still queued: neither a scan nor another press sends it again.
            nanduti(&mut d, &state, "SELECT 1");
            d.key("R");
            let to_chief = |s: &(String, String)| s.1.contains("Start the second part now.");
            assert_eq!(d.fake.w().sends.iter().filter(|s| to_chief(s)).count(), 1);
        }
    }
}

#[test]
fn a_failed_send_to_chief_leaves_the_entry_open_with_its_text() {
    if child("a_failed_send_to_chief_leaves_the_entry_open_with_its_text").is_none() {
        return;
    }
    for (n, kept) in [None, Some(Kept::Typing)].into_iter().enumerate() {
        let mut d = on_message_one(&format!("unsent-{n}"));
        d.fake.w().keeps_queued = kept;
        d.fake.w().send_error = "agent-manager: session c1 takes no message like this".into();
        d.keys(&["enter", "R"]);
        d.shows("resend to chief: chief takes no message like this");
        d.hides("agent-manager");
        d.hides("waits for chief");
        d.hides("B brings chief back");
        d.shows("Start the second part now.");
        d.shows("R to chief");
        d.fake.w().send_error.clear();
        d.fake.w().sends.clear();
        d.key("R");
        d.shows("as message 42");
        let sends = d.fake.w().sends.clone();
        assert_eq!(sends.iter().filter(|s| s.0 == "c1").count(), 1, "{sends:?}");
    }
}

#[test]
fn a_chief_known_to_be_stopped_leaves_the_message_with_its_recipient() {
    if child("a_chief_known_to_be_stopped_leaves_the_message_with_its_recipient").is_none() {
        return;
    }
    let mut d = Drv::open("known-stopped", "");
    d.fake.w().chief_refuses = "session c1 is not running (its agent has exited); revive it".into();
    d.keys(&["c", "type:ping", "ctrl+d"]);
    d.pass(61);
    d.focus_on("Delivery · 2 open");
    d.keys(&["enter", "R"]);
    d.shows("chief has stopped: nothing sent. B brings chief back");
    assert!(d.fake.w().taken_back.is_empty());
    sent_nothing(&d);
    d.shows("Delivery · 2 open");
    d.shows("held · orchestrator → spec-s1");
    // Chief is back and the waiting message has left: the same key sends.
    d.keys(&["esc", "B"]);
    d.pass(16);
    assert_eq!(d.fake.w().chiefs.len(), 1);
    d.focus_on("Delivery · 2 open");
    d.keys(&["enter", "R"]);
    d.shows("sent it to chief as message 42");
    assert_eq!(d.fake.w().taken_back.len(), 1);
}

const EXITED: &str = "agent-manager: session c1 is not running (its agent has exited); \
                      revive it with `agent-manager revive c1` first";
const TAKEN: &str = "took message 1 back from spec-s1 and kept it for chief: chief has stopped. \
                     B brings chief back, and then it is sent";

/// R on message 1 while chief has stopped and nothing says so yet.
fn kept_for_chief(name: &str, state: &Path) -> Drv {
    let mut d = on_message_one(name);
    d.fake.w().send_error = EXITED.into();
    d.fake.w().chief_refuses = EXITED.into();
    d.key("R");
    if d.fake.w().keeps_queued.is_none() {
        nanduti_quiet(state, WITHDRAW_1);
    }
    d
}

fn nanduti_quiet(state: &Path, sql: &str) {
    let made = zen_flowdb::rusqlite::Connection::open(state).and_then(|c| c.execute_batch(sql));
    assert!(made.is_ok(), "{made:?}");
}

const REQUEUE_1: &str = "UPDATE session_inbox SET cancelled_at = 0, delivered_at = 0 WHERE id = 1";

/// How often message 1's text went to chief, counting only sends that left.
fn copies(d: &Drv) -> usize {
    let w = d.fake.w();
    let to_chief = |s: &&(String, String)| s.0 == "c1" && s.1.ends_with("second part now.");
    w.sends.iter().filter(to_chief).count()
}

#[test]
fn a_message_taken_back_for_a_stopped_chief_waits_and_leaves_once() {
    let Some(state) = child("a_message_taken_back_for_a_stopped_chief_waits_and_leaves_once")
    else {
        return;
    };
    for (n, screen) in ["list", "delivery", "entry"].into_iter().enumerate() {
        nanduti_quiet(&state, REQUEUE_1);
        let mut d = kept_for_chief(&format!("kept-{n}"), &state);
        d.shows(TAKEN);
        d.shows("chief has stopped · 1 queued · B brings chief back");
        d.shows("B bring chief back");
        d.shows("waits for chief · orchestrator → spec-s1");
        d.shows("sent when chief is back");
        d.hides("lost");
        d.hides("agent-manager");
        // Another R, on it or on another message, takes and sends nothing.
        d.key("R");
        d.shows("this message already waits for it. B brings chief back");
        d.key("up");
        d.key("R");
        d.shows("chief has stopped: nothing sent. B brings chief back");
        assert_eq!(d.fake.w().taken_back, [1]);
        d.key("down");

        // It is asked again in silence, with the scans in between.
        d.app.hush();
        for _ in 0..12 {
            d.pass(170);
            assert_eq!(d.app.flash.text, "", "{}", d.view());
        }
        d.shows("Delivery · 2 open");
        d.shows("waits for chief");
        let scanned = d.db(zen_inbox::delivery::scan);
        assert_eq!((scanned.open, scanned.lost), (2, 0));
        let asked = d.db(|ib| zen_inbox::delivery::check(ib, "1"));
        assert_eq!(
            asked.map(|c| c.status),
            Ok("held: kept for chief, and sent when chief is back; check again later".into())
        );
        match screen {
            "list" => {
                d.key("esc");
                d.shows("waiting chief: 1 message(s) · chief has stopped");
                d.hides("1 lost");
            }
            "entry" => {
                d.key("enter");
                d.shows("Start the second part now.");
                d.shows("B bring chief back");
            }
            _ => {}
        }
        assert!(d.fake.w().revives.is_empty());
        d.fake.w().sends.clear();
        d.keys(&["B", "B"]);
        for _ in 0..8 {
            d.pass(61);
        }
        assert_eq!(copies(&d), 1, "{:?}", d.fake.w().sends);
        assert!(d.fake.w().revives.iter().all(|id| id == "c1"));
        d.hides("waits for chief");
        d.hides("chief has stopped ·");
        let left = d.db(|ib| zen_inbox::delivery::list(ib, true));
        let e = left.iter().find(|e| e.source_id == "1");
        assert!(
            e.is_some_and(|e| !e.is_open()
                && e.resolution == "taken back from spec-s1, sent to chief as message 42"),
            "{e:?}"
        );
        // As a message that chief got at once reads.
        assert!(e.is_some_and(|e| e.kind == "held"), "{e:?}");
        let row = e.map_or_else(String::new, |e| e.short(store::now()));
        assert!(row.starts_with("sent to chief 12:"), "{row}");
    }
}

#[test]
fn a_kept_message_keeps_its_place_among_the_chats() {
    let Some(state) = child("a_kept_message_keeps_its_place_among_the_chats") else {
        return;
    };
    let mut d = kept_for_chief("kept-order", &state);
    d.keys(&["esc", "c", "type:later", "ctrl+d"]);
    d.shows("message kept: chief has stopped. B brings chief back");
    d.shows("waiting chief: 2 message(s) · chief has stopped");
    d.fake.w().sends.clear();
    d.fake.w().send_error.clear();
    d.fake.w().chief_refuses.clear();
    // Another panel is sending the older one: the chat does not pass it.
    let marks = |d: &Drv| -> String {
        d.db(|ib| {
            let sql = "SELECT resolution FROM delivery_log WHERE source_id = '1'";
            Ok(ib.conn.query_row(sql, [], |r| r.get(0))?)
        })
    };
    let kept = marks(&d);
    let claim = kept.replace("taken 0 held", &format!("sending {NOW} 0"));
    assert_ne!(kept, claim);
    let set = |d: &mut Drv, mark: &str| {
        let mark = mark.replace('\'', "''");
        d.sql(&format!(
            "UPDATE delivery_log SET resolution = '{mark}' WHERE source_id = '1'"
        ));
    };
    set(&mut d, &claim);
    d.pass(16);
    sent_nothing(&d);
    set(&mut d, &kept);
    d.pass(16);
    assert_eq!((copies(&d), d.fake.w().chiefs.len()), (1, 0));
    d.shows("queued behind an earlier message to chief");
    d.hides("behind c");
    d.pass(16);
    assert_eq!((copies(&d), d.fake.w().chiefs.len()), (1, 1));
    d.hides("Waiting ·");
}

#[test]
fn a_kept_message_that_arrived_is_dismissed_or_is_refused_does_not_go() {
    let Some(state) = child("a_kept_message_that_arrived_is_dismissed_or_is_refused_does_not_go")
    else {
        return;
    };
    // Being typed in, it was not taken back: once it arrived chief gets none.
    let mut d = on_message_one("kept-typed");
    d.fake.w().keeps_queued = Some(Kept::Typing);
    d.fake.w().send_error = EXITED.into();
    d.key("R");
    d.shows(
        "message 1 was already being typed into spec-s1, so it may arrive twice; it is kept for \
         chief: chief has stopped. B brings chief back, and then it is sent",
    );
    d.fake.w().sends.clear();
    d.fake.w().send_error.clear();
    nanduti_quiet(
        &state,
        "UPDATE session_inbox SET delivered_at = 1796126400 WHERE id = 1",
    );
    d.pass(16);
    d.pass(61);
    sent_nothing(&d);
    d.hides("waits for chief");

    nanduti_quiet(&state, REQUEUE_1);
    let mut d = kept_for_chief("kept-dismissed", &state);
    d.key("x");
    d.hides("chief has stopped ·");
    d.fake.w().sends.clear();
    d.fake.w().send_error.clear();
    d.pass(16);
    d.pass(61);
    sent_nothing(&d);

    // Chief is back and turns it away: it waits no longer and keeps its text.
    nanduti_quiet(&state, REQUEUE_1);
    let mut d = kept_for_chief("kept-refused", &state);
    d.fake.w().send_error = "too long".into();
    d.pass(16);
    d.hides("waits for chief");
    d.hides("chief has stopped ·");
    d.shows("lost · orchestrator → spec-s1");
    d.fake.w().sends.clear();
    d.pass(16);
    sent_nothing(&d);
    d.fake.w().send_error.clear();
    d.key("R");
    assert_eq!(copies(&d), 1);
}

fn message_one(d: &Drv) -> Entry {
    let all = d.db(|ib| zen_inbox::delivery::list(ib, true));
    let one = all.into_iter().find(|e| e.source_id == "1");
    assert!(one.is_some());
    one.unwrap_or_default()
}

/// Renames sessions in what agent-manager lists.
fn rename(d: &Drv, id: &str, name: &str) {
    for s in &mut d.fake.w().sessions {
        if field(s, "id") == id {
            s.insert("name".into(), json!(name));
        }
    }
}

#[test]
fn a_kept_message_that_cannot_go_lets_the_chats_past_and_keeps_its_text() {
    let Some(state) = child("a_kept_message_that_cannot_go_lets_the_chats_past_and_keeps_its_text")
    else {
        return;
    };
    let whole = std::fs::read(&state);
    assert!(whole.is_ok());
    let whole = whole.unwrap_or_default();
    for (case, typing, why) in [
        (
            "unreadable",
            false,
            "could not check where message 1 stands",
        ),
        ("missing", true, "could not check where message 1 stands"),
        (
            "over-the-limit",
            false,
            "the copy is too long: over Nanduti's 10 bytes",
        ),
        (
            "for-chief-itself",
            true,
            "message 1 already waits for chief",
        ),
    ] {
        assert!(std::fs::write(&state, &whole).is_ok());
        let mut d = on_message_one(&format!("past-{case}"));
        d.fake.w().send_error = EXITED.into();
        d.fake.w().chief_refuses = EXITED.into();
        d.fake.w().keeps_queued = typing.then_some(Kept::Typing);
        d.key("R");
        if !typing {
            nanduti_quiet(&state, WITHDRAW_1);
        }
        d.keys(&["esc", "c", "type:later", "ctrl+d"]);
        d.shows("waiting chief: 2 message(s) · chief has stopped");
        match case {
            "unreadable" => assert!(std::fs::write(&state, "no database").is_ok()),
            "missing" => assert!(std::fs::remove_file(&state).is_ok()),
            "over-the-limit" => d.fake.w().limit = 10,
            _ => {
                rename(&d, "c1", "chief-old");
                rename(&d, "s1", "chief");
            }
        }
        // Chief is back, and the user looks at the waiting message.
        d.fake.w().sends.clear();
        d.fake.w().send_error.clear();
        d.fake.w().chief_refuses.clear();
        d.focus_on("Delivery · 2 open");
        d.keys(&["enter", "down"]);
        d.pass(16);
        eprintln!("{case} pass 1: {}", d.app.flash.text);
        assert_eq!(d.fake.w().chiefs.len(), 0, "{case}");
        d.shows("a message kept for chief did not go");
        d.shows(why);
        for gone in [
            "waits for chief ·",
            "sent when chief is back",
            "chief has stopped",
            "B brings chief back",
            "agent-manager",
        ] {
            d.hides(gone);
        }
        d.pass(16);
        eprintln!("{case} pass 2: {} chat(s) left", d.fake.w().chiefs.len());
        assert_eq!(d.fake.w().chiefs.len(), 1, "{case}");
        d.pass(16);
        assert!(d.fake.w().sends.is_empty(), "{case}");
        let e = message_one(&d);
        assert!(
            e.is_open() && e.body == "Start the second part now.",
            "{e:?}"
        );

        // Opened later it says why, whatever was scanned since.
        d.pass(61);
        d.app.hush();
        d.key("enter");
        d.shows("it did not go to chief: ");
        d.shows(why);
        d.key("esc");

        // R says the same reason, and sends once that is mended.
        d.key("R");
        d.shows(why);
        assert!(d.fake.w().sends.is_empty(), "{case}");
        if case == "for-chief-itself" {
            rename(&d, "s1", "spec-s1");
            rename(&d, "c1", "chief");
        }
        d.fake.w().limit = 8000;
        assert!(std::fs::write(&state, &whole).is_ok());
        if !typing {
            nanduti_quiet(&state, WITHDRAW_1);
        }
        d.key("R");
        assert_eq!(copies(&d), 1, "{case}: {}", d.view());
        assert_eq!(message_one(&d).kind, "held", "{case}");
    }
}

#[test]
fn a_kept_message_waits_out_a_second_chief_and_says_so() {
    let Some(state) = child("a_kept_message_waits_out_a_second_chief_and_says_so") else {
        return;
    };
    let mut d = kept_for_chief("two-chiefs", &state);
    d.keys(&["esc", "c", "type:later", "ctrl+d"]);
    d.fake.w().sends.clear();
    d.fake.w().send_error.clear();
    d.fake.w().chief_refuses.clear();
    rename(&d, "s2", "chief");
    let says = "2 sessions are named chief: close all but one";
    for _ in 0..2 {
        d.pass(16);
        d.send(Msg::DbChanged);
        d.shows(&format!("waiting chief: 2 message(s) · {says}"));
        d.hides("chief has stopped ·");
        d.hides("· chief has stopped");
        d.hides("B brings chief back");
        sent_nothing(&d);
    }
    d.focus_on("Delivery · 2 open");
    d.key("enter");
    d.shows("waits for chief · orchestrator → spec-s1 · 1");
    d.shows(says);
    d.key("esc");
    rename(&d, "s2", "spec-s2");
    d.pass(16);
    assert_eq!((copies(&d), d.fake.w().chiefs.len()), (1, 0));
    d.pass(16);
    assert_eq!((copies(&d), d.fake.w().chiefs.len()), (1, 1));
    d.hides(says);
    d.hides("Waiting ·");
}

#[test]
fn a_chat_that_leaves_does_not_close_a_kept_one() {
    if child("a_chat_that_leaves_does_not_close_a_kept_one").is_none() {
        return;
    }
    let mut d = Drv::open("kept-chat", "");
    let refused = |n: u8, mark: &str| {
        format!(
            "INSERT INTO delivery_log (kind, source, source_id, sender, recipient_id, \
             recipient_name, body, reason, sent_at, first_seen, last_seen, state, resolution, \
             closed_at) VALUES ('refused', 'zen_inbox_send', 'chat:c{n}', 'zen-inbox', 'c1', \
             'chief', 'words {n}', 'too long', '{NOW}', '{NOW}', '{NOW}', 'open', '{mark}', '');"
        )
    };
    let kept = format!(" for chief {NOW} chief''s agent has exited");
    d.sql_all(&format!(
        "{}{}INSERT INTO chats (task, text, sent_at, status, error) \
         VALUES ('', 'older', '2026-01-01T00:00:00+00:00', 'waiting', 'no live session named chief');",
        refused(90, &kept),
        refused(91, "")
    ));
    let open = |d: &Drv| -> Vec<String> {
        let all = d.db(|ib| zen_inbox::delivery::list(ib, false));
        let ids = all.into_iter().map(|e| e.source_id);
        ids.filter(|id| id.starts_with("chat:")).collect()
    };
    // Seeing them starts a pass.
    assert_eq!(d.fake.w().chiefs.len(), 1);
    assert!(d.fake.w().sends.is_empty());
    assert_eq!(open(&d), ["chat:c90"]);
    d.pass(16);
    assert!(open(&d).is_empty());
    let sends = d.fake.w().sends.clone();
    assert!(
        sends.len() == 1 && sends[0].1.ends_with("words 90"),
        "{sends:?}"
    );
}

/// Sets a field of a listed session, and has the panel read the list again.
fn listed(d: &mut Drv, ids: &[&str], key: &str, value: bool) {
    for s in &mut d.fake.w().sessions {
        if ids.contains(&field(s, "id")) {
            s.insert(key.into(), json!(value));
        }
    }
    d.send(Msg::SessionsChanged);
}

/// The row, the header, B and the opened message all say chief has stopped.
fn says_stopped(d: &mut Drv, n: usize, stale: &str) {
    d.shows(&format!(
        "waiting chief: {n} message(s) · chief has stopped"
    ));
    d.shows(&format!(
        "chief has stopped · {n} queued · B brings chief back"
    ));
    d.shows("B bring chief back");
    d.hides(stale);
    if d.db(|ib| zen_inbox::delivery::list(ib, false))
        .iter()
        .any(|e| e.for_chief().is_some())
    {
        d.focus_on("Delivery · ");
        d.key("enter");
        let shown = d.app.delivery_shown();
        let at = shown.iter().position(|e| e.for_chief().is_some());
        d.app.cursor = at.unwrap_or_default();
        d.key("enter");
        d.shows("kind waits for chief");
        d.shows("reason chief has stopped · sent when chief is back");
        d.hides(stale);
        d.keys(&["esc", "esc"]);
    }
}

#[test]
fn a_chief_that_stops_after_two_were_named_so_is_said_and_b_works() {
    let Some(state) = child("a_chief_that_stops_after_two_were_named_so_is_said_and_b_works")
    else {
        return;
    };
    let mut d = kept_for_chief("two-then-none", &state);
    d.keys(&["esc", "c", "type:later", "ctrl+d"]);
    d.fake.w().sends.clear();
    rename(&d, "s2", "chief");
    d.pass(16);
    d.send(Msg::DbChanged);
    let stale = "2 sessions are named chief: close all but one";
    d.shows(stale);
    listed(&mut d, &["s2", "c1"], "running", false);
    d.pass(16);
    says_stopped(&mut d, 2, stale);
    // The last list read still stands, but proves nothing now.
    d.fake.w().unreadable = true;
    d.send(Msg::SessionsChanged);
    d.shows(stale);
    d.hides("chief has stopped");
    d.fake.w().unreadable = false;
    d.send(Msg::SessionsChanged);
    says_stopped(&mut d, 2, stale);

    // Which of two stopped ones to start is the user's to say.
    d.key("B");
    d.shows("2 sessions are named chief");
    assert!(d.fake.w().revives.is_empty());
    listed(&mut d, &["s2"], "archived", true);
    d.app.hush();
    says_stopped(&mut d, 2, stale);
    d.pass(3600);
    let notices = d.fake.w().notices.clone();
    let down = |n: &&(String, String)| n.0.contains("chief still down");
    assert_eq!(notices.iter().filter(down).count(), 1, "{notices:?}");
    d.key("B");
    assert_eq!(d.fake.w().revives, ["c1"]);
    sent_nothing(&d);
    listed(&mut d, &["c1"], "running", true);
    for _ in 0..3 {
        d.pass(16);
    }
    assert_eq!((copies(&d), d.fake.w().chiefs.len()), (1, 1));
    d.hides("Waiting ·");
}

const SLOW: &str = "agent-manager send timed out after 30s";

#[test]
fn a_chief_that_stops_after_a_send_timed_out_is_said_and_b_works() {
    let Some(state) = child("a_chief_that_stops_after_a_send_timed_out_is_said_and_b_works") else {
        return;
    };
    for chat in [true, false] {
        nanduti_quiet(&state, REQUEUE_1);
        let mut d = if chat {
            let mut d = Drv::open("slow-chat", "");
            d.fake.w().chief_refuses = SLOW.into();
            d.keys(&["c", "type:later", "ctrl+d"]);
            d.shows("queued for chief: retrying");
            d
        } else {
            let mut d = kept_for_chief("slow-kept", &state);
            d.fake.w().send_error = SLOW.into();
            d.key("esc");
            d.focus_on("waiting chief");
            d.key("R");
            d.shows("kept it for chief: retrying (attempt 1");
            d
        };
        // Chief runs: nothing says that it has stopped.
        d.shows("waiting chief: 1 message(s) · retrying (attempt 1");
        for text in [
            "chief has stopped",
            "chief has stopped",
            "chief has stopped",
            "B brings chief back",
            "B bring chief back",
        ] {
            d.hides(text);
        }
        listed(&mut d, &["c1"], "running", false);
        d.pass(16);
        d.app.hush();
        says_stopped(&mut d, 1, "retrying");
        d.fake.w().sends.clear();
        d.key("B");
        assert_eq!(d.fake.w().revives, ["c1"]);
        listed(&mut d, &["c1"], "running", true);
        // The pinned clock never reaches the next attempt.
        d.fake.w().chief_refuses.clear();
        d.sql("DELETE FROM send_retry");
        d.pass(16);
        let chiefs = d.fake.w().chiefs.len();
        assert_eq!((copies(&d), chiefs), if chat { (0, 1) } else { (1, 0) });
        d.hides("Waiting ·");
    }
}

#[test]
fn a_refusal_leaves_a_message_that_another_panel_took_meanwhile() {
    let Some(state) = child("a_refusal_leaves_a_message_that_another_panel_took_meanwhile") else {
        return;
    };
    let mut d = kept_for_chief("taken-meanwhile", &state);
    d.keys(&["esc", "c", "type:later", "ctrl+d"]);
    d.fake.w().sends.clear();
    d.fake.w().send_error.clear();
    d.fake.w().chief_refuses.clear();
    let kept = message_one(&d).resolution;
    let claim = kept.replace("taken 0 held", &format!("sending {NOW} 0"));
    assert_ne!(kept, claim);
    let set = |mark: &str| {
        format!(
            "UPDATE delivery_log SET resolution = '{}' WHERE source_id = '1'",
            mark.replace('\'', "''")
        )
    };
    let db = d.dir.join("zen-flow.db");
    d.app.hush();
    d.fake.w().limit = 10;
    d.fake.w().meanwhile = Some((db, set(&claim)));
    for _ in 0..2 {
        d.pass(16);
        assert!(d.fake.w().meanwhile.is_none());
        assert_eq!(message_one(&d).resolution, claim);
        assert_eq!(d.app.flash.text, "");
        sent_nothing(&d);
    }
    d.fake.w().limit = 8000;
    d.sql(&set(&kept));
    d.pass(16);
    d.pass(16);
    assert_eq!((copies(&d), d.fake.w().chiefs.len()), (1, 1));
}

#[test]
fn a_kept_chat_that_chief_refuses_stays_open_when_the_next_one_lands() {
    if child("a_kept_chat_that_chief_refuses_stays_open_when_the_next_one_lands").is_none() {
        return;
    }
    // Half an hour of tries, the last of them due.
    let tried = "INSERT INTO send_retry (target, attempts, first_at, next_at, error) VALUES \
                 ('c1', 5, '2026-12-01T11:29:00+00:00', '2026-12-01T11:59:59+00:00', 'slow');";
    for (name, error, before, why) in [
        ("refused", "too long", "", "resend to chief: too long"),
        ("gave-up", SLOW, tried, "resend to chief: gave up after 6"),
    ] {
        let mut d = Drv::open(&format!("kept-chat-{name}"), "");
        d.fake.w().send_error = error.into();
        d.sql_all(&format!(
            "{before}INSERT INTO delivery_log (kind, source, source_id, sender, recipient_id, \
             recipient_name, body, reason, sent_at, first_seen, last_seen, state, resolution, \
             closed_at) VALUES ('refused', 'zen_inbox_send', 'chat:c90', 'zen-inbox', 'c1', \
             'chief', 'words 90', 'too long', '{NOW}', '{NOW}', '{NOW}', 'open', \
             ' for chief 2026-01-01T00:00:00+00:00 chief''s agent has exited', '');\
             INSERT INTO chats (task, text, sent_at, status, error) \
             VALUES ('', 'later', '{NOW}', 'waiting', 'chief''s agent has exited');"
        ));
        let c90 = |d: &Drv| -> Entry {
            let all = d.db(|ib| zen_inbox::delivery::list(ib, true));
            let one = all.into_iter().find(|e| e.source_id == "chat:c90");
            one.unwrap_or_default()
        };
        // Seeing them starts the first pass.
        assert_eq!(d.fake.w().sends.len(), 1, "{name}");
        assert!(d.fake.w().chiefs.is_empty(), "{name}");
        d.pass(16);
        assert_eq!(d.fake.w().chiefs.len(), 1, "{name}");
        let e = c90(&d);
        assert!(e.is_open() && e.body == "words 90", "{name}: {e:?}");

        d.fake.w().sends.clear();
        d.fake.w().send_error.clear();
        d.focus_on("Delivery · ");
        d.key("enter");
        let shown = d.app.delivery_shown();
        let at = shown.iter().position(|e| e.source_id == "chat:c90");
        assert!(at.is_some(), "{name}");
        d.app.cursor = at.unwrap_or_default();
        d.key("enter");
        d.shows("it did not go to chief: ");
        d.shows(why);
        d.key("R");
        d.pass(16);
        let sends = d.fake.w().sends.clone();
        assert!(
            sends.len() == 1 && sends[0].1.ends_with("words 90"),
            "{name}: {sends:?}"
        );
        assert!(!c90(&d).is_open(), "{name}");
    }
}
