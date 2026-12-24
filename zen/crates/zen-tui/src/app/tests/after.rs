//! An ask filed `--after` another: hidden until that one has run.

use super::*;

/// A manual step of s1 and the ask that waits for it, of s2.
const CHAIN: &str = "
INSERT INTO decisions (id, task, seq, session_id, session_name, question, kind, status, created_at, updated_at)
  VALUES ('7.1', '7', 1, 's1', 'spec-s1', 'Install the build', 'manual', 'open', '2026-12-01T11:00:00+00:00', '');
INSERT INTO decision_options VALUES ('7.1', 'a', 'Done'), ('7.1', 'b', 'Later');
INSERT INTO decisions (id, task, seq, session_id, session_name, question, status, after_id, created_at, updated_at)
  VALUES ('8.1', '8', 1, 's2', 'spec-s2', 'Does the new build start?', 'blocked', '7.1', '2026-12-01T11:00:00+00:00', '');";

fn chain(name: &str) -> Drv {
    let mut d = Drv::open(name, "");
    d.sql_all(CHAIN);
    d
}

#[test]
fn only_the_first_of_a_chain_shows_and_the_next_rings_when_it_opens() {
    if !pinned("after::only_the_first_of_a_chain_shows_and_the_next_rings_when_it_opens") {
        return;
    }
    let mut d = chain("after-shows");
    d.shows("#7");
    d.hides("#8");
    assert_eq!(d.app.snap.open.len(), 1);
    assert_eq!(d.fake.w().notices.len(), 1);
    // Time alone never opens it.
    d.pass(48 * 3600);
    d.hides("#8");
    assert_eq!(d.fake.w().notices.len(), 1);

    d.focus_on("#7");
    d.keys(&["enter", "enter", "a", "type:y", "enter"]);
    assert_eq!(d.ask("7.1").answer_option, "a", "{}", d.view());
    d.send(Msg::DbChanged);
    assert_eq!(d.ask("8.1").status, "open");
    d.shows("#8");
    let notices = d.fake.w().notices.clone();
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert!(format!("{:?}", notices[1]).contains("Does the new build start?"));
    let sends = d.fake.w().sends.clone();
    assert_eq!(sends.len(), 1, "{sends:?}");
}

#[test]
fn later_in_the_panel_tells_the_asker_of_the_hidden_ask() {
    if !pinned("after::later_in_the_panel_tells_the_asker_of_the_hidden_ask") {
        return;
    }
    let mut d = chain("after-later");
    d.focus_on("#7");
    d.keys(&["enter", "enter", "b", "enter"]);
    assert_eq!(d.ask("7.1").answer_option, "b", "{}", d.view());
    d.pass(120);
    let sends = d.fake.w().sends.clone();
    let told: Vec<_> = sends.iter().filter(|(to, _)| to == "s2").collect();
    assert_eq!(told.len(), 1, "{sends:?}");
    assert!(told[0].1.contains(
        "8.1 \"Does the new build start?\" stays hidden: \
         7.1 \"Install the build\" was answered \"Later\""
    ));
    d.hides("#8");
}

#[test]
fn the_panel_opens_what_an_older_build_left_blocked() {
    if !pinned("after::the_panel_opens_what_an_older_build_left_blocked") {
        return;
    }
    let mut d = chain("after-older");
    d.sql(
        "UPDATE decisions SET status = 'answered', answer_kind = 'pick', answer_option = 'a', \
         answered_at = '2026-12-01T11:30:00+00:00', delivery = 'sent' WHERE id = '7.1'",
    );
    d.pass(120);
    assert_eq!(d.ask("8.1").status, "open");
    d.shows("#8");
}

#[test]
fn a_task_thread_leaves_a_hidden_ask_out() {
    if !pinned("after::a_task_thread_leaves_a_hidden_ask_out") {
        return;
    }
    let mut d = chain("after-thread");
    d.sql("UPDATE decisions SET task = '7', seq = 2 WHERE id = '8.1'");
    let shown = |d: &Drv| d.db(|ib| ib.thread("7")).items.len();
    assert_eq!(shown(&d), 1);
    d.sql("UPDATE decisions SET status = 'open' WHERE id = '8.1'");
    assert_eq!(shown(&d), 2);
}

#[test]
fn a_pass_shows_who_could_not_be_told() {
    if !pinned("after::a_pass_shows_who_could_not_be_told") {
        return;
    }
    let mut d = chain("after-gone");
    d.fake.w().sessions.retain(|s| field(s, "id") != "s2");
    d.sql(
        "UPDATE decisions SET status = 'answered', answer_kind = 'pick', answer_option = 'b', \
         answered_at = '2026-12-01T11:30:00+00:00', delivery = 'sent' WHERE id = '7.1'",
    );
    d.pass(120);
    d.shows("spec-s2 was not told (");
    assert!(!d.app.flash.ok);
    let logged = d.db(|ib| zen_inbox::delivery::list(ib, true));
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(
        logged[0]
            .body
            .contains("8.1 \"Does the new build start?\" stays hidden")
    );
    assert!(d.fake.w().sends.is_empty());
}

#[test]
fn done_reaches_the_asker_though_it_opened_its_next_ask() {
    if !pinned("after::done_reaches_the_asker_though_it_opened_its_next_ask") {
        return;
    }
    let mut d = chain("after-same-task");
    d.sql(
        "UPDATE decisions SET task = '7', seq = 2, session_id = 's1', session_name = 'spec-s1' \
         WHERE id = '8.1'",
    );
    d.send(Msg::DbChanged);
    d.focus_on("#7");
    d.keys(&["enter", "enter", "a", "type:y", "enter"]);
    assert_eq!(d.ask("8.1").status, "open", "{}", d.view());
    let sends = d.fake.w().sends.clone();
    assert_eq!(sends.len(), 1, "{sends:?}");
    assert!(sends[0].1.contains("a: Done (confirmed)"), "{sends:?}");
    assert!(!sends[0].1.contains("Left open"), "{sends:?}");
    assert_eq!(d.ask("7.1").delivery, "sent");
}

#[test]
fn both_answers_of_a_send_go_though_one_opened_the_next_ask() {
    if !pinned("after::both_answers_of_a_send_go_though_one_opened_the_next_ask") {
        return;
    }
    for kind in ["manual", ""] {
        let mut d = Drv::open(&format!("after-both-{kind}"), "");
        let ask = |seq: u8, kind: &str, status: &str, after: &str| {
            format!(
                "INSERT INTO decisions (id, task, seq, session_id, session_name, question, kind, status, after_id, created_at, updated_at) \
                 VALUES ('7.{seq}', '7', {seq}, 's1', 'spec-s1', 'Step {seq}?', '{kind}', '{status}', '{after}', '2026-12-01T11:00:00+00:00', ''); \
                 INSERT INTO decision_options VALUES ('7.{seq}', 'a', 'Done'), ('7.{seq}', 'b', 'Later');"
            )
        };
        d.sql_all(
            &[
                ask(1, "", "open", ""),
                ask(2, kind, "open", ""),
                ask(3, "", "blocked", "7.2"),
            ]
            .concat(),
        );
        d.focus_on("#7");
        d.keys(&["enter", "enter", "a", "a"]);
        if kind == "manual" {
            d.key("type:y");
        }
        d.shows("Review: Send");
        d.key("enter");
        assert_eq!(d.ask("7.3").status, "open", "{}", d.view());
        let sent = ["7.1", "7.2"].map(|id| d.ask(id).delivery);
        assert_eq!(sent, ["sent", "sent"], "{kind}: {}", d.view());
        assert_eq!(d.fake.w().sends.len(), 1);
    }
}
