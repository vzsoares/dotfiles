//! One session asking over several tasks: what a round holds, and what
//! leaving it keeps.

use super::*;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

/// Session s1 with prod asks 10.1 and 20.2 and plain ones 20.1 and 30.1;
/// two notes give tasks 10 and 20 a thread header.
fn one_session(name: &str, access: &Access) -> Drv {
    let mut d = Drv::new(name, "", 92, 29, access);
    for (id, task, seq, prod) in [
        ("10.1", "10", 1, true),
        ("20.1", "20", 1, false),
        ("20.2", "20", 2, true),
        ("30.1", "30", 1, false),
    ] {
        let at = format!("2026-12-01T11:{task}:0{seq}+00:00");
        d.sql(&format!(
            "INSERT INTO decisions (id, task, seq, session_id, session_name, question, rec, \
             created_at, updated_at) VALUES ('{id}', '{task}', {seq}, 's1', 'spec-s1', \
             'Question {id}?', 'a', '{at}', '{at}')"
        ));
        let (a, b) = if prod {
            ("Approve", "Hold")
        } else {
            ("Yes", "No")
        };
        d.sql(&format!(
            "INSERT INTO decision_options (decision_id, letter, text) \
             VALUES ('{id}', 'a', '{a}'), ('{id}', 'b', '{b}')"
        ));
        if prod {
            d.sql(&format!(
                "INSERT INTO prod_actions (decision_id, action, repo, branch, sha, cmd) \
                 VALUES ('{id}', 'release', 'demo', 'prod', '{SHA}', '')"
            ));
        }
    }
    for task in ["10", "20", "20"] {
        d.sql(&format!(
            "INSERT INTO notes (task, session_id, session_name, title, body, created_at) \
             VALUES ('{task}', 's1', 'spec-s1', 'Note', 'text', '2026-12-01T10:00:00+00:00')"
        ));
    }
    d
}

fn open_ids(d: &Drv) -> Vec<String> {
    let mut ids: Vec<String> = d
        .db(|ib| ib.session_open("s1"))
        .into_iter()
        .map(|x| x.id)
        .collect();
    ids.sort_unstable();
    ids
}

/// The whole session's round, from its row in the Inbox list.
fn full_round(d: &mut Drv) {
    d.app.inbox_open = true;
    d.focus_on("spec-s1 · #");
    d.keys(&["enter", "enter"]);
}

fn leave(d: &mut Drv) {
    d.keys(&["esc", "esc"]);
    d.app.inbox_open = false;
}

#[test]
fn skipping_a_confirmed_pick_keeps_it_and_says_so() {
    if !pinned("round::skipping_a_confirmed_pick_keeps_it_and_says_so") {
        return;
    }
    for (manual, id, said) in [(false, "10.1", "Approve"), (true, "20.1", "Done")] {
        // The key, and the Skip row under the cursor.
        for keys in [&["s"][..], &["down", "down", "down", "enter"]] {
            let mut d = confirm_again(&format!("round-skip-{said}-{}", keys.len()), manual);
            d.key("esc");
            d.shows(&format!("Question {id}?"));
            d.keys(keys);
            d.shows(&format!(
                "{id} {said} stays picked, not sent yet; a then n drops it"
            ));
            assert!(d.app.picks.contains_key(id), "{}", d.view());
            assert_eq!(
                d.app.p.as_ref().map(|p| p.answers()),
                Some(2),
                "{}",
                d.view()
            );
            // Nothing went out, and nothing was recorded.
            assert_eq!(d.ask(id).status, "open");
        }
    }
}

#[test]
fn another_answer_over_a_confirmed_pick_says_it_is_dropped() {
    if !pinned("round::another_answer_over_a_confirmed_pick_says_it_is_dropped") {
        return;
    }
    let mut d = confirm_again("round-replace", false);
    d.keys(&["esc", "b"]);
    d.shows("10.1 Approve dropped: your new answer replaces it");
    assert!(!d.app.picks.contains_key("10.1"), "{}", d.view());
}

#[test]
fn a_pick_that_goes_stale_off_the_round_says_so() {
    if !pinned("round::a_pick_that_goes_stale_off_the_round_says_so") {
        return;
    }
    let mut d = one_session("round-stale-said", &user());
    full_round(&mut d);
    d.keys(&["a", "y"]);
    leave(&mut d);
    d.sql("UPDATE decisions SET rev = 2 WHERE id = '10.1'");
    d.shows("10.1 changed: your picked Approve was dropped, confirm it again");
    // The flash left from before still claims the pick.
    d.hides("Approve is picked, not sent");
    assert!(!d.app.picks.contains_key("10.1"), "{}", d.view());
    assert_eq!(d.ask("10.1").status, "open");
}

#[test]
fn a_pick_dropped_during_another_rounds_send_is_still_said() {
    if !pinned("round::a_pick_dropped_during_another_rounds_send_is_still_said") {
        return;
    }
    for (change, said) in [
        (
            "UPDATE decisions SET rev = 2 WHERE id = '20.1'",
            "20.1 changed: your picked Done was dropped, confirm it again",
        ),
        (
            "UPDATE decisions SET status = 'withdrawn' WHERE id = '20.1'",
            "20.1 closed: your picked Done was not sent",
        ),
    ] {
        let mut d = one_session("round-busy-drop", &user());
        d.sql("UPDATE decisions SET kind = 'manual' WHERE id = '20.1'");
        d.sql(
            "UPDATE decision_options SET text = 'Done' WHERE decision_id = '20.1' AND letter = 'a'",
        );
        d.sql(
            "INSERT INTO decisions (id, task, seq, session_id, session_name, question, created_at, \
             updated_at) VALUES ('40.1', '40', 1, 's2', 'spec-s2', 'Other?', \
             '2026-12-01T11:00:00+00:00', '')",
        );
        d.sql(
            "INSERT INTO decision_options (decision_id, letter, text) VALUES ('40.1', 'a', 'Yes')",
        );
        // Keep Done on 20.1, then send 40.1 of another session.
        full_round(&mut d);
        d.keys(&["right", "a", "y"]);
        leave(&mut d);
        d.app.inbox_open = true;
        d.focus_on("spec-s2");
        d.keys(&["enter", "enter", "a"]);
        d.shows("Review: Send records");
        d.wait(1000);
        d.app.update(Msg::Term(Event::Key(KeyCode::Enter.into())));
        d.db(|ib| ib.exec(change, []).map(drop));
        d.settle();
        d.shows(said);
        d.shows("sent 40.1");
        assert!(d.app.picks.is_empty(), "{}", d.view());
    }
}

#[test]
fn a_refresh_during_a_cockpit_check_is_followed_once_it_ends() {
    if !pinned("round::a_refresh_during_a_cockpit_check_is_followed_once_it_ends") {
        return;
    }
    let mut d = one_session("round-verify", &cockpit());
    full_round(&mut d);
    d.key("a");
    d.app
        .update(Msg::Term(Event::Key(KeyCode::Char('y').into())));
    let verify = d.app.out.remove(0);
    d.db(|ib| {
        ib.exec(
            "INSERT INTO decisions (id, task, seq, session_id, session_name, question, created_at, \
             updated_at) VALUES ('30.2', '30', 2, 's1', 'spec-s1', 'New?', \
             '2026-12-01T11:59:00+00:00', '')",
            [],
        )
        .map(drop)
    });
    d.app.update(Msg::DbChanged);
    d.settle();
    let verified = verify(&d.ctx);
    assert!(verified.is_some());
    if let Some(m) = verified {
        d.app.update(m);
    }
    let joined = d
        .app
        .p
        .as_ref()
        .is_some_and(|p| p.order.iter().any(|id| id == "30.2"));
    assert!(joined, "{}", d.view());
}

#[test]
fn a_pick_dropped_during_a_cockpit_check_or_a_talk_is_still_said() {
    if !pinned("round::a_pick_dropped_during_a_cockpit_check_or_a_talk_is_still_said") {
        return;
    }
    let said = "10.1 changed: your picked Approve was dropped, confirm it again";
    let amend = |d: &Drv| {
        d.db(|ib| {
            ib.exec("UPDATE decisions SET rev = 2 WHERE id = '10.1'", [])
                .map(drop)
        });
    };
    let mut d = one_session("round-drop-verify", &cockpit());
    full_round(&mut d);
    d.keys(&["a", "y", "right", "a"]);
    d.app
        .update(Msg::Term(Event::Key(KeyCode::Char('y').into())));
    let verify = d.app.out.remove(0);
    amend(&d);
    d.app.update(Msg::DbChanged);
    d.settle();
    if let Some(m) = verify(&d.ctx) {
        d.send(m);
    }
    d.shows(said);
    let mut d = one_session("round-drop-talk", &user());
    full_round(&mut d);
    d.keys(&["a", "y", "t"]);
    d.wait(1000);
    d.app.update(Msg::Term(Event::Key(KeyCode::Enter.into())));
    amend(&d);
    d.settle();
    // The talk's own screens do not draw it; it is said once back.
    assert_eq!(d.app.scr, Screen::TalkPick, "{}", d.view());
    d.key("esc");
    d.shows(said);
}

#[test]
fn a_confirmed_pick_stays_picked_after_leaving_the_round() {
    if !pinned("round::a_confirmed_pick_stays_picked_after_leaving_the_round") {
        return;
    }
    let mut d = one_session("round-kept", &user());
    full_round(&mut d);
    d.keys(&["a", "y"]);
    d.shows("20.1 Question 20.1?");
    d.shows("1 picked, not sent yet");
    d.keys(&["esc"]);
    d.shows("● 10.1 Question 10.1? → a: Approve");
    d.keys(&["esc"]);
    d.shows("10.1 Approve is picked, not sent: kept only while this panel runs");
    assert!(d.db(Inbox::drafts).is_empty());
    // Opening it again goes on past the pick instead of asking it again.
    d.app.inbox_open = false;
    full_round(&mut d);
    d.shows("20.1 Question 20.1?");
    d.keys(&["left"]);
    d.shows("picked: a: Approve");
    d.keys(&["right", "a", "a", "y", "a"]);
    d.shows("Review: Send records");
    d.shows("10.1 Question 10.1?");
    d.shows("4 picked, not sent yet");
    assert_eq!(open_ids(&d).len(), 4);
    // A restart asks the approvals again and keeps the other drafts.
    d.app = App::new(&d.ctx, &user(), d.dir.join("state.json"));
    d.app.start(92, 29);
    d.settle();
    full_round(&mut d);
    d.shows("10.1 Question 10.1?");
    d.hides("picked: a: Approve");
    d.shows("2 picked, not sent yet");
}

#[test]
fn a_thread_round_holds_and_sends_only_that_threads_asks() {
    if !pinned("round::a_thread_round_holds_and_sends_only_that_threads_asks") {
        return;
    }
    let mut d = one_session("round-thread", &user());
    // Picks and drafts on other tasks, made in the whole round.
    full_round(&mut d);
    d.keys(&["right", "a", "right", "right", "a", "y"]);
    d.keys(&["right", "right", "right", "a"]);
    leave(&mut d);
    // `a` on the list's thread header: only task 10, straight to its ask.
    d.focus_on("#10 ");
    d.keys(&["a"]);
    d.shows("10.1 Question 10.1?");
    d.keys(&["esc"]);
    d.hides("20.1");
    d.hides("30.1");
    d.keys(&["enter", "a", "y"]);
    d.shows("Review: Send records");
    d.hides("20.1");
    d.hides("30.1");
    d.keys(&["enter"]);
    assert_eq!(d.ask("10.1").answer_option, "a");
    assert_eq!(open_ids(&d), ["20.1", "20.2", "30.1"]);
    let drafts = d.db(Inbox::drafts);
    let mut kept: Vec<&str> = drafts.keys().map(String::as_str).collect();
    kept.sort_unstable();
    assert_eq!(kept, ["20.1", "30.1"]);
    // Task 20's thread, both ways: enter on an ask, then `a`.
    // Enter needs the mark moved past the two notes.
    for keys in [&["tab", "tab", "enter"][..], &["a"]] {
        d.focus_on("#20 ");
        d.key("o");
        d.keys(keys);
        // Both are picked already: `a` opens the review, enter the marked ask.
        if keys.last() == Some(&"enter") {
            d.shows("draft: a: Yes");
            d.key("right");
            d.shows("picked: a: Approve");
            d.key("right");
        }
        d.shows("Review: Send records. 2 picked, not sent yet");
        d.shows("Question 20.2? → a: Approve");
        d.hides("30.1");
        d.keys(&["esc", "esc"]);
    }
    // The session's other asks are still picked in the whole round.
    full_round(&mut d);
    d.shows("Review: Send records");
    d.shows("3 picked, not sent yet");
}

#[test]
fn a_kept_pick_drops_when_amended_closed_or_refused() {
    if !pinned("round::a_kept_pick_drops_when_amended_closed_or_refused") {
        return;
    }
    let mut d = one_session("round-drop", &cockpit());
    full_round(&mut d);
    d.keys(&["a", "y", "right", "a", "y"]);
    leave(&mut d);
    // Amended while the round is not on screen.
    d.sql("UPDATE decisions SET rev = 2 WHERE id = '10.1'");
    full_round(&mut d);
    d.shows("10.1 Question 10.1?");
    d.hides("picked: a: Approve");
    d.keys(&["a", "y"]);
    leave(&mut d);
    // Closed elsewhere.
    d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '20.2'");
    assert!(!d.app.picks.contains_key("20.2"));
    assert!(d.app.picks.contains_key("10.1"));
    // The check refused at Send, after the round was left and reopened.
    full_round(&mut d);
    d.keys(&["a", "a"]);
    d.shows("Review: Send records");
    d.fake.w().verdict = Some((Cockpit::Refused, "not the cockpit".into()));
    d.keys(&["enter"]);
    assert!(d.app.picks.is_empty());
    d.shows("your picked Approve or Done was dropped, not sent");
    assert_eq!(d.ask("10.1").status, "open");
    leave(&mut d);
    full_round(&mut d);
    d.shows("prod approvals only from the cockpit terminal");
}

#[test]
fn a_typed_note_is_named_in_every_round_and_an_emptied_one_ends_on_its_thread() {
    if !pinned("round::a_typed_note_is_named_in_every_round_and_an_emptied_one_ends_on_its_thread")
    {
        return;
    }
    let mut d = one_session("round-note", &user());
    d.focus_on("#10 ");
    d.keys(&["a", "a", "y", "n", "type:only after five", "esc", "esc"]);
    // The session's round holds the same approval: it must not send silently.
    full_round(&mut d);
    d.keys(&["a", "a", "y", "a"]);
    d.shows("typed note from #10 not sent: Send with note sends it");
    d.keys(&["n"]);
    d.shows("from #10 · note for");
    d.keys(&["esc"]);
    leave(&mut d);
    d.focus_on("#20 ");
    d.keys(&["o", "a"]);
    d.shows("typed note from #10 not sent");
    // The round's last asks close elsewhere: back on the thread.
    d.sql("UPDATE decisions SET status = 'withdrawn' WHERE task = '20'");
    assert_eq!(d.app.scr, Screen::Thread, "{}", d.view());
}

/// Round of a manual ask and a prod one, both confirmed, back on the first
/// one's confirm screen.
fn confirm_again(name: &str, manual: bool) -> Drv {
    let mut d = one_session(name, &user());
    d.sql("UPDATE decisions SET kind = 'manual' WHERE id = '20.1'");
    d.sql("UPDATE decision_options SET text = 'Done' WHERE decision_id = '20.1' AND letter = 'a'");
    full_round(&mut d);
    d.keys(&["a", "y", "a", "y"]);
    // On 20.2: back to the ask wanted.
    d.keys(if manual {
        &["left", "a"]
    } else {
        &["left", "left", "a"]
    });
    d.shows("already picked");
    d.shows("n drop · esc keep");
    d
}

#[test]
fn n_on_a_confirm_of_a_picked_ask_drops_the_pick() {
    if !pinned("round::n_on_a_confirm_of_a_picked_ask_drops_the_pick") {
        return;
    }
    for (manual, id, said) in [(false, "10.1", "Approve"), (true, "20.1", "Done")] {
        let mut d = confirm_again(&format!("round-n-{said}"), manual);
        d.key("n");
        assert_eq!(d.app.scr, Screen::Walk);
        d.shows(&format!("{id} {said} dropped: no longer picked"));
        d.hides("picked: a:");
        assert!(!d.app.picks.contains_key(id));
        let staged = d.app.p.as_ref().map(|p| p.staged.contains_key(id));
        assert_eq!(staged, Some(false));
    }
}

#[test]
fn esc_on_a_confirm_of_a_picked_ask_keeps_the_pick() {
    if !pinned("round::esc_on_a_confirm_of_a_picked_ask_keeps_the_pick") {
        return;
    }
    for (manual, id, said) in [(false, "10.1", "Approve"), (true, "20.1", "Done")] {
        let mut d = confirm_again(&format!("round-esc-{said}"), manual);
        d.key("esc");
        assert_eq!(d.app.scr, Screen::Walk);
        d.shows(&format!("picked: a: {said}"));
        assert!(d.app.picks.contains_key(id));
    }
}

#[test]
fn a_partly_refused_amended_send_keeps_the_refused_pick() {
    if !pinned("round::a_partly_refused_amended_send_keeps_the_refused_pick") {
        return;
    }
    let mut d = one_session("round-refused", &user());
    full_round(&mut d);
    d.keys(&["a", "y", "a", "a", "y", "a"]);
    d.shows("Review: Send records");
    // 20.1 is amended with no read in between, and the db refuses 10.1.
    d.db(|ib| ib.exec("UPDATE decisions SET rev = 2 WHERE id = '20.1'", []));
    d.db(|ib| {
        ib.exec(
            "CREATE TRIGGER refuse BEFORE UPDATE ON decisions WHEN old.id = '10.1' \
             BEGIN SELECT RAISE(ABORT, 'db says no'); END",
            [],
        )
    });
    d.key("enter");
    d.shows("20.1 amended; shown again");
    assert_eq!(d.ask("10.1").status, "open");
    assert_eq!(d.ask("20.2").answer_option, "a");
    d.keys(&["a"]);
    d.shows("Review: Send records. 2 picked, not sent yet");
    d.shows("10.1 Question 10.1? → a: Approve");
    d.db(|ib| ib.exec("DROP TRIGGER refuse", []));
    d.keys(&["enter"]);
    assert_eq!(d.ask("10.1").answer_option, "a");
}

/// Confirms the session's first unpicked approval, then back to the main list.
fn pick_and_leave(d: &mut Drv) {
    full_round(d);
    d.keys(&["a", "y"]);
    leave(d);
}

#[test]
fn quitting_over_a_pick_is_refused_once() {
    if !pinned("round::quitting_over_a_pick_is_refused_once") {
        return;
    }
    for key in ["q", "esc"] {
        let mut d = one_session(&format!("round-quit-{key}"), &user());
        pick_and_leave(&mut d);
        d.key(key);
        assert!(!d.app.quit);
        d.shows("1 confirmed Approve or Done not sent: q again quits and drops it");
        d.key(key);
        assert!(d.app.quit);
    }
}

#[test]
fn quitting_with_nothing_picked_or_by_ctrl_c_is_at_once() {
    if !pinned("round::quitting_with_nothing_picked_or_by_ctrl_c_is_at_once") {
        return;
    }
    // A plain draft is saved, so it holds nothing up.
    let mut d = one_session("round-quit-draft", &user());
    full_round(&mut d);
    d.keys(&["right", "a"]);
    leave(&mut d);
    d.key("q");
    assert!(d.app.quit);
    let mut d = one_session("round-quit-ctrl", &user());
    pick_and_leave(&mut d);
    d.key("ctrl+c");
    assert!(d.app.quit);
}

#[test]
fn a_pick_made_after_a_refused_quit_is_asked_about_again() {
    if !pinned("round::a_pick_made_after_a_refused_quit_is_asked_about_again") {
        return;
    }
    let mut d = one_session("round-quit-again", &user());
    pick_and_leave(&mut d);
    d.key("q");
    full_round(&mut d);
    d.keys(&["a", "a", "y"]);
    leave(&mut d);
    d.key("q");
    assert!(!d.app.quit);
    d.shows("2 confirmed Approves or Dones not sent: q again quits and drops them");
}

#[test]
fn a_quit_warning_goes_with_the_next_key() {
    if !pinned("round::a_quit_warning_goes_with_the_next_key") {
        return;
    }
    let mut d = one_session("round-quit-stale", &user());
    pick_and_leave(&mut d);
    d.keys(&["q", "down"]);
    d.hides("again quits");
    d.key("q");
    assert!(!d.app.quit);
    d.shows("again quits");
}

#[test]
fn the_session_screen_and_review_all_count_what_is_unsent() {
    if !pinned("round::the_session_screen_and_review_all_count_what_is_unsent") {
        return;
    }
    let mut d = one_session("round-overview", &user());
    pick_and_leave(&mut d);
    d.app.inbox_open = true;
    d.focus_on("spec-s1 · #");
    d.key("enter");
    d.shows("1 picked, not sent yet");
    d.key("r");
    d.shows("1 picked, not sent yet");
}

#[test]
fn a_review_with_every_ask_skipped_says_there_is_nothing_to_send() {
    if !pinned("round::a_review_with_every_ask_skipped_says_there_is_nothing_to_send") {
        return;
    }
    let mut d = one_session("round-skipped", &user());
    d.focus_on("#10 ");
    d.keys(&["a", "s"]);
    d.shows("Review: every ask is skipped; Send has nothing to send.");
    // A note closes no prod ask, so it has nothing to go with either.
    d.keys(&["n", "type:x", "esc"]);
    d.shows("typed note not sent: nothing here for it to go with");
    d.keys(&["n"]);
    d.shows("note (optional); nothing here for it to go with");
}
