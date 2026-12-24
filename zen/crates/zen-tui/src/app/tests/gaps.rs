use super::*;

/// An open two-option ask of session `sid`, filed at `10:<id's sequence>`.
fn ask(d: &mut Drv, task: &str, seq: u32, sid: &str) {
    d.sql(&format!(
        "INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, status, created_at, updated_at, rev) \
         VALUES ('{task}.{seq}', '{task}', {seq}, 0, '{sid}', 'spec-{sid}', 'Which way {task}.{seq}?', 'open', \
         '2026-12-01T10:{seq:02}:00+00:00', '2026-12-01T10:{seq:02}:00+00:00', 1)"
    ));
    d.sql(&format!(
        "INSERT INTO decision_options (decision_id, letter, text) VALUES \
         ('{task}.{seq}','a','left'), ('{task}.{seq}','b','right')"
    ));
}

/// An unread note, or a read one.
fn note(d: &mut Drv, id: u32, task: &str, title: &str, read: bool) {
    let read = if read {
        "2026-12-01T11:00:00+00:00"
    } else {
        ""
    };
    d.sql(&format!(
        "INSERT INTO notes (id, task, session_id, session_name, title, body, created_at, read_at) VALUES \
         ({id}, '{task}', 'c1', 'chief', '{title}', 'body', '2026-12-01T11:{id:02}:00+00:00', '{read}')"
    ));
}

fn row(d: &Drv) -> String {
    d.app.list_rows()[d.app.cursor].label.clone()
}

#[test]
fn the_decision_list_keeps_its_cursor_across_enter_and_back() {
    if !pinned("gaps::the_decision_list_keeps_its_cursor_across_enter_and_back") {
        return;
    }
    let mut d = Drv::open("jump", "");
    for seq in 1..=4 {
        ask(&mut d, "7", seq, "s2");
    }
    d.focus_on("spec-s2");
    d.keys(&["enter", "enter", "a", "a", "esc"]);
    assert_eq!(d.app.scr, Screen::Jump);
    d.keys(&["up", "enter", "esc"]);
    assert_eq!((d.app.scr, d.app.cursor), (Screen::Jump, 1));
}

#[test]
fn the_inbox_list_keeps_its_cursor_and_wraps() {
    if !pinned("gaps::the_inbox_list_keeps_its_cursor_and_wraps") {
        return;
    }
    let mut d = Drv::open("inbox-cursor", "");
    ask(&mut d, "7", 1, "s2");
    d.focus_on("Inbox");
    d.keys(&["enter", "up", "down", "k", "j"]);
    assert_eq!(d.app.cursor, 0);
    ask(&mut d, "7", 2, "s2");
    ask(&mut d, "8", 3, "s3");
    d.keys(&["up"]);
    assert_eq!(d.app.cursor, 2);
    d.keys(&["down", "down"]);
    let kept = row(&d);
    ask(&mut d, "9", 4, "s4");
    assert_eq!(row(&d), kept);
    d.sql("UPDATE decisions SET status = 'withdrawn'");
    d.keys(&["up", "down", "k", "j"]);
    assert_eq!(d.app.cursor, 0);
}

#[test]
fn j_and_k_scroll_full_note_and_confirm_and_type_into_boxes() {
    if !pinned("gaps::j_and_k_scroll_full_note_and_confirm_and_type_into_boxes") {
        return;
    }
    let long = "word ".repeat(600);
    let mut d = Drv::new("jk", "", 40, 14, &user());
    ask(&mut d, "7", 1, "s2");
    d.sql(&format!("UPDATE decisions SET context = '{long}'"));
    note(&mut d, 1, "", "Long report", false);
    d.sql(&format!("UPDATE notes SET body = '{long}'"));
    let scrolls = |d: &mut Drv, at: Screen| {
        assert_eq!(d.app.scr, at);
        let top = d.app.scroll;
        d.key("J");
        assert!(d.app.scroll > top, "{at:?}: J");
        d.key("K");
        assert_eq!(d.app.scroll, top, "{at:?}: K");
    };
    d.focus_on("spec-s2");
    d.keys(&["enter", "enter", "v"]);
    scrolls(&mut d, Screen::Full);
    d.keys(&["esc", "f", "type:JKgG"]);
    assert_eq!(
        (d.app.scr, d.app.ta.value()),
        (Screen::Free, "JKgG".to_owned())
    );
    d.keys(&["esc", "esc", "esc", "esc"]);
    d.focus_on("Long report");
    d.key("enter");
    scrolls(&mut d, Screen::Note);
    let mut d = Drv::new("jk-confirm", "", 40, 14, &user());
    ask(&mut d, "7", 1, "s2");
    d.sql(&format!(
        "UPDATE decisions SET kind = 'manual', body = '{long}'"
    ));
    d.sql("UPDATE decision_options SET text = 'Done' WHERE letter = 'a'");
    d.focus_on("spec-s2");
    d.keys(&["enter", "enter", "a"]);
    scrolls(&mut d, Screen::Confirm);
}

#[test]
fn a_failed_reply_keeps_the_cursor_on_its_note_and_a_read_one_is_not_rewritten() {
    if !pinned("gaps::a_failed_reply_keeps_the_cursor_on_its_note_and_a_read_one_is_not_rewritten")
    {
        return;
    }
    let mut d = Drv::open("reply-cursor", "");
    // Newest first: the read note is the last row, with nothing unread below.
    note(&mut d, 1, "", "seen", true);
    note(&mut d, 2, "", "older", false);
    note(&mut d, 3, "", "newer", false);
    d.focus_on("seen");
    d.keys(&["enter", "enter"]);
    assert_eq!(d.app.scr, Screen::List);
    assert_eq!(d.db(|ib| ib.note(1)).read_at, "2026-12-01T11:00:00+00:00");
    d.fake.w().send_error = "session gone".into();
    d.focus_on("older");
    d.keys(&["enter", "f", "type:hi", "ctrl+d"]);
    d.shows("retry reply");
    assert!(row(&d).contains("older"), "{}", d.view());
}

#[test]
fn a_note_with_every_question_skipped_closes_them_even_when_the_send_fails() {
    if !pinned("gaps::a_note_with_every_question_skipped_closes_them_even_when_the_send_fails") {
        return;
    }
    for error in ["", "session refused the message"] {
        let mut d = Drv::open("all-skipped", "");
        ask(&mut d, "7", 1, "s2");
        ask(&mut d, "7", 2, "s2");
        d.fake.w().send_error = error.into();
        d.focus_on("spec-s2");
        d.keys(&["enter", "enter", "s", "s", "n", "type:need a day", "ctrl+d"]);
        for id in ["7.1", "7.2"] {
            let a = d.ask(id);
            assert_eq!(
                (a.status.as_str(), a.answer_kind.as_str()),
                ("answered", "note")
            );
            let delivery = if error.is_empty() { "sent" } else { "failed" };
            assert_eq!(a.delivery, delivery);
        }
        if error.is_empty() {
            d.shows("sent your note to spec-s2; 2 closed by note");
            let sent = d.fake.w().sends[0].1.clone();
            assert!(sent.contains("Note: need a day"), "{sent}");
        } else {
            d.shows(error);
        }
    }
}

#[test]
fn light_terminals_keep_each_type_apart() {
    if !pinned("gaps::light_terminals_keep_each_type_apart") {
        return;
    }
    let mut d = Drv::open("light", "rich");
    let colours = |d: &Drv| -> std::collections::BTreeSet<String> {
        d.cells()
            .content
            .iter()
            .map(|c| format!("{:?}", c.fg))
            .collect()
    };
    let dark = colours(&d);
    d.app.set_dark(false);
    let light = colours(&d);
    assert_ne!(dark, light);
    assert_eq!(dark.len(), light.len(), "{dark:?} {light:?}");
}

#[test]
fn a_thread_keeps_its_cursor_marks_only_its_notes_and_shows_a_waiting_chat() {
    if !pinned("gaps::a_thread_keeps_its_cursor_marks_only_its_notes_and_shows_a_waiting_chat") {
        return;
    }
    let mut d = Drv::open("thread-cursor", "");
    for id in 1..=3 {
        note(&mut d, id, "843", &format!("Phone step {id}"), false);
    }
    note(&mut d, 4, "", "loose", false);
    d.focus_on("#843");
    ask(&mut d, "9", 1, "s2");
    assert!(row(&d).contains("#843"), "{}", row(&d));
    d.keys(&["o", "tab"]);
    let at = d.app.cursor;
    note(&mut d, 5, "843", "Phone step 5", false);
    d.shows("Phone step 5");
    assert_ne!(d.app.cursor, 0, "the cursor stays on its entry: {at}");
    d.fake.w().chief_down = true;
    for s in d
        .fake
        .w()
        .sessions
        .iter_mut()
        .filter(|s| field(s, "id") == "c1")
    {
        s.insert("running".into(), json!(false));
    }
    d.send(Msg::SessionsChanged);
    d.keys(&["c", "type:status?", "ctrl+d", "G"]);
    assert_eq!(d.app.scr, Screen::Thread);
    d.shows("waiting for chief");
    d.shows("status?");
    d.key("m");
    for id in [1, 2, 3, 5] {
        assert_ne!(d.db(|ib| ib.note(id)).read_at, "", "n{id}");
    }
    assert_eq!(d.db(|ib| ib.note(4)).read_at, "");
}

#[test]
fn folds_outlive_an_empty_read_and_drop_with_their_thread() {
    if !pinned("gaps::folds_outlive_an_empty_read_and_drop_with_their_thread") {
        return;
    }
    let mut d = Drv::open("folds", "");
    d.app.threads_open.insert("843".into());
    d.send(Msg::DbChanged);
    assert!(d.app.threads_open.contains("843"));
    note(&mut d, 1, "843", "one", false);
    note(&mut d, 2, "843", "two", false);
    d.app.threads_open.insert("999".into());
    d.send(Msg::DbChanged);
    assert!(d.app.threads_open.contains("843"));
    assert!(!d.app.threads_open.contains("999"));
}

#[test]
fn finishing_an_inbox_item_opens_the_next_then_returns() {
    if !pinned("gaps::finishing_an_inbox_item_opens_the_next_then_returns") {
        return;
    }
    let mut d = Drv::open("inbox-next", "");
    ask(&mut d, "7", 1, "s2");
    ask(&mut d, "8", 2, "s3");
    note(&mut d, 1, "707", "Unread merged", false);
    d.focus_on("Inbox");
    d.keys(&["enter", "enter", "enter", "a", "enter"]);
    assert_eq!(d.ask("7.1").status, "answered");
    assert_eq!(
        (d.app.scr, d.app.sid.as_str()),
        (Screen::Session, "s3"),
        "{}",
        d.view()
    );
    d.keys(&["enter", "a", "enter"]);
    assert_eq!(d.app.scr, Screen::Note, "{}", d.view());
    d.key("enter");
    assert_eq!(d.app.scr, Screen::List);
    assert!(!d.app.inbox_open);
    note(&mut d, 2, "", "First unread", false);
    note(&mut d, 3, "", "Second unread", false);
    d.focus_on("Inbox");
    d.keys(&["enter", "down", "enter", "enter"]);
    assert_eq!(d.app.scr, Screen::List);
    assert!(d.app.inbox_open, "{}", d.view());
}

#[test]
fn finishing_a_decision_in_a_thread_or_list_opens_what_is_next() {
    if !pinned("gaps::finishing_a_decision_in_a_thread_or_list_opens_what_is_next") {
        return;
    }
    let mut d = Drv::open("thread-next", "");
    ask(&mut d, "900", 1, "s2");
    ask(&mut d, "900", 2, "s3");
    note(&mut d, 1, "900", "Then this", false);
    d.focus_on("#900");
    d.keys(&["o"]);
    d.app.cursor = 0;
    d.keys(&["enter", "a", "enter"]);
    assert_eq!(d.ask("900.1").status, "answered");
    assert_eq!(d.app.scr, Screen::Walk, "{}", d.view());
    d.keys(&["a", "enter"]);
    assert_eq!(d.app.scr, Screen::Note, "{}", d.view());
    d.key("enter");
    assert_eq!(d.app.scr, Screen::Thread, "{}", d.view());

    let mut d = Drv::open("thread-read-next", "");
    ask(&mut d, "901", 1, "s2");
    note(&mut d, 1, "901", "Old news", true);
    d.focus_on("#901");
    d.keys(&["o"]);
    d.app.cursor = 0;
    d.keys(&["enter", "a", "enter"]);
    assert_eq!(d.app.scr, Screen::Thread, "{}", d.view());

    let mut d = Drv::open("list-next", "");
    ask(&mut d, "7", 1, "s2");
    ask(&mut d, "8", 2, "s3");
    let at = |d: &Drv, sid: &str| {
        let rows = d.app.list_rows();
        rows.iter().position(|r| r.label.contains(sid)).unwrap_or(0)
    };
    let (upper, lower) = if at(&d, "spec-s2") < at(&d, "spec-s3") {
        ("s2", "s3")
    } else {
        ("s3", "s2")
    };
    d.focus_on(&format!("spec-{upper}"));
    d.keys(&["a", "a", "enter"]);
    assert_eq!(
        (d.app.scr, d.app.sid.as_str()),
        (Screen::Session, lower),
        "{}",
        d.view()
    );
    d.keys(&["enter", "a", "enter"]);
    assert_eq!(d.app.scr, Screen::List);
}

#[test]
fn a_talk_returns_to_review_all_and_a_popup_that_fails_settles_nothing() {
    if !pinned("gaps::a_talk_returns_to_review_all_and_a_popup_that_fails_settles_nothing") {
        return;
    }
    let mut d = Drv::open("talk-all", "");
    for seq in 1..=3 {
        ask(&mut d, "7", seq, "s2");
    }
    d.focus_on("spec-s2");
    d.keys(&["enter", "r", "down", "t", "enter"]);
    assert_eq!(d.app.scr, Screen::TalkPick, "{}", d.view());
    d.key("esc");
    assert_eq!((d.app.scr, d.app.cursor), (Screen::All, 1), "{}", d.view());
    d.fake.w().no_popup = true;
    let sent = d.fake.w().sends.len();
    d.keys(&["down", "t", "enter"]);
    assert_eq!((d.app.scr, d.app.cursor), (Screen::All, 2), "{}", d.view());
    d.shows("no terminal client attached");
    d.shows("open spec-s2 in agent-manager");
    assert_eq!(d.fake.w().sends.len(), sent);
}

#[test]
fn a_busy_screen_offers_no_keys() {
    if !pinned("gaps::a_busy_screen_offers_no_keys") {
        return;
    }
    for (w, h) in [(60, 12), (28, 8)] {
        let mut d = Drv::new("busy", "", w, h, &user());
        ask(&mut d, "7", 1, "s2");
        d.focus_on("spec-s2");
        d.keys(&["enter", "enter", "a"]);
        d.app.update(Msg::Term(Event::Key(KeyCode::Enter.into())));
        assert!(!d.app.busy.is_empty(), "{}", d.view());
        for hidden in ["Change one", "Cancel", "›", "enter", "esc", "q quit", "↑↓"] {
            d.hides(hidden);
        }
        d.fits("busy");
    }
}

#[test]
fn view_full_returns_to_the_same_scroll() {
    if !pinned("gaps::view_full_returns_to_the_same_scroll") {
        return;
    }
    let mut d = Drv::new("keep-scroll", "", 40, 15, &user());
    ask(&mut d, "7", 1, "s2");
    d.sql(&format!(
        "UPDATE decision_options SET text = '{}'",
        "word ".repeat(150)
    ));
    d.focus_on("spec-s2");
    d.keys(&["enter", "enter", "pgdown"]);
    let before = d.app.scroll;
    assert!(before > 0, "{}", d.view());
    d.keys(&["v", "down", "esc"]);
    assert_eq!(d.app.scroll, before);
}

#[test]
fn a_draft_write_that_fails_cancels_the_quit() {
    if !pinned("gaps::a_draft_write_that_fails_cancels_the_quit") {
        return;
    }
    let mut d = Drv::open("draft-fail", "");
    ask(&mut d, "7", 1, "s2");
    d.focus_on("spec-s2");
    d.keys(&["enter", "enter"]);
    d.app.saving = true;
    d.keys(&["esc", "q", "q"]);
    d.app.saving = false;
    d.send(Msg::DraftsSaved(Err("disk full".into())));
    assert!(!d.app.quit, "{}", d.view());
}

#[test]
fn a_chief_refusal_keeps_the_box_and_fails_the_chat() {
    if !pinned("gaps::a_chief_refusal_keeps_the_box_and_fails_the_chat") {
        return;
    }
    let mut d = Drv::open("two-chiefs", "");
    let why = "2 live sessions named 'chief': a, b";
    d.fake.w().chief_refuses = why.into();
    d.keys(&["c", "type:ping", "ctrl+d"]);
    assert_eq!(
        (d.app.scr, d.app.chief_box.now.value()),
        (Screen::Chief, "ping".to_owned())
    );
    d.shows(why);
    let chat = d.db(|ib| ib.chats(""))[0].clone();
    assert_eq!((chat.status.as_str(), chat.error.as_str()), ("failed", why));
    d.keys(&["esc"]);
    d.hides("Waiting ·");
}

#[test]
fn r_retries_a_waiting_row_when_nothing_has_failed() {
    if !pinned("gaps::r_retries_a_waiting_row_when_nothing_has_failed") {
        return;
    }
    let mut d = Drv::open("r-waiting", "");
    ask(&mut d, "7", 1, "s2");
    d.sql(
        "UPDATE decisions SET status = 'answered', answer_kind = 'pick', answer_option = 'a', \
         delivery = 'waiting', answered_at = updated_at",
    );
    d.focus_on("Inbox");
    d.key("r");
    assert_eq!(d.ask("7.1").delivery, "sent", "{}", d.view());
    assert_eq!(d.fake.w().sends.len(), 1);
}

#[test]
fn a_long_chat_goes_whole_and_the_task_header_counts_against_the_limit() {
    if !pinned("gaps::a_long_chat_goes_whole_and_the_task_header_counts_against_the_limit") {
        return;
    }
    let mut d = Drv::open("long-chat", "rich");
    d.fake.w().limit = 30_000;
    let long = "x".repeat(20_000);
    d.keys(&["c"]);
    d.app.chief_box.now.set(&long);
    d.key("ctrl+d");
    assert_eq!(d.fake.w().chiefs, [long]);
    let budget = d.db(|ib| ib.chat_budget("843"));
    let bare = d.db(|ib| ib.chat_budget(""));
    assert_eq!(
        bare - budget,
        "[#843 Phone cockpit setup] ".len(),
        "{bare} {budget}"
    );
}

#[test]
fn a_dropped_chief_message_without_state_db_is_logged_unverified() {
    if !pinned("gaps::a_dropped_chief_message_without_state_db_is_logged_unverified") {
        return;
    }
    let mut d = Drv::open("dropped", "");
    d.fake.w().chief_status = "dropped".into();
    d.keys(&["c", "type:ping", "ctrl+d"]);
    d.pass(15);
    let entries = d.db(|ib| ib.strings("SELECT kind || ' ' || body FROM delivery_log", []));
    assert_eq!(entries, ["unverified ping"]);
}

#[test]
fn a_popup_that_fails_to_open_settles_nothing() {
    if !pinned("gaps::a_popup_that_fails_to_open_settles_nothing") {
        return;
    }
    let mut d = Drv::open("popup-fails", "");
    ask(&mut d, "7", 1, "s2");
    d.fake.w().popup_fails = true;
    d.focus_on("spec-s2");
    d.keys(&["enter", "t", "enter"]);
    assert_eq!(d.fake.w().popups, 1);
    assert_ne!(d.app.scr, Screen::TalkPick, "{}", d.view());
    d.shows("talk popup failed: popup exited 1");
}

#[test]
fn the_quota_is_collected_at_most_every_thirty_seconds() {
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn collect() {
        RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    if !pinned("gaps::the_quota_is_collected_at_most_every_thirty_seconds") {
        return;
    }
    let runs = || RUNS.load(std::sync::atomic::Ordering::Relaxed);
    let mut d = Drv::open("collect", "");
    d.app.collect = Some(collect);
    d.pass(30);
    let first = runs();
    assert!(first > 0);
    d.pass(29);
    assert_eq!(runs(), first);
    d.pass(30);
    assert_eq!(runs(), first + 1);
}

#[test]
fn a_panel_drawn_without_colour_has_none() {
    if !pinned("gaps::a_panel_drawn_without_colour_has_none") {
        return;
    }
    let d = Drv::open("no-colour", "rich");
    let Ok(mut t) = Terminal::new(TestBackend::new(92, 29));
    let Ok(()) = crate::watch::draw(&mut t, &d.app.view(), false);
    let plain = t
        .backend()
        .buffer()
        .content
        .iter()
        .all(|c| (c.fg, c.bg) == (Color::Reset, Color::Reset) && c.modifier.is_empty());
    assert!(plain);
}

#[test]
fn replies_from_two_panels_at_once_are_all_kept_or_refused() {
    if !pinned("gaps::replies_from_two_panels_at_once_are_all_kept_or_refused") {
        return;
    }
    for _ in 0..5 {
        let mut d = Drv::open("two-replies", "");
        note(&mut d, 1, "", "race", false);
        let ctx = &d.ctx;
        let sent: usize = std::thread::scope(|s| {
            let runs: Vec<_> = (0..2)
                .map(|_| s.spawn(|| ctx.inbox().and_then(|ib| ib.reply(1, "mine")).is_ok()))
                .collect();
            runs.into_iter()
                .filter_map(|r| r.join().ok())
                .filter(|ok| *ok)
                .count()
        });
        assert!(sent > 0);
        assert_eq!(d.fake.w().sends.len(), sent);
        assert_eq!(d.db(|ib| ib.note(1)).replies.len(), sent);
    }
}

/// A dropped message the recipient's transcript holds counts as delivered,
/// one it lacks as lost. Runs in a child with its own state.db.
#[test]
fn a_dropped_chief_message_is_checked_against_the_transcript() {
    let name = "app::tests::gaps::a_dropped_chief_message_is_checked_against_the_transcript";
    let Ok(dir) = std::env::var("ZEN_DROP_DIR") else {
        for seen in [true, false] {
            let dir = std::env::temp_dir().join(format!("zen-drop-{}-{seen}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let projects = dir.join("projects/-w");
            assert!(std::fs::create_dir_all(&projects).is_ok());
            let text = if seen { "ping" } else { "something else" };
            let line = format!(
                r#"{{"type":"user","message":{{"content":"[agent-manager] Message from zen-inbox: {text}"}}}}"#
            );
            assert!(std::fs::write(projects.join("convc.jsonl"), line).is_ok());
            let made = zen_flowdb::rusqlite::Connection::open(dir.join("state.db")).and_then(|c| {
                c.execute_batch(
                    "CREATE TABLE session_inbox (id INTEGER, session_id, sender_id, sender_name, body, sent_at, delivered_at, dropped_at);
                     CREATE TABLE sessions (id, name, tool, cwd, status, archived, agent_session_id, retired_agent_session_id, released_agent_session_id);
                     INSERT INTO session_inbox VALUES (42, 'c1', '', 'zen-inbox', 'ping', 1794311400, 0, 1);
                     INSERT INTO sessions VALUES ('c1', 'chief', 'claude', '/w', 'idle', 0, 'convc', '', '');",
                )
            });
            assert!(made.is_ok(), "{made:?}");
            let out = std::env::current_exe().and_then(|exe| {
                Command::new(exe)
                    .args([name, "--exact", "--nocapture"])
                    .env("ZEN_DROP_DIR", &dir)
                    .env("ZEN_DROP_SEEN", seen.to_string())
                    .env("ZEN_AM_STATE_DB", dir.join("state.db"))
                    .env("ZEN_CLAUDE_PROJECTS", dir.join("projects"))
                    .env("ZEN_INBOX_NOW", NOW)
                    .env("TZ", "UTC")
                    .output()
            });
            let ok = out.as_ref().is_ok_and(|o| {
                o.status.success() && String::from_utf8_lossy(&o.stdout).contains("1 passed")
            });
            assert!(ok, "{out:?}");
            let _ = std::fs::remove_dir_all(&dir);
        }
        return;
    };
    assert!(!dir.is_empty());
    let mut d = Drv::open("drop-check", "");
    d.fake.w().chief_status = "dropped".into();
    d.keys(&["c", "type:ping", "ctrl+d"]);
    d.pass(15);
    let status = d.db(|ib| ib.chats(""))[0].status.clone();
    if std::env::var("ZEN_DROP_SEEN").is_ok_and(|v| v == "true") {
        assert_eq!(status, "delivered");
    } else {
        assert!(status.contains("lost"), "{status}");
    }
}

/// Withdrawn after the panel listed it, then `r`: nothing is sent and the row
/// closes. Runs in a child with its own state.db.
#[test]
fn a_withdrawn_message_is_not_resent_from_the_panel() {
    let name = "app::tests::gaps::a_withdrawn_message_is_not_resent_from_the_panel";
    let Ok(state) = std::env::var("ZEN_WITHDRAWN_DB").map(PathBuf::from) else {
        let dir = std::env::temp_dir().join(format!("zen-withdrawn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        // Sent ten minutes before NOW, still queued.
        let made = zen_flowdb::rusqlite::Connection::open(dir.join("state.db")).and_then(|c| {
            c.execute_batch(
                "CREATE TABLE session_inbox (id INTEGER, session_id, sender_id, sender_name, body, fingerprint DEFAULT '', sent_at, delivered_at DEFAULT 0, dropped_at DEFAULT 0, cancelled_at DEFAULT 0, replaced_by DEFAULT 0, auto DEFAULT 0);
                 CREATE TABLE sessions (id, name, tool, cwd, status, archived, agent_session_id, retired_agent_session_id, released_agent_session_id);
                 INSERT INTO session_inbox (id, session_id, sender_id, sender_name, body, sent_at) VALUES
                   (6479, 's1', 'o1', 'orchestrator', 'Start the second part now.', 1796125800),
                   (6491, 's1', 'o1', 'orchestrator', 'Skip the old branch.', 1796125860);
                 INSERT INTO sessions VALUES ('s1', 'spec-s1', 'claude', '/w', 'working', 0, 'a1', '', '');",
            )
        });
        assert!(made.is_ok(), "{made:?}");
        let out = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .args([name, "--exact", "--nocapture"])
                .env("ZEN_AM_STATE_DB", dir.join("state.db"))
                .env("ZEN_WITHDRAWN_DB", dir.join("state.db"))
                .env("ZEN_INBOX_NOW", NOW)
                .env("TZ", "UTC")
                .output()
        });
        let ok = out.as_ref().is_ok_and(|o| {
            o.status.success() && String::from_utf8_lossy(&o.stdout).contains("1 passed")
        });
        assert!(ok, "{out:?}");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    let mut d = Drv::open("withdrawn", "");
    d.pass(61);
    d.focus_on("Delivery · 2 open");
    d.key("enter");
    d.shows("held · orchestrator → spec-s1");
    let made = zen_flowdb::rusqlite::Connection::open(&state).and_then(|c| {
        c.execute_batch(
            "UPDATE session_inbox SET cancelled_at = 1796126400, delivered_at = 1796126400",
        )
    });
    assert!(made.is_ok(), "{made:?}");
    d.key("r");
    d.shows("withdrawn by orchestrator at 12:00");
    d.shows("1 open");
    d.key("R");
    d.shows("withdrawn by orchestrator at 12:00");
    d.shows("Nothing open");
    d.key("a");
    d.shows("withdrawn by orchestrator at 12:00 · orchestrator → spec-s1");
    d.key("enter");
    d.shows("closed withdrawn by orchestrator at 12:00");
    d.shows("sent 11:");
    d.shows("message 64");
    d.hides("am_inbox");
    d.hides("(s1)");
    d.keys(&["esc", "a", "esc"]);
    d.shows("Delivery · 0 open · 2 closed today");
    d.focus_on("Delivery");
    d.keys(&["enter", "a"]);
    d.shows("withdrawn by orchestrator at 12:00");
    assert!(d.fake.w().sends.is_empty() && d.fake.w().chiefs.is_empty());
}

/// The open entry closes under the reader: it says why, offers no dead key,
/// and leaves a cursor behind, also on a narrow pane.
#[test]
fn an_entry_closed_while_read_stays_readable() {
    let name = "app::tests::gaps::an_entry_closed_while_read_stays_readable";
    let Ok(state) = std::env::var("ZEN_CLOSING_DB").map(PathBuf::from) else {
        let dir = std::env::temp_dir().join(format!("zen-closing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let made = zen_flowdb::rusqlite::Connection::open(dir.join("state.db")).and_then(|c| {
            c.execute_batch(
                "CREATE TABLE session_inbox (id INTEGER, session_id, sender_id, sender_name, body, fingerprint DEFAULT '', sent_at, delivered_at DEFAULT 0, dropped_at DEFAULT 0, cancelled_at DEFAULT 0, replaced_by DEFAULT 0, auto DEFAULT 0);
                 CREATE TABLE sessions (id, name, tool, cwd, status, archived, agent_session_id, retired_agent_session_id, released_agent_session_id);
                 INSERT INTO session_inbox (id, session_id, sender_id, sender_name, body, sent_at) VALUES
                   (1, 's1', 'o1', 'orchestrator', 'Start the second part now.', 1796125800),
                   (2, 's1', 'o1', 'orchestrator', 'Skip the old branch.', 1796125860);
                 INSERT INTO sessions VALUES ('s1', 'spec-s1', 'claude', '/w', 'working', 0, 'a1', '', '');",
            )
        });
        assert!(made.is_ok(), "{made:?}");
        let out = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .args([name, "--exact", "--nocapture"])
                .env("ZEN_AM_STATE_DB", dir.join("state.db"))
                .env("ZEN_CLOSING_DB", dir.join("state.db"))
                .env("ZEN_INBOX_NOW", NOW)
                .env("TZ", "UTC")
                .output()
        });
        let ok = out.as_ref().is_ok_and(|o| {
            o.status.success() && String::from_utf8_lossy(&o.stdout).contains("1 passed")
        });
        assert!(ok, "{out:?}");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    let mut d = Drv::open("closing", "");
    d.pass(61);
    d.focus_on("Delivery · 2 open");
    // The bottom row: its place is gone once it closes.
    d.keys(&["enter", "down", "enter"]);
    d.shows("Start the second part now.");
    d.shows("x dismiss");
    let made = zen_flowdb::rusqlite::Connection::open(&state).and_then(|c| {
        c.execute_batch(
            "UPDATE session_inbox SET cancelled_at = 1796126400, delivered_at = 1796126400, replaced_by = 9 WHERE id = 1",
        )
    });
    assert!(made.is_ok(), "{made:?}");
    d.pass(61);
    // What the live watcher sends after the scan's write.
    d.send(Msg::DbChanged);
    d.shows("closed replaced by a newer message from orchestrator at 12:00");
    d.shows("Start the second part now.");
    d.hides("x dismiss");
    d.hides("r resend");
    d.hides("kind");
    d.key("?");
    d.shows("This entry is closed");
    d.keys(&["?", "esc"]);
    d.shows("› held · orchestrator → spec-s1");
    d.resize(44, 24);
    d.keys(&["a", "down"]);
    d.shows("› replaced by a newer message from orchestrator at 12:00 · orchestrator → spec-s1");
    d.hides("x dismiss");
    d.fits("closed rows");
}
