//! Vim keys in the panel's five multi-line boxes.

use super::paste::{attached, copies, file, holds, paste};
use super::*;
use crate::clipboard::Data;
use crate::textbox::{SharedRegisters, TextBox};
use zen_vim::Mode;

/// A box: its name, the row it opens on, the keys that open it, its screen.
type Box5 = (&'static str, &'static str, &'static [&'static str], Screen);

const BOXES: [Box5; 5] = [
    ("free", "#570 ", &["enter", "enter", "f"], Screen::Free),
    ("reply", "Swept", &["f"], Screen::Reply),
    ("chief", "#570 ", &["c"], Screen::Chief),
    (
        "review-note",
        "#570 ",
        &["enter", "enter", "b", "a", "s", "n"],
        Screen::ReviewNote,
    ),
    (
        "talk-note",
        "#570 ",
        &["enter", "t", "enter", "space", "enter"],
        Screen::TalkNote,
    ),
];

fn vim(name: &str) -> Drv {
    let mut d = Drv::open(&format!("vim-{name}"), "rich");
    d.app.registers = Some(SharedRegisters::default());
    d
}

fn open(d: &mut Drv, (name, row, keys, scr): &Box5) {
    d.focus_on(row);
    d.keys(keys);
    assert_eq!(d.app.scr, *scr, "{name}:\n{}", d.view());
    assert_eq!(mode(d), Some(Mode::Insert), "{name}");
}

fn mode(d: &Drv) -> Option<Mode> {
    d.app.shown_box().and_then(TextBox::mode)
}

fn raw(d: &Drv) -> String {
    d.app
        .shown_box()
        .map_or_else(String::new, |b| b.raw().to_owned())
}

/// What left the panel from a box, wherever it goes.
fn sent(d: &mut Drv) -> String {
    let w = d.fake.w();
    let mut out: Vec<String> = w.chiefs.clone();
    out.extend(w.sends.iter().map(|s| s.1.clone()));
    drop(w);
    out.push(format!("{:?}", d.ask("570.1")));
    for (_, draft) in d.db(Inbox::drafts) {
        out.push(format!("{draft:?}"));
    }
    out.join("\n")
}

#[test]
fn esc_leaves_a_box_only_from_normal_mode() {
    if !pinned("vim::esc_leaves_a_box_only_from_normal_mode") {
        return;
    }
    for b in &BOXES {
        let (name, _, _, scr) = b;
        for out in ["esc", "ctrl+c"] {
            let mut d = vim(&format!("esc-{name}-{out}"));
            open(&mut d, b);
            d.key("type:half a thought");
            d.shows("-- INSERT --");
            d.shows("esc normal");
            d.key(out);
            d.shows("-- NORMAL --");
            d.shows("i insert");
            for start in ["type:v", "type:V", "type:d", "type:2"] {
                d.key(start);
                d.key(out);
                assert_eq!((d.app.scr, mode(&d)), (*scr, Some(Mode::Normal)), "{name}");
            }
            assert_eq!(raw(&d), "half a thought", "{name}");
            assert!(!d.app.quit && !d.app.quit_asked, "{name}");
            if out == "ctrl+c" {
                // From normal mode it quits, as in a plain box.
                d.key(out);
                d.shows("ctrl+c again to quit");
                assert_eq!((d.app.scr, d.app.quit), (*scr, false), "{name}");
                d.key(out);
                assert!(d.app.quit, "{name}");
                continue;
            }
            d.key(out);
            if *scr == Screen::TalkNote {
                d.shows("esc again resolves without this note");
                d.key(out);
                assert_ne!(d.app.scr, *scr);
                continue;
            }
            assert_ne!(d.app.scr, *scr, "{name}:\n{}", d.view());
            if *scr == Screen::Free {
                assert!(sent(&mut d).contains("half a thought"), "kept as a draft");
                continue;
            }
            d.key(if *scr == Screen::ReviewNote {
                "n"
            } else {
                b.2[0]
            });
            assert_eq!(raw(&d), "half a thought", "{name}");
            assert_eq!(mode(&d), Some(Mode::Insert), "{name}");
        }
    }
}

#[test]
fn a_removed_file_comes_back_with_u_and_is_sent_from_normal_mode() {
    if !pinned("vim::a_removed_file_comes_back_with_u_and_is_sent_from_normal_mode") {
        return;
    }
    for b in &BOXES {
        let (name, _, _, scr) = b;
        let mut d = vim(&format!("undo-{name}"));
        open(&mut d, b);
        d.key("type:see ");
        let a = file(&d, "a.png", 5);
        paste(&mut d, &a);
        let line = attached(&d, "a.png", "5 B");
        let full = raw(&d);
        // Every way to remove it, each undone.
        for keys in [
            &["esc", "type:dd"][..],
            &["type:0wx"],
            &["type:A", "backspace", "backspace", "esc"],
            &["type:cc", "ctrl+u", "esc"],
            &["type:Vd"],
        ] {
            d.keys(keys);
            assert!(!raw(&d).contains("a.png"), "{name} {keys:?}: {}", raw(&d));
            assert_eq!(copies(&d), ["a.png"], "{name} {keys:?}");
            d.key("type:u");
            assert_eq!(raw(&d), full, "{name} {keys:?}");
        }
        d.key("ctrl+d");
        assert_ne!(d.app.scr, *scr, "{name}:\n{}", d.view());
        let sent = sent(&mut d);
        assert!(sent.contains(&line), "{name}: {sent}");
        assert_eq!(copies(&d), ["a.png"], "{name}: a send keeps the copy");
    }
}

#[test]
fn a_removed_copy_goes_when_the_message_is_sent_or_left() {
    if !pinned("vim::a_removed_copy_goes_when_the_message_is_sent_or_left") {
        return;
    }
    for last in ["ctrl+d", "esc"] {
        let mut d = vim(&format!("gone-{last}"));
        d.key("c");
        d.key("type:x ");
        let a = file(&d, "a.png", 5);
        paste(&mut d, &a);
        // Into the black hole, or the register would still hold it.
        d.keys(&["esc", "type:\"_dbA", "type:y", "esc"]);
        assert_eq!(copies(&d), ["a.png"]);
        d.key(last);
        assert!(copies(&d).is_empty(), "{last}: {:?}", copies(&d));
    }
}

#[test]
fn a_chip_put_in_another_box_takes_its_content_along() {
    if !pinned("vim::a_chip_put_in_another_box_takes_its_content_along") {
        return;
    }
    let mut d = vim("across");
    let long = "one\ntwo\nthree\nfour\nfive";
    d.focus_on("#570 ");
    d.key("c");
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    paste(&mut d, long);
    // Cut, so that leaving the first box discards its copy but the register's.
    d.keys(&["esc", "type:dd", "esc"]);
    assert_eq!(copies(&d), ["a.png"]);
    d.focus_on("Swept");
    d.keys(&["f", "type:got ", "esc", "type:p"]);
    let label = raw(&d);
    assert!(
        label.contains("a.png · 5 B]") && label.contains("[Pasted text #"),
        "{label}"
    );
    d.key("ctrl+d");
    let reply = d.fake.w().sends[0].1.clone();
    assert!(
        reply.contains("[Attached: ") && reply.contains(long),
        "{reply}"
    );
    let path = reply
        .split("[Attached: ")
        .nth(1)
        .and_then(|s| s.split(" (").next())
        .unwrap_or_default();
    assert!(std::path::Path::new(path).is_file(), "{path}");
}

#[test]
fn the_system_clipboard_gets_what_chips_stand_for() {
    if !pinned("vim::the_system_clipboard_gets_what_chips_stand_for") {
        return;
    }
    let mut d = vim("clip");
    let long = "one\ntwo\nthree\nfour\nfive";
    d.key("c");
    paste(&mut d, long);
    d.keys(&["esc", "type:V", "space", "type:y"]);
    assert_eq!(
        d.copied.lock().map(|c| c.last().cloned()).ok().flatten(),
        Some(format!("{long}\n"))
    );
    d.shows("copied");

    // A file goes out as its line and comes back as the file.
    d.keys(&["type:cc", "esc"]);
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    d.keys(&["type:0\"+yy"]);
    let out = d.copied.lock().map(|c| c.last().cloned()).ok().flatten();
    let out = out.unwrap_or_default();
    assert!(out.contains("[Attached: "), "{out}");
    d.keys(&["type:cc", "esc"]);
    holds(
        &mut d,
        Ok(Data {
            text: out,
            ..Data::default()
        }),
        0,
    );
    d.key("type:\"+p");
    assert!(
        raw(&d).contains("[Image #") && !raw(&d).contains("[Attached"),
        "{}",
        raw(&d)
    );
    assert_eq!(mode(&d), Some(Mode::Normal));
}

#[test]
fn a_paste_in_normal_mode_is_one_undo() {
    if !pinned("vim::a_paste_in_normal_mode_is_one_undo") {
        return;
    }
    for b in &BOXES {
        let mut d = vim(&format!("paste-{}", b.0));
        open(&mut d, b);
        d.keys(&["type:ab", "esc", "type:0"]);
        paste(&mut d, "x\r\ny");
        assert_eq!(raw(&d), "ax\nyb", "{}", b.0);
        assert_eq!(mode(&d), Some(Mode::Normal), "{}", b.0);
        d.key("type:u");
        assert_eq!(raw(&d), "ab", "{}", b.0);
        let a = file(&d, "a.png", 5);
        paste(&mut d, &a);
        assert!(raw(&d).contains("a.png · 5 B]"), "{}", raw(&d));
        d.keys(&["type:u", "ctrl+r"]);
        assert!(raw(&d).contains("a.png · 5 B]"), "{}", raw(&d));
    }
}

#[test]
fn a_box_too_long_to_save_still_warns_before_it_drops() {
    if !pinned("vim::a_box_too_long_to_save_still_warns_before_it_drops") {
        return;
    }
    let mut d = vim("long");
    open(&mut d, &BOXES[0]);
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    paste(&mut d, &"w ".repeat(3000));
    d.keys(&["esc", "esc"]);
    d.shows("esc again leaves without saving");
    // A paste that lands after the warning is not dropped by the next esc.
    paste(&mut d, "more");
    d.key("esc");
    assert_eq!(d.app.scr, Screen::Free);
    d.key("esc");
    assert_eq!(d.app.scr, Screen::Walk);
}

#[test]
fn the_model_and_refile_boxes_stay_plain() {
    if !pinned("vim::the_model_and_refile_boxes_stay_plain") {
        return;
    }
    let mut d = vim("plain");
    d.focus_on("Swept");
    d.key("T");
    assert_eq!((d.app.scr, mode(&d)), (Screen::Refile, None));
    d.key("esc");
    assert_ne!(d.app.scr, Screen::Refile);
}

/// The free answer holding `text` and a file, saved, with keys to do it.
fn saved(name: &str, keys: &[&str]) -> Drv {
    let mut d = vim(name);
    open(&mut d, &BOXES[0]);
    let a = file(&d, "a.png", 5);
    d.key("type:keep ");
    paste(&mut d, &a);
    d.keys(keys);
    assert_eq!(d.app.scr, Screen::Walk, "{}", d.view());
    d
}

#[test]
fn a_file_named_twice_stays_until_neither_names_it() {
    if !pinned("vim::a_file_named_twice_stays_until_neither_names_it") {
        return;
    }
    for (i, one) in [
        &["esc", "type:\"_dd"][..],
        &["backspace", "backspace"],
        &["esc", "type:ddx"],
    ]
    .iter()
    .enumerate()
    {
        for out in [&["esc", "esc"][..], &["ctrl+d"]] {
            let mut d = saved(
                &format!("twice-{i}-{}", out.len()),
                &["esc", "type:yyp", "esc"],
            );
            d.key("f");
            d.keys(one);
            d.keys(out);
            assert_ne!(d.app.scr, Screen::Free, "{}", d.view());
            assert_eq!(copies(&d), ["a.png"], "{one:?} {out:?}");
        }
    }
    // With neither left it goes.
    let mut d = saved("twice-none", &["esc", "type:yyp", "esc"]);
    d.keys(&["f", "esc", "type:gg\"_dGix", "esc", "type:yy", "esc"]);
    assert_eq!(d.app.scr, Screen::Walk);
    assert!(copies(&d).is_empty(), "{:?}", copies(&d));
}

#[test]
fn a_register_keeps_the_file_of_an_answer_saved_without_it() {
    if !pinned("vim::a_register_keeps_the_file_of_an_answer_saved_without_it") {
        return;
    }
    let mut d = saved("held-clip", &["esc", "type:\"+yy", "esc"]);
    let text = d.copied.lock().map(|c| c.concat()).unwrap_or_default();
    // Another yank leaves the file to the clipboard's register alone.
    d.keys(&["f", "backspace", "backspace", "esc", "type:yy", "esc"]);
    assert_eq!(d.app.scr, Screen::Walk);
    let data = Data {
        text,
        ..Data::default()
    };
    holds(&mut d, Ok(data), 0);
    d.keys(&["f", "esc", "type:\"+p"]);
    assert!(raw(&d).contains("a.png"), "{}\n{}", raw(&d), d.view());

    // The own register, put in another box.
    let mut d = saved("held-own", &["esc", "type:yy", "esc"]);
    d.keys(&["f", "backspace", "backspace", "esc", "esc", "esc", "esc"]);
    d.focus_on("Swept");
    d.keys(&["f", "esc", "type:p"]);
    assert!(
        raw(&d).contains("keep [Image #"),
        "{}\n{}",
        raw(&d),
        d.view()
    );
}

#[test]
fn keys_typed_during_a_clipboard_put_wait_for_it() {
    if !pinned("vim::keys_typed_during_a_clipboard_put_wait_for_it") {
        return;
    }
    let clip = |d: &mut Drv, text: &str| {
        let data = Data {
            text: text.into(),
            ..Data::default()
        };
        holds(d, Ok(data), 0);
    };
    let burst = |d: &mut Drv, keys: &str| {
        for c in keys.chars() {
            d.app
                .update(Msg::Term(Event::Key(KeyEvent::from(KeyCode::Char(c)))));
        }
    };
    let mut d = vim("wait");
    d.keys(&[
        "c",
        "type:one",
        "enter",
        "type:two",
        "enter",
        "type:three",
        "esc",
    ]);
    clip(&mut d, "CLIP\n");
    burst(&mut d, "ggV\"+pjx");
    assert_eq!(raw(&d), "one\ntwo\nthree");
    d.settle();
    assert_eq!(raw(&d), "CLIP\nwo\nthree");
    // `.` puts it again.
    clip(&mut d, "X\n");
    d.key("type:\"+p");
    clip(&mut d, "X\n");
    d.key("type:.");
    assert_eq!(raw(&d), "CLIP\nwo\nX\nX\nthree");
    // ctrl+c gives the read up and keeps what was typed meanwhile.
    clip(&mut d, "LATE");
    burst(&mut d, "gg\"+pihey ");
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    d.app.update(Msg::Term(Event::Key(ctrl_c)));
    assert_eq!(
        (raw(&d).lines().next(), mode(&d)),
        (Some("hey CLIP"), Some(Mode::Normal))
    );
    d.settle();
    assert!(!raw(&d).contains("LATE") && !d.app.quit, "{}", raw(&d));
}
