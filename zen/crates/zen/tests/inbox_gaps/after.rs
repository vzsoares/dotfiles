//! `ask --after`: an ask stays hidden until the ask it waits for has run.

use zen_inbox::store::Inbox;

use super::*;

const LATER: &str = "2026-11-11T08:00:00Z";

impl Sandbox {
    /// Files an ask of `task` as session `who`.
    fn file(&self, who: &str, task: &str, q: &str, more: &[&str]) -> String {
        self.run(who, &[&["ask", task, "-q", q][..], more].concat())
    }

    fn after(&self, step: &str) -> String {
        self.file("s1", "9", "Did it work?", &["--after", step])
    }

    fn status(&self, id: &str) -> String {
        self.rows(&format!("SELECT status FROM decisions WHERE id = '{id}'"))
            .concat()
    }

    /// Answers as the user's panel does, without the send that follows.
    fn panel(&self, id: &str, letter: &str) {
        let ib = Inbox::open(&self.path("zen-flow.db")).expect("open inbox");
        ib.user.store(true, std::sync::atomic::Ordering::Relaxed);
        ib.record(id, Some(letter), None, "", None).expect(id);
        self.sql(&format!(
            "UPDATE decisions SET answered_at = '{T1}', delivery = 'sent' WHERE id = '{id}'"
        ));
    }

    fn fails(&self, who: &str, args: &[&str]) -> (Option<i32>, String) {
        let o = self.run_at(who, NOW, args);
        let text = String::from_utf8_lossy(&o.stderr).trim().to_owned();
        assert!(!o.status.success(), "{args:?}: {text}");
        (o.status.code(), text)
    }

    fn pass(&self, now: &str) -> String {
        let o = self.run_at("", now, &["retry", "--waiting"]);
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }

    fn told(&self) -> String {
        self.lines("bodies").join("\n")
    }

    /// `step` can no longer run: `b` stays hidden and its asker hears why, once.
    fn never(&self, b: &str, why: &str) {
        assert_eq!(self.status(b), "blocked");
        self.pass(NOW);
        self.pass(NOW);
        let told = self.told();
        assert_eq!(told.matches("stays hidden").count(), 1, "{told}");
        assert!(told.contains(why), "{told}");
        assert!(told.contains(&format!(
            "Withdraw {b}; if it is still needed, file it again"
        )));
        let list = self.run("s1", &["list"]).replace("\n    ", " ");
        assert!(list.contains("it never opens: "), "{list}");
    }
}

#[test]
fn a_plain_step_opens_what_waits_for_it_when_answered() {
    let s = Sandbox::new("after-plain");
    let a = s.file("s1", "7", "Which name?", &["-o", "Red", "-o", "Blue"]);
    let filed = s.run_at("s1", NOW, &["ask", "8", "-q", "Is it red?", "--after", &a]);
    assert_eq!(String::from_utf8_lossy(&filed.stdout), "8.1\n");
    assert_eq!(
        String::from_utf8_lossy(&filed.stderr),
        "zen-inbox: 8.1 waits for 7.1: \"Is it red?\" comes after \"Which name?\"; hidden until then\n"
    );
    let list = s.run("s1", &["list"]);
    assert!(list.contains("· 1 open ·"), "{list}");
    assert!(!list.contains("#8"), "{list}");
    assert!(list.replace("\n    ", " ").contains("8.1 waits for 7.1: "));
    let json: serde_json::Value =
        serde_json::from_str(&s.run("s1", &["list", "--json"])).expect("json");
    let of = |k: &str| json[1][k].as_str().unwrap_or_default().to_owned();
    assert_eq!(
        [of("id"), of("status"), of("after_id"), of("after_question")],
        ["8.1", "blocked", "7.1", "Which name?"]
    );
    let show = s.run("s1", &["show", "8.1"]);
    assert!(
        show.starts_with("8.1  [blocked until 7.1 has run]"),
        "{show}"
    );
    assert!(show.contains("8.1 waits for 7.1: \"Is it red?\""), "{show}");
    s.run("", &["answer", &a, "a"]);
    assert_eq!(s.status("8.1"), "open");
    assert!(s.run("s1", &["list"]).contains("#8"));
    assert_eq!(s.lines("sends"), ["s1"]);
}

#[test]
fn a_manual_step_runs_on_done_and_never_on_later() {
    let s = Sandbox::new("after-manual");
    let a = s.file("s1", "7", "Install it", &["--manual"]);
    let b = s.after(&a);
    s.panel(&a, "a");
    assert_eq!(s.status(&b), "open");
    let c = s.file("s1", "7", "Install it again", &["--manual"]);
    let d = s.after(&c);
    s.run("", &["answer", &c, "b"]);
    s.never(&d, "7.2 \"Install it again\" was answered \"Later\"");
}

#[test]
fn an_agent_runs_step_runs_when_its_asker_says_so_after_approve() {
    let s = Sandbox::new("after-ran");
    let a = s.file("s1", "9", "Install the build?", &["--agent-runs"]);
    let b = s.after(&a);
    let ran = ["ran", a.as_str()];
    let open = "zen-inbox: 9.1 is not answered yet. End your turn: the answer arrives as a \
                message. If it approves, run the step, then call zen-inbox ran 9.1";
    assert_eq!(s.fails("s1", &ran), (Some(1), open.into()));
    s.run("", &["answer", &a, "a"]);
    // The same session and task: the blocked ask does not hold the approval back.
    assert_eq!(s.lines("sends"), ["s1"]);
    assert!(s.told().contains("Approve: an agent runs it"));
    assert_eq!(s.status(&b), "blocked");
    assert_eq!(s.pass(NOW), "nothing waiting");
    for who in ["c1", ""] {
        let (code, e) = s.fails(who, &ran);
        assert_eq!(code, Some(1));
        assert!(e.contains("only its asker reports the run"), "{e}");
    }
    assert_eq!(s.status(&b), "blocked");
    assert_eq!(s.run("s1", &ran), "9.1 has run\nopened 9.2: Did it work?");
    assert_eq!(s.status(&b), "open");
    assert_eq!(s.run("s1", &ran), "9.1 was already reported as run");
    assert_eq!(s.lines("sends"), ["s1"]);
}

#[test]
fn ran_takes_only_an_approved_agent_runs_ask() {
    let s = Sandbox::new("after-ran-refused");
    let plain = s.ask("7");
    let prod = s.approved("push");
    let later = s.file("s1", "7", "Install it?", &["--agent-runs"]);
    s.run("", &["answer", &later, "b"]);
    let words = s.file("s1", "7", "Install it?", &["--agent-runs"]);
    s.run("", &["answer", &words, "--text", "sure, approve"]);
    let gone = s.file("s1", "7", "Install it?", &["--agent-runs"]);
    s.run("s1", &["withdraw", &gone]);
    for (id, why) in [
        (&plain, "7.1 is not an --agent-runs ask"),
        (
            &prod,
            "796.1 is a prod ask: ran does not apply to it. Its run is recorded by itself when \
             its approval is used",
        ),
        (&later, "7.2 was answered \"Later\", not approved"),
        (&words, "7.3 was answered in words, not approved"),
        (&gone, "7.4 is withdrawn"),
    ] {
        let want = (Some(1), format!("zen-inbox: {why}"));
        assert_eq!(s.fails("s1", &["ran", id]), want);
    }
}

#[test]
fn an_agent_runs_step_the_user_took_over() {
    let s = Sandbox::new("after-user-ran");
    let own = ["--agent-runs", "-o", "Approve", "-o", "I'll do it myself"];
    let a = s.file("s1", "7", "Install it?", &own);
    let b = s.after(&a);
    // The panel's mark that the user ran it counts at the answer.
    s.sql(&format!(
        "UPDATE decisions SET confirmed_at = '{T1}' WHERE id = '{a}'"
    ));
    s.run("", &["answer", &a, "b"]);
    assert_eq!(s.status(&b), "open");
    assert_eq!(s.run("s1", &["ran", &a]), "7.1 was already reported as run");
    let c = s.file("s1", "7", "Install it?", &own);
    let d = s.after(&c);
    s.run("", &["answer", &c, "b"]);
    s.never(&d, "7.2 \"Install it?\" was answered \"I'll do it myself\"");
}

#[test]
fn a_prod_step_runs_when_its_approval_is_used() {
    for action in ["push", "deploy", "run"] {
        let s = Sandbox::new(&format!("after-prod-{action}"));
        let bound: &[&str] = if action == "run" {
            &["--repo", "r", "--cmd", "just migrate"]
        } else {
            &["--repo", "r", "--branch", "main", "--sha", SHA]
        };
        let a = s.run("s1", &[&["ask", "7", "--prod", action][..], bound].concat());
        let b = s.after(&a);
        s.panel(&a, "a");
        assert_eq!(s.status(&b), "blocked", "{action}");
        let used = [
            &["approval", "use", "--match", "--action", action][..],
            bound,
        ]
        .concat();
        s.run("s1", &used);
        assert_eq!(s.status(&b), "open", "{action}");
    }
}

#[test]
fn a_release_step_runs_when_its_push_goes_out() {
    let s = Sandbox::new("after-release");
    let a = s.approved("release");
    let b = s.after(&a);
    let mut used = BOUND;
    used[1] = "release";
    s.run("s1", &[&["approval", "use", &a][..], &used].concat());
    assert_eq!(s.status(&b), "blocked");
    s.run("s1", &[&["approval", "push", &a][..], &used[2..]].concat());
    assert_eq!(s.status(&b), "open");
}

#[test]
fn a_step_that_ran_already_opens_the_ask_at_once() {
    let s = Sandbox::new("after-already");
    let a = s.ask("7");
    s.run("", &["answer", &a, "a"]);
    let o = s.run_at("s1", NOW, &["ask", "8", "-q", "Next?", "--after", &a]);
    assert_eq!(String::from_utf8_lossy(&o.stderr), "");
    assert_eq!(s.status("8.1"), "open");
}

#[test]
fn a_step_refused_withdrawn_or_out_of_time_never_opens_the_ask() {
    let s = Sandbox::new("after-hold");
    let push = prod_ask("7", "push", ["r", "main", SHA]);
    let a = s.run("s1", &push);
    let b = s.after(&a);
    s.panel(&a, "b");
    s.never(&b, "was answered \"Hold\"");

    let s = Sandbox::new("after-withdrawn");
    let a = s.ask("7");
    let b = s.after(&a);
    let o = s.run_at("s1", NOW, &["withdraw", &a]);
    // The asker did it itself: it reads the line here, not in a message.
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(e.contains("9.1 \"Did it work?\" stays hidden: 7.1 \"Ship it?\" was withdrawn"));
    assert!(s.lines("sends").is_empty());
    assert_eq!(s.status(&b), "blocked");

    let s = Sandbox::new("after-expired");
    let a = s.run("s1", &push);
    let b = s.after(&a);
    s.panel(&a, "a");
    assert_eq!(s.pass(NOW), "nothing waiting");
    s.pass(LATER);
    assert_eq!(s.status(&b), "blocked");
    let told = s.told();
    assert!(told.contains("an approval lasts 12 hours"), "{told}");
    assert_eq!(s.lines("sends"), ["s1"]);
}

#[test]
fn an_asker_that_is_down_hears_it_once_it_is_back() {
    let s = Sandbox::new("after-down");
    let a = s.ask("7");
    let b = s.after(&a);
    let down = SESSIONS.replace(r#""running":true},"#, r#""running":false},"#);
    fs::write(s.path("sessions.json"), down).expect("write sessions");
    s.run("c1", &["withdraw", &a, "--force"]);
    assert!(s.lines("sends").is_empty());
    fs::write(s.path("sessions.json"), SESSIONS).expect("write sessions");
    s.never(&b, "was withdrawn");
}

#[test]
fn a_replaced_step_points_at_its_replacement() {
    let s = Sandbox::new("after-replaced");
    let a = s.run("s1", &prod_ask("7", "push", ["r", "main", SHA]));
    let b = s.after(&a);
    let new = s.run("c1", &prod_ask("8", "push", ["r", "main", SHA2]));
    s.never(&b, "file it again with --after 8.1");
    assert!(s.told().contains("was replaced by 8.1 \"push r main@"));
    let (code, e) = s.fails("s1", &["ask", "9", "-q", "Ok?", "--after", &a]);
    assert_eq!(code, Some(1));
    assert!(e.ends_with(&format!("use --after {new}")), "{e}");
}

#[test]
fn a_step_that_cannot_run_is_refused_at_filing() {
    let s = Sandbox::new("after-refused");
    let filed = |step: &str| s.fails("s1", &["ask", "9", "-q", "Ok?", "--after", step]);
    assert_eq!(filed("7.9"), (Some(1), "zen-inbox: no decision 7.9".into()));
    // An ask cannot wait for itself: its ID is not there yet.
    assert_eq!(filed("9.1"), (Some(1), "zen-inbox: no decision 9.1".into()));
    assert_eq!(filed("").0, Some(2));
    let a = s.ask("7");
    s.run("s1", &["withdraw", &a]);
    let later = s.file("s1", "7", "Do it", &["--manual"]);
    s.run("", &["answer", &later, "b"]);
    let odd = ["--agent-runs", "-o", "Run it", "-o", "Later"];
    let odd = s.file("s1", "7", "Do it?", &odd);
    let old = s.approved("deploy");
    s.sql(&format!(
        "UPDATE decisions SET answered_at = '2026-11-09T11:00:00+00:00' WHERE id = '{old}'"
    ));
    for (id, why) in [
        (&a, "was withdrawn"),
        (&later, "was answered \"Later\""),
        (&odd, "has no option that starts with Approve"),
        (&old, "an approval lasts 12 hours"),
    ] {
        let (code, e) = filed(id);
        assert_eq!(code, Some(1));
        assert!(e.contains("would never open") && e.contains(why), "{e}");
    }
    assert!(
        s.rows("SELECT id FROM decisions WHERE task = '9'")
            .is_empty()
    );
}

#[test]
fn a_chain_opens_one_step_at_a_time() {
    let s = Sandbox::new("after-chain");
    let a = s.file("s1", "9", "Install?", &["--agent-runs"]);
    let b = s.file("s1", "9", "Install two?", &["--agent-runs", "--after", &a]);
    let c = s.after(&b);
    let twin = s.after(&a);
    let states = || [&a, &b, &c, &twin].map(|id| s.status(id)).join(" ");
    assert_eq!(states(), "open blocked blocked blocked");
    s.run("", &["answer", &a, "a"]);
    s.run("s1", &["ran", &a]);
    assert_eq!(states(), "answered open blocked open");
    s.run("", &["answer", &twin, "--text", "yes"]);
    s.run("", &["answer", &b, "a"]);
    assert_eq!(s.status(&c), "blocked");
    s.run("s1", &["ran", &b]);
    assert_eq!(states(), "answered answered open answered");
}

#[test]
fn a_chain_that_breaks_tells_every_asker() {
    let s = Sandbox::new("after-chain-breaks");
    let a = s.ask("7");
    let b = s.file("s1", "8", "Two?", &["--after", &a]);
    let c = s.file("c1", "9", "Three?", &["--after", &b]);
    s.run("", &["withdraw", &a, "--force"]);
    let mut sends = s.lines("sends");
    sends.sort();
    assert_eq!(sends, ["c1", "s1"]);
    assert!(s.told().contains(&format!(
        "{c} \"Three?\" stays hidden: {a} \"Ship it?\" was withdrawn, so {b} \"Two?\" never opens"
    )));
}

#[test]
fn a_circle_is_refused_and_never_opens() {
    let s = Sandbox::new("after-circle");
    let a = s.ask("7");
    let b = s.after(&a);
    s.sql(&format!(
        "UPDATE decisions SET status = 'blocked', after_id = '{b}' WHERE id = '{a}'"
    ));
    let (code, e) = s.fails("s1", &["ask", "9", "-q", "Ok?", "--after", &b]);
    assert_eq!(code, Some(1));
    assert!(e.contains("waits for itself"), "{e}");
    s.pass(NOW);
    assert_eq!([s.status(&a), s.status(&b)], ["blocked", "blocked"]);
}

#[test]
fn a_blocked_ask_can_be_withdrawn_and_amended_but_not_answered() {
    let s = Sandbox::new("after-edit");
    let a = s.ask("7");
    let b = s.after(&a);
    s.run("s1", &["amend", &b, "-q", "Did it really work?"]);
    let file = s.path("shot.png");
    fs::write(&file, "one").expect("write file");
    s.run("s1", &["attach", &b, file.to_str().expect("utf-8 path")]);
    assert_eq!(s.status(&b), "blocked");
    let refused = format!("zen-inbox: {b} is blocked until {a} has run");
    for call in [&["answer", &b, "--text", "yes"][..], &["resolve", &b]] {
        assert_eq!(s.fails("", call), (Some(1), refused.clone()));
    }
    let (_, e) = s.fails("s1", &["delete", &b]);
    assert!(e.contains("withdraw it first"), "{e}");
    s.run("", &["answer", &a, "a"]);
    let show = s.run("s1", &["show", &b]);
    assert!(show.contains("Did it really work?"), "{show}");

    let c = s.ask("7");
    let d = s.after(&c);
    s.run("s1", &["withdraw", &d]);
    s.run("", &["answer", &c, "a"]);
    assert_eq!(s.status(&d), "withdrawn");
}

#[test]
fn a_step_that_an_ask_waits_for_is_not_deleted() {
    let s = Sandbox::new("after-delete");
    let a = s.ask("7");
    let b = s.after(&a);
    s.run("s1", &["withdraw", &a]);
    let (_, e) = s.fails("s1", &["delete", &a]);
    assert!(e.contains(&format!("withdraw {b} first")), "{e}");
    s.run("s1", &["withdraw", &b]);
    s.run("s1", &["delete", &a]);
}

#[test]
fn a_hidden_approval_is_not_usable_and_its_time_starts_at_the_answer() {
    let s = Sandbox::new("after-hours");
    let a = s.ask("7");
    let mut call = prod_ask("8", "deploy", ["r", "main", SHA]);
    call.extend(["--after", &a]);
    let b = s.run("s1", &call);
    let mut bound = BOUND;
    bound[1] = "deploy";
    let take = [&["approval", "use", &b][..], &bound].concat();
    let refused = format!("zen-inbox: approval {b}: blocked until {a} has run");
    assert_eq!(s.fails("s1", &take), (Some(1), refused));
    // 20 hours hidden, then an hour from answer to use.
    let o = s.run_at("", LATER, &["answer", &a, "a"]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(
        s.rows("SELECT created_at FROM decisions WHERE id = '8.1'"),
        ["2026-11-11T08:00:00+00:00"]
    );
    s.panel(&b, "a");
    s.sql("UPDATE decisions SET answered_at = '2026-11-11T08:30:00+00:00' WHERE id = '8.1'");
    let o = s.run_at("s1", "2026-11-11T09:30:00Z", &take);
    assert!(o.status.success(), "{o:?}");
}

#[test]
fn a_hidden_push_ask_replaces_the_open_one_only_when_it_opens() {
    let s = Sandbox::new("after-push");
    let push = |who: &str, task: &str, sha: &str, more: &[&str]| {
        let mut call = prod_ask(task, "push", ["r", "main", sha]);
        call.extend(more);
        s.run(who, &call)
    };
    let step = s.ask("7");
    let old = push("c1", "8", SHA, &["--context", "force push over 1234"]);
    push(
        "s1",
        "9",
        SHA,
        &["--context", "Tests pass.", "--after", &step],
    );
    assert_eq!(s.status(&old), "open");
    s.run("", &["answer", &step, "a"]);
    assert_eq!(s.rows(STATES)[1..], ["8.1 withdrawn 9.1", "9.1 open "]);
    assert_eq!(
        s.rows("SELECT context FROM decisions WHERE id = '9.1'"),
        ["force push over 1234\nReplaces 8.1 (#8)\nTests pass."]
    );
    assert!(s.told().contains("8.1 was replaced by 9.1"));

    // One filed later for a newer commit wins over the one that was hidden.
    let step = s.ask("7");
    let hidden = push("s1", "9", SHA2, &["--after", &step]);
    let newer = push("s1", "9", SHA3, &[]);
    s.run("", &["answer", &step, "a"]);
    assert_eq!(s.status(&hidden), "withdrawn");
    assert_eq!(s.status(&newer), "open");
    assert!(
        s.told()
            .contains(&format!("{hidden} was replaced by {newer}"))
    );
}

#[test]
fn an_answer_and_a_run_at_once_open_the_ask_once() {
    let s = Sandbox::new("after-race");
    let a = s.file("s1", "7", "Install?", &["--agent-runs"]);
    let b = s.after(&a);
    s.run("", &["answer", &a, "a"]);
    let runs: Vec<_> = (0..6)
        .map(|_| ("s1".to_owned(), args(&["ran", &a])))
        .collect();
    let outs = s.race(&runs);
    assert_eq!(codes(&outs), [0; 6]);
    let opened = outs
        .iter()
        .filter(|o| String::from_utf8_lossy(&o.stdout).contains("opened 9.1"));
    assert_eq!(opened.count(), 1);
    assert_eq!(
        s.rows(&format!("SELECT rev || '' FROM decisions WHERE id = '{b}'")),
        ["1"]
    );
}

const REFUSED: &str = "SELECT recipient_name || ': ' || body FROM delivery_log \
                       WHERE state = 'open' ORDER BY id";

#[test]
fn an_asker_that_is_gone_leaves_the_message_in_delivery() {
    let gone = r#"[{"id":"c1","name":"chief","status":"idle","running":true}]"#;
    let shared = r#"[{"id":"s8","name":"spec-s1","status":"idle","running":true},
{"id":"s9","name":"spec-s1","status":"idle","running":true}]"#;
    for (name, sessions, why) in [
        ("gone", gone, "session s1 is gone"),
        ("shared", shared, "2 live sessions named spec-s1: s8, s9"),
    ] {
        // By the command that closed the step.
        let s = Sandbox::new(&format!("after-{name}-cli"));
        let a = s.ask("7");
        let b = s.after(&a);
        fs::write(s.path("sessions.json"), sessions).expect("write sessions");
        let o = s.run_at("c1", NOW, &["withdraw", &a, "--force"]);
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(e.contains(&format!("spec-s1 was not told ({why}")), "{e}");
        let logged = s.rows(REFUSED).join("\n");
        let want = format!("spec-s1: [zen-inbox] {b} \"Did it work?\" stays hidden: {a}");
        assert!(logged.starts_with(&want), "{logged}");
        assert_eq!(s.pass(NOW), "nothing waiting");

        // By a pass, for a step that closed without one.
        let s = Sandbox::new(&format!("after-{name}-pass"));
        let a = s.file("s1", "7", "Install it", &["--manual"]);
        s.after(&a);
        s.panel(&a, "b");
        fs::write(s.path("sessions.json"), sessions).expect("write sessions");
        let o = s.run_at("", NOW, &["retry", "--waiting"]);
        assert_eq!(o.status.code(), Some(3), "{o:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains(why), "{o:?}");
        assert_eq!(s.pass(NOW), "nothing waiting");
        assert_eq!(s.rows(REFUSED).len(), 1);
        assert!(s.lines("sends").is_empty());
    }
}

const ON_TIME: &str = "2026-11-10T23:59:00Z";

#[test]
fn an_approved_step_nobody_reports_is_told_after_12_hours() {
    let s = Sandbox::new("after-unreported");
    let a = s.file("s1", "7", "Install it?", &["--agent-runs"]);
    let b = s.file("c1", "8", "Start it?", &["--agent-runs", "--after", &a]);
    let c = s.file("c1", "9", "Did it work?", &["--after", &b]);
    s.run("", &["answer", &a, "a"]);
    assert!(
        s.told()
            .contains("a: Approve: an agent runs it; then run: zen-inbox ran 7.1")
    );
    assert_eq!(s.pass(ON_TIME), "nothing waiting");
    s.pass(LATER);
    s.pass(LATER);
    assert_eq!(s.lines("sends"), ["s1", "c1", "c1"]);
    let why = "7.1 \"Install it?\" was approved 12 h ago and nobody reported that it ran. \
               If it ran, spec-s1 calls zen-inbox ran 7.1. \
               If it has not run yet, leave it: ran still opens";
    for hidden in ["8.1 \"Start it?\"", "9.1 \"Did it work?\""] {
        let want = format!("[zen-inbox] {hidden} stays hidden: {why} {}.", &hidden[..3]);
        assert!(s.told().contains(&want), "{}", s.told());
    }
    let o = s.run_at("c1", LATER, &["list"]);
    let list = String::from_utf8_lossy(&o.stdout).replace("\n    ", " ");
    assert!(list.contains("nobody reported that it ran"), "{list}");
    assert!(!list.contains("never opens"), "{list}");
    assert_eq!([s.status(&b), s.status(&c)], ["blocked", "blocked"]);

    // Reporting it late still opens what waits, and a new reason is told anew.
    let o = s.run_at("s1", LATER, &["ran", &a]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "7.1 has run\nopened 8.1: Start it?\n"
    );
    assert_eq!(s.pass(LATER), "nothing waiting");
    s.run("", &["withdraw", &b, "--force"]);
    assert_eq!(s.told().matches("9.1 \"Did it work?\" stays").count(), 2);
    assert!(s.told().contains("8.1 \"Start it?\" was withdrawn"));
}

#[test]
fn an_unreported_step_with_a_gone_asker_goes_to_delivery() {
    let s = Sandbox::new("after-unreported-gone");
    let a = s.file("s1", "7", "Install it?", &["--agent-runs"]);
    s.after(&a);
    s.run("", &["answer", &a, "a"]);
    fs::write(s.path("sessions.json"), "[]").expect("write sessions");
    s.pass(LATER);
    let logged = s.rows(REFUSED).join("\n");
    assert!(logged.contains("nobody reported that it ran"), "{logged}");
}

#[test]
fn an_approve_names_ran_only_when_an_ask_waits_for_it() {
    let s = Sandbox::new("after-hint");
    for (letter, waits) in [("a", false), ("b", true), ("a", true)] {
        let a = s.file("s1", "7", "Install it?", &["--agent-runs"]);
        if waits {
            s.after(&a);
        }
        s.run("", &["answer", &a, letter]);
        let hint = format!("then run: zen-inbox ran {a}");
        assert_eq!(s.told().contains(&hint), waits && letter == "a", "{a}");
    }
    assert_eq!(s.told().matches("then run:").count(), 1, "{}", s.told());
}

#[test]
fn an_ask_opened_by_a_prod_step_says_its_result_is_not_checked() {
    let context = |s: &Sandbox, id: &str| {
        s.rows(&format!("SELECT context FROM decisions WHERE id = '{id}'"))
            .concat()
    };
    for action in ["push", "deploy", "release"] {
        let s = Sandbox::new(&format!("after-line-{action}"));
        let a = s.approved(action);
        let b = s.file(
            "s1",
            "9",
            "Did it work?",
            &["--context", "Look at it.", "--after", &a],
        );
        let mut bound = BOUND;
        bound[1] = action;
        s.run("s1", &[&["approval", "use", &a][..], &bound].concat());
        if action == "release" {
            s.run("s1", &[&["approval", "push", &a][..], &bound[2..]].concat());
        }
        assert_eq!(
            context(&s, &b),
            format!(
                "After {a} \"{action} r main@0123456789ab\": approval used, result not checked\n\
                 Look at it."
            )
        );
    }

    let s = Sandbox::new("after-line-order");
    let a = s.approved("deploy");
    let old = prod_ask("8", "push", ["r", "main", SHA]);
    s.run(
        "c1",
        &[&old[..], &["--context", "force push over 1234"]].concat(),
    );
    let mut new = prod_ask("9", "push", ["r", "main", SHA]);
    new.extend(["--context", "Tests pass.", "--after", &a]);
    let new = s.run("s1", &new);
    let mut bound = BOUND;
    bound[1] = "deploy";
    s.run("s1", &[&["approval", "use", &a][..], &bound].concat());
    assert_eq!(
        context(&s, &new),
        format!(
            "force push over 1234\nReplaces 8.1 (#8)\n\
             After {a} \"deploy r main@0123456789ab\": approval used, result not checked\n\
             Tests pass."
        )
    );
}

#[test]
fn the_ask_a_step_opens_does_not_hold_the_answer_of_the_step() {
    let s = Sandbox::new("after-same-task");
    let a = s.file("s1", "9", "Which name?", &["-o", "Red", "-o", "Blue"]);
    let b = s.after(&a);
    let o = s.run("", &["answer", &a, "a"]);
    assert_eq!(s.status(&b), "open");
    assert!(o.contains("sent 9.1 to"), "{o}");
    assert_eq!(s.lines("sends"), ["s1"]);
    assert!(!s.told().contains("Left open"), "{}", s.told());

    // It holds every other answer of the task, as any open ask does.
    let other = s.file("s1", "9", "Which colour?", &[]);
    let o = s.run("", &["answer", &other, "--text", "red"]);
    assert_eq!(o, format!("held until {b}"));
    assert_eq!(s.lines("sends").len(), 1);
    s.run("", &["answer", &b, "--text", "yes"]);
    assert_eq!(s.lines("sends").len(), 2);

    // And any other open ask still holds the step's answer.
    let c = s.file("s1", "9", "Install it?", &[]);
    s.file("s1", "9", "And now?", &["--after", &c]);
    let more = s.file("s1", "9", "One more?", &[]);
    let o = s.run("", &["answer", &c, "--text", "yes"]);
    assert_eq!(o, format!("held until {more}"));
}

#[test]
fn a_step_answer_left_unsent_is_found_while_its_ask_is_open() {
    let s = Sandbox::new("after-same-task-retry");
    let a = s.file("s1", "9", "Install it", &["--manual"]);
    let b = s.after(&a);
    s.panel(&a, "a");
    s.sql(&format!(
        "UPDATE decisions SET delivery = 'held' WHERE id = '{a}'"
    ));
    assert_eq!(s.status(&b), "open");
    s.run("", &["retry", "s1"]);
    assert_eq!(s.lines("sends"), ["s1"]);
    assert!(s.told().contains("a: Done (confirmed)"), "{}", s.told());
}

#[test]
fn ran_names_only_the_asks_that_are_still_open() {
    let s = Sandbox::new("after-ran-closed");
    let a = s.file("s1", "7", "Install it?", &["--agent-runs"]);
    let mut hidden = prod_ask("8", "push", ["r", "main", SHA2]);
    hidden.extend(["--after", &a]);
    let hidden = s.run("s1", &hidden);
    s.run("s1", &prod_ask("8", "push", ["r", "main", SHA3]));
    s.run("", &["answer", &a, "a"]);
    assert_eq!(s.run("s1", &["ran", &a]), "7.1 has run");
    assert_eq!(s.status(&hidden), "withdrawn");
}

#[test]
fn a_used_release_not_pushed_in_time_never_opens_the_ask() {
    let s = Sandbox::new("after-release-late");
    let a = s.approved("release");
    let b = s.after(&a);
    let mut used = BOUND;
    used[1] = "release";
    s.run("s1", &[&["approval", "use", &a][..], &used].concat());
    assert_eq!(s.pass(ON_TIME), "nothing waiting");
    s.pass(LATER);
    s.pass(LATER);
    assert_eq!(s.status(&b), "blocked");
    assert_eq!(s.lines("sends"), ["s1"]);
    let told = s.told();
    assert!(
        told.contains("a used release can push for 12 hours"),
        "{told}"
    );
}

#[test]
fn a_pass_and_a_run_at_once_open_the_ask_once() {
    let s = Sandbox::new("after-race-pass");
    let a = s.file("s1", "7", "Install?", &["--agent-runs"]);
    let b = s.after(&a);
    s.run("", &["answer", &a, "a"]);
    // Past its 12 hours, so the passes have a message to send meanwhile.
    s.sql(&format!(
        "UPDATE decisions SET answered_at = '2026-11-09T11:00:00+00:00' WHERE id = '{a}'"
    ));
    let runs: Vec<_> = (0..8)
        .map(|i| match i % 2 {
            0 => (String::new(), args(&["retry", "--waiting"])),
            _ => ("s1".to_owned(), args(&["ran", &a])),
        })
        .collect();
    let outs = s.race(&runs);
    assert_eq!(codes(&outs), [0; 8]);
    let opened = outs
        .iter()
        .filter(|o| String::from_utf8_lossy(&o.stdout).contains("opened 9.1"));
    assert_eq!(opened.count(), 1);
    assert_eq!(
        s.rows(&format!(
            "SELECT status || ' ' || rev FROM decisions WHERE id = '{b}'"
        )),
        ["open 1"]
    );
    assert!(s.told().matches("stays hidden").count() <= 1);
}

#[test]
fn an_ask_opened_by_one_of_two_answers_holds_neither() {
    let s = Sandbox::new("after-two-answers");
    let port = s.file("s1", "9", "Which port?", &[]);
    let step = s.file("s1", "9", "Install it", &[]);
    let next = s.after(&step);
    let o = s.run("", &["answer", &port, "--text", "80"]);
    assert_eq!(o, format!("held until {step}"));
    let o = s.run("", &["answer", &step, "--text", "yes"]);
    assert!(o.contains("sent 9.1, 9.2 to"), "{o}");
    assert_eq!(s.lines("sends"), ["s1"]);
    assert_eq!(s.status(&next), "open");

    // A step on its way, or already sent, frees no later answer.
    let later = s.file("s1", "9", "Which colour?", &[]);
    s.run("", &["answer", &later, "--text", "red"]);
    for delivery in ["sending", "sent"] {
        s.sql(&format!(
            "UPDATE decisions SET delivery = '{delivery}', updated_at = '{NOW}' WHERE id = '{step}'"
        ));
        s.run_at("", NOW, &["retry", "s1"]);
        s.pass(NOW);
        assert_eq!(s.lines("sends").len(), 1, "{delivery}");
    }
}

#[test]
fn the_message_about_a_hidden_ask_leaves_delivery_when_it_no_longer_holds() {
    let logged = |s: &Sandbox| s.rows("SELECT source_id FROM delivery_log WHERE state = 'open'");
    for end in ["ran", "withdraw", "refused"] {
        let s = Sandbox::new(&format!("after-stale-{end}"));
        let a = s.file("s1", "7", "Install it?", &["--agent-runs"]);
        let b = s.file("s2", "9", "Did it work?", &["--after", &a]);
        // Ten asks of one task: 9.1 is not 9.10.
        for _ in 0..8 {
            s.file("s2", "9", "Other?", &[]);
        }
        let ten = s.file("s2", "9", "And the rest?", &["--after", &a]);
        s.run("", &["answer", &a, "a"]);
        fs::write(s.path("sessions.json"), "[]").expect("write sessions");
        s.pass(LATER);
        let key = |id: &str| format!("after:{id}:unreported {a}");
        assert_eq!(logged(&s), [key(&b), key(&ten)]);
        match end {
            "ran" => {
                s.run_at("s1", LATER, &["ran", &a]);
                assert_eq!(s.status(&b), "open");
                assert!(logged(&s).is_empty(), "{:?}", logged(&s));
            }
            "withdraw" => {
                s.run("", &["withdraw", &b, "--force"]);
                assert_eq!(logged(&s), [key(&ten)]);
            }
            _ => {
                s.sql(&format!(
                    "UPDATE decisions SET answer_option = 'b' WHERE id = '{a}'"
                ));
                s.pass(LATER);
                // Only the new reason is left.
                assert_eq!(logged(&s), [&b, &ten].map(|id| format!("after:{id}:never")));
            }
        }
    }
}

#[test]
fn a_step_that_runs_during_a_failed_send_leaves_no_delivery_entry() {
    let s = Sandbox::new("after-ran-mid-send");
    let a = s.file("s1", "7", "Install it?", &["--agent-runs"]);
    let b = s.after(&a);
    s.run("", &["answer", &a, "a"]);
    let am = "#!/bin/sh\n[ \"$1\" = sessions ] && exec cat \"$STUB/sessions.json\"\n\
              AGENT_MANAGER_SESSION_ID=s1 zen-inbox ran 7.1 >\"$STUB/ran\"\n\
              echo 'no such session'; exit 1\n";
    fs::write(s.path("bin/agent-manager"), am).expect("write stub");
    let o = s.run_at("", LATER, &["retry", "--waiting"]);
    assert_eq!(s.lines("ran"), ["7.1 has run", "opened 9.1: Did it work?"]);
    assert_eq!(s.status(&b), "open");
    assert!(o.status.success(), "{o:?}");
    let logged = s.rows("SELECT source_id FROM delivery_log WHERE state = 'open'");
    assert!(logged.is_empty(), "{logged:?}");
}

#[test]
fn ran_and_show_say_what_a_hidden_ask_waits_for() {
    let s = Sandbox::new("after-words");
    let a = s.file("s1", "7", "Ship it?", &["-o", "Yes", "-o", "No"]);
    let b = s.file("s1", "9", "Install?", &["--agent-runs", "--after", &a]);
    let hidden = "zen-inbox: 9.1 has nothing to run yet: it is hidden until 7.1 \"Ship it?\" has \
                  run, and only then is it asked. End your turn: the answer arrives as a \
                  message. If it approves, run the step, then call zen-inbox ran 9.1";
    assert_eq!(s.fails("s1", &["ran", &b]), (Some(1), hidden.into()));
    let show = s.run("s1", &["show", &b]);
    assert!(
        show.starts_with("9.1  [blocked until 7.1 has run]"),
        "{show}"
    );
    s.run("s1", &["withdraw", &a]);
    let never = "zen-inbox: 9.1 has nothing to run: it never opens, because 7.1 \"Ship it?\" was \
                 withdrawn. Withdraw 9.1; if it is still needed, file it again";
    assert_eq!(s.fails("s1", &["ran", &b]), (Some(1), never.into()));
    let show = s.run("s1", &["show", &b]);
    assert!(show.starts_with("9.1  [never opens]  "), "{show}");
    let was = "9.1 was to come after 7.1: \"Install?\" was to follow \"Ship it?\"";
    let list = s.run("s1", &["list"]).replace("\n    ", " ");
    for text in [&show, &list] {
        assert!(
            text.contains(was) && !text.contains("9.1 waits for"),
            "{text}"
        );
    }
}
