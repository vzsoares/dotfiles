//! Nothing typed is dropped or sent from another place than it was typed in.

use super::*;

#[test]
fn a_chief_message_stays_with_the_task_it_was_typed_on() {
    if !pinned("unsent::a_chief_message_stays_with_the_task_it_was_typed_on") {
        return;
    }
    let mut d = Drv::open("unsent-chief", "rich");
    d.focus_on("#570 ");
    d.keys(&["c", "type:about five", "esc"]);
    d.focus_on("#843 ");
    d.key("c");
    d.hides("about five");
    d.keys(&["type:about eight", "esc"]);
    d.focus_on("#570 ");
    d.key("c");
    d.shows("about five");
    d.hides("about eight");
    d.key("ctrl+d");
    let sent = d.fake.w().chiefs.clone();
    assert!(
        sent.len() == 1 && sent[0].contains("about five") && !sent[0].contains("eight"),
        "{sent:?}"
    );
    d.focus_on("#843 ");
    d.key("c");
    d.shows("about eight");
}

#[test]
fn a_reply_draft_stays_with_its_note() {
    if !pinned("unsent::a_reply_draft_stays_with_its_note") {
        return;
    }
    let mut d = Drv::open("unsent-reply", "rich");
    d.focus_on("Swept");
    d.keys(&["f", "type:for the sweep", "esc"]);
    d.focus_on("#843 ");
    d.key("f");
    d.hides("for the sweep");
    d.keys(&["type:for the phone", "esc"]);
    // A free answer opened between does not take the box.
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "f", "esc", "esc", "esc"]);
    d.focus_on("Swept");
    d.key("f");
    d.shows("for the sweep");
    d.hides("for the phone");
    d.key("ctrl+d");
    let sent = d.fake.w().sends.clone();
    assert!(
        sent.len() == 1 && sent[0].1.contains("for the sweep") && !sent[0].1.contains("phone"),
        "{sent:?}"
    );
}

fn to_review(d: &mut Drv) {
    d.focus_on("#570 ");
    d.keys(&["enter", "enter"]);
    while d.app.scr == Screen::Walk {
        d.key("s");
    }
    assert_eq!(d.app.scr, Screen::Review, "{}", d.view());
}

#[test]
fn a_review_note_is_kept_through_esc_and_a_cancelled_review() {
    if !pinned("unsent::a_review_note_is_kept_through_esc_and_a_cancelled_review") {
        return;
    }
    let mut d = Drv::open("unsent-note", "rich");
    to_review(&mut d);
    d.keys(&["n", "type:mind the cache", "esc"]);
    assert_eq!(d.app.scr, Screen::Review);
    d.shows("typed note not sent: Send with note sends it");
    d.shows("› Send with note");
    d.key("n");
    d.shows("mind the cache");
    d.keys(&["esc", "esc"]);
    assert_eq!(d.app.scr, Screen::List, "{}", d.view());
    to_review(&mut d);
    d.shows("typed note not sent");
    d.key("n");
    d.shows("mind the cache");
}

#[test]
fn a_talk_note_is_not_dropped_by_one_esc() {
    if !pinned("unsent::a_talk_note_is_not_dropped_by_one_esc") {
        return;
    }
    let mut d = Drv::open("unsent-talk", "rich");
    d.focus_on("#570 ");
    d.keys(&[
        "enter",
        "t",
        "enter",
        "space",
        "enter",
        "type:we agreed",
        "esc",
    ]);
    assert_eq!(d.app.scr, Screen::TalkNote, "{}", d.view());
    d.shows("we agreed");
    d.shows("esc again resolves without this note");
    assert_eq!(d.ask("570.1").status, "open");
    d.key("esc");
    assert_ne!(d.ask("570.1").status, "open");
}

#[test]
fn quitting_with_unsent_text_asks_once() {
    if !pinned("unsent::quitting_with_unsent_text_asks_once") {
        return;
    }
    let mut d = Drv::open("unsent-quit", "rich");
    d.keys(&["c", "esc", "q"]);
    assert!(d.app.quit, "an empty box does not ask: {}", d.view());

    let mut d = Drv::open("unsent-quit-q", "rich");
    d.keys(&["c", "type:half a thought", "esc", "q"]);
    assert!(!d.app.quit);
    d.shows("unsent text: q again to quit");
    // Any other key disarms it.
    d.keys(&["down", "esc"]);
    assert!(!d.app.quit);
    d.shows("unsent text: q again to quit");
    d.key("q");
    assert!(d.app.quit);

    let mut d = Drv::open("unsent-quit-c", "rich");
    d.keys(&["c", "type:half", "ctrl+c"]);
    assert!(!d.app.quit);
    d.shows("unsent text: ctrl+c again to quit");
    d.key("ctrl+c");
    assert!(d.app.quit);
}

#[test]
fn an_answer_typed_for_a_question_closed_elsewhere_stays_on_screen() {
    if !pinned("unsent::an_answer_typed_for_a_question_closed_elsewhere_stays_on_screen") {
        return;
    }
    let mut d = Drv::open("unsent-closed", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "f", "type:long thought"]);
    d.sql("UPDATE decisions SET status = 'withdrawn', rev = rev + 1 WHERE id = '570.1'");
    assert_eq!(d.app.scr, Screen::Free, "{}", d.view());
    d.shows("long thought");
    d.shows("closed elsewhere: this text cannot be saved; esc drops it");
    d.key("ctrl+d");
    d.shows("long thought");
    d.key("esc");
    assert_eq!(d.app.scr, Screen::Walk, "{}", d.view());
    d.hides("long thought");
}

#[test]
fn a_reply_to_a_note_deleted_elsewhere_stays_on_screen() {
    if !pinned("unsent::a_reply_to_a_note_deleted_elsewhere_stays_on_screen") {
        return;
    }
    let mut d = Drv::open("unsent-gone", "rich");
    d.focus_on("Swept");
    d.keys(&["f", "type:long reply"]);
    d.sql("DELETE FROM notes WHERE id = 3");
    assert_eq!(d.app.scr, Screen::Reply, "{}", d.view());
    d.shows("long reply");
    d.shows("note deleted elsewhere: this reply cannot be sent; esc drops it");
    d.key("ctrl+d");
    assert!(d.fake.w().sends.is_empty());
    d.key("esc");
    assert_eq!(d.app.scr, Screen::List, "{}", d.view());
    d.key("q");
    assert!(d.app.quit, "nothing is left unsent");
}

#[test]
fn box_footers_say_what_the_keys_do() {
    if !pinned("unsent::box_footers_say_what_the_keys_do") {
        return;
    }
    let mut d = Drv::open("unsent-foot", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "f"]);
    d.shows("ctrl+d next");
    d.hides("ctrl+d send");
    d.key("type:x");
    d.shows("ctrl+d next");
    d.shows("esc keep");
}

#[test]
fn help_asked_on_a_small_question_screen_is_shown() {
    if !pinned("unsent::help_asked_on_a_small_question_screen_is_shown") {
        return;
    }
    for h in [30, 24, 20, 16, 12] {
        let mut d = Drv::open("unsent-help", "rich");
        d.resize(44, h);
        d.focus_on("#570 ");
        d.keys(&["enter", "enter"]);
        let before = d.view();
        d.key("?");
        assert_ne!(d.view(), before, "? changed nothing at 44x{h}");
        d.key("?");
        assert_eq!(d.view(), before, "44x{h}");
    }
}

#[test]
fn a_key_after_a_copied_command_only_closes_the_question() {
    if !pinned("unsent::a_key_after_a_copied_command_only_closes_the_question") {
        return;
    }
    for key in ["enter", "a", "s", "down", "esc"] {
        let mut d = Drv::open(&format!("ran-{key}"), "rich");
        d.focus_on("#926");
        d.keys(&["enter", "enter", "y", "2"]);
        d.shows("Did you run it? type y (any other key: no)");
        let cursor = d.app.cursor;
        d.key(key);
        assert_eq!((d.app.scr, d.app.cursor), (Screen::Walk, cursor), "{key}");
        d.hides("Did you run it?");
        let staged = d.app.p.as_ref().is_some_and(|p| !p.staged.is_empty());
        assert!(!staged, "{key}: {}", d.view());
    }
}

#[test]
fn a_cut_answer_says_where_the_agent_reads_the_rest() {
    if !pinned("unsent::a_cut_answer_says_where_the_agent_reads_the_rest") {
        return;
    }
    const CUT: &str = "long answer, the agent reads the rest with show";
    for (name, len) in [("short", 100), ("long", 9000)] {
        let mut d = Drv::open(&format!("cut-{name}"), "rich");
        d.sql("DELETE FROM decision_options WHERE decision_id = '570.2'");
        d.sql("DELETE FROM decisions WHERE id IN ('570.2', '570.g')");
        d.focus_on("#570 ");
        d.keys(&["enter", "enter", "f"]);
        d.event(Event::Paste("x".repeat(len)));
        d.keys(&["ctrl+d", "enter"]);
        assert_eq!(d.ask("570.1").answer_text.len(), len);
        let sent = d.fake.w().sends[0].1.clone();
        assert_eq!(sent.contains("truncated"), len > 8000, "{sent}");
        if len > 8000 {
            d.shows(CUT);
        } else {
            d.hides(CUT);
        }
    }
}

#[test]
fn a_failed_talk_names_the_box_c_opens_only_where_c_opens_one() {
    if !pinned("unsent::a_failed_talk_names_the_box_c_opens_only_where_c_opens_one") {
        return;
    }
    let mut d = Drv::open("talk-list", "rich");
    d.fake.w().no_popup = true;
    d.focus_on("#570 ");
    d.keys(&["enter", "t", "enter"]);
    assert_eq!(d.app.scr, Screen::List, "{}", d.view());
    d.shows("c to message chief");

    // On a question c is an answer letter, not a box.
    let mut d = Drv::open("talk-walk", "rich");
    d.fake.w().no_popup = true;
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "t", "enter"]);
    assert_eq!(d.app.scr, Screen::Walk, "{}", d.view());
    d.shows("talk popup failed");
    d.shows("in agent-manager");
    d.hides("c to ");
}

#[test]
fn delivery_offers_resend_only_where_it_does_something() {
    if !pinned("unsent::delivery_offers_resend_only_where_it_does_something") {
        return;
    }
    let mut d = Drv::open("resend-keys", "rich");
    d.focus_on("Delivery");
    d.key("enter");
    let mut seen = [false, false];
    for _ in 0..2 {
        let body = d.app.cursor_entry().is_some_and(|e| !e.body.is_empty());
        seen[usize::from(body)] = true;
        for open in [false, true] {
            if open {
                d.key("enter");
            }
            if body {
                d.shows("r resend");
                d.shows("R to chief");
            } else {
                d.hides("r resend");
                d.hides("R to chief");
            }
        }
        d.keys(&["esc", "down"]);
    }
    assert_eq!(seen, [true, true], "{}", d.view());
}
