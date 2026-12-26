use super::*;
use crate::app::pictures::{NO_PICTURES, NO_VIEWER, fence_count, zen_view};

const FENCE: &str = "```mermaid\ngraph TD\n A-->B\n```\n";

/// An empty db whose viewer records the owners it was asked to open.
fn panel(name: &str, w: usize, h: usize) -> (Drv, Arc<Mutex<Vec<String>>>) {
    let mut d = Drv::new(name, "", w, h, &user());
    let opened: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = Arc::clone(&opened);
    d.ctx.viewer = Box::new(move |owner| {
        if let Ok(mut v) = log.lock() {
            v.push(owner.into());
        }
        Ok(())
    });
    (d, opened)
}

fn opened(o: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    o.lock().map(|v| v.clone()).unwrap_or_default()
}

fn ask(d: &mut Drv, id: &str, task: &str, sid: &str, body: &str, at: &str) {
    let seq = id.rsplit('.').next().unwrap_or_default();
    d.sql(&format!(
        "INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, body, context, rec, \
         kind, created_at, updated_at, rev) VALUES ('{id}','{task}',{seq},0,'{sid}','spec-{sid}','Question {id}?',\
         '{body}','','','','{at}','{at}',1)"
    ));
    d.sql(&format!(
        "INSERT INTO decision_options (decision_id, letter, text) VALUES ('{id}','a','yes'),('{id}','b','no')"
    ));
}

fn note(d: &mut Drv, id: i64, task: &str, title: &str, at: &str) {
    d.sql(&format!(
        "INSERT INTO notes (id, task, session_id, session_name, title, body, created_at, read_at) VALUES \
         ({id},'{task}','c1','chief','{title}','','{at}','')"
    ));
}

fn attach(d: &mut Drv, owner: &str) {
    d.sql(&format!(
        "INSERT INTO attachments (owner, kind, name, path, bytes, created_at) VALUES \
         ('{owner}','image','shot.png','/nonexistent/shot.png',3,'2026-12-01T10:00:00+00:00')"
    ));
}

#[test]
fn fences_are_counted_as_zen_view_draws_them() {
    for (body, want) in [
        ("", 0),
        ("mermaid in prose", 0),
        (FENCE, 1),
        (&*format!("{FENCE}text\n{FENCE}"), 2),
        ("```mermaid\nnever closed", 0),
        ("  ```mermaid\r\nA-->B\r\n  ```\r\n", 1),
        ("```go\nx\n```", 0),
    ] {
        assert_eq!(fence_count(body), want, "{body:?}");
    }
}

#[test]
fn rows_carry_the_marker_only_with_pictures_and_fit_the_pane() {
    if !pinned("pictures::rows_carry_the_marker_only_with_pictures_and_fit_the_pane") {
        return;
    }
    for w in [20, 40, 80, 140] {
        let (mut d, _) = panel(&format!("mark-{w}"), w, 30);
        let at = "2026-12-01T10:00:00+00:00";
        ask(&mut d, "7.1", "7", "s1", "", at);
        ask(&mut d, "8.1", "8", "s2", FENCE, at);
        note(&mut d, 1, "", "A note with a long title for clipping", at);
        attach(&mut d, "n1");
        attach(&mut d, "n1");
        d.fits("marker");
        d.hides("▣ 0");
        if w >= 40 {
            assert_eq!(d.view().matches('▣').count(), 2, "{}", d.view());
            d.shows("▣ 1");
            d.shows("▣ 2");
        }
    }
}

#[test]
fn a_fence_in_a_question_is_not_a_picture() {
    if !pinned("pictures::a_fence_in_a_question_is_not_a_picture") {
        return;
    }
    let (mut d, _) = panel("question-fence", 92, 30);
    ask(&mut d, "7.1", "7", "s1", "", "2026-12-01T10:00:00+00:00");
    d.sql("UPDATE decisions SET question = '```mermaid' || char(10) || 'x' || char(10) || '```'");
    d.hides("▣");
}

#[test]
fn o_opens_the_item_of_each_screen() {
    if !pinned("pictures::o_opens_the_item_of_each_screen") {
        return;
    }
    let (mut d, log) = panel("open", 92, 30);
    let at = "2026-12-01T10:00:00+00:00";
    note(&mut d, 1, "", "Proof", at);
    attach(&mut d, "n1");
    ask(&mut d, "8.1", "8", "s2", "", at);
    attach(&mut d, "d8.1");
    d.focus_on("Proof");
    d.shows("o pictures");
    d.keys(&["o"]);
    d.shows("opened the note's pictures");
    d.keys(&["enter"]);
    d.shows("▣ 1");
    d.shows("o pictures");
    d.keys(&["o", "esc"]);
    d.focus_on("spec-s2");
    d.keys(&["o"]);
    d.shows("opened the pictures of 8.1");
    d.keys(&["a"]);
    assert_eq!(d.app.scr, Screen::Walk);
    d.shows("▣ 1");
    d.keys(&["o"]);
    assert_eq!(opened(&log), ["n1", "n1", "d8.1", "d8.1"]);
    assert!(d.app.drafts.is_empty(), "o staged an answer");
    d.keys(&["esc", "esc"]);
    // In a text box o is a letter.
    d.focus_on("spec-s2");
    d.keys(&["a", "f", "o"]);
    assert_eq!((d.app.ta.value().as_str(), opened(&log).len()), ("o", 4));
}

#[test]
fn without_pictures_o_says_so_and_nothing_names_it() {
    if !pinned("pictures::without_pictures_o_says_so_and_nothing_names_it") {
        return;
    }
    let (mut d, log) = panel("none", 92, 30);
    ask(&mut d, "8.1", "8", "s2", "", "2026-12-01T10:00:00+00:00");
    d.focus_on("spec-s2");
    d.hides("o pictures");
    d.keys(&["?"]);
    d.hides("in the browser");
    d.keys(&["?", "o"]);
    d.shows(NO_PICTURES);
    assert!(opened(&log).is_empty());
}

#[test]
fn a_failing_viewer_shows_its_line() {
    if !pinned("pictures::a_failing_viewer_shows_its_line") {
        return;
    }
    let (mut d, _) = panel("failing", 92, 30);
    d.ctx.viewer = Box::new(|_| Err(NO_VIEWER.into()));
    ask(&mut d, "8.1", "8", "s2", "", "2026-12-01T10:00:00+00:00");
    attach(&mut d, "d8.1");
    d.focus_on("spec-s2");
    d.keys(&["o"]);
    d.shows(NO_VIEWER);
}

#[test]
fn a_session_row_opens_its_newest_item_with_pictures() {
    if !pinned("pictures::a_session_row_opens_its_newest_item_with_pictures") {
        return;
    }
    let (mut d, log) = panel("session", 92, 30);
    ask(&mut d, "8.1", "8", "s2", "", "2026-12-01T10:00:00+00:00");
    ask(&mut d, "8.2", "8", "s2", "", "2026-12-01T10:05:00+00:00");
    ask(&mut d, "8.3", "8", "s2", "", "2026-12-01T10:10:00+00:00");
    attach(&mut d, "d8.1");
    attach(&mut d, "d8.2");
    d.focus_on("spec-s2");
    d.shows("▣ 2");
    d.keys(&["?"]);
    d.shows("newest item that has some (8.2)");
    d.keys(&["?", "o", "enter", "o"]);
    assert_eq!(d.app.scr, Screen::Session);
    assert_eq!(opened(&log), ["d8.2", "d8.2"]);
}

#[test]
fn a_thread_opens_the_marked_entry_else_the_newest_with_pictures() {
    if !pinned("pictures::a_thread_opens_the_marked_entry_else_the_newest_with_pictures") {
        return;
    }
    let (mut d, log) = panel("thread", 92, 40);
    ask(&mut d, "9.1", "9", "s1", "", "2026-12-01T10:00:00+00:00");
    note(&mut d, 1, "9", "Second item", "2026-12-01T10:05:00+00:00");
    note(&mut d, 2, "9", "Plain item", "2026-12-01T10:10:00+00:00");
    attach(&mut d, "d9.1");
    attach(&mut d, "n1");
    d.focus_on("#9");
    d.keys(&["o"]);
    assert_eq!(d.app.scr, Screen::Thread, "o on a header opens the thread");
    d.shows("▣ 1");
    // The marked entry, then from the plain one the newest with pictures.
    d.keys(&["g", "o", "tab", "tab", "o"]);
    assert_eq!(opened(&log), ["d9.1", "n1"]);
}

#[test]
fn a_marker_appears_after_an_attach_to_an_open_panel() {
    if !pinned("pictures::a_marker_appears_after_an_attach_to_an_open_panel") {
        return;
    }
    let (mut d, _) = panel("late", 92, 30);
    note(&mut d, 1, "", "Late proof", "2026-12-01T10:00:00+00:00");
    d.hides("▣");
    attach(&mut d, "n1");
    d.shows("▣ 1");
}

#[test]
fn zen_view_runs_with_the_owner_and_reports_one_line() {
    if std::env::var_os("ZEN_FAKE_VIEW").is_none() {
        // A child of its own, so PATH can be replaced.
        let dir = std::env::temp_dir().join(format!("zen-view-{}", std::process::id()));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let out = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .args([
                    "app::tests::pictures::zen_view_runs_with_the_owner_and_reports_one_line",
                    "--exact",
                ])
                .env("ZEN_FAKE_VIEW", &dir)
                .env("PATH", &dir)
                .output()
        });
        let _ = std::fs::remove_dir_all(&dir);
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        assert!(
            text.as_ref().is_ok_and(|t| t.contains("1 passed")),
            "{text:?}"
        );
        return;
    }
    let dir = PathBuf::from(std::env::var_os("ZEN_FAKE_VIEW").unwrap_or_default());
    assert_eq!(zen_view("n1"), Err(NO_VIEWER.into()));
    let script = |body: &str| {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("zen-view");
        let made = std::fs::write(&path, format!("#!/bin/sh\n{body}"))
            .and_then(|()| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)));
        assert!(made.is_ok(), "{made:?}");
    };
    script("echo noise >&2\necho \"zen-view: bad $# $1\" >&2\nexit 2\n");
    assert_eq!(zen_view("d1.1"), Err("zen-view: bad 1 d1.1".into()));
    script("exit 0\n");
    assert_eq!(zen_view("n1"), Ok(()));
    script("exit 3\n");
    assert_eq!(zen_view("n1"), Err("exit status 3".into()));
}

#[test]
fn a_grouped_task_row_carries_the_mark_of_its_items() {
    if !pinned("pictures::a_grouped_task_row_carries_the_mark_of_its_items") {
        return;
    }
    let (mut d, _) = panel("grouped", 92, 30);
    ask(&mut d, "9.1", "9", "s1", "", "2026-12-01T10:00:00+00:00");
    note(&mut d, 1, "9", "Second item", "2026-12-01T10:05:00+00:00");
    attach(&mut d, "d9.1");
    attach(&mut d, "n1");
    d.focus_on("#9");
    d.shows("2 items · 1h ▣ 2");
    d.hides("o pictures");
}

#[test]
fn review_all_marks_its_questions_and_opens_them() {
    if !pinned("pictures::review_all_marks_its_questions_and_opens_them") {
        return;
    }
    let (mut d, log) = panel("review-all", 92, 40);
    let at = "2026-12-01T10:00:00+00:00";
    ask(&mut d, "8.1", "8", "s2", "", at);
    ask(&mut d, "8.2", "8", "s2", "", at);
    attach(&mut d, "d8.1");
    d.focus_on("spec-s2");
    d.keys(&["enter"]);
    // The session screen's questions carry it too.
    d.shows("decision ▣ 1 8.1 Question 8.1?");
    d.keys(&["r"]);
    assert_eq!(d.app.scr, Screen::All);
    d.shows("decision ▣ 1 8.1 Question 8.1?");
    d.shows("o pictures");
    d.keys(&["o"]);
    d.shows("opened the pictures of 8.1");
    // A question without any says so: another's are not its own.
    d.keys(&["down", "o"]);
    d.shows(NO_PICTURES);
    assert_eq!(opened(&log), ["d8.1"]);
}

#[test]
fn an_ask_screen_shows_the_marker_once_on_the_lead() {
    if !pinned("pictures::an_ask_screen_shows_the_marker_once_on_the_lead") {
        return;
    }
    let (mut d, _) = panel("mark-once", 92, 60);
    ask(&mut d, "7.1", "7", "s1", FENCE, "2026-12-01T10:00:00+00:00");
    let once = |d: &Drv, what: &str| {
        let rows = d.app.view();
        let marked: Vec<String> = rows
            .iter()
            .map(text_of)
            .filter(|t| t.contains("▣ 1"))
            .collect();
        assert_eq!(marked.len(), 1, "{what}:\n{}", d.view());
        assert!(marked[0].contains("decision ▣ 1"), "{what}: {marked:?}");
    };
    d.focus_on("#7 ");
    d.key("enter");
    once(&d, "session");
    d.keys(&["down", "enter"]);
    once(&d, "review all");
    d.keys(&["esc", "up", "up", "enter", "v"]);
    once(&d, "view full");
    d.app.open_thread("7");
    d.settle();
    once(&d, "thread");
}
