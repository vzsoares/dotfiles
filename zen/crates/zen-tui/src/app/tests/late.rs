//! Asks replaced in the db that the panel only learns of from its own action.
use super::*;

const SIZES: [(usize, usize); 2] = [(92, 29), (44, 24)];
const GONE: &str = "7.1 was replaced by 7.3; nothing was sent for 7.1";
const TWICE: &str = "7.1 was replaced by 7.4; nothing was sent for 7.1";

/// A push ask 7.1 and an ordinary question 7.2, both of session s2.
fn round(name: &str, (w, h): (usize, usize), access: &Access) -> Drv {
    let mut d = Drv::new(&format!("late-{name}-{w}"), "", w, h, access);
    d.sql_all(&(push_sql("7.1", "demo", "") + &question("7.2")));
    d.focus_on("#7");
    d
}

fn question(id: &str) -> String {
    let (task, seq) = id.split_once('.').unwrap_or((id, "1"));
    format!(
        "INSERT INTO decisions (id, task, seq, session_id, session_name, question, status, created_at, updated_at) \
         VALUES ('{id}', '{task}', {seq}, 's2', 'spec-s2', 'Which colour?', 'open', '2026-12-01T11:31:00+00:00', ''); \
         INSERT INTO decision_options (decision_id, letter, text) VALUES ('{id}', 'a', 'Red'), ('{id}', 'b', 'Blue');"
    )
}

fn once() -> String {
    push_sql("7.3", "demo", "7.1")
}

fn twice() -> String {
    once() + &push_sql("7.4", "demo", "7.3")
}

/// Written with no refresh: the panel has not seen it.
fn unseen(d: &Drv, sql: &str) {
    d.db(|ib| Ok(ib.conn.execute_batch(sql)?));
}

/// Both lines are on screen, the replacement once and first.
fn says_both(d: &Drv, replaced: &str, other: &str, what: &str) {
    let text = d.text();
    let at = (text.find(&format!("» {replaced}")), text.rfind(other));
    assert!(
        matches!(at, (Some(a), Some(b)) if a < b),
        "{what}: {replaced:?} then {other:?} not in\n{}",
        d.view()
    );
    assert_eq!(text.matches("was replaced by").count(), 1, "{}", d.view());
    d.fits(what);
}

#[test]
fn a_send_names_the_ask_replaced_before_the_refresh() {
    if !pinned("late::a_send_names_the_ask_replaced_before_the_refresh") {
        return;
    }
    let ways: &[(&str, &[&str], &str)] = &[
        ("send", &[], "enter"),
        ("note", &["n", "type:go on"], "ctrl+d"),
    ];
    for size in SIZES {
        for (sql, line, new) in [(once(), GONE, "7.3 push"), (twice(), TWICE, "7.4 push")] {
            for down in [false, true] {
                for (way, before, send) in ways {
                    let mut d = round(&format!("{way}-{down}-{}", &new[..3]), size, &user());
                    if down {
                        d.fake.w().send_error = "agent-manager not found".into();
                    }
                    d.keys(&["enter", "enter", "s", "a"]);
                    d.shows("Review: Send");
                    d.keys(before);
                    unseen(&d, &sql);
                    d.key(send);
                    let sent = if down {
                        "agent-manager not found"
                    } else {
                        "sent"
                    };
                    says_both(&d, line, sent, way);
                    d.shows(new);
                    assert_eq!(d.ask("7.2").answer_option, "a");
                    assert_eq!(d.ask(&new[..3]).status, "open");
                    let sends = d.fake.w().sends.clone();
                    assert!(sends.iter().all(|(_, m)| !m.contains("7.1")), "{sends:?}");
                    // The refresh that follows says nothing twice.
                    d.send(Msg::DbChanged);
                    says_both(&d, line, sent, "after the refresh");
                }
            }
        }
    }
}

#[test]
fn a_chain_that_goes_on_after_a_send_names_the_last() {
    if !pinned("late::a_chain_that_goes_on_after_a_send_names_the_last") {
        return;
    }
    for size in SIZES {
        let mut d = round("chain", size, &user());
        d.keys(&["enter", "enter", "s", "a"]);
        unseen(&d, &once());
        d.key("enter");
        says_both(&d, GONE, "sent", "once");
        d.sql_all(&push_sql("7.4", "demo", "7.3"));
        says_both(&d, TWICE, "sent", "twice");
    }
}

#[test]
fn a_send_from_a_thread_or_with_nothing_left_names_the_replacement() {
    if !pinned("late::a_send_from_a_thread_or_with_nothing_left_names_the_replacement") {
        return;
    }
    // The newer push belongs to another session and task.
    let away = push_sql("8.1", "demo", "7.1").replace("'s2', 'spec-s2'", "'s1', 'spec-s1'");
    let gone = GONE.replace("7.3", "8.1");
    let note = "INSERT INTO notes (session_id, session_name, task, title, body, created_at) \
                VALUES ('s2', 'spec-s2', '7', 'Built', 'Ready.', '2026-12-01T11:10:00+00:00')";
    for size in SIZES {
        for (sql, line) in [(once(), GONE), (away.clone(), &*gone)] {
            let mut d = round("list", size, &user());
            d.keys(&["enter", "enter", "s", "a"]);
            unseen(&d, &sql);
            d.key("enter");
            says_both(&d, line, "sent", "list");
            let mut d = round("thread", size, &user());
            d.sql(note);
            d.focus_on("#7");
            d.keys(&["a", "s", "a"]);
            d.shows("Review: Send");
            unseen(&d, &sql);
            d.key("enter");
            says_both(&d, line, "sent", "thread");
        }
    }
}

#[test]
fn a_send_that_shows_a_question_again_names_the_replacement_too() {
    if !pinned("late::a_send_that_shows_a_question_again_names_the_replacement_too") {
        return;
    }
    let amend = "UPDATE decisions SET rev = rev + 1, question = 'Which shade?' WHERE id = '7.2';";
    for size in SIZES {
        let mut d = round("amended", size, &user());
        d.keys(&["enter", "enter", "s", "a"]);
        unseen(&d, &(once() + amend));
        d.key("enter");
        says_both(&d, GONE, "7.2 amended; shown again", "amended");
        assert!(d.fake.w().sends.is_empty());
    }
}

#[test]
fn a_send_says_that_a_skipped_ask_was_withdrawn() {
    if !pinned("late::a_send_says_that_a_skipped_ask_was_withdrawn") {
        return;
    }
    let mut d = round("withdrawn", (44, 24), &user());
    d.keys(&["enter", "enter", "s", "a"]);
    unseen(
        &d,
        "UPDATE decisions SET status = 'withdrawn' WHERE id = '7.1'",
    );
    d.key("enter");
    d.shows("7.1 withdrawn by spec-s2");
}

#[test]
fn a_talk_that_leaves_the_session_names_the_replacement() {
    if !pinned("late::a_talk_that_leaves_the_session_names_the_replacement") {
        return;
    }
    for size in SIZES {
        // The popup fails, from the session and from a question.
        for (name, keys) in [
            ("session", &["enter", "t"][..]),
            ("question", &["enter", "enter", "t"][..]),
        ] {
            let mut d = round(&format!("talk-{name}"), size, &user());
            d.fake.w().popup_fails = true;
            d.keys(keys);
            unseen(&d, &once());
            d.key("enter");
            says_both(&d, GONE, "popup", name);
        }
        // Review all has a line for each.
        let mut d = round("talk-all", size, &user());
        d.fake.w().popup_fails = true;
        d.keys(&["enter", "r", "t"]);
        unseen(&d, &once());
        d.key("enter");
        d.shows("» talk popup failed");
        d.shows(&format!("» {GONE}"));
        // The talk settles what is left.
        let mut d = round("talk-settled", size, &user());
        d.keys(&["enter", "t", "enter", "down", "space", "enter"]);
        unseen(&d, &once());
        d.key("ctrl+d");
        says_both(&d, GONE, "resolved 7.2", "settled");
    }
}

#[test]
fn a_retry_from_the_open_inbox_names_the_replacement() {
    if !pinned("late::a_retry_from_the_open_inbox_names_the_replacement") {
        return;
    }
    for size in SIZES {
        let mut d = round("retry", size, &user());
        d.app.inbox_open = true;
        unseen(&d, &once());
        // What a retry's own read brings back.
        let snap = d.ctx.load(&d.app.watch());
        d.send(Msg::Retried {
            flash: "sent 1 answer to spec-s2".into(),
            ok: true,
            snap,
        });
        says_both(&d, GONE, "sent 1 answer to spec-s2", "retry");
    }
}

#[test]
fn a_session_opened_while_a_read_is_out_names_the_replacement() {
    if !pinned("late::a_session_opened_while_a_read_is_out_names_the_replacement") {
        return;
    }
    for size in SIZES {
        for (name, keys) in [("session", &["enter"][..]), ("inbox", &[][..])] {
            let mut d = round(&format!("read-out-{name}"), size, &user());
            unseen(&d, &once());
            d.app.update(Msg::DbChanged);
            let read: Vec<Cmd> = std::mem::take(&mut d.app.out);
            if name == "inbox" {
                d.app.inbox_open = true;
            }
            d.keys(keys);
            d.app.out.extend(read);
            d.settle();
            d.shows(GONE);
        }
    }
}

#[test]
fn the_answer_box_names_another_question_that_was_replaced() {
    if !pinned("late::the_answer_box_names_another_question_that_was_replaced") {
        return;
    }
    for size in SIZES {
        for (sql, line) in [(once(), GONE), (twice(), TWICE)] {
            let mut d = round("answer-box", size, &user());
            d.keys(&["enter", "enter", "s", "f", "type:typed answer"]);
            d.hides("»");
            d.sql_all(&sql);
            d.shows(&format!("» {line}"));
            d.keys(&["type: here"]);
            d.shows("typed answer here");
            d.shows(&format!("» {line}"));
            d.fits("answer box");
            // The text still stages for its own question.
            d.key("ctrl+d");
            assert_eq!(d.db(|ib| ib.drafts())["7.2"].text, "typed answer here");
            assert!(d.fake.w().sends.is_empty());
        }
    }
}

#[test]
fn a_locked_push_question_says_that_an_arrow_picks() {
    if !pinned("late::a_locked_push_question_says_that_an_arrow_picks") {
        return;
    }
    let locked = Access {
        reason: "CLAUDECODE is set".into(),
        ..Access::default()
    };
    for size in SIZES {
        // A replacement, then an amend.
        let amend = "UPDATE decisions SET rev = rev + 1 WHERE id = '7.1'";
        for (sql, hint) in [
            (&*once(), "new question: arrow picks"),
            (amend, "changed while open: arrow picks"),
        ] {
            let mut d = round("locked-hint", size, &locked);
            d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '7.2'");
            d.focus_on("#7");
            d.keys(&["enter", "enter"]);
            d.shows("prod approvals only from the cockpit terminal");
            d.hides("arrow picks");
            d.sql_all(sql);
            d.shows(hint);
            d.shows("prod approvals only from the cockpit terminal");
            d.hides("› ");
            d.fits("locked question");
            d.key("down");
            d.shows("› Skip");
            d.hides("arrow picks");
        }
        // Back to a question already seen.
        let mut d = round("locked-back", size, &locked);
        d.keys(&["enter", "enter", "right"]);
        d.shows("Which colour?");
        d.sql_all("UPDATE decisions SET status = 'withdrawn' WHERE id = '7.2'");
        d.shows("back to 7.1: arrow picks");
    }
}

/// The ids `zen-inbox approval open` lists.
fn approvals(d: &Drv) -> Vec<String> {
    let open = d.db(Inbox::approvals_open);
    open.into_iter().map(|o| o.id).collect()
}

#[test]
fn a_staged_approve_of_a_push_replaced_before_the_send_approves_nothing() {
    if !pinned("late::a_staged_approve_of_a_push_replaced_before_the_send_approves_nothing") {
        return;
    }
    let ways: &[(&str, &[&str], &str)] = &[
        ("send", &[], "enter"),
        ("note", &["n", "type:go on"], "ctrl+d"),
    ];
    for size in SIZES {
        for access in [user(), cockpit()] {
            for (sql, line, new) in [(once(), GONE, "7.3"), (twice(), TWICE, "7.4")] {
                for (way, before, send) in ways {
                    for alone in [false, true] {
                        let name = format!("approve-{way}-{new}-{alone}-{}", access.via_cockpit);
                        let mut d = round(&name, size, &access);
                        if alone {
                            d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '7.2'");
                            d.focus_on("#7");
                        }
                        d.keys(&["enter", "enter", "a", "y"]);
                        if !alone {
                            d.key("a");
                        }
                        d.shows("Review: Send");
                        assert!(d.app.picks.contains_key("7.1"), "{}", d.view());
                        d.keys(before);
                        unseen(&d, &sql);
                        d.key(send);
                        d.shows(line);
                        d.hides("Approve is picked");
                        d.fits(&name);
                        assert_eq!(d.text().matches("was replaced by").count(), 1);
                        assert!(approvals(&d).is_empty(), "{:?}", approvals(&d));
                        for id in ["7.1", "7.3", new] {
                            let a = d.ask(id);
                            assert_eq!((&*a.answer_option, &*a.answered_at), ("", ""), "{id}");
                        }
                        assert_eq!(d.ask(new).status, "open");
                        assert_eq!(d.ask("7.2").answer_option, if alone { "" } else { "a" });
                        let sends = d.fake.w().sends.clone();
                        assert!(sends.iter().all(|(_, m)| !m.contains("Approve")));
                        // Nor does the dropped pick go on the newer ask, or come
                        // back as news once the line was read.
                        d.send(Msg::DbChanged);
                        assert_eq!(d.text().matches("was replaced by").count(), 1);
                        d.key("down");
                        d.sql("UPDATE decisions SET updated_at = 'x' WHERE id = '7.2'");
                        assert!(d.app.picks.is_empty(), "{}", d.view());
                        d.hides("was replaced by");
                        assert!(approvals(&d).is_empty());
                    }
                }
            }
        }
    }
}

#[test]
fn an_approve_given_here_is_open_for_twelve_hours() {
    if !pinned("late::an_approve_given_here_is_open_for_twelve_hours") {
        return;
    }
    let mut d = round("hours", (92, 29), &user());
    d.keys(&["enter", "enter", "a", "y", "a"]);
    assert!(approvals(&d).is_empty());
    d.key("enter");
    d.shows("sent 7.1");
    assert_eq!(approvals(&d), ["7.1"]);
    let given = d.ask("7.1").answered_at;
    for (hours, open) in [(11, true), (13, false)] {
        let at = store::parse_stamp(&given).map(|t| t - chrono::TimeDelta::hours(hours));
        let at = at.map(|t| t.to_rfc3339()).unwrap_or_default();
        d.sql(&format!(
            "UPDATE decisions SET answered_at = '{at}' WHERE id = '7.1'"
        ));
        assert_eq!(!approvals(&d).is_empty(), open, "{hours} hours, {at}");
    }
}

const BY_HIDDEN: &str = "7.1 was replaced by 9.1; nothing was sent for 7.1";

/// [`round`] plus `step`, an ask that the hidden push ask 9.1 waits for.
fn hidden(name: &str, size: (usize, usize), step: &str, sid: &str) -> Drv {
    let mut d = round(name, size, &user());
    let ask = question(step).replace("'s2', 'spec-s2'", &format!("'{sid}', 'spec-{sid}'"));
    let push = push_sql("9.1", "demo", "").replace("'s2', 'spec-s2'", "'s1', 'spec-s1'");
    let wait = "UPDATE decisions SET status = 'blocked', after_id = ";
    d.sql_all(&format!("{ask}{push}{wait}'{step}' WHERE id = '9.1';"));
    d.focus_on("#7");
    d
}

/// Another process answers the step, which opens 9.1.
fn opens(d: &Drv, step: &str) {
    d.db(|ib| {
        ib.record(step, Some("a"), None, "", None)?;
        ib.tell_waiting();
        Ok(())
    });
    assert_eq!(d.ask("9.1").status, "open");
}

fn nothing_approved(d: &Drv, what: &str) {
    let old = d.ask("7.1");
    assert_eq!(
        (&*old.status, &*old.replaced_by, &*old.answer_option),
        ("withdrawn", "9.1", ""),
        "{what}"
    );
    let new = d.ask("9.1");
    assert_eq!((&*new.status, &*new.answer_option), ("open", ""), "{what}");
    let sends = d.fake.w().sends.clone();
    assert!(
        sends.iter().all(|(_, m)| !m.contains("Approve")),
        "{sends:?}"
    );
}

#[test]
fn a_hidden_push_that_opens_replaces_the_question_on_screen() {
    if !pinned("late::a_hidden_push_that_opens_replaces_the_question_on_screen") {
        return;
    }
    for size in SIZES {
        // On screen, then picked and not sent.
        for keys in [&["enter", "enter"][..], &["enter", "enter", "a", "y"]] {
            let mut d = hidden(&format!("hidden-{}", keys.len()), size, "8.1", "s1");
            d.keys(keys);
            assert_eq!(d.app.picks.contains_key("7.1"), keys.len() == 4);
            opens(&d, "8.1");
            d.send(Msg::DbChanged);
            d.shows(BY_HIDDEN);
            d.fits("replaced on screen");
            d.shows("7.2");
            d.keys(&["down", "a", "enter"]);
            nothing_approved(&d, "refreshed");
            assert_eq!(d.ask("7.2").answer_option, "a", "{}", d.view());
        }
    }
}

#[test]
fn a_send_before_the_refresh_approves_nothing_for_a_hidden_push() {
    if !pinned("late::a_send_before_the_refresh_approves_nothing_for_a_hidden_push") {
        return;
    }
    for size in SIZES {
        let mut d = hidden("hidden-send", size, "8.1", "s1");
        d.keys(&["enter", "enter", "a", "y", "a"]);
        d.shows("Review: Send");
        assert!(d.app.picks.contains_key("7.1"), "{}", d.view());
        opens(&d, "8.1");
        d.key("enter");
        says_both(&d, BY_HIDDEN, "sent", "send");
        nothing_approved(&d, "send");
        d.send(Msg::DbChanged);
        says_both(&d, BY_HIDDEN, "sent", "after the refresh");
    }
}

#[test]
fn a_send_that_opens_the_hidden_push_itself_approves_nothing() {
    if !pinned("late::a_send_that_opens_the_hidden_push_itself_approves_nothing") {
        return;
    }
    for size in SIZES {
        let mut d = hidden("hidden-own", size, "6.1", "s2");
        d.keys(&["enter", "enter", "a", "a", "y", "a"]);
        d.shows("Review: Send");
        d.key("enter");
        assert_eq!(d.ask("6.1").answer_option, "a", "{}", d.view());
        says_both(&d, BY_HIDDEN, "sent", "own send");
        nothing_approved(&d, "own send");
        // An approve stored before its step is an answer already given.
        let mut d = hidden("hidden-own-after", size, "8.1", "s2");
        d.keys(&["enter", "enter", "a", "y", "a", "a"]);
        d.shows("Review: Send");
        d.key("enter");
        d.hides("was replaced by");
        assert_eq!(d.ask("7.1").answer_option, "a", "{}", d.view());
        assert_eq!(d.ask("9.1").status, "open");
    }
}
