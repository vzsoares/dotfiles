use super::*;

/// One open ask per entry, `(id, options, rec)`, all of session s1's task 7.
fn asks(name: &str, list: &[(&str, &[&str], &str)]) -> Drv {
    asks_in(Drv::open(name, ""), list)
}

fn asks_in(mut d: Drv, list: &[(&str, &[&str], &str)]) -> Drv {
    for (seq, (id, options, rec)) in list.iter().enumerate() {
        d.sql(&format!(
            "INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, body, context, rec, \
             kind, created_at, updated_at, rev) VALUES ('{id}','7',{seq},0,'s1','spec-s1','Question {id}?','','',\
             '{rec}','','2026-12-01T10:00:00+00:00','2026-12-01T10:00:00+00:00',1)"
        ));
        for letter in *options {
            d.sql(&format!(
                "INSERT INTO decision_options (decision_id, letter, text) VALUES ('{id}','{letter}','option {letter}')"
            ));
        }
    }
    d
}

#[test]
fn a_thread_opened_again_loads() {
    if !pinned("faults::a_thread_opened_again_loads") {
        return;
    }
    let mut d = Drv::open("reopen", "rich");
    d.focus_on("#843 ");
    d.keys(&["o"]);
    d.shows("Phone step 2");
    d.keys(&["esc", "o"]);
    d.hides("loading…");
    d.shows("Phone step 2");
}

#[test]
fn enter_records_the_recommended_option_wherever_it_is() {
    if !pinned("faults::enter_records_the_recommended_option_wherever_it_is") {
        return;
    }
    let abc: &[&str] = &["a", "b", "c"];
    for (rec, want) in [("a", "a"), ("b", "b"), ("c", "c"), ("", "a")] {
        let mut d = asks(
            &format!("rec-{rec}"),
            &[("7.1", abc, rec), ("7.2", abc, rec)],
        );
        d.focus_on("spec-s1");
        d.keys(&["enter", "enter"]);
        assert_eq!(
            d.app.p.as_ref().map(|p| &*p.cur),
            Some("7.1"),
            "{}",
            d.view()
        );
        // The second Enter is on the next question's own cursor.
        d.keys(&["enter", "enter"]);
        let got = d.db(|ib| ib.drafts());
        for id in ["7.1", "7.2"] {
            let picked = got.get(id).map(|x| &*x.option);
            assert_eq!(picked, Some(want), "rec {rec:?}, {id}\n{}", d.view());
        }
    }
}

#[test]
fn without_a_recommendation_the_first_option_is_selected_not_recommended() {
    if !pinned("faults::without_a_recommendation_the_first_option_is_selected_not_recommended") {
        return;
    }
    let abc: &[&str] = &["a", "b", "c"];
    let mut d = asks("no-rec", &[("7.1", abc, ""), ("7.2", abc, "")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter"]);
    d.shows("› a");
    d.hides("← rec");
    assert!(d.db(|ib| ib.drafts()).is_empty(), "{}", d.view());
    d.keys(&["enter", "down", "enter"]);
    d.shows("Review: Send records");
    let got = d.db(|ib| ib.drafts());
    let picked = |id| got.get(id).map(|x| &*x.option);
    assert_eq!((picked("7.1"), picked("7.2")), (Some("a"), Some("b")));
    // Enter staged them; only the review sends.
    assert_eq!(d.ask("7.1").status, "open");
    // A drafted question is marked on its draft again.
    d.key("left");
    d.shows("› b");
}

#[test]
fn an_ask_amended_on_screen_waits_for_a_key_before_enter_picks() {
    if !pinned("faults::an_ask_amended_on_screen_waits_for_a_key_before_enter_picks") {
        return;
    }
    let abc: &[&str] = &["a", "b", "c"];
    let mut d = asks("amended-open", &[("7.1", abc, ""), ("7.2", abc, "")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter"]);
    d.sql("UPDATE decision_options SET text = 'something else' WHERE decision_id = '7.1' AND letter = 'a'");
    d.sql("UPDATE decisions SET rev = 2 WHERE id = '7.1'");
    d.shows("changed while open: ↑↓ or a letter picks");
    d.hides("› ");
    d.key("enter");
    d.shows("Question 7.1?");
    assert!(d.db(|ib| ib.drafts()).is_empty(), "{}", d.view());
    d.key("down");
    d.shows("› a");
    d.hides("changed while open");
    d.key("enter");
    d.shows("Question 7.2?");
    assert_eq!(d.db(|ib| ib.drafts()).get("7.1").map(|x| x.rev), Some(2));
}

#[test]
fn enter_on_a_preselected_approve_or_done_still_takes_a_typed_y() {
    if !pinned("faults::enter_on_a_preselected_approve_or_done_still_takes_a_typed_y") {
        return;
    }
    let mut d = asks(
        "no-rec-confirm",
        &[("7.1", &["a", "b"], ""), ("7.2", &["a", "b"], "")],
    );
    d.sql("UPDATE decision_options SET text = 'Done' WHERE decision_id = '7.1' AND letter = 'a'");
    d.sql("UPDATE decisions SET kind = 'manual' WHERE id = '7.1'");
    d.sql(
        "UPDATE decision_options SET text = 'Approve' WHERE decision_id = '7.2' AND letter = 'a'",
    );
    d.sql(
        "INSERT INTO prod_actions (decision_id, action, repo, branch, sha, cmd) VALUES \
         ('7.2','push','dotfiles','master','0123456789abcdef0123456789abcdef01234567','')",
    );
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter"]);
    for (id, ask) in [("7.1", "Did you run it? type y"), ("7.2", "Approve? y/N")] {
        d.shows(&format!("Question {id}?"));
        d.shows("› a");
        d.key("enter");
        d.shows(ask);
        // Enter is not the y.
        d.key("enter");
        assert!(d.app.picks.is_empty(), "{}", d.view());
        d.shows(&format!("Question {id}?"));
        d.key("right");
    }
}

#[test]
fn enter_on_a_free_text_ask_answers_nothing() {
    if !pinned("faults::enter_on_a_free_text_ask_answers_nothing") {
        return;
    }
    let mut d = asks("free-only", &[("7.1", &[], "")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter"]);
    d.shows("› Free text");
    d.keys(&["enter", "enter", "enter"]);
    assert!(d.db(|ib| ib.drafts()).is_empty(), "{}", d.view());
    assert_eq!(d.ask("7.1").status, "open");
}

#[test]
fn a_draft_still_wins_over_the_recommendation() {
    if !pinned("faults::a_draft_still_wins_over_the_recommendation") {
        return;
    }
    let abc: &[&str] = &["a", "b", "c"];
    let mut d = asks("rec-draft", &[("7.1", abc, "b"), ("7.2", abc, "b")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "c", "left"]);
    d.shows("› c");
}

#[test]
fn the_review_warns_before_an_answer_is_held() {
    if !pinned("faults::the_review_warns_before_an_answer_is_held") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let mut d = asks("held", &[("7.1", ab, "a"), ("7.2", ab, "a")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "enter", "s"]);
    d.shows("Send holds 7.1 until 7.2 is answered; with a typed note it sends now and closes 7.2.");
    // Nothing to warn about once every question is answered.
    d.keys(&["left", "a"]);
    d.shows("Review: Send records. 2 picked, not sent yet");
    d.hides("Send holds");
}

#[test]
fn esc_closes_the_help_and_nothing_else() {
    if !pinned("faults::esc_closes_the_help_and_nothing_else") {
        return;
    }
    for seed in ["rich", ""] {
        let mut d = Drv::open(&format!("help-{seed}"), seed);
        d.keys(&["?", "esc"]);
        assert!(
            !d.app.quit && !d.app.quitting,
            "esc quit with the help open"
        );
        d.hides("Failed deliveries, one thread");
        d.keys(&["esc"]);
        assert!(d.app.quit);
    }
    // Away from the list it closes the help before it goes back.
    let mut d = Drv::open("help-walk", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "?", "esc"]);
    assert_eq!(d.app.scr, Screen::Walk);
    d.keys(&["esc"]);
    assert_eq!(d.app.scr, Screen::Jump);
}

#[test]
fn leaving_a_reply_returns_to_where_f_was_pressed() {
    if !pinned("faults::leaving_a_reply_returns_to_where_f_was_pressed") {
        return;
    }
    let mut d = Drv::open("reply-back", "rich");
    // Esc, and ctrl+d on an empty box.
    for leave in ["esc", "ctrl+d"] {
        d.focus_on("Swept");
        let at = d.app.cursor;
        d.keys(&["f", leave]);
        assert_eq!((d.app.scr, d.app.cursor), (Screen::List, at), "{leave}");
        d.keys(&["enter", "f", leave]);
        assert_eq!(d.app.scr, Screen::Note, "{leave}");
        d.keys(&["esc"]);
    }
    d.focus_on("#843 ");
    d.keys(&["o", "f", "esc"]);
    assert_eq!(d.app.scr, Screen::Thread);
}

/// spec-s1 asks 7.1 and 9.1 on two tasks; spec-s2 asks 8.1.
fn two_sessions(name: &str) -> Drv {
    let ab: &[&str] = &["a", "b"];
    let mut d = asks(
        name,
        &[("7.1", ab, "a"), ("9.1", ab, "a"), ("8.1", ab, "a")],
    );
    d.sql("UPDATE decisions SET task = '9' WHERE id = '9.1'");
    d.sql("UPDATE decisions SET task = '8', session_id = 's2', session_name = 'spec-s2' WHERE id = '8.1'");
    d
}

#[test]
fn a_send_says_sent_wherever_it_lands() {
    if !pinned("faults::a_send_says_sent_wherever_it_lands") {
        return;
    }
    // A skipped question of the same session stays open: stay in it.
    let mut d = two_sessions("send-open");
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "a", "s", "enter"]);
    assert_eq!(
        (d.app.scr, &*d.app.sid),
        (Screen::Session, "s1"),
        "{}",
        d.view()
    );
    d.shows("sent 7.1 to spec-s1");

    // Nothing of it is left: the next session opens, and still says sent.
    let mut d = two_sessions("send-next");
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "a", "a", "enter"]);
    assert_eq!(
        (d.app.scr, &*d.app.sid),
        (Screen::Session, "s2"),
        "{}",
        d.view()
    );
    d.shows("sent 7.1, 9.1 to spec-s1");
}

#[test]
fn a_send_that_opens_a_note_still_says_sent() {
    if !pinned("faults::a_send_that_opens_a_note_still_says_sent") {
        return;
    }
    let mut d = asks("send-note", &[("7.1", &["a", "b"], "a")]);
    d.sql(
        "INSERT INTO notes (id, task, session_id, session_name, title, body, created_at, read_at) VALUES \
         (1,'','c1','chief','Report ready','All green.','2026-12-01T09:00:00+00:00','')",
    );
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "a", "enter"]);
    assert_eq!(d.app.scr, Screen::Note, "{}", d.view());
    d.shows("sent 7.1 to spec-s1");
}

/// No note or chat id, session target or environment variable name.
fn no_internal_names(d: &Drv) {
    let text = d.text();
    let internal = text.split_whitespace().find(|w| {
        let id = w
            .strip_prefix(['n', 'c'])
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        id || w.starts_with("am_") || w.contains("AGENT_MANAGER") || w.contains("CLAUDECODE")
    });
    assert_eq!(internal, None, "\n{}", d.view());
}

#[test]
fn note_screens_and_lines_show_no_ids() {
    if !pinned("faults::note_screens_and_lines_show_no_ids") {
        return;
    }
    let mut d = Drv::open("ids", "rich");
    d.focus_on("Swept");
    d.keys(&["enter"]);
    no_internal_names(&d);
    d.keys(&["f"]);
    d.shows("reply to chief");
    no_internal_names(&d);
    d.keys(&["esc", "T"]);
    no_internal_names(&d);
    d.keys(&["ctrl+d"]);
    no_internal_names(&d);
    d.keys(&["esc"]);
    d.focus_on("#843 ");
    d.keys(&["o"]);
    no_internal_names(&d);
    d.keys(&["esc"]);
    // A reply that fails, its row and its retry.
    d.fake.w().send_error = "refused".into();
    d.focus_on("Swept");
    d.keys(&["f", "type:hi", "ctrl+d"]);
    no_internal_names(&d);
    d.keys(&["esc", "r"]);
    no_internal_names(&d);
}

#[test]
fn a_locked_panel_names_no_variable() {
    if !pinned("faults::a_locked_panel_names_no_variable") {
        return;
    }
    let access = Access {
        reason: "AGENT_MANAGER_SESSION_ID is set; AGENT_MANAGER_AGENT_PID is set".into(),
        ..Access::default()
    };
    let mut d = Drv::new("locked-names", "rich", 92, 29, &access);
    d.focus_on("#680 ");
    d.keys(&["enter", "enter"]);
    d.shows("only from the cockpit terminal (this panel runs inside an agent session)");
    no_internal_names(&d);
}

#[test]
fn a_stopped_agent_is_named_by_its_name() {
    let got =
        crate::app::talk::popup_failed("spec-s1", "s1", "agent session am_s1 is not running", true);
    assert_eq!(
        got,
        "talk popup failed: spec-s1 is not running; c to message chief"
    );
    let got = crate::app::talk::popup_failed("spec-s1", "s1", "can't find session: am_s1", true);
    assert_eq!(
        got,
        "talk popup failed: can't find session: spec-s1; open spec-s1 in agent-manager, or c to message chief"
    );
}

#[test]
fn a_pick_made_before_an_amend_does_not_hold_the_cursor() {
    if !pinned("faults::a_pick_made_before_an_amend_does_not_hold_the_cursor") {
        return;
    }
    let abc: &[&str] = &["a", "b", "c"];
    let mut d = asks("rec-amended", &[("7.1", abc, "b"), ("7.2", abc, "b")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "c", "esc", "esc"]);
    d.sql("UPDATE decisions SET rev = 2 WHERE id = '7.1'");
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter"]);
    d.shows("› b ← rec");
}

#[test]
fn the_help_is_on_screen_on_a_long_thread_and_session() {
    if !pinned("faults::the_help_is_on_screen_on_a_long_thread_and_session") {
        return;
    }
    let mut d = Drv::new("help-reach", "rich", 92, 29, &user());
    d.focus_on("#843 ");
    d.keys(&["o"]);
    d.resize(44, 24);
    d.keys(&["g"]);
    d.hides("oldest first");
    d.keys(&["?"]);
    d.shows("jump to the top and end");
    d.keys(&["esc"]);
    assert_eq!((d.app.scr, d.app.scroll), (Screen::Thread, 0));
    d.keys(&["esc"]);
    d.resize(92, 29);
    d.focus_on("#570 ");
    d.keys(&["enter"]);
    d.resize(44, 24);
    d.keys(&["?"]);
    d.shows("copies that code block.");
    d.keys(&["?"]);
    assert_eq!(d.app.scroll, 0);
}

#[test]
fn counts_say_what_is_sent_and_drafted() {
    if !pinned("faults::counts_say_what_is_sent_and_drafted") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let mut d = asks(
        "counts",
        &[("7.1", ab, "a"), ("7.2", ab, "a"), ("7.3", ab, "a")],
    );
    d.focus_on("spec-s1");
    // One answered, two skipped: one draft of three.
    d.keys(&["enter", "enter", "a", "s", "s", "l"]);
    d.shows("1/3 drafted");
    d.keys(&["esc", "n"]);
    d.shows("note for 1 answer; closes skipped 7.2, 7.3 (optional)");
    d.keys(&["esc", "esc"]);
    // Sent without a note, 7.1 is held; the next note carries it along.
    d.sql("DELETE FROM decision_drafts");
    d.sql(
        "UPDATE decisions SET status = 'answered', answer_kind = 'pick', answer_option = 'a', \
         delivery = 'held' WHERE id = '7.1'",
    );
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "a", "a", "n"]);
    d.shows("note for all 2 answers (optional); it also sends 1 held");
}

#[test]
fn a_locked_done_says_why() {
    if !pinned("faults::a_locked_done_says_why") {
        return;
    }
    let access = Access {
        reason: "CLAUDECODE is set".into(),
        ..Access::default()
    };
    let mut d = Drv::new("locked-done", "rich", 92, 29, &access);
    d.focus_on("#929 ");
    d.keys(&["enter", "enter", "enter"]);
    d.shows("» Done is locked here: this panel runs inside an agent session");
    assert_eq!(d.app.scr, Screen::Walk);
    assert!(d.app.drafts.is_empty());
}

#[test]
fn leaving_says_a_confirmed_approval_is_picked_not_sent() {
    if !pinned("faults::leaving_says_a_confirmed_approval_is_picked_not_sent") {
        return;
    }
    let lost = "680.1 Approve is picked, not sent: kept only while this panel runs";
    let mut d = Drv::open("approve-left", "rich");
    d.resize(44, 24);
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a", "y", "b"]);
    d.keys(&["esc"]);
    d.shows(lost);
    d.shows("drafts kept");
    d.resize(92, 29);
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a", "y", "esc"]);
    d.shows(lost);
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "left", "?"]);
    d.shows("a confirmed Approve or Done only while this panel runs");
}

#[test]
fn an_entry_with_nothing_to_resend_has_no_resend_help() {
    if !pinned("faults::an_entry_with_nothing_to_resend_has_no_resend_help") {
        return;
    }
    let mut d = Drv::open("help-refused", "rich");
    d.focus_on("Delivery");
    d.key("enter");
    while d.app.cursor_entry().is_some_and(|e| !e.body.is_empty()) {
        d.key("down");
    }
    d.key("?");
    d.shows("x dismisses it");
    d.hides("resends");
    d.keys(&["?", "enter", "?"]);
    d.shows("x dismisses");
    d.hides("resends");
}

#[test]
fn asked_help_comes_into_view_on_any_screen() {
    if !pinned("faults::asked_help_comes_into_view_on_any_screen") {
        return;
    }
    let seen = |d: &mut Drv, end: &str| {
        d.hides(end);
        d.key("?");
        d.shows(end);
        d.key("?");
        d.hides(end);
    };
    let mut d = Drv::open("help-scroll", "rich");
    d.resize(92, 16);
    seen(&mut d, super::super::layout::help_tail(Screen::List));
    d.resize(92, 29);
    d.focus_on("#570 ");
    d.keys(&["enter", "r"]);
    assert_eq!(d.app.scr, Screen::All, "{}", d.view());
    d.resize(92, 12);
    seen(&mut d, super::super::layout::help_tail(Screen::All));
    let mut d = Drv::open("help-review", "rich");
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "b", "b"]);
    d.shows("Review: Send");
    d.resize(44, 10);
    seen(&mut d, super::super::layout::help_tail(Screen::Review));
}

#[test]
fn a_on_a_thread_of_notes_says_why_nothing_opens() {
    if !pinned("faults::a_on_a_thread_of_notes_says_why_nothing_opens") {
        return;
    }
    let mut d = Drv::open("notes-only", "");
    d.sql(
        "INSERT INTO notes (id, task, session_id, session_name, title, body, created_at, read_at) VALUES \
         (1,'42','c1','chief','Setup finished','All good.','2026-12-01T11:00:00+00:00',''), \
         (2,'42','c1','chief','Second step','Done too.','2026-12-01T11:10:00+00:00','')",
    );
    d.focus_on("#42 ");
    d.key("a");
    d.shows("#42 has no open ask to answer");
}

const NEW: &str = "new question: arrow or a letter picks";

fn add_ask(d: &mut Drv, id: &str, seq: u8) {
    d.sql(&format!(
        "INSERT INTO decisions (id, task, seq, session_id, session_name, question, created_at, updated_at) \
         VALUES ('{id}', '7', {seq}, 's1', 'spec-s1', 'Delete the backups?', \
         '2026-12-01T11:59:00+00:00', '')"
    ));
    d.sql(&format!(
        "INSERT INTO decision_options (decision_id, letter, text) \
         VALUES ('{id}', 'a', 'Delete them'), ('{id}', 'b', 'Keep them')"
    ));
}

/// Nothing on screen is selected, and Enter neither picks nor sends.
fn enter_does_nothing(d: &mut Drv) {
    let (before, scr) = (d.db(|ib| ib.drafts()).len(), d.app.scr);
    let sends = d.fake.w().sends.len();
    d.hides("› ");
    d.key("enter");
    assert_eq!(d.db(|ib| ib.drafts()).len(), before, "{}", d.view());
    assert_eq!(d.app.scr, scr, "{}", d.view());
    assert_eq!(d.fake.w().sends.len(), sends, "{}", d.view());
}

#[test]
fn a_question_a_refresh_brings_is_not_selected() {
    if !pinned("faults::a_question_a_refresh_brings_is_not_selected") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let mut d = asks("refresh-closed", &[("7.1", ab, ""), ("7.2", ab, "")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter"]);
    d.shows("Question 7.1?");
    d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '7.1'");
    d.shows("Question 7.2?");
    d.shows(NEW);
    enter_does_nothing(&mut d);
    d.key("down");
    d.shows("› a");
    d.hides(NEW);
}

#[test]
fn a_question_seen_before_is_not_called_new() {
    if !pinned("faults::a_question_seen_before_is_not_called_new") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    for (w, h) in [(92, 29), (44, 24)] {
        let asked: &[(&str, &[&str], &str)] = &[
            ("1417.11", ab, ""),
            ("1417.12", ab, ""),
            ("1417.13", ab, ""),
        ];
        let mut d = asks_in(
            Drv::new(&format!("seen-before-{w}"), "", w, h, &user()),
            asked,
        );
        d.focus_on("spec-s1");
        d.keys(&["enter", "enter", "right"]);
        d.shows("Question 1417.12?");
        d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '1417.12'");
        d.shows("Question 1417.11?");
        d.shows("back to 1417.11: arrow or a letter picks");
        d.hides(NEW);
        d.fits("back to a question");
        enter_does_nothing(&mut d);
        d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '1417.11'");
        d.shows("Question 1417.13?");
        d.shows(NEW);
        d.hides("back to");
        enter_does_nothing(&mut d);
    }
}

#[test]
fn a_picked_answer_closed_from_outside_is_said_at_once() {
    if !pinned("faults::a_picked_answer_closed_from_outside_is_said_at_once") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let asked: &[(&str, &[&str], &str)] = &[("7.1", ab, ""), ("7.2", ab, ""), ("7.3", ab, "")];
    let gone = "UPDATE decisions SET status = 'withdrawn' WHERE id = '7.1'; ";
    let answered = "UPDATE decisions SET status = 'answered', answer_kind = 'pick', \
                    answer_option = 'b' WHERE id = '7.1'; ";
    let new = "INSERT INTO decisions (id, task, seq, session_id, session_name, question, created_at, updated_at) \
               VALUES ('7.9', '7', 9, 's1', 'spec-s1', 'More?', '2026-12-01T11:59:00+00:00', ''); ";
    let swapped = push_sql("7.8", "demo", "7.2").replace("'s2', 'spec-s2'", "'s1', 'spec-s1'");
    let one = "7.1 closed: your picked option a was not sent; withdrawn by spec-s1";
    // The keys, what one refresh brings, and the line it must leave.
    let cases: &[(&[&str], String, &str)] = &[
        (&["a"], gone.into(), one),
        (&["a"], format!("{gone}{new}"), one),
        (&["a", "v"], format!("{gone}{new}"), one),
        (&["a", "f"], format!("{gone}{new}"), one),
        (
            &["a"],
            format!("{answered}{new}"),
            "7.1 closed: your picked option a was not sent; answered elsewhere: b: option b",
        ),
        (
            &["f", "type:wait", "ctrl+d"],
            gone.into(),
            "7.1 closed: your typed answer was not sent; withdrawn by spec-s1",
        ),
        (
            &["a", "a"],
            format!("{gone}{}{new}", gone.replace("7.1", "7.2")),
            "7.1 and 7.2 closed: your picks were not sent",
        ),
        (
            &["a"],
            format!("{gone}{}", gone.replace("7.1", "7.2")),
            "7.1 closed: your picked option a was not sent; withdrawn by spec-s1; \
             7.2 withdrawn by spec-s1",
        ),
        (
            &["a", "a"],
            format!("{gone}{swapped}"),
            "7.2 was replaced by 7.8; nothing was sent for 7.2; \
             7.1 closed: your picked option a was not sent",
        ),
    ];
    for (w, h) in [(92, 29), (44, 24)] {
        for (i, (keys, sql, line)) in cases.iter().enumerate() {
            for toast in ["", "copied"] {
                let name = format!("lost-pick-{w}-{i}{toast}");
                let mut d = asks_in(Drv::new(&name, "", w, h, &user()), asked);
                d.focus_on("spec-s1");
                d.keys(&["enter", "enter"]);
                d.keys(keys);
                d.app.copied = toast.into();
                d.sql_all(sql);
                // These screens show no count: the line waits on the question.
                if matches!(d.app.scr, Screen::Full | Screen::Free) {
                    d.key("esc");
                    d.shows(&format!("» {line}"));
                    continue;
                }
                d.shows(&format!(
                    "» {toast}{}{line}",
                    if toast.is_empty() { "" } else { "; " }
                ));
                d.hides("picked, not sent yet");
                d.fits(&name);
                assert!(d.fake.w().sends.is_empty(), "{}", d.view());
            }
        }
    }
}

#[test]
fn a_question_that_arrives_on_the_review_is_not_selected() {
    if !pinned("faults::a_question_that_arrives_on_the_review_is_not_selected") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let mut d = asks("refresh-added", &[("7.1", ab, "")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "enter"]);
    d.shows("Review: Send records");
    add_ask(&mut d, "7.2", 2);
    d.shows("Delete the backups?");
    d.shows(NEW);
    enter_does_nothing(&mut d);
}

#[test]
fn a_review_a_refresh_opens_does_not_send_on_enter() {
    if !pinned("faults::a_review_a_refresh_opens_does_not_send_on_enter") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let mut d = asks("refresh-review", &[("7.1", ab, ""), ("7.2", ab, "")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "enter"]);
    d.shows("Question 7.2?");
    d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '7.2'");
    d.shows("Review: Send records");
    enter_does_nothing(&mut d);
    d.keys(&["down", "up", "enter"]);
    assert_eq!(d.ask("7.1").status, "answered");
}

#[test]
fn the_review_note_box_stays_when_a_question_arrives() {
    if !pinned("faults::the_review_note_box_stays_when_a_question_arrives") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let mut d = asks("refresh-note", &[("7.1", ab, "")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "enter", "n", "type:ke"]);
    add_ask(&mut d, "7.2", 2);
    d.keys(&["type:ep a b"]);
    assert_eq!(d.app.scr, Screen::ReviewNote, "{}", d.view());
    d.shows("keep a b");
    d.shows("the round changed");
    assert_eq!(d.db(|ib| ib.drafts()).len(), 1, "{}", d.view());
    // Nor does a submit send past the question the note was not typed against.
    d.key("ctrl+d");
    assert_eq!(d.app.scr, Screen::ReviewNote, "{}", d.view());
    assert!(d.fake.w().sends.is_empty(), "{}", d.view());
    d.key("esc");
    d.shows("Delete the backups?");
    d.shows(NEW);
    enter_does_nothing(&mut d);
}

#[test]
fn a_held_enter_answers_one_question_and_never_sends() {
    if !pinned("faults::a_held_enter_answers_one_question_and_never_sends") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let list = [("7.1", ab, ""), ("7.2", ab, ""), ("7.3", ab, "")];
    // The pause before the first repeat: macOS, X11's 660 and a late one.
    for pause in [40, 500, 660, 700] {
        let mut d = asks(&format!("held-walk-{pause}"), &list);
        d.focus_on("spec-s1");
        d.keys(&["enter", "enter"]);
        d.enter_after(1000);
        d.enter_after(pause);
        for _ in 0..40 {
            d.enter_after(40);
        }
        assert_eq!(d.db(|ib| ib.drafts()).len(), 1, "{pause}: {}", d.view());
        // On the only question the pick opens the review.
        let mut d = asks(&format!("held-review-{pause}"), &list[..1]);
        d.focus_on("spec-s1");
        d.keys(&["enter", "enter"]);
        d.enter_after(1000);
        d.enter_after(pause);
        for _ in 0..40 {
            d.enter_after(40);
        }
        d.shows("Review: Send records");
        assert!(d.fake.w().sends.is_empty(), "{pause}: {}", d.view());
        assert_eq!(d.ask("7.1").status, "open");
        d.enter_after(600);
        assert_eq!(d.ask("7.1").status, "answered", "{}", d.view());
    }
}

#[test]
fn a_held_letter_answers_one_question() {
    if !pinned("faults::a_held_letter_answers_one_question") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let list = [("7.1", ab, ""), ("7.2", ab, ""), ("7.3", ab, "")];
    for pause in [500, 660, 700] {
        let mut d = asks(&format!("held-letter-{pause}"), &list);
        d.focus_on("spec-s1");
        d.keys(&["enter", "enter", "b"]);
        d.letter_after(pause, 'b');
        for _ in 0..40 {
            d.letter_after(40, 'b');
        }
        assert_eq!(d.db(|ib| ib.drafts()).len(), 1, "{pause}: {}", d.view());
    }
}

#[test]
fn a_question_just_on_screen_takes_no_answer_and_says_so() {
    if !pinned("faults::a_question_just_on_screen_takes_no_answer_and_says_so") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let list = [("7.1", ab, ""), ("7.2", ab, ""), ("7.3", ab, "")];
    let mut d = asks("just-shown", &list);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "b"]);
    d.shows("Question 7.2?");
    // Another key than the one that brought it, at once.
    d.letter_after(300, 'a');
    d.shows("press a again");
    assert_eq!(d.db(|ib| ib.drafts()).len(), 1, "{}", d.view());
    // The ignored press does not restart the wait.
    d.letter_after(600, 'a');
    assert_eq!(d.db(|ib| ib.drafts()).len(), 2, "{}", d.view());
    // One a refresh brings.
    d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '7.3'");
    add_ask(&mut d, "7.4", 4);
    d.shows("Delete the backups?");
    for c in ['a', 'b', 'f', 's', 't'] {
        d.letter_after(100, c);
        d.shows(&format!("press {c} again"));
        d.shows("Delete the backups?");
    }
    d.enter_after(100);
    d.shows("press enter again");
    assert_eq!(d.db(|ib| ib.drafts()).len(), 2, "{}", d.view());
}

/// On 7.1's talk, with `change` made while the popup is up.
fn talked(name: &str, rec: &str, change: Option<&str>) -> Drv {
    let mut d = asks(name, &[("7.1", &["a", "b"], rec)]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter", "t"]);
    d.wait(1000);
    d.app.update(Msg::Term(Event::Key(KeyCode::Enter.into())));
    if let Some(sql) = change {
        d.db(|ib| ib.exec(sql, []).map(drop));
        // The db watcher wakes the panel while the popup is still up.
        d.app.update(Msg::DbChanged);
    }
    d.settle();
    d.key("esc");
    d.shows("Question 7.1?");
    d
}

#[test]
fn a_question_amended_during_a_talk_comes_back_unselected() {
    if !pinned("faults::a_question_amended_during_a_talk_comes_back_unselected") {
        return;
    }
    let amend = "UPDATE decisions SET rev = 2 WHERE id = '7.1'";
    let mut d = talked("talk-amended", "", Some(amend));
    enter_does_nothing(&mut d);
}

#[test]
fn a_question_after_a_talk_is_back_on_its_recommendation() {
    if !pinned("faults::a_question_after_a_talk_is_back_on_its_recommendation") {
        return;
    }
    let d = talked("talk-rec", "b", None);
    d.shows("› b ← rec");
}

#[test]
fn a_question_amended_on_screen_takes_no_letter_at_once() {
    if !pinned("faults::a_question_amended_on_screen_takes_no_letter_at_once") {
        return;
    }
    let ab: &[&str] = &["a", "b"];
    let mut d = asks("amend-wait", &[("7.1", ab, ""), ("7.2", ab, "")]);
    d.focus_on("spec-s1");
    d.keys(&["enter", "enter"]);
    d.wait(1000);
    d.sql("UPDATE decisions SET rev = 2 WHERE id = '7.1'");
    d.letter_after(100, 'a');
    d.shows("press a again");
    assert!(d.db(|ib| ib.drafts()).is_empty(), "{}", d.view());
    d.letter_after(900, 'a');
    assert_eq!(d.db(|ib| ib.drafts()).len(), 1, "{}", d.view());
}
