//! A session whose agent ended with its window still open: what is sent to it
//! is kept, and only B or enter on chief's row starts chief again.

use super::*;
use crate::textbox::SharedRegisters;
use zen_inbox::delivery::Entry;

const EXITED: &str = "session c1 is not running (its agent has exited); \
                      revive it with `agent-manager revive c1` first";
const STOPPED: &str = "session s1 is not running; revive it with `agent-manager revive s1` first";
const KEPT: &str = "message kept: chief has stopped. B brings chief back, and then it is sent";

/// A panel whose chief is listed as running and refuses as exited, with each
/// of `chats` sent from the chief box.
fn stopped(name: &str, chats: &[&str]) -> Drv {
    let mut d = Drv::open(name, "");
    d.fake.w().chief_refuses = EXITED.into();
    for text in chats {
        d.keys(&["c", &format!("type:{text}"), "ctrl+d"]);
        assert_eq!(d.app.scr, Screen::List, "{}", d.view());
    }
    d
}

fn chats(d: &Drv) -> Vec<(String, String)> {
    let all = d.db(|ib| ib.chats(""));
    all.into_iter().map(|c| (c.text, c.status)).collect()
}

fn count(d: &Drv, table: &str) -> i64 {
    d.db(|ib| {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        Ok(ib.conn.query_row(&sql, [], |r| r.get(0))?)
    })
}

/// Passes until nothing more leaves.
fn drain(d: &mut Drv) {
    for _ in 0..8 {
        d.pass(16);
    }
}

#[test]
fn messages_for_a_stopped_chief_wait_in_silence_and_leave_once_in_order() {
    if !pinned("stopped::messages_for_a_stopped_chief_wait_in_silence_and_leave_once_in_order") {
        return;
    }
    let mut d = stopped("exited-order", &["one"]);
    d.shows(KEPT);
    d.shows("chief has stopped · 1 queued · B brings chief back");
    d.keys(&["c", "type:two", "ctrl+d", "c", "type:three", "ctrl+d"]);
    d.app.hush();
    let before = d.view();
    // More passes than the pace allows sends, and past the give-up time.
    for _ in 0..12 {
        d.pass(170);
        assert_eq!(d.app.flash.text, "", "{}", d.view());
    }
    assert!(before.contains("chief has stopped"), "{before}");
    d.shows("chief has stopped");
    d.hides("agent-manager");
    d.hides("failed");
    assert!(
        chats(&d).iter().all(|c| c.1 == "waiting"),
        "{:?}",
        chats(&d)
    );
    for table in ["delivery_log", "send_retry", "send_log"] {
        assert_eq!(count(&d, table), 0, "{table}");
    }
    assert!(d.fake.w().revives.is_empty());

    d.key("B");
    assert_eq!(d.fake.w().revives, ["c1"]);
    d.shows("queued behind an earlier message to chief");
    d.hides("behind c");
    drain(&mut d);
    let sent = d.fake.w().chiefs.clone();
    assert_eq!(sent.len(), 3, "{sent:?}");
    for (got, text) in sent.iter().zip(["one", "two", "three"]) {
        assert!(got.ends_with(text), "{sent:?}");
    }
    assert_eq!(d.fake.w().revives, ["c1"]);
    d.hides("Waiting ·");
}

#[test]
fn an_answer_and_a_reply_for_a_stopped_asker_wait_and_leave_once() {
    if !pinned("stopped::an_answer_and_a_reply_for_a_stopped_asker_wait_and_leave_once") {
        return;
    }
    let mut d = Drv::open("exited-asker", "rich");
    d.sql("DELETE FROM decisions WHERE id = '570.g'");
    d.sql("UPDATE notes SET session_id = 's1', session_name = 'spec-s1'");
    d.fake.w().send_error = STOPPED.into();
    d.focus_on("Swept");
    d.keys(&["f", "type:well done", "ctrl+d"]);
    d.hides("agent-manager");
    d.keys(&["esc", "esc"]);
    d.app.scr = Screen::List;
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "b", "c", "enter"]);
    assert_eq!(d.ask("570.1").delivery, "waiting", "{}", d.view());
    assert_eq!(d.ask("570.1").delivery_error, "spec-s1's agent has exited");
    d.app.scr = Screen::List;
    let open = count(&d, "delivery_log WHERE state = 'open'");
    d.app.hush();
    for _ in 0..12 {
        d.pass(170);
        assert_eq!(d.app.flash.text, "", "{}", d.view());
    }
    assert_eq!(count(&d, "delivery_log WHERE state = 'open'"), open);
    assert_eq!(d.ask("570.1").delivery, "waiting");
    // Another session than chief is never brought back.
    d.key("B");
    assert!(d.fake.w().revives.is_empty());

    d.fake.w().sends.clear();
    d.fake.w().send_error.clear();
    drain(&mut d);
    let sends = d.fake.w().sends.clone();
    assert_eq!(sends.len(), 2, "{sends:?}");
    assert!(sends.iter().all(|(to, _)| to == "s1"), "{sends:?}");
    let with = |text: &str| sends.iter().filter(|(_, m)| m.contains(text)).count();
    assert_eq!((with("well done"), with("570.1 ")), (1, 1), "{sends:?}");
    assert_eq!(d.ask("570.1").delivery, "sent");
    assert_eq!(count(&d, "notes WHERE delivery = 'waiting'"), 0);
}

#[test]
fn only_b_or_enter_on_the_waiting_row_brings_chief_back() {
    if !pinned("stopped::only_b_or_enter_on_the_waiting_row_brings_chief_back") {
        return;
    }
    let revives = |d: &Drv| d.fake.w().revives.len();
    let mut d = Drv::open("b-idle", "rich");
    d.hides("bring chief back");
    d.key("B");
    d.shows("B brings chief back when chief has stopped and something waits for it");
    assert_eq!(revives(&d), 0);

    let mut d = stopped("b-keys", &["ping"]);
    d.fake.w().revive_error = "no".into();
    d.focus_on("waiting chief");
    d.shows("enter bring chief back");
    d.shows("R send now");
    for key in ["r", "R"] {
        d.focus_on("waiting chief");
        d.key(key);
    }
    d.send(Msg::SessionsChanged);
    d.pass(3600);
    assert_eq!(revives(&d), 0);
    d.shows("chief has stopped");
    d.focus_on("waiting chief");
    d.key("enter");
    assert_eq!(revives(&d), 1);
    d.focus_on("Inbox");
    d.shows("B bring chief back");
    d.key("B");
    assert_eq!(revives(&d), 2);
    // In the box a B is a letter.
    d.keys(&["c", "type:B", "esc"]);
    assert_eq!(revives(&d), 2);
}

#[test]
fn a_chief_that_does_not_come_back_is_told_in_plain_words() {
    if !pinned("stopped::a_chief_that_does_not_come_back_is_told_in_plain_words") {
        return;
    }
    let mut d = stopped("b-fails", &["ping"]);
    for (error, says) in [
        (
            "agent-manager: another program runs in its pane, so open it and look",
            "another program is open in its window",
        ),
        (
            "agent-manager: whether session c1 is running is not known (tmux timed out); try again",
            "press B again in a moment",
        ),
        ("timed out", "chief is slow to start"),
        (
            "agent-manager: session c1 is archived; restore it before reviving",
            "it is archived",
        ),
        (
            "agent-manager: working directory no longer exists: /gone",
            "its folder no longer exists",
        ),
        (
            "run `agent-manager doctor`",
            "Open chief in Nanduti to see why",
        ),
        (
            "agent-manager: no such luck",
            "chief was not started: no such luck",
        ),
        (
            "agent-manager: session c1 is still running; revive brings back an agent that exited",
            "chief is already running",
        ),
    ] {
        d.fake.w().revive_error = error.into();
        d.key("B");
        d.shows(says);
        d.hides("agent-manager");
        assert_eq!(chats(&d), [("ping".to_owned(), "waiting".to_owned())]);
    }
    // One archived chief, or none, or two: nothing is started.
    let before = d.fake.w().revives.len();
    let live = d.fake.w().sessions.clone();
    d.fake.w().sessions.retain(|s| field(s, "id") != "c1");
    d.send(Msg::SessionsChanged);
    d.key("B");
    d.shows("there is no chief to bring back");
    let mut two = live.clone();
    let twin = live.iter().find(|s| field(s, "id") == "c1").cloned();
    two.extend(twin.map(|mut s| {
        s.insert("id".into(), json!("c2"));
        s
    }));
    d.fake.w().sessions = two;
    d.send(Msg::SessionsChanged);
    d.key("B");
    d.shows("2 sessions are named chief");
    d.fake.w().unreadable = true;
    d.key("B");
    d.shows("the list of agents could not be read");
    assert_eq!(d.fake.w().revives.len(), before);
}

#[test]
fn capital_r_on_the_waiting_row_sends_all_that_waits() {
    if !pinned("stopped::capital_r_on_the_waiting_row_sends_all_that_waits") {
        return;
    }
    let mut d = stopped("r-now", &["one", "two"]);
    d.focus_on("waiting chief");
    d.key("R");
    d.shows("chief has stopped · B brings chief back");
    d.hides("agent-manager");
    d.fake.w().chief_refuses.clear();
    d.focus_on("waiting chief");
    d.key("R");
    d.shows("sent 2 messages to chief");
    let sent = d.fake.w().chiefs.clone();
    assert!(
        sent.len() == 2 && sent[0].ends_with("one") && sent[1].ends_with("two"),
        "{sent:?}"
    );
    assert!(d.fake.w().revives.is_empty());
    drain(&mut d);
    assert_eq!(d.fake.w().chiefs.len(), 2);
}

#[test]
fn a_second_panel_does_not_send_past_a_message_being_sent() {
    if !pinned("stopped::a_second_panel_does_not_send_past_a_message_being_sent") {
        return;
    }
    let mut d = stopped("two-panels", &["one", "two"]);
    d.fake.w().chief_refuses.clear();
    // The other panel took "one" and has not finished.
    d.sql(&format!(
        "UPDATE chats SET status = 'sending', claimed_at = '{NOW}' WHERE text = 'one'"
    ));
    d.shows("waiting chief: 2 message(s)");
    d.focus_on("waiting chief");
    d.key("R");
    d.shows("they are being sent now");
    d.pass(16);
    assert!(d.fake.w().chiefs.is_empty());
    d.sql("UPDATE chats SET status = 'waiting' WHERE text = 'one'");
    drain(&mut d);
    let sent = d.fake.w().chiefs.clone();
    assert!(sent.len() == 2 && sent[0].ends_with("one"), "{sent:?}");
}

#[test]
fn the_words_fit_a_narrow_panel_and_name_the_list_in_a_thread() {
    if !pinned("stopped::the_words_fit_a_narrow_panel_and_name_the_list_in_a_thread") {
        return;
    }
    let mut d = stopped("narrow-b", &[]);
    d.resize(44, 24);
    d.keys(&["c", "type:ping", "ctrl+d"]);
    d.shows(KEPT);
    d.fits("kept");
    d.focus_on("waiting chief");
    d.fits("waiting row");
    d.key("?");
    d.fits("help");
    d.key("?");

    let mut d = Drv::open("thread-b", "rich");
    d.fake.w().chief_refuses = EXITED.into();
    d.focus_on("#843 ");
    d.keys(&["o", "c", "type:ping", "ctrl+d"]);
    assert_eq!(d.app.scr, Screen::Thread);
    d.shows("message kept: chief has stopped. B brings chief back");
}

#[test]
fn a_reply_waits_while_an_earlier_one_is_being_sent() {
    if !pinned("stopped::a_reply_waits_while_an_earlier_one_is_being_sent") {
        return;
    }
    let mut d = Drv::open("reply-order", "");
    for (id, delivery) in [(1, "sending"), (2, "waiting")] {
        d.sql(&format!(
            "INSERT INTO notes (id, session_id, session_name, title, created_at, reply, replied_at, claimed_at, \
             delivery, delivery_error) VALUES ({id}, 's1', 'spec-s1', 'N{id}', '{NOW}', 'reply {id}', '{NOW}', \
             '{NOW}', '{delivery}', 'spec-s1''s agent has exited')"
        ));
        d.sql(&format!(
            "INSERT INTO note_replies (note_id, text, replied_at) VALUES ({id}, 'reply {id}', '{NOW}')"
        ));
    }
    drain(&mut d);
    assert!(d.fake.w().sends.is_empty(), "{:?}", d.fake.w().sends);
    d.sql("UPDATE notes SET delivery = 'sent' WHERE id = 1");
    drain(&mut d);
    let sends = d.fake.w().sends.clone();
    assert!(
        sends.len() == 1 && sends[0].1.contains("reply 2"),
        "{sends:?}"
    );
}

#[test]
fn a_reason_names_no_program_command_or_id() {
    if !pinned("stopped::a_reason_names_no_program_command_or_id") {
        return;
    }
    let mut d = Drv::open("words", "");
    for (says, wants) in [
        (EXITED, "chief has stopped"),
        ("spec-s1's agent has exited", "spec-s1 has stopped"),
        (STOPPED, "spec-s1 is not running"),
        ("agent-manager: no such luck", "no such luck"),
        (
            "agent-manager send timed out after 30s",
            "Nanduti send timed out after 30s",
        ),
        ("session c12 and session c1.", "session c12 and chief."),
        ("session gone1 is gone", "the session is gone"),
        ("message 3 waits", "message 3 waits"),
        (
            "agent-manager: unable to open /home/x/.config/agent-manager/state.db: agent-manager",
            "unable to open /home/x/.config/agent-manager/state.db: Nanduti",
        ),
    ] {
        assert_eq!(d.app.in_words(says), wants);
        d.app.say(says, false);
        assert_eq!(d.app.flash.text, wants);
    }
}

#[test]
fn an_opened_entry_tells_its_newest_state_first_and_that_chief_stopped() {
    if !pinned("stopped::an_opened_entry_tells_its_newest_state_first_and_that_chief_stopped") {
        return;
    }
    let e = Entry {
        kind: "held".into(),
        state: "closed".into(),
        resolution: "sent to chief".into(),
        closed_at: NOW.into(),
        ..Entry::default()
    };
    let out: Vec<String> = super::super::delivery::entry_lines(&e, "", 80, zen_inbox::store::now())
        .iter()
        .map(text_of)
        .collect();
    assert!(out[0].starts_with("closed    sent to chief"), "{out:?}");
    assert!(out[1].starts_with("kind      held"), "{out:?}");

    // One word for it in the flash, the waiting row and the header.
    let d = stopped("one-word", &["ping"]);
    d.shows(KEPT);
    d.shows("waiting chief: 1 message(s) · chief has stopped");
    d.shows("chief has stopped · 1 queued");
}

/// What waits for chief as `kind`, with chief refusing as exited.
fn waits_as(name: &str, kind: &str) -> Drv {
    let mut d = Drv::open(name, "");
    d.fake.w().chief_refuses = EXITED.into();
    d.fake.w().send_error = EXITED.into();
    match kind {
        "chat" => d.keys(&["c", "type:ping", "ctrl+d"]),
        "reply" => d.sql_all(&format!(
            "INSERT INTO notes (id, task, session_id, session_name, title, created_at, reply, replied_at, \
             delivery, delivery_error) VALUES (1, '9', 'c1', 'chief', 'Report', '{NOW}', 'thanks', '{NOW}', \
             'waiting', 'chief''s agent has exited'), (2, '9', 'c1', 'chief', 'More', '{NOW}', '', '', 'none', ''); \
             INSERT INTO note_replies (note_id, text, replied_at) VALUES (1, 'thanks', '{NOW}')"
        )),
        _ => d.sql_all(&format!(
            "INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, status, \
             answer_kind, answer_option, delivery, delivery_error, answered_at, created_at, updated_at, rev) \
             VALUES ('9.1', '9', 1, 0, 'c1', 'chief', 'Go?', 'answered', 'pick', 'a', 'waiting', \
             'chief''s agent has exited', '{NOW}', '{NOW}', '{NOW}', 1); \
             INSERT INTO decision_options (decision_id, letter, text) VALUES ('9.1', 'a', 'Yes')"
        )),
    }
    d
}

#[test]
fn b_and_enter_bring_chief_back_for_each_kind_that_waits() {
    if !pinned("stopped::b_and_enter_bring_chief_back_for_each_kind_that_waits") {
        return;
    }
    for (kind, row) in [
        ("chat", "waiting chief"),
        ("reply", "waiting reply to chief"),
        ("answer", "waiting chief: 1 answer"),
    ] {
        for key in ["B", "enter"] {
            let mut d = waits_as(&format!("each-{kind}-{key}"), kind);
            d.shows("chief has stopped · 1 queued · B brings chief back");
            d.focus_on(row);
            d.shows("enter bring chief back");
            d.key(key);
            assert_eq!(d.fake.w().revives, ["c1"], "{kind} {key}");
        }
        // No chief in the list: said, and nothing started. An answer then fails
        // instead of waiting.
        if kind == "answer" {
            continue;
        }
        let mut d = waits_as(&format!("none-{kind}"), kind);
        d.fake.w().sessions.retain(|s| field(s, "id") != "c1");
        d.send(Msg::SessionsChanged);
        d.focus_on(row);
        d.key("B");
        d.shows("there is no chief to bring back");
        assert!(d.fake.w().revives.is_empty(), "{kind}");
    }
}

#[test]
fn an_opened_thread_and_note_say_chief_has_stopped_and_take_b() {
    if !pinned("stopped::an_opened_thread_and_note_say_chief_has_stopped_and_take_b") {
        return;
    }
    let mut d = waits_as("opened-reply", "reply");
    d.focus_on("#9 ");
    d.key("o");
    assert_eq!(d.app.scr, Screen::Thread, "{}", d.view());
    d.shows("chief has stopped · 1 queued · B brings chief back");
    d.shows("↩ chief has stopped · ");
    d.hides("waiting for chief");
    d.shows("B bring chief back");
    d.keys(&["tab", "enter"]);
    while d.app.scr == Screen::Note && !d.text().contains("thanks") {
        d.keys(&["esc", "shift+tab", "enter"]);
    }
    assert_eq!(d.app.scr, Screen::Note, "{}", d.view());
    d.shows("chief has stopped · 1 queued · B brings chief back");
    d.shows("↩ chief has stopped · ");
    d.shows("B bring chief back");
    d.key("B");
    assert_eq!(d.fake.w().revives, ["c1"]);
    d.shows("chief is starting again");

    for (name, kind, says) in [
        ("opened-chat", "chat", "chief has stopped"),
        ("opened-answer", "answer", "chief has stopped · → a: Yes"),
    ] {
        let mut d = waits_as(name, kind);
        d.sql(&format!(
            "INSERT INTO notes (id, task, session_id, session_name, title, created_at) VALUES \
             (7, '9', 's1', 'spec-s1', 'One', '{NOW}'), (8, '9', 's1', 'spec-s1', 'Two', '{NOW}')"
        ));
        d.sql("UPDATE chats SET task = '9'");
        d.app.scr = Screen::List;
        d.focus_on("#9 ");
        d.key("o");
        d.shows(says);
        d.hides("waiting for chief");
        d.key("B");
        assert_eq!(d.fake.w().revives, ["c1"], "{kind}");
    }
    // Nothing waits: B still answers.
    let mut d = Drv::open("opened-idle", "rich");
    d.focus_on("#843 ");
    d.keys(&["o", "B"]);
    d.shows("B brings chief back when chief has stopped and something waits for it");
    assert!(d.fake.w().revives.is_empty());
}

#[test]
fn only_the_waiting_row_of_a_live_chiefs_name_brings_chief_back() {
    if !pinned("stopped::only_the_waiting_row_of_a_live_chiefs_name_brings_chief_back") {
        return;
    }
    // A failed answer beside the waiting one: enter on it retries it.
    let mut d = waits_as("failed-beside", "answer");
    d.sql(&format!(
        "INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, status, \
         answer_kind, answer_option, delivery, delivery_error, answered_at, created_at, updated_at, rev) \
         VALUES ('9.2', '9', 2, 0, 'c1', 'chief', 'And?', 'answered', 'pick', 'a', 'failed', \
         'no such luck', '{NOW}', '{NOW}', '{NOW}', 1)"
    ));
    d.focus_on("retry chief");
    d.shows("enter retry");
    d.key("enter");
    assert!(d.fake.w().revives.is_empty(), "{}", d.view());

    // The asker is no longer chief: nothing of it starts the one that is.
    let mut d = waits_as("renamed-asker", "answer");
    rename(&d, "c1", "old");
    rename(&d, "s2", "chief");
    d.send(Msg::SessionsChanged);
    d.key("B");
    d.shows("when chief has stopped and something waits for it");
    assert!(d.fake.w().revives.is_empty());

    // Held back by the pace when chief's window closed: B still works.
    let mut d = waits_as("behind-then-gone", "reply");
    d.sql("UPDATE notes SET delivery_error = 'retrying (attempt 2)' WHERE id = 1");
    for s in &mut d.fake.w().sessions {
        if field(s, "id") == "c1" {
            s.insert("running".into(), json!(false));
        }
    }
    d.send(Msg::SessionsChanged);
    d.key("B");
    assert_eq!(d.fake.w().revives, ["c1"], "{}", d.view());
}

fn rename(d: &Drv, id: &str, name: &str) {
    for s in &mut d.fake.w().sessions {
        if field(s, "id") == id {
            s.insert("name".into(), json!(name));
        }
    }
}

#[test]
fn what_goes_to_the_new_chief_by_name_brings_it_back() {
    if !pinned("stopped::what_goes_to_the_new_chief_by_name_brings_it_back") {
        return;
    }
    for (kind, running) in [("reply", true), ("answer", false)] {
        let mut d = waits_as(&format!("by-name-{kind}"), kind);
        rename(&d, "c1", "old");
        rename(&d, "s2", "chief");
        for s in &mut d.fake.w().sessions {
            if field(s, "id") == "c1" {
                s.insert("running".into(), json!(running));
            }
        }
        d.send(Msg::SessionsChanged);
        d.key("B");
        assert_eq!(d.fake.w().revives, ["s2"], "{kind}: {}", d.view());
    }
}

#[test]
fn an_answer_of_a_session_that_is_chief_now_brings_it_back() {
    if !pinned("stopped::an_answer_of_a_session_that_is_chief_now_brings_it_back") {
        return;
    }
    let mut d = waits_as("now-chief", "answer");
    d.sql("UPDATE decisions SET session_name = 'helper', delivery_error = 'helper''s agent has exited'");
    d.key("B");
    assert_eq!(d.fake.w().revives, ["c1"], "{}", d.view());
}

#[test]
fn a_late_enter_after_send_does_not_bring_chief_back() {
    if !pinned("stopped::a_late_enter_after_send_does_not_bring_chief_back") {
        return;
    }
    let mut d = waits_as("late-enter", "chat");
    d.fake.w().send_error.clear();
    d.sql_all(&format!(
        "INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, status, \
         created_at, updated_at, rev) VALUES ('7.1', '7', 1, 0, 's1', 'spec-s1', 'Go?', 'open', \
         '{NOW}', '{NOW}', 1); \
         INSERT INTO decision_options (decision_id, letter, text) VALUES ('7.1', 'a', 'Yes')"
    ));
    d.focus_on("#7 ");
    d.keys(&["enter", "enter", "a", "enter"]);
    assert_eq!(d.app.scr, Screen::List, "{}", d.view());
    d.key("enter");
    let w = d.fake.w();
    assert!(w.revives.is_empty() && w.chiefs.is_empty());
}

#[test]
fn every_screen_says_what_to_press_to_bring_chief_back() {
    if !pinned("stopped::every_screen_says_what_to_press_to_bring_chief_back") {
        return;
    }
    const ESC: &str = "esc, then B brings chief back";
    const LIST: &str = "B on the main list brings chief back";
    for w in [50, 80, 120] {
        for (name, keys, says) in [
            ("list", &[][..], "B brings chief back"),
            ("session", &["@#7 ", "enter"][..], ESC),
            ("walk", &["@#7 ", "enter", "enter"][..], LIST),
            ("full", &["@#7 ", "enter", "enter", "v"][..], LIST),
            ("agents", &["S"][..], ESC),
            ("box", &["c"][..], ESC),
        ] {
            let mut d = waits_as(&format!("press-{name}-{w}"), "chat");
            d.sql_all(&format!(
                "INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, \
                 status, created_at, updated_at, rev) VALUES ('7.1', '7', 1, 0, 's1', 'spec-s1', \
                 'Go?', 'open', '{NOW}', '{NOW}', 1); \
                 INSERT INTO decision_options (decision_id, letter, text) VALUES ('7.1', 'a', 'Yes')"
            ));
            d.resize(w, 24);
            for k in keys {
                match k.strip_prefix('@') {
                    Some(row) => d.focus_on(row),
                    None => d.key(k),
                }
            }
            let top = d.view().lines().next().unwrap_or_default().to_owned();
            assert!(top.contains(says), "{name} {w}: {top}");
            // At 50 columns words give way to the B part.
            let word = if w == 50 {
                "stopped"
            } else {
                "chief has stopped"
            };
            assert!(top.contains(word), "{name} {w}: {top}");
            d.hides("sends when back");
            // No chief at all: nothing about B where B is not.
            if name != "list" {
                d.fake.w().sessions.retain(|s| field(s, "id") != "c1");
                d.send(Msg::SessionsChanged);
                d.hides("brings chief back");
            }
        }
    }
    let mut d = waits_as("starting", "chat");
    // Taken as started, and the message still waits.
    d.fake.w().revive_error = "session c1 is still running".into();
    d.key("B");
    d.pass(16);
    d.shows("chief is starting · 1 queued");
    d.hides("B brings chief back");
    d.pass(120);
    d.shows("B brings chief back");
}

/// The next screen; a new one does not compile until it is walked here.
fn after(s: Screen) -> Option<Screen> {
    use Screen::*;
    Some(match s {
        List => Agents,
        Agents => Yolo,
        Yolo => YoloConfirm,
        YoloConfirm => Model,
        Model => Effort,
        Effort => SwitchTools,
        SwitchTools => SwitchProfiles,
        SwitchProfiles => Session,
        Session => Walk,
        Walk => Free,
        Free => Full,
        Full => Review,
        Review => Jump,
        Jump => All,
        All => TalkWho,
        TalkWho => TalkPick,
        TalkPick => TalkNote,
        TalkNote => ReviewNote,
        ReviewNote => Confirm,
        Confirm => Note,
        Note => Reply,
        Reply => Chief,
        Chief => Thread,
        Thread => Refile,
        Refile => Delivery,
        Delivery => DeliveryEntry,
        DeliveryEntry => Locked,
        Locked => FreeBlank,
        FreeBlank => ConfirmManual,
        ConfirmManual => ChiefKept,
        ChiefKept => ConfirmKept,
        ConfirmKept => ConfirmManualKept,
        ConfirmManualKept => return None,
    })
}

/// The ways into a screen; `@` puts the cursor on a row.
fn ways(s: Screen) -> &'static [&'static [&'static str]] {
    use Screen::*;
    match s {
        List => &[&[]],
        Agents => &[&["S"]],
        Yolo => &[&["S", "y"]],
        YoloConfirm => &[&["S", "y", "down", "enter"]],
        Model => &[&["S", "m"]],
        Effort => &[&["S", "e"]],
        SwitchTools => &[&["S", "p"]],
        SwitchProfiles => &[&["S", "enter"]],
        Session => &[&["@#570 ", "enter"]],
        Walk => &[&["@#570 ", "enter", "enter"]],
        Free => &[&["@#570 ", "enter", "enter", "f", "type:x"]],
        Full => &[&["@#570 ", "enter", "enter", "v"]],
        Review => &[&["@#680 ", "enter", "enter", "b", "b"]],
        Jump => &[
            &["@#570 ", "enter", "enter", "esc"],
            &["@#680 ", "enter", "enter", "b", "b", "l"],
        ],
        All => &[&["@#570 ", "enter", "r"]],
        TalkWho => &[&["@#570 ", "enter", "t"]],
        TalkPick => &[&["@#570 ", "enter", "t", "enter"]],
        TalkNote => &[&["@#570 ", "enter", "t", "enter", "space", "enter"]],
        ReviewNote => &[&["@#570 ", "enter", "enter", "b", "a", "s", "n"]],
        Confirm => &[&["@#680 ", "enter", "enter", "a"]],
        Note => &[&["@Swept", "enter"]],
        Reply => &[&["@Swept", "f"], &["@Swept", "enter", "f"]],
        Chief => &[&["c"], &["@#843 ", "o", "c"]],
        Thread => &[&["@#843 ", "o"]],
        Refile => &[
            &["@Swept", "T"],
            &["@Swept", "T", "type:9"],
            // Vim's normal mode, with a change the first esc only warns about.
            &["vim", "@Swept", "T", "type:9", "esc"],
        ],
        Delivery => &[&["@Delivery", "enter"]],
        DeliveryEntry => &[&["@Delivery", "enter", "enter"]],
        Locked => &[&["@#680 ", "enter", "enter"]],
        FreeBlank => &[&["@#570 ", "enter", "enter", "f"]],
        ConfirmManual => &[&["@#929 ", "enter", "enter", "a"]],
        ChiefKept => &[&["c", "type:x"]],
        ConfirmKept => &[&["@#680 ", "enter", "enter", "a", "y", "left", "a"]],
        ConfirmManualKept => &[&["@#929 ", "enter", "enter", "a", "y", "left", "a"]],
    }
}

/// Esc until the screen takes B; how many it took.
fn esc_to(d: &mut Drv, takes: &[Screen]) -> usize {
    for n in 0..8 {
        if takes.contains(&d.app.scr) {
            return n;
        }
        d.wait(1000);
        d.key("esc");
    }
    panic!("no way out:\n{}", d.view());
}

#[test]
fn the_top_line_of_every_screen_tells_what_the_keys_do() {
    if !pinned("stopped::the_top_line_of_every_screen_tells_what_the_keys_do") {
        return;
    }
    use Screen::*;
    const TAKES: [Screen; 5] = [List, Delivery, DeliveryEntry, Thread, Note];
    let mut next = Some(List);
    let mut wrong = Vec::new();
    while let Some(screen) = next {
        next = after(screen);
        for (n, keys) in ways(screen).iter().enumerate() {
            for vim in [false, true] {
                let (keys, needs_vim) = match keys.split_first() {
                    Some((&"vim", rest)) => (rest, true),
                    _ => (*keys, false),
                };
                if needs_vim && !vim {
                    continue;
                }
                let access = if screen == Locked {
                    Access {
                        reason: "CLAUDECODE is set".into(),
                        ..Access::default()
                    }
                } else {
                    user()
                };
                let name = format!("top-{screen:?}-{n}-{vim}");
                let mut d = Drv::new(&name, "rich", 100, 30, &access);
                d.app.registers = vim.then(SharedRegisters::default);
                d.fake.w().chief_refuses = EXITED.into();
                d.keys(&["c", "type:ping", "ctrl+d"]);
                if vim && d.app.scr == Chief {
                    d.keys(&["esc", "esc"]);
                }
                d.app.hush();
                for k in keys {
                    match k.strip_prefix('@') {
                        Some(row) => d.focus_on(row),
                        None => d.key(k),
                    }
                }
                let at = d.app.frame().s.unwrap_or(d.app.scr);
                // Vim boxes open in insert mode, so some footers differ.
                assert_eq!(at, screen, "{name}:\n{}", d.view());
                let top = d.view().lines().next().unwrap_or_default().to_owned();
                let revives = |d: &Drv| d.fake.w().revives.len();
                let ok = if top.contains("B on the main list brings chief back") {
                    d.key("B");
                    let here = revives(&d);
                    esc_to(&mut d, &[List]);
                    d.key("B");
                    here == 0 && revives(&d) == 1
                } else if top.contains("esc, then B brings chief back") {
                    d.key("esc");
                    d.key("B");
                    TAKES.contains(&d.app.scr) && revives(&d) == 1
                } else if top.contains("leave the box, then B brings chief back") {
                    let left = esc_to(&mut d, &TAKES);
                    d.key("B");
                    left > 1 && revives(&d) == 1
                } else if top.contains("B brings chief back") {
                    d.key("B");
                    revives(&d) == 1
                } else {
                    false
                };
                if !ok {
                    wrong.push(format!("{name}: {top}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
