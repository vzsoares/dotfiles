//! The ? box: every screen's keys in it, over a screen that stays as it was.

use super::*;
use crossterm::event::{MouseEvent, MouseEventKind};

const SIZES: [(usize, usize); 3] = [(80, 24), (120, 40), (50, 24)];

/// Each screen with help, and how it is reached; `@` puts the cursor on a row.
const SCREENS: &[(Screen, &[&str])] = &[
    (Screen::List, &[]),
    (Screen::Thread, &["@#843 ", "o"]),
    (Screen::Session, &["@#570 ", "enter"]),
    (Screen::All, &["@#570 ", "enter", "r"]),
    (Screen::Walk, &["@#570 ", "enter", "enter"]),
    (Screen::Full, &["@#570 ", "enter", "enter", "v"]),
    (Screen::Jump, &["@#570 ", "enter", "enter", "esc"]),
    (Screen::Review, &["@#680 ", "enter", "enter", "b", "b"]),
    (Screen::Locked, &["@#680 ", "enter", "enter"]),
    (Screen::Note, &["@Swept", "enter"]),
    (Screen::Delivery, &["@Delivery", "enter", "down"]),
    (
        Screen::DeliveryEntry,
        &["@Delivery", "enter", "down", "enter"],
    ),
    (Screen::Agents, &["S"]),
    (Screen::Yolo, &["S", "y"]),
    (Screen::Effort, &["S", "e"]),
    (Screen::SwitchTools, &["S", "p"]),
    (Screen::SwitchProfiles, &["S", "enter"]),
];

fn on(s: Screen, keys: &[&str], w: usize, h: usize) -> Drv {
    let access = if s == Screen::Locked {
        Access {
            reason: "CLAUDECODE is set".into(),
            ..Access::default()
        }
    } else {
        user()
    };
    let mut d = Drv::new(&format!("box-{s:?}-{w}"), "rich", w, h, &access);
    for k in keys {
        match k.strip_prefix('@') {
            Some(row) => d.focus_on(row),
            None => d.key(k),
        }
    }
    d
}

/// The help's key column as single keys, however its rows are drawn.
fn keys_of(d: &Drv, s: Screen) -> Vec<String> {
    let card = d.app.help_card(s);
    assert!(card.is_some(), "{s:?} has no help");
    let groups = card.map(|c| c.groups).unwrap_or_default();
    let rows = groups.iter().flat_map(|(_, r)| r);
    rows.flat_map(|(k, _)| k.split(' '))
        .map(str::to_owned)
        .collect()
}

/// The screen as help is asked on it: the locked footer is a walk's.
fn asked(d: &Drv) -> Screen {
    d.app.frame().s.unwrap_or(d.app.scr)
}

/// The keys the footer names, which it prints bold.
fn footer_names(d: &Drv, s: Screen) -> Vec<String> {
    let foot = d.app.footer(s, true);
    let bold = foot.iter().flat_map(|l| &l.spans);
    let bold = bold.filter(|x| x.style == crate::line::BOLD);
    let split = bold.flat_map(|x| x.content.split(['/', ' ']));
    split
        .flat_map(|k| match k {
            "←→" => vec!["←".to_owned(), "→".to_owned()],
            k => vec![k.to_owned()],
        })
        .collect()
}

/// The box's columns and rows, from its corners.
fn frame_of(view: &str) -> (usize, usize, usize, usize) {
    let rows: Vec<&str> = view.lines().collect();
    let top = rows.iter().position(|r| r.contains("┌─ keys "));
    let bottom = rows.iter().rposition(|r| r.contains('┘'));
    assert!(top.is_some() && bottom.is_some(), "no box in\n{view}");
    let (top, bottom) = (top.unwrap_or(0), bottom.unwrap_or(0));
    let col = |r: &str, c: char| r.chars().position(|x| x == c);
    let left = col(rows[top], '┌').unwrap_or(0);
    let right = col(rows[top], '┐').unwrap_or(0);
    (left, right + 1, top, bottom + 1)
}

#[test]
fn every_screen_with_help_opens_a_box_that_leaves_it_as_it_was() {
    if !pinned("help::every_screen_with_help_opens_a_box_that_leaves_it_as_it_was") {
        return;
    }
    for (w, h) in SIZES {
        for (s, keys) in SCREENS {
            let mut d = on(*s, keys, w, h);
            assert_eq!(asked(&d), *s, "{}", d.view());
            let (under, cells) = (d.view(), d.cells());
            let at = (d.app.scr, d.app.cursor, d.app.scroll);
            for close in ["q", "esc", "?"] {
                d.wait(300);
                d.key("?");
                assert!(d.app.show_help, "{s:?} {w}x{h}");
                d.fits(&format!("{s:?} help"));
                let (l, r, t, b) = frame_of(&d.view());
                // 80% of the pane, wider when the pane is narrow.
                assert_eq!(b - t, h * 4 / 5, "{s:?} {w}x{h}");
                assert_eq!(r - l, (w * 4 / 5).max((w - 2).min(60)), "{s:?} {w}x{h}");
                assert_eq!(l, (w - (r - l)) / 2, "{s:?} {w}x{h}");
                let over = d.cells();
                for y in 0..h {
                    for x in 0..w {
                        // A wide character beside the box may give way to it.
                        if (l.saturating_sub(1)..=r).contains(&x) && (t..b).contains(&y) {
                            continue;
                        }
                        let p = (u16::try_from(x).unwrap_or(0), u16::try_from(y).unwrap_or(0));
                        assert_eq!(over[p], cells[p], "{s:?} {w}x{h} at {x},{y}");
                    }
                }
                assert_eq!((d.app.scr, d.app.cursor, d.app.scroll), at);
                d.key(close);
                assert!(!d.app.show_help, "{close} on {s:?}");
                assert_eq!(d.view(), under, "{close} on {s:?} {w}x{h}");
                assert_eq!((d.app.scr, d.app.cursor, d.app.scroll), at);
                assert!(!d.app.quit, "{close} quit");
            }
        }
    }
}

#[test]
fn other_keys_do_nothing_under_the_box() {
    if !pinned("help::other_keys_do_nothing_under_the_box") {
        return;
    }
    let others = [
        "enter",
        "a",
        "b",
        "f",
        "s",
        "t",
        "r",
        "R",
        "x",
        "y",
        "m",
        "M",
        "c",
        "S",
        "B",
        "T",
        "z",
        "o",
        "g",
        "G",
        "J",
        "K",
        "left",
        "right",
        "tab",
        "backspace",
        "ctrl+d",
        "ctrl+u",
        "1",
    ];
    for (s, keys) in SCREENS {
        let mut d = on(*s, keys, 80, 24);
        d.key("?");
        let over = d.view();
        let at = (d.app.scr, d.app.cursor, d.app.scroll);
        for k in others {
            d.key(k);
            assert_eq!(d.view(), over, "{k} on {s:?}");
            assert_eq!((d.app.scr, d.app.cursor, d.app.scroll), at, "{k} on {s:?}");
        }
        d.event(Event::Paste("y\n".into()));
        assert_eq!(d.view(), over, "paste on {s:?}");
        let w = d.fake.w();
        assert!(w.sends.is_empty() && w.chiefs.is_empty() && w.revives.is_empty());
    }
}

#[test]
fn the_box_scrolls_when_its_keys_do_not_fit() {
    if !pinned("help::the_box_scrolls_when_its_keys_do_not_fit") {
        return;
    }
    let mut d = on(Screen::List, &[], 50, 16);
    let under = d.view();
    d.key("?");
    let top = d.view();
    d.shows("↑↓ scroll");
    d.shows("more ─┘");
    d.shows("What waits for you");
    for (down, up) in [
        ("down", "up"),
        ("j", "k"),
        ("space", "pgup"),
        ("pgdown", "pgup"),
    ] {
        d.key(down);
        assert_ne!(d.view(), top, "{down}");
        d.key(up);
        assert_eq!(d.view(), top, "{up}");
    }
    for _ in 0..40 {
        d.key("space");
    }
    d.shows("close this help");
    d.hides("more ─┘");
    let end = d.view();
    // Nothing is stored past the end: one step up moves at once.
    d.key("up");
    assert_ne!(d.view(), end);
    let wheel = |kind| {
        Event::Mouse(MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        })
    };
    d.event(wheel(MouseEventKind::ScrollDown));
    assert_eq!(d.view(), end);
    d.event(wheel(MouseEventKind::ScrollUp));
    assert_ne!(d.view(), end);
    assert_eq!(d.app.scroll, 0);
    d.key("esc");
    assert_eq!(d.view(), under);
    d.wait(300);
    // It opens at the top again.
    d.key("?");
    assert_eq!(d.view(), top);
}

/// Every key the help named while it was running text, screen by screen.
const NAMED_BEFORE: &[(Screen, &str)] = &[
    (Screen::List, "S enter z → ← a f m M T r c R B"),
    (Screen::Thread, "tab shift+tab enter f m a c T J K g G y"),
    (Screen::Yolo, "y enter"),
    (Screen::Effort, ""),
    (Screen::Agents, "y m e x enter a p"),
    (Screen::SwitchTools, ""),
    (Screen::SwitchProfiles, ""),
    (Screen::Session, "S p y"),
    (Screen::All, "↑↓ pgup pgdn J K enter t y"),
    (Screen::Walk, "a-d f s t v y ← shift+tab → esc l J K"),
    (Screen::Full, ""),
    (Screen::Jump, "enter esc"),
    (Screen::Review, "n l ←"),
    (Screen::Locked, "y"),
    (Screen::Note, "enter m f T J K y"),
    (Screen::Delivery, "enter r R B x a f"),
    (Screen::DeliveryEntry, "r R B f x J K"),
];

#[test]
fn no_key_is_lost_from_the_help_or_the_footer() {
    if !pinned("help::no_key_is_lost_from_the_help_or_the_footer") {
        return;
    }
    assert_eq!(NAMED_BEFORE.len(), SCREENS.len());
    for (s, before) in NAMED_BEFORE {
        let keys = SCREENS.iter().find(|(x, _)| x == s).map(|(_, k)| *k);
        assert!(keys.is_some(), "{s:?}");
        let d = on(*s, keys.unwrap_or_default(), 120, 40);
        let now = keys_of(&d, *s);
        let footer = footer_names(&d, *s);
        assert!(!footer.is_empty(), "{s:?}");
        let before = before.split_whitespace().map(str::to_owned);
        for k in before.chain(footer) {
            assert!(now.contains(&k), "{s:?} lost {k}: {now:?}");
        }
        for k in ["?", "q", "esc", "g", "G", "pgup", "pgdn", "J", "K"] {
            assert!(now.iter().any(|x| x == k), "{s:?} lacks {k}");
        }
    }
}

#[test]
fn the_box_keeps_what_the_screen_adds() {
    if !pinned("help::the_box_keeps_what_the_screen_adds") {
        return;
    }
    // Vim text boxes.
    let mut d = on(Screen::List, &[], 120, 40);
    d.app.registers = Some(SharedRegisters::default());
    let keys = keys_of(&d, Screen::List);
    for k in ["ctrl+d", "ctrl+g"] {
        assert!(keys.iter().any(|x| x == k), "{k}: {keys:?}");
    }
    // An entry with nothing to resend says nothing of resending.
    let mut d = on(Screen::Delivery, &["@Delivery", "enter"], 120, 40);
    while d.app.cursor_entry().is_some_and(|e| !e.body.is_empty()) {
        d.key("down");
    }
    for s in [Screen::Delivery, Screen::DeliveryEntry] {
        let keys = keys_of(&d, s);
        assert!(keys.iter().any(|x| x == "x"), "{keys:?}");
        assert!(!keys.iter().any(|x| x == "r" || x == "R"), "{keys:?}");
        d.key("enter");
    }
}

#[test]
fn a_key_for_a_box_that_is_gone_does_not_act_on_the_screen() {
    if !pinned("help::a_key_for_a_box_that_is_gone_does_not_act_on_the_screen") {
        return;
    }
    // A held key closes the box and its repeats stop there.
    let mut d = on(Screen::List, &[], 80, 24);
    d.keys(&["?", "esc", "esc", "esc"]);
    assert!(!d.app.quit && !d.app.quitting && !d.app.show_help);
    d.wait(300);
    d.key("q");
    assert!(d.app.quit);

    // The question is answered elsewhere while the box covers it.
    let mut d = on(Screen::Walk, &["@#570 ", "enter", "enter"], 80, 24);
    let was = d.app.on_screen();
    d.key("?");
    d.sql("UPDATE decisions SET status = 'answered', delivery = 'sent' WHERE id = '570.1'");
    d.pass(16);
    assert_ne!(d.app.on_screen(), was, "{}", d.view());
    assert!(!d.app.show_help, "{}", d.view());
    let now = (d.app.on_screen(), d.app.cursor);
    for k in ["q", "esc", "down", "space"] {
        d.key(k);
        assert_eq!((d.app.on_screen(), d.app.cursor), now, "{k}");
    }
    // Nor does a pick typed for the question that was under the box.
    d.letter_after(0, 'a');
    assert!(d.app.drafts.is_empty() && d.app.picks.is_empty());
    d.wait(1500);
    d.key("esc");
    assert_eq!(d.app.scr, Screen::Jump, "{}", d.view());

    // A quit warning is not left under the box.
    let mut d = on(Screen::List, &[], 80, 24);
    d.keys(&["c", "type:later", "esc"]);
    d.wait(300);
    d.keys(&["?", "ctrl+c"]);
    assert!(!d.app.quit && !d.app.show_help);
    d.shows("ctrl+c again");

    // ? after y drops the copy and opens the box.
    let mut d = on(Screen::Walk, &["@#926", "enter", "enter"], 80, 24);
    d.keys(&["y", "?"]);
    assert!(d.app.show_help, "{}", d.view());

    // A pane with no room for a box opens none, so its keys still work.
    let mut d = on(Screen::List, &[], 6, 24);
    d.key("?");
    assert!(!d.app.show_help);
}
