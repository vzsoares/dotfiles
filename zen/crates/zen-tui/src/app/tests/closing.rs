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
fn r_leaves_a_queued_message_alone_and_capital_r_takes_it_back() {
    let Some(state) = child("r_leaves_a_queued_message_alone_and_capital_r_takes_it_back") else {
        return;
    };
    let mut d = on_message_one("queued");
    d.key("r");
    d.shows("message 1 is still queued for spec-s1");
    d.shows("R in the panel takes it back and sends it to chief");
    sent_nothing(&d);
    // Nothing happens before y.
    for back in ["n", "esc", "R"] {
        d.key("R");
        d.shows("Send this message to chief?");
        d.shows("Takes message 1 from orchestrator back from spec-s1");
        d.shows("y send");
        d.fits("confirm");
        d.key(back);
        d.hides("Send this message to chief?");
        d.shows("Delivery · 2 open");
        sent_nothing(&d);
        assert!(d.fake.w().taken_back.is_empty(), "{back}");
    }
    for (kept, says) in [
        (Kept::Typing, "nanduti already started typing message 1"),
        (Kept::TooOld, "the running nanduti is too old"),
    ] {
        d.fake.w().keeps_queued = Some(kept);
        d.keys(&["R", "y"]);
        d.shows(says);
        d.shows("nothing sent");
        sent_nothing(&d);
    }
    d.fake.w().keeps_queued = None;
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
    d.keys(&["enter", "R", "y"]);
    d.shows("took message 1 back from spec-s1 and sent it to chief as message 42");
    let w = d.fake.w();
    assert_eq!(w.taken_back, [1]);
    assert_eq!(w.sends[0].0, "c1", "{:?}", w.sends);
}
