//! The coloured `project ● type` line above every ask.

use super::*;
use crate::app::list::{Kind, lead};
use crate::line::L;

/// The asks of the `rich` seed: id, task, project, type.
const ASKS: [(&str, &str, &str, Kind); 4] = [
    ("570.1", "570", "Fakeproj", Kind::Decision),
    ("570.g", "570", "Fakeproj", Kind::Gate),
    ("929.1", "929", "Keyproj", Kind::Human),
    ("680.1", "680", "", Kind::Approval),
];

fn panel(name: &str, w: usize, h: usize) -> Drv {
    let mut d = Drv::new(name, "rich", w, h, &user());
    d.sql("UPDATE task_projects SET project='Keyproj' WHERE task='929'");
    d
}

fn session(d: &mut Drv, task: &str) {
    d.focus_on(&format!("#{task} "));
    d.key("enter");
    d.shows("Review all");
}

/// The first row of the ask `id`, past any gutter.
fn question_row(rows: &[L], id: &str) -> Option<usize> {
    rows.iter().position(|l| {
        let t = text_of(l);
        let t = t.trim_start_matches(['›', ' ']);
        t.starts_with(&format!("{id} "))
    })
}

fn leads_with(row: &L, project: &str, kind: Kind) -> bool {
    let want = lead(project, kind, true);
    row.spans.windows(want.len()).any(|w| w == want)
}

/// The row above the ask's question is its lead, in both colours.
fn led(d: &Drv, id: &str, project: &str, kind: Kind) {
    let rows = d.app.view();
    let q = question_row(&rows, id).filter(|q| *q > 0);
    assert!(q.is_some(), "{id} not on screen:\n{}", d.view());
    let above = &rows[q.unwrap_or(1) - 1];
    assert!(leads_with(above, project, kind), "{id}:\n{}", d.view());
    let head = text_of(above);
    let head = head.trim_start_matches(['›', ' ']);
    assert!(
        !project.is_empty() || !head.contains('●'),
        "{id} has no project: {head}"
    );
}

#[test]
fn every_ask_screen_starts_each_ask_with_its_lead() {
    if !pinned("leads::every_ask_screen_starts_each_ask_with_its_lead") {
        return;
    }
    for (id, task, project, kind) in ASKS {
        let mut d = panel(&format!("lead-{id}"), 92, 80);
        session(&mut d, task);
        led(&d, id, project, kind);
        d.fits("session");
        d.keys(&["down", "enter"]);
        d.shows("Review all · ");
        led(&d, id, project, kind);
        d.fits("review all");
        d.keys(&["esc", "up", "up", "enter"]);
        for _ in 0..3 {
            if question_row(&d.app.view(), id).is_some() {
                break;
            }
            d.key("right");
        }
        d.key("v");
        led(&d, id, project, kind);
        d.hides("esc list");
        d.fits("view full");
    }
}

#[test]
fn review_all_marks_the_lead_and_keeps_the_question_in_view() {
    if !pinned("leads::review_all_marks_the_lead_and_keeps_the_question_in_view") {
        return;
    }
    for h in 9..30 {
        let mut d = panel(&format!("all-{h}"), 60, h);
        session(&mut d, "570");
        d.keys(&["down", "enter"]);
        d.shows("Review all · ");
        // Down the asks and back: the › row is a lead with its question under it.
        for k in ["", "down", "down", "up", "up"] {
            if !k.is_empty() {
                d.key(k);
            }
            let rows = d.app.view();
            let at = rows.iter().position(|l| text_of(l).starts_with("› "));
            assert!(at.is_some(), "{h} {k}:\n{}", d.view());
            let at = at.unwrap_or_default();
            assert!(text_of(&rows[at]).contains("Fakeproj ● "), "{}", d.view());
            let next = rows.get(at + 1).map(text_of).unwrap_or_default();
            assert!(next.starts_with("  570."), "{h} {k}:\n{}", d.view());
        }
    }
}

#[test]
fn the_walk_keeps_the_lead_at_every_body_length() {
    if !pinned("leads::the_walk_keeps_the_lead_at_every_body_length") {
        return;
    }
    let mut d = panel("walk-lead", 134, 38);
    session(&mut d, "570");
    d.key("enter");
    for n in 1..=60 {
        let body: Vec<String> = (1..=n).map(|i| format!("- step {i}")).collect();
        d.sql(&format!(
            "UPDATE decisions SET body='{}', rev=rev+1 WHERE task='570'",
            body.join("\n")
        ));
        let rows = d.app.view();
        assert!(
            rows.iter().any(|l| {
                leads_with(l, "Fakeproj", Kind::Decision) || leads_with(l, "Fakeproj", Kind::Gate)
            }),
            "body {n}:\n{}",
            d.view()
        );
        d.fits("walk");
        d.keys(&["ctrl+d"; 5]);
        d.shows("b) keep them in the db");
        d.keys(&["ctrl+u"; 5]);
    }
}

#[test]
fn a_thread_head_starts_with_the_coloured_lead() {
    if !pinned("leads::a_thread_head_starts_with_the_coloured_lead") {
        return;
    }
    for w in [14, 24, 30, 44, 92] {
        let mut d = panel(&format!("thread-lead-{w}"), w, 60);
        d.sql(
            "UPDATE decisions SET status='answered', answer_kind='pick', answer_option='a' \
             WHERE id='680.1'",
        );
        for (task, project, kind) in [
            ("843", "Otherproj", Kind::Decision),
            ("680", "", Kind::Approval),
        ] {
            d.app.open_thread(task);
            d.settle();
            d.fits("thread");
            if w >= 44 {
                let rows = d.app.view();
                assert!(
                    rows.iter().any(|l| leads_with(l, project, kind)),
                    "{}",
                    d.view()
                );
                d.hides("· approval");
            }
        }
    }
}
