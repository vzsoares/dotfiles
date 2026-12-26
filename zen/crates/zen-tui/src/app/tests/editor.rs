//! The one-line vim fields, and ctrl+g with a stub editor in all seven boxes.

use super::paste::{copies, file, paste};
use super::*;
use crate::editor;
use crate::textbox::{SharedRegisters, TextBox};
use nanduti_vim::Mode;

type Box7 = (&'static str, &'static str, &'static [&'static str], Screen);

const BOXES: [Box7; 7] = [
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
    ("refile", "Swept", &["T"], Screen::Refile),
    ("model", "", &["S", "m"], Screen::Model),
];

fn open(name: &str, (_, row, keys, scr): &Box7) -> Drv {
    let mut d = Drv::open(&format!("editor-{name}"), "rich");
    d.app.registers = Some(SharedRegisters::default());
    if !row.is_empty() {
        d.focus_on(row);
    }
    d.keys(keys);
    assert_eq!(d.app.scr, *scr, "{name}:\n{}", d.view());
    assert_eq!(mode(&d), Some(Mode::Insert), "{name}");
    d
}

fn mode(d: &Drv) -> Option<Mode> {
    d.app.shown_box().and_then(TextBox::mode)
}

fn raw(d: &Drv) -> String {
    d.app
        .shown_box()
        .map_or_else(String::new, |b| b.raw().to_owned())
}

fn set(d: &mut Drv, text: &str) {
    d.keys(&["ctrl+u"]);
    for _ in 0..raw(d).chars().count() {
        d.key("backspace");
    }
    d.key(&format!("type:{text}"));
}

/// ctrl+g, with `script` as the editor: `$1` is the file. Returns what it got.
fn edit_with(d: &mut Drv, script: &str) -> String {
    let stub = d.dir.join("editor.sh");
    assert!(std::fs::write(&stub, script).is_ok());
    d.key("ctrl+g");
    let Some(text) = d.app.take_edit() else {
        panic!("ctrl+g asked for no editor:\n{}", d.view());
    };
    let command = format!("sh {}", stub.display());
    let out = editor::edit(&text, &d.ctx.cache, &command, false, &mut |c| c.status());
    d.app.edited(out);
    d.settle();
    let left: Vec<_> = std::fs::read_dir(&d.ctx.cache)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| n.to_string_lossy().starts_with("edit-"))
        .collect();
    assert!(left.is_empty(), "temp files left: {left:?}");
    text
}

/// How much has left the panel; opening the talk note already sends one.
fn sent(d: &Drv) -> usize {
    let w = d.fake.w();
    w.chiefs.len() + w.sends.len()
}

#[test]
fn every_box_goes_to_the_editor_and_back() {
    if !pinned("editor::every_box_goes_to_the_editor_and_back") {
        return;
    }
    for b in &BOXES {
        let (name, _, _, scr) = b;
        let mut d = open(name, b);
        let before = sent(&d);
        set(&mut d, "ação");
        let got = edit_with(&mut d, "printf 'olá %s' \"$(cat \"$1\")\" >\"$1\"\n");
        assert_eq!(got, "ação", "{name}");
        assert_eq!(raw(&d), "olá ação", "{name}");
        assert_eq!((d.app.scr, mode(&d)), (*scr, Some(Mode::Insert)), "{name}");
        // Saved as it was, or given up on: the text stays.
        for (script, why) in [
            ("true\n", ""),
            ("echo junk >\"$1\"; exit 1\n", "the editor exited 1"),
            ("kill -9 $$\n", "the editor was killed: text unchanged"),
            (
                "echo junk >\"$1\"; kill -9 $$\n",
                "the editor was killed: text unchanged; your save is in",
            ),
            ("rm \"$1\"\n", "cannot read the edited file"),
        ] {
            edit_with(&mut d, script);
            assert_eq!(raw(&d), "olá ação", "{name} {script}");
            d.shows(why);
        }
        // The one save that was not given up is kept, and only that one.
        let kept: Vec<_> = std::fs::read_dir(&d.ctx.cache)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("kept-"))
            .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
            .collect();
        assert_eq!(kept, ["junk\n"], "{name}");
        // Emptied is emptied, and one u brings the text back.
        edit_with(&mut d, ": >\"$1\"\n");
        assert_eq!((raw(&d).as_str(), d.app.scr), ("", *scr), "{name}");
        d.keys(&["esc", "type:u"]);
        assert_eq!(raw(&d), "olá ação", "{name}");
        assert_eq!(sent(&d), before, "{name}");
    }
}

#[test]
fn no_key_reaches_the_panel_while_the_editor_runs() {
    if !pinned("editor::no_key_reaches_the_panel_while_the_editor_runs") {
        return;
    }
    for b in &BOXES {
        let (name, _, _, scr) = b;
        let mut d = open(name, b);
        let before = sent(&d);
        set(&mut d, "kept");
        d.key("ctrl+g");
        for _ in 0..2 {
            d.keys(&[
                "type:x", "enter", "ctrl+d", "esc", "esc", "ctrl+c", "ctrl+g",
            ]);
            paste(&mut d, "pasted");
            assert_eq!((raw(&d).as_str(), d.app.scr), ("kept", *scr), "{name}");
            assert!(!d.app.quit && !d.app.quit_asked, "{name}");
            // The same once the runtime has taken the text.
            let _ = d.app.take_edit();
        }
        assert_eq!(d.app.take_edit(), None, "{name}");
        d.app.edited(editor::Edited::Same);
        d.key("type:x");
        assert_eq!(raw(&d), "keptx", "{name}");
        assert_eq!(sent(&d), before, "{name}");
    }
}

#[test]
fn chips_go_to_the_editor_as_text_or_label_and_come_back_chips() {
    if !pinned("editor::chips_go_to_the_editor_as_text_or_label_and_come_back_chips") {
        return;
    }
    let long = "um\ndois\ntrês\nquatro\ncinco\n";
    for b in &BOXES[..5] {
        let (name, ..) = b;
        let mut d = open(&format!("chips-{name}"), b);
        let at_open = sent(&d);
        d.key("type:vê ");
        paste(&mut d, long);
        let a = file(&d, "a.png", 5);
        paste(&mut d, &a);
        let before = raw(&d);
        assert!(before.contains("[Pasted text #1"), "{name}: {before}");
        // The file holds the pasted text and the file's label, 0600.
        let seen = d.dir.join("seen");
        let got = edit_with(
            &mut d,
            &format!("ls -l \"$1\" >{}\necho fim >>\"$1\"\n", seen.display()),
        );
        assert!(got.starts_with("vê um\ndois") && got.contains("a.png · 5 B]"));
        let mode = std::fs::read_to_string(&seen).unwrap_or_default();
        assert!(mode.starts_with("-rw-------"), "{name}: {mode}");
        assert_eq!(raw(&d), format!("{before}\nfim"), "{name}");
        assert_eq!(copies(&d), ["a.png"], "{name}");
        // A label deleted in the editor comes back with u, its file kept.
        edit_with(&mut d, "echo nada >\"$1\"\n");
        assert_eq!(raw(&d), "nada", "{name}");
        d.keys(&["esc", "type:u"]);
        assert_eq!(raw(&d), format!("{before}\nfim"), "{name}");
        assert_eq!(copies(&d), ["a.png"], "{name}");
        assert_eq!(sent(&d), at_open, "{name}");
    }
}

#[test]
fn ctrl_g_waits_for_a_clipboard_read_and_is_nothing_in_a_plain_box() {
    if !pinned("editor::ctrl_g_waits_for_a_clipboard_read_and_is_nothing_in_a_plain_box") {
        return;
    }
    for b in &BOXES {
        let mut d = open(&format!("plain-{}", b.0), b);
        d.app.registers = None;
        d.app.open_box();
        d.key("ctrl+g");
        assert_eq!(d.app.take_edit(), None, "{}", b.0);
        d.hides("ctrl+g");
    }
    let mut d = open("reading", &BOXES[2]);
    for keys in [&["ctrl+v"][..], &["esc", "ctrl+v"]] {
        for k in keys {
            let code = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
            // Not run: the read stays in flight.
            d.app.update(Msg::Term(Event::Key(match *k {
                "ctrl+v" => code('v'),
                _ => KeyCode::Esc.into(),
            })));
        }
        d.app.update(Msg::Term(Event::Key(KeyEvent::new(
            KeyCode::Char('g'),
            KeyModifiers::CONTROL,
        ))));
        assert_eq!(d.app.take_edit(), None, "{keys:?}");
        d.settle();
    }
}

#[test]
fn a_one_line_field_takes_a_second_esc_to_drop_a_change() {
    if !pinned("editor::a_one_line_field_takes_a_second_esc_to_drop_a_change") {
        return;
    }
    for b in &BOXES[5..] {
        let (name, _, _, scr) = b;
        for change in [false, true] {
            for from in [&["esc"][..], &["esc", "type:v", "esc"], &["ctrl+c"]] {
                let mut d = open(&format!("esc-{name}-{change}-{}", from.len()), b);
                if change {
                    d.key("type:zz");
                }
                d.keys(from);
                assert_eq!((d.app.scr, mode(&d)), (*scr, Some(Mode::Normal)));
                d.key("esc");
                if change {
                    d.shows("esc again drops the change");
                    assert_eq!(d.app.scr, *scr, "{name}");
                    // Any other key takes the warning back.
                    d.keys(&["type:h", "esc"]);
                    assert_eq!(d.app.scr, *scr, "{name}");
                    d.key("esc");
                }
                assert_ne!(d.app.scr, *scr, "{name} {change}:\n{}", d.view());
            }
        }
    }
}

#[test]
fn enter_saves_a_one_line_field_from_every_mode() {
    if !pinned("editor::enter_saves_a_one_line_field_from_every_mode") {
        return;
    }
    for (i, keys) in [&[][..], &["esc"], &["esc", "type:v"], &["esc", "type:d"]]
        .iter()
        .enumerate()
    {
        for b in &BOXES[5..] {
            let (name, _, _, scr) = b;
            let mut d = open(&format!("enter-{name}-{i}"), b);
            set(&mut d, "77");
            d.shows("enter save");
            d.keys(keys);
            d.key("enter");
            assert_ne!(d.app.scr, *scr, "{name} {keys:?}:\n{}", d.view());
            if *scr == Screen::Refile {
                d.shows("note → #77");
            }
        }
    }
}

#[test]
fn nothing_puts_a_second_line_or_a_file_in_a_one_line_field() {
    if !pinned("editor::nothing_puts_a_second_line_or_a_file_in_a_one_line_field") {
        return;
    }
    let mut d = open("line", &BOXES[5]);
    set(&mut d, "7");
    paste(&mut d, "8\r\n9\n");
    assert_eq!((raw(&d).as_str(), d.app.scr), ("78 9", Screen::Refile));
    d.keys(&["esc", "type:yyp"]);
    assert_eq!(raw(&d), "78 978 9");
    d.keys(&["type:u", "type:oa", "esc", "type:Ob", "esc"]);
    assert!(!raw(&d).contains('\n'), "{}", raw(&d));
    let got = edit_with(&mut d, "printf '1\\n2\\n\\n' >\"$1\"\n");
    assert!(!got.contains('\n'), "{got:?}");
    assert_eq!(raw(&d), "1 2");
    assert_eq!(sent(&d), 0);

    // A long paste is one line too, not a chip, and so is a chip yanked.
    for b in &BOXES[5..] {
        let mut d = open(&format!("long-{}", b.0), b);
        set(&mut d, "");
        paste(&mut d, "1\r\n2\r\n3\r\n4\r\n5\r\n");
        assert_eq!(raw(&d), "1 2 3 4 5", "{}", b.0);
    }
    let mut d = open("line-yank", &BOXES[2]);
    paste(&mut d, "1\n2\n3\n4\n5");
    d.keys(&["esc", "type:yy", "esc", "esc"]);
    d.focus_on("Swept");
    d.keys(&["T", "esc", "type:p"]);
    assert!(raw(&d).contains("1 2 3 4 5"), "{}", raw(&d));

    // ctrl+c, the other way out of insert mode, asks once before it quits.
    let mut d = open("quit-model", &BOXES[6]);
    d.keys(&["type:zz", "ctrl+c", "ctrl+c"]);
    d.shows("ctrl+c again to quit");
    assert!(!d.app.quit);

    // A file chip yanked elsewhere stays there.
    let mut d = open("line-chip", &BOXES[2]);
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    d.keys(&["esc", "type:yy", "esc", "esc"]);
    d.focus_on("Swept");
    d.keys(&["T", "esc", "type:p"]);
    d.shows("not pasted: this field takes text, not files");
    assert!(!raw(&d).contains("a.png"), "{}", raw(&d));
}
