use super::*;

/// One open ask per entry, `(id, options, rec)`, all of session s1's task 7.
fn asks(name: &str, list: &[(&str, &[&str], &str)]) -> Drv {
    let mut d = Drv::open(name, "");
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
        assert_eq!(d.app.p.as_ref().map(|p| &*p.cur), Some("7.1"), "{}", d.view());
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
    d.shows("Send holds 7.1 until 7.2 is answered");
    d.shows("Send with note sends now");
    // Nothing to warn about once every question is answered.
    d.keys(&["left", "a"]);
    d.shows("Review: Send records these answers.");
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
        assert!(!d.app.quit && !d.app.quitting, "esc quit with the help open");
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
