use super::*;

/// Changes one session as agent-manager would report it.
fn set(d: &mut Drv, id: &str, key: &str, value: Option<Value>) {
    for s in d
        .fake
        .w()
        .sessions
        .iter_mut()
        .filter(|s| field(s, "id") == id)
    {
        match &value {
            Some(v) => s.insert(key.into(), v.clone()),
            None => s.remove(key),
        };
    }
    d.send(Msg::SessionsChanged);
}

fn setting(d: &Drv, id: &str, key: &str) -> String {
    let s: Sessions = Some(d.fake.w().sessions.clone());
    zen_inbox::am::find(&s, id).map_or(String::new(), |s| field(s, key).into())
}

fn locked() -> Access {
    Access {
        reason: "CLAUDECODE is set".into(),
        ..Access::default()
    }
}

#[test]
fn effort_is_not_behind_the_yolo_guard() {
    if !pinned("ported::effort_is_not_behind_the_yolo_guard") {
        return;
    }
    let mut d = Drv::new("yolo-guard", "rich", 92, 29, &locked());
    d.fake.w().verdict = Some((Cockpit::Refused, "not the cockpit".into()));
    d.keys(&["S", "y"]);
    d.hides("Enable YOLO");
    let asked = d.fake.w().verified;
    d.keys(&["e", "enter"]);
    assert_eq!(setting(&d, "c1", "effort"), "low");
    assert_eq!(d.fake.w().verified, asked);
}

#[test]
fn a_setting_screen_refuses_a_session_it_cannot_change() {
    if !pinned("ported::a_setting_screen_refuses_a_session_it_cannot_change") {
        return;
    }
    for (key, value, want) in [
        ("running", Some(json!(false)), "not running"),
        ("agent_session_id", Some(json!("")), "no conversation"),
        ("yolo", None, "Update agent-manager"),
        (
            "tool",
            Some(json!("other")),
            "YOLO is unavailable for other",
        ),
    ] {
        let mut d = Drv::open("refusals", "rich");
        d.key("S");
        set(&mut d, "c1", key, value);
        d.key("y");
        d.shows(want);
        d.hides("Enable YOLO");
    }
}

#[test]
fn a_waiting_setting_is_replaced_cancelled_or_dropped() {
    if !pinned("ported::a_waiting_setting_is_replaced_cancelled_or_dropped") {
        return;
    }
    let mut d = Drv::open("pending", "rich");
    // The list's cursor returns to the top after each choice.
    d.keys(&["S", "down", "e", "enter", "down", "e", "down", "enter"]);
    d.shows("effort max · waits for idle");
    d.hides("effort low");
    d.keys(&["down", "x"]);
    d.shows("cancelled effort max");
    d.hides("waits for idle");
    d.keys(&["e", "enter"]);
    d.shows("effort low · waits for idle");
    set(&mut d, "s1", "running", Some(json!(false)));
    d.shows("dropped: spec-s1 is not running");
    set(&mut d, "s1", "running", Some(json!(true)));
    set(&mut d, "s1", "status", Some(json!("idle")));
    assert_eq!(setting(&d, "s1", "effort"), "high");
}

#[test]
fn a_waiting_setting_is_dropped_on_a_refusal_that_is_not_busy() {
    if !pinned("ported::a_waiting_setting_is_dropped_on_a_refusal_that_is_not_busy") {
        return;
    }
    let mut d = Drv::open("refused-setting", "rich");
    d.keys(&["S", "down", "e", "enter"]);
    d.fake.w().refuses = "refused: conversation changed".into();
    set(&mut d, "s1", "status", Some(json!("idle")));
    d.shows("refused: conversation changed");
    d.hides("waits for idle");
    d.fake.w().refuses.clear();
    d.pass(60);
    assert_eq!(setting(&d, "s1", "effort"), "high");
}

#[test]
fn a_restart_that_did_not_take_the_setting_says_so() {
    if !pinned("ported::a_restart_that_did_not_take_the_setting_says_so") {
        return;
    }
    let mut d = Drv::open("unverified", "rich");
    d.fake.w().keeps = true;
    d.keys(&["S", "e", "enter"]);
    d.shows("Could not verify effort change for chief");
}

#[test]
fn a_session_gone_while_yolo_is_verified_changes_nothing() {
    if !pinned("ported::a_session_gone_while_yolo_is_verified_changes_nothing") {
        return;
    }
    for before in [&["S"][..], &["S", "y", "down", "enter"][..]] {
        let mut d = Drv::new("yolo-gone", "rich", 92, 29, &cockpit());
        d.keys(before);
        d.app
            .update(Msg::Term(Event::Key(KeyCode::Char('y').into())));
        let check: Vec<Cmd> = std::mem::take(&mut d.app.out);
        d.fake.w().sessions.retain(|s| field(s, "id") != "c1");
        d.send(Msg::SessionsChanged);
        d.app.out.extend(check);
        d.settle();
        d.hides("Enable YOLO");
        d.hides("YOLO enabled");
    }
}

#[test]
fn a_waiting_yolo_is_dropped_when_the_check_fails_at_apply() {
    if !pinned("ported::a_waiting_yolo_is_dropped_when_the_check_fails_at_apply") {
        return;
    }
    let mut d = Drv::new("yolo-apply", "rich", 92, 29, &cockpit());
    set(&mut d, "c1", "status", Some(json!("working")));
    d.keys(&["S", "y", "down", "enter", "y"]);
    d.shows("waits for idle");
    d.fake.w().verdict = Some((Cockpit::Unknown, "timeout".into()));
    set(&mut d, "c1", "status", Some(json!("idle")));
    d.shows("cockpit check failed: timeout; try again");
    d.hides("waits for idle");
    assert!(d.app.is_user());
    assert!(
        !d.fake
            .w()
            .sessions
            .iter()
            .any(|s| s.get("yolo") == Some(&json!(true)))
    );
}

#[test]
fn a_run_command_is_copied_exactly_even_from_a_locked_panel() {
    if !pinned("ported::a_run_command_is_copied_exactly_even_from_a_locked_panel") {
        return;
    }
    let cmd = r#"STAGE=prod just deploy --only "a b" && echo 'x  y' `date` | tee out.log --so-long-that-it-must-wrap-across-lines=yes"#;
    for access in [user(), locked()] {
        let mut d = Drv::new("run-copy", "rich", 92, 29, &access);
        d.db(|ib| {
            ib.exec(
                "UPDATE prod_actions SET cmd = ?1 WHERE decision_id = '680.2'",
                [cmd],
            )
        });
        d.send(Msg::DbChanged);
        d.focus_on("#680 ");
        d.keys(&["enter", "enter", "right", "y", "1"]);
        let copied = d.copied.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(copied, [cmd]);
    }
}

#[test]
fn y_copies_only_the_block_that_was_named() {
    if !pinned("ported::y_copies_only_the_block_that_was_named") {
        return;
    }
    let mut d = Drv::open("yank", "rich");
    d.focus_on("#926");
    d.keys(&["enter", "enter"]);
    let copied = |d: &Drv| d.copied.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for keys in [["y", "3"], ["y", "0"]] {
        d.keys(&keys);
        assert!(copied(&d).is_empty(), "{keys:?}");
    }
    // Another key ends the wait and does its own job.
    d.keys(&["y", "v", "esc", "1"]);
    assert!(copied(&d).is_empty());
    d.keys(&["esc", "esc"]);
    d.focus_on("#570 ");
    d.keys(&["enter", "enter"]);
    d.keys(&["y", "1"]);
    assert!(copied(&d).is_empty());
}

#[test]
fn chief_status_stops_being_asked_after_three_misses() {
    if !pinned("ported::chief_status_stops_being_asked_after_three_misses") {
        return;
    }
    let mut d = Drv::open("misses", "rich");
    d.fake.w().chief_status = String::new();
    d.keys(&["c", "type:hi", "ctrl+d"]);
    let status = |d: &Drv| d.db(|ib| ib.chats(""))[0].status.clone();
    d.pass(15);
    assert_eq!(status(&d), "queued");
    for _ in 0..3 {
        d.pass(15);
    }
    // Given up: a later answer from agent-manager changes nothing.
    d.fake.w().chief_status = "delivered".into();
    d.pass(15);
    assert_eq!(status(&d), "sent");
}

#[test]
fn a_prod_ask_arriving_does_not_move_the_cursor_off_its_row() {
    if !pinned("ported::a_prod_ask_arriving_does_not_move_the_cursor_off_its_row") {
        return;
    }
    let mut d = Drv::open("cursor", "rich");
    d.focus_on("#570");
    let row = |d: &Drv| d.app.list_rows()[d.app.cursor].label.clone();
    let before = row(&d);
    d.sql(
        "INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, status, created_at, updated_at) \
         VALUES ('999.1', '999', 1, 0, 's2', 'spec-s2', 'push?', 'open', '2026-12-01T09:00:00+00:00', '2026-12-01T09:00:00+00:00')",
    );
    d.sql("INSERT INTO prod_actions (decision_id, action, repo, branch, sha) VALUES ('999.1', 'push', 'r', 'main', 'a')");
    assert_eq!(row(&d), before);
}
