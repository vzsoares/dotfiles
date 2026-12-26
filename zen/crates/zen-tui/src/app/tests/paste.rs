use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::*;
use crate::clipboard::{Cancel, Data, Error as Clip};

/// A file of `size` bytes outside the panel's home.
pub(super) fn file(d: &Drv, name: &str, size: usize) -> String {
    let src = d.dir.join("src");
    assert!(fs::create_dir_all(&src).is_ok());
    let p = src.join(name);
    assert!(fs::write(&p, vec![b'x'; size]).is_ok(), "{name:?}");
    p.display().to_string()
}

fn draft_dirs(d: &Drv) -> Vec<PathBuf> {
    let drafts = d.ctx.home.join(".cache/zen/attach/draft");
    let listed = fs::read_dir(drafts).into_iter().flatten().flatten();
    listed.map(|e| e.path()).collect()
}

/// The names of every draft copy.
pub(super) fn copies(d: &Drv) -> Vec<String> {
    let mut out: Vec<String> = draft_dirs(d)
        .iter()
        .flat_map(|dir| fs::read_dir(dir).into_iter().flatten().flatten())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

pub(super) fn paste(d: &mut Drv, text: &str) {
    d.event(Event::Paste(text.to_owned()));
}

/// The line an attached copy of `name` sends.
pub(super) fn attached(d: &Drv, name: &str, size: &str) -> String {
    let dir = draft_dirs(d)
        .into_iter()
        .find(|dir| dir.join(name).is_file())
        .unwrap_or_default();
    format!("[Attached: {} ({size})]", dir.join(name).display())
}

/// The clipboard holds `data`; an image is written where the read asks.
pub(super) fn holds(d: &mut Drv, data: std::result::Result<Data, Clip>, image: usize) {
    let data = std::sync::Mutex::new(Some(data));
    d.ctx.clip = Box::new(move |dir: &Path, _: &Cancel| {
        let png = dir.join("clip.png");
        if image > 0 {
            assert!(fs::write(&png, vec![0; image]).is_ok());
            return Ok(Data {
                image: Some(png),
                ..Data::default()
            });
        }
        let taken = data.lock().ok().and_then(|mut d| d.take());
        taken.unwrap_or(Ok(Data::default()))
    });
}

#[test]
fn chips_show_name_and_size_and_chief_gets_the_attached_lines() {
    if !pinned("paste::chips_show_name_and_size_and_chief_gets_the_attached_lines") {
        return;
    }
    let mut d = Drv::open("paste-chips", "rich");
    let (shot, doc) = (file(&d, "shot.png", 214 * 1024), file(&d, "notes.txt", 10));
    d.keys(&["c", "type:look at "]);
    paste(&mut d, &format!("{shot}\n{doc}"));
    d.key("type:thanks");
    d.shows("[Image #1: shot.png · 214 KB] [File #2: notes.txt · 10 B] thanks");
    assert_eq!(copies(&d), ["notes.txt", "shot.png"]);
    let mode = |p: &Path| fs::metadata(p).map(|m| m.permissions().mode() & 0o777).ok();
    let dir = draft_dirs(&d).remove(0);
    assert_eq!(
        (mode(&dir), mode(&dir.join("shot.png"))),
        (Some(0o700), Some(0o600))
    );
    let want = format!(
        "look at\n{}\n{}\nthanks",
        attached(&d, "shot.png", "214 KB"),
        attached(&d, "notes.txt", "10 B")
    );
    d.key("ctrl+d");
    assert_eq!(d.fake.w().chiefs, [want]);
    assert_eq!(copies(&d).len(), 2, "a send keeps the copies");
    d.key("c");
    d.hides("#1:");
    d.keys(&["type:next", "ctrl+d"]);
    assert_eq!(d.fake.w().chiefs[1], "next");
    assert_eq!(copies(&d).len(), 2);
}

#[test]
fn a_wrong_guess_is_plain_text_and_costs_nothing() {
    if !pinned("paste::a_wrong_guess_is_plain_text_and_costs_nothing") {
        return;
    }
    let mut d = Drv::open("paste-guess", "rich");
    let bad = format!("{} {}", file(&d, "a.png", 5), "/nonexistent/gone.png");
    d.key("c");
    paste(&mut d, &bad);
    d.key("ctrl+d");
    assert_eq!(d.fake.w().chiefs, [bad]);
    assert!(draft_dirs(&d).is_empty());
}

#[test]
fn a_refusal_is_one_line_until_the_next_key() {
    if !pinned("paste::a_refusal_is_one_line_until_the_next_key") {
        return;
    }
    let mut d = Drv::open("paste-refusal", "rich");
    let big = file(&d, "big.bin", (10 << 20) + 1);
    d.key("c");
    paste(&mut d, &big);
    d.shows("» not pasted: big.bin: over the per-file cap (10 MiB)");
    assert!(draft_dirs(&d).is_empty());
    d.key("type:x");
    d.hides("not pasted");
    d.shows("┃ x");
    // A name cannot write to the screen.
    let hostile = file(&d, "t\x1b]0;pwned\x07\x1b[2J.txt", 1);
    paste(&mut d, &hostile);
    assert!(!d.view().contains("\x1b]0;") && !d.view().contains('\x07'));
}

#[test]
fn backspace_and_discard_remove_the_copy() {
    if !pinned("paste::backspace_and_discard_remove_the_copy") {
        return;
    }
    let mut d = Drv::open("paste-remove", "rich");
    let shot = file(&d, "zażółć shot.png", 2048);
    d.keys(&["c", "type:é "]);
    paste(&mut d, &shot);
    assert_eq!(copies(&d), ["zażółć shot.png"]);
    d.key("backspace");
    d.shows("┃ é");
    d.hides("Image #");
    assert!(draft_dirs(&d).is_empty());

    // Esc keeps the chief draft and its copy; emptying the box discards both.
    paste(&mut d, &shot);
    d.keys(&["esc", "c"]);
    assert_eq!(copies(&d).len(), 1);
    d.key("ctrl+u");
    assert!(draft_dirs(&d).is_empty(), "{:?}", copies(&d));

    // A label edited away is text; leaving then drops its copy.
    paste(&mut d, &shot);
    d.keys(&["ctrl+a", "delete"]);
    assert_eq!(copies(&d).len(), 1, "a typo can still be undone");
    d.key("esc");
    assert!(draft_dirs(&d).is_empty());
    d.keys(&["c", "ctrl+d"]);
    assert!(!d.fake.w().chiefs[0].contains("[Attached"));
}

#[test]
fn a_failed_send_keeps_text_chips_and_files() {
    if !pinned("paste::a_failed_send_keeps_text_chips_and_files") {
        return;
    }
    let mut d = Drv::open("paste-failed", "rich");
    d.sql("DROP TABLE chats");
    d.keys(&["c", "type:hi "]);
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    d.key("ctrl+d");
    d.shows("message chief");
    d.shows("hi [Image #1: a.png · 5 B]");
    assert_eq!(copies(&d), ["a.png"]);
    d.keys(&["backspace"]);
    assert!(draft_dirs(&d).is_empty());
}

#[test]
fn every_box_takes_a_paste() {
    if !pinned("paste::every_box_takes_a_paste") {
        return;
    }
    let boxes: &[(&str, &str, &[&str], Screen, bool)] = &[
        (
            "free",
            "#570 ",
            &["enter", "enter", "f"],
            Screen::Free,
            true,
        ),
        ("reply", "Swept", &["f"], Screen::Reply, true),
        ("chief", "", &["c"], Screen::Chief, true),
        (
            "review-note",
            "#570 ",
            &["enter", "enter", "b", "a", "s", "n"],
            Screen::ReviewNote,
            true,
        ),
        (
            "talk-note",
            "#570 ",
            &["enter", "t", "enter", "space", "enter"],
            Screen::TalkNote,
            true,
        ),
        ("refile", "Swept", &["T"], Screen::Refile, false),
        ("model", "", &["S", "m"], Screen::Model, false),
    ];
    for (name, row, keys, scr, takes) in boxes {
        let mut d = Drv::open(&format!("paste-box-{name}"), "rich");
        if !row.is_empty() {
            d.focus_on(row);
        }
        d.keys(keys);
        assert_eq!(d.app.scr, *scr, "{name}:\n{}", d.view());
        d.keys(&["ctrl+u"]);
        let a = file(&d, "a.png", 5);
        paste(&mut d, &a);
        let chip = d.text().contains("[Image #1: a.png");
        assert_eq!(chip, *takes, "{name}:\n{}", d.view());
        assert_eq!(!copies(&d).is_empty(), *takes, "{name}");
        if *scr == Screen::Refile {
            d.shows("not pasted: a task takes text, not files");
        }
        d.keys(&["ctrl+u"]);
        paste(&mut d, "plain words");
        d.shows("plain words");
    }
}

#[test]
fn a_reply_sends_the_attached_line_and_keeps_the_copy() {
    if !pinned("paste::a_reply_sends_the_attached_line_and_keeps_the_copy") {
        return;
    }
    let mut d = Drv::open("paste-reply", "rich");
    d.focus_on("Swept");
    d.keys(&["f", "type:see "]);
    let r = file(&d, "r.txt", 4);
    paste(&mut d, &r);
    let line = attached(&d, "r.txt", "4 B");
    d.key("ctrl+d");
    let reply = d.fake.w().sends[0].1.clone();
    assert!(reply.contains(&format!("see\n{line}")), "{reply}");
    assert_eq!(copies(&d), ["r.txt"]);
    // The next reply starts clean and leaves that copy.
    d.focus_on("Swept");
    d.keys(&["f", "esc", "esc"]);
    assert_eq!(copies(&d), ["r.txt"]);
}

#[test]
fn a_free_answer_keeps_the_copy_its_draft_points_at() {
    if !pinned("paste::a_free_answer_keeps_the_copy_its_draft_points_at") {
        return;
    }
    let mut d = Drv::open("paste-free", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "f"]);
    let keep = file(&d, "keep.txt", 4);
    paste(&mut d, &keep);
    let line = attached(&d, "keep.txt", "4 B");
    d.key("esc");
    assert_eq!(d.db(Inbox::drafts)["570.1"].text.trim_end(), line);
    d.keys(&["f", "esc"]);
    assert_eq!(copies(&d), ["keep.txt"], "reopening the box keeps it");
    d.keys(&["f", "ctrl+d"]);
    assert_eq!(d.db(Inbox::drafts)["570.1"].text.trim_end(), line);
    assert_eq!(copies(&d), ["keep.txt"]);
}

#[test]
fn review_and_talk_notes_send_the_attached_line() {
    if !pinned("paste::review_and_talk_notes_send_the_attached_line") {
        return;
    }
    let mut d = Drv::open("paste-review", "rich");
    d.sql("DELETE FROM decisions WHERE id = '570.g'");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "b", "c", "n", "type:ok "]);
    assert_eq!(d.app.scr, Screen::ReviewNote, "{}", d.view());
    let n = file(&d, "n.txt", 4);
    paste(&mut d, &n);
    let line = attached(&d, "n.txt", "4 B");
    d.key("ctrl+d");
    let sent = d.fake.w().sends[0].1.clone();
    assert!(sent.contains(&format!("ok\n{line}")), "{sent}");
    assert_eq!(copies(&d), ["n.txt"]);

    let mut d = Drv::open("paste-talk", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "t", "enter", "space", "enter"]);
    let t = file(&d, "t.txt", 4);
    paste(&mut d, &t);
    let line = attached(&d, "t.txt", "4 B");
    d.key("ctrl+d");
    assert_eq!(d.ask("570.1").note, line);
    assert_eq!(copies(&d), ["t.txt"]);
}

#[test]
fn over_the_limit_the_chat_and_a_reply_go_as_a_file_with_the_lines_inside() {
    if !pinned("paste::over_the_limit_the_chat_and_a_reply_go_as_a_file_with_the_lines_inside") {
        return;
    }
    let mut d = Drv::open("paste-spill", "rich");
    let tail = file(&d, "tail.txt", 5);
    let long = "w ".repeat(5000);
    let spilled = |sent: &str| {
        let path = pointed(sent, "[Long message: ", " (");
        fs::read_to_string(path).unwrap_or_default()
    };
    d.key("c");
    paste(&mut d, &tail);
    let line = attached(&d, "tail.txt", "5 B");
    paste(&mut d, &long);
    d.key("ctrl+d");
    let sent = d.fake.w().chiefs[0].clone();
    assert_eq!(spilled(&sent), format!("{line}\n{long}"));

    d.focus_on("Swept");
    d.key("f");
    paste(&mut d, &tail);
    paste(&mut d, &long);
    d.key("ctrl+d");
    let reply = d.fake.w().sends[0].1.clone();
    assert!(spilled(&reply).contains("[Attached: "), "{reply}");
}

#[test]
fn over_the_limit_a_free_answer_with_files_stays_in_the_box() {
    if !pinned("paste::over_the_limit_a_free_answer_with_files_stays_in_the_box") {
        return;
    }
    let mut d = Drv::open("paste-long-free", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "f"]);
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    paste(&mut d, &"w ".repeat(3000));
    for key in ["esc", "ctrl+d"] {
        d.key(key);
        assert_eq!(d.app.scr, Screen::Free, "{key}");
        d.shows("over the 3900 byte limit here");
    }
    // A second esc in a row leaves; any other key between starts over.
    d.keys(&["esc", "type:x", "esc"]);
    assert_eq!(d.app.scr, Screen::Free);
    d.shows("esc again leaves without saving");
    d.shows("esc back");
    d.hides("esc keep");
    d.key("esc");
    assert_eq!(d.app.scr, Screen::Walk);
    assert!(d.db(Inbox::drafts).is_empty());
}

#[test]
fn ctrl_v_and_an_empty_paste_take_what_the_clipboard_holds() {
    if !pinned("paste::ctrl_v_and_an_empty_paste_take_what_the_clipboard_holds") {
        return;
    }
    let mut d = Drv::open("paste-clip", "rich");
    d.key("c");
    holds(&mut d, Ok(Data::default()), 3000);
    d.key("ctrl+v");
    d.shows("[Image #1: screenshot-120000.png · 3 KB]");

    let f = file(&d, "f.txt", 7);
    let files = Data {
        files: vec![f.clone()],
        ..Data::default()
    };
    holds(&mut d, Ok(files), 0);
    paste(&mut d, "");
    d.shows("[File #2: f.txt · 7 B]");

    let text = |t: &str| Data {
        text: t.into(),
        ..Data::default()
    };
    holds(&mut d, Ok(text(&f)), 0);
    d.key("ctrl+v");
    d.shows("[File #3: f-2.txt · 7 B]");
    holds(&mut d, Ok(text("copied words")), 0);
    d.key("ctrl+v");
    d.shows("copied words");

    for (got, line) in [
        (
            Ok(Data::default()),
            "nothing to paste: the clipboard has no image, file or text",
        ),
        (Err(Clip::Timeout), "clipboard read timed out after 5 s"),
        (
            Err(Clip::Failed("osascript exited 1: no window server".into())),
            "clipboard read failed: osascript exited 1",
        ),
    ] {
        holds(&mut d, got, 0);
        d.key("ctrl+v");
        d.shows(line);
    }
    // The temp folders of the reads are gone.
    let left = fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with(&format!("zen-paste-{}-", std::process::id()))
        })
        .count();
    assert_eq!(left, 0);
}

/// A key without running the commands it queues.
fn press(d: &mut Drv, code: KeyCode, m: KeyModifiers) {
    d.app.update(Msg::Term(Event::Key(KeyEvent::new(code, m))));
}

/// Starts a read of an image and returns it unfinished.
fn reading(d: &mut Drv) -> Cmd {
    holds(d, Ok(Data::default()), 100);
    press(d, KeyCode::Char('v'), KeyModifiers::CONTROL);
    assert_eq!(d.app.out.len(), 1);
    d.app.out.remove(0)
}

fn finish(d: &mut Drv, read: Cmd) {
    if let Some(m) = read(&d.ctx) {
        d.send(m);
    }
}

#[test]
fn a_read_that_ends_late_lands_nowhere() {
    if !pinned("paste::a_read_that_ends_late_lands_nowhere") {
        return;
    }
    let mut d = Drv::open("paste-late", "rich");
    d.key("c");
    let read = reading(&mut d);
    d.shows("» reading clipboard…");
    d.key("type:meanwhile");
    d.shows("meanwhile");
    press(&mut d, KeyCode::Char('v'), KeyModifiers::CONTROL);
    assert!(d.app.out.is_empty(), "one read at a time");
    finish(&mut d, read);
    d.shows("[Image #1:");
    d.hides("reading clipboard");
    d.key("ctrl+u");

    // Left and opened again.
    let read = reading(&mut d);
    d.keys(&["esc", "c"]);
    finish(&mut d, read);
    d.hides("Image #");

    // Left for another box.
    let read = reading(&mut d);
    d.key("esc");
    d.focus_on("Swept");
    d.key("f");
    finish(&mut d, read);
    d.hides("Image #");
    d.keys(&["esc", "esc"]);

    // Sent.
    d.keys(&["c", "ctrl+u", "type:only text"]);
    let read = reading(&mut d);
    d.key("ctrl+d");
    finish(&mut d, read);
    assert_eq!(d.fake.w().chiefs, ["only text"]);
    d.key("c");
    d.hides("Image #");
    assert!(draft_dirs(&d).is_empty());
}

#[test]
fn quitting_ends_the_read() {
    if !pinned("paste::quitting_ends_the_read") {
        return;
    }
    let mut d = Drv::open("paste-quit", "rich");
    let (tx, rx) = mpsc::channel();
    d.ctx.clip = Box::new(move |_, cancel: &Cancel| {
        let until = Instant::now() + Duration::from_secs(20);
        while !cancel.cancelled() && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        let _ = tx.send(cancel.cancelled());
        Err(Clip::Timeout)
    });
    d.key("c");
    press(&mut d, KeyCode::Char('v'), KeyModifiers::CONTROL);
    let read = d.app.out.remove(0);
    let ctx = &d.ctx;
    let app = &mut d.app;
    thread::scope(|s| {
        s.spawn(|| assert!(read(ctx).is_none()));
        app.update(Msg::Term(Event::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        ))));
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(true));
    });
}

#[test]
fn a_starting_panel_drops_old_drafts_only() {
    if !pinned("paste::a_starting_panel_drops_old_drafts_only") {
        return;
    }
    let mut d = Drv::open("paste-prune", "rich");
    let attach = d.ctx.home.join(".cache/zen/attach");
    let (old, fresh, item) = (
        attach.join("draft/20260101-000000-1"),
        attach.join("draft/20261125-000000-1"),
        attach.join("n12"),
    );
    for dir in [&old, &fresh, &item] {
        assert!(fs::create_dir_all(dir).is_ok());
    }
    // An agent's panel: the disk cleanup stays off.
    d.ctx.housekeeping = true;
    let locked = Access::default();
    let mut app = App::new(&d.ctx, &locked, d.dir.join("state.json"));
    app.quiet_scans();
    app.start(92, 29);
    let cmd = app.out.remove(0);
    assert!(cmd(&d.ctx).is_none());
    assert!(!old.exists() && fresh.exists() && item.exists());
}

#[test]
fn drafts_and_screenshots_are_named_in_local_time() {
    if !pinned_in(
        "paste::drafts_and_screenshots_are_named_in_local_time",
        "Etc/GMT+3",
    ) {
        return;
    }
    let mut d = Drv::open("paste-zone", "rich");
    d.key("c");
    holds(&mut d, Ok(Data::default()), 10);
    d.key("ctrl+v");
    d.shows("[Image #1: screenshot-090000.png");
    let dir = draft_dirs(&d).remove(0);
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    assert_eq!(name.as_deref(), Some("20261201-090000-1"));
}

#[test]
fn a_real_read_past_its_deadline_says_so_and_frees_the_box() {
    if !pinned("paste::a_real_read_past_its_deadline_says_so_and_frees_the_box") {
        return;
    }
    let mut d = Drv::open("paste-deadline", "rich");
    let bin = d.dir.join("slow");
    assert!(fs::write(&bin, "#!/bin/sh\nsleep 30\n").is_ok());
    assert!(fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).is_ok());
    d.ctx.clip = Box::new(move |dir: &Path, cancel: &Cancel| {
        let until = Instant::now() + Duration::from_millis(200);
        crate::clipboard::Read1 { dir, cancel, until }.mac(&bin)
    });
    d.keys(&["c", "ctrl+v"]);
    d.shows("clipboard read timed out after 5 s");
    d.hides("reading clipboard");
    // The next read starts.
    press(&mut d, KeyCode::Char('v'), KeyModifiers::CONTROL);
    assert_eq!(d.app.out.len(), 1);
}

#[test]
fn a_reopened_answer_is_measured_against_the_real_limit() {
    if !pinned("paste::a_reopened_answer_is_measured_against_the_real_limit") {
        return;
    }
    let mut d = Drv::open("paste-limit", "rich");
    d.fake.w().limit = 100_000;
    // A panel that has pasted no file, on an answer that carries one.
    let mut app = App::new(&d.ctx, &user(), d.dir.join("state.json"));
    app.quiet_scans();
    app.start(92, 29);
    d.app = app;
    d.settle();
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "f"]);
    paste(&mut d, "[Attached: /x/y.png (1 B)]\n");
    paste(&mut d, &"w ".repeat(3000));
    d.key("ctrl+d");
    assert_ne!(d.app.scr, Screen::Free, "{}", d.view());
}

#[test]
fn a_reopened_draft_shows_chips_that_can_be_removed() {
    if !pinned("paste::a_reopened_draft_shows_chips_that_can_be_removed") {
        return;
    }
    let mut d = Drv::open("paste-reopen", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "f"]);
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    d.key("esc");
    d.shows("draft: free text: [Image: a.png · 5 B]");
    d.hides("[Attached:");
    d.key("f");
    d.shows("┃ [Image #1: a.png · 5 B]");
    d.hides("[Attached:");
    d.keys(&["backspace", "type:none", "esc"]);
    assert_eq!(d.db(Inbox::drafts)["570.1"].text, "none");
    assert!(draft_dirs(&d).is_empty(), "{:?}", copies(&d));
}

#[test]
fn a_sent_message_names_its_files_without_their_paths() {
    if !pinned("paste::a_sent_message_names_its_files_without_their_paths") {
        return;
    }
    let mut d = Drv::open("paste-shown", "rich");
    d.focus_on("Swept");
    d.key("f");
    let r = file(&d, "r.txt", 4);
    paste(&mut d, &r);
    d.key("ctrl+d");
    d.focus_on("Swept");
    d.key("enter");
    d.shows("[File: r.txt · 4 B]");
    d.hides("[Attached:");
}

/// A panel with a text draft on 570.1, its box closed.
fn drafted(name: &str) -> Drv {
    let mut d = Drv::open(name, "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "f", "type:maybe", "esc"]);
    assert_eq!(d.db(Inbox::drafts)["570.1"].text, "maybe");
    d
}

#[test]
fn an_erased_answer_stays_gone_after_a_restart() {
    if !pinned("paste::an_erased_answer_stays_gone_after_a_restart") {
        return;
    }
    let mut d = drafted("erase");
    d.keys(&["f", "ctrl+u", "esc"]);
    assert_eq!(d.app.scr, Screen::Walk);
    d.hides("draft:");
    assert!(d.db(Inbox::drafts).is_empty());
    assert_eq!(d.ask("570.1").status, "open");
    assert!(d.fake.w().sends.is_empty());

    let mut app = App::new(&d.ctx, &user(), d.dir.join("state.json"));
    app.quiet_scans();
    // The restarted panel keeps the test's key clock.
    app.mono = std::mem::replace(&mut d.app.mono, Box::new(std::time::Instant::now));
    app.start(92, 29);
    d.app = app;
    d.settle();
    d.focus_on("#570 ");
    d.keys(&["enter", "enter"]);
    d.hides("draft:");
    d.key("f");
    d.shows("answer (empty cancels)");
}

#[test]
fn an_answer_erased_down_to_a_chip_keeps_the_chip() {
    if !pinned("paste::an_answer_erased_down_to_a_chip_keeps_the_chip") {
        return;
    }
    let mut d = drafted("erase-chip");
    d.keys(&["f", "ctrl+u"]);
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    let line = attached(&d, "a.png", "5 B");
    d.key("esc");
    assert_eq!(d.db(Inbox::drafts)["570.1"].text.trim_end(), line);
    assert_eq!(copies(&d), ["a.png"]);
}

#[test]
fn esc_without_an_edit_changes_nothing() {
    if !pinned("paste::esc_without_an_edit_changes_nothing") {
        return;
    }
    let mut d = drafted("unedited");
    let stamp =
        |d: &Drv| d.db(|ib| ib.strings("SELECT rev || updated_at FROM decision_drafts", []));
    d.sql("UPDATE decision_drafts SET updated_at = 'before'");
    d.sql("UPDATE decisions SET rev = rev + 1 WHERE id = '570.1'");
    let before = stamp(&d);
    d.keys(&["f", "esc"]);
    assert_eq!(d.app.scr, Screen::Walk);
    assert_eq!(stamp(&d), before, "a stale draft stays stale");
}

#[test]
fn an_empty_box_over_a_picked_option_leaves_the_pick() {
    if !pinned("paste::an_empty_box_over_a_picked_option_leaves_the_pick") {
        return;
    }
    let mut d = Drv::open("erase-pick", "rich");
    d.focus_on("#570 ");
    d.keys(&[
        "enter",
        "enter",
        "a",
        "left",
        "f",
        "type:x",
        "backspace",
        "esc",
    ]);
    assert_eq!(d.db(Inbox::drafts)["570.1"].option, "a");
}

#[test]
fn the_chief_footer_says_back_while_the_box_keeps_something() {
    if !pinned("paste::the_chief_footer_says_back_while_the_box_keeps_something") {
        return;
    }
    let mut d = Drv::open("chief-foot", "rich");
    d.key("c");
    d.shows("esc cancel");
    d.key("type:x");
    d.shows("esc back");
    d.hides("esc cancel");
}

#[test]
fn an_erased_answer_stays_gone_after_ctrl_d_too() {
    if !pinned("paste::an_erased_answer_stays_gone_after_ctrl_d_too") {
        return;
    }
    let mut d = drafted("erase-send");
    d.keys(&["f", "ctrl+u", "ctrl+d"]);
    assert_eq!(d.app.scr, Screen::Walk);
    assert!(d.db(Inbox::drafts).is_empty());
    assert!(d.fake.w().sends.is_empty());
}

#[test]
fn the_review_note_footer_says_back_and_esc_keeps_the_text() {
    if !pinned("paste::the_review_note_footer_says_back_and_esc_keeps_the_text") {
        return;
    }
    let mut d = Drv::open("review-foot", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "b", "a", "s", "n"]);
    d.shows("esc back");
    d.key("type:xyz");
    d.shows("esc back");
    d.hides("esc cancel");
    d.keys(&["esc", "n"]);
    d.shows("xyz");
}

#[test]
fn a_kept_review_note_keeps_its_copy_and_a_dropped_talk_note_does_not() {
    if !pinned("paste::a_kept_review_note_keeps_its_copy_and_a_dropped_talk_note_does_not") {
        return;
    }
    let mut d = Drv::open("cancel-review", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "b", "a", "s", "n"]);
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    d.key("esc");
    assert_eq!(copies(&d), ["a.png"]);
    d.key("n");
    d.shows("#1: a.png");

    let mut d = Drv::open("cancel-talk", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "t", "enter", "space", "enter"]);
    let a = file(&d, "a.png", 5);
    paste(&mut d, &a);
    assert_eq!(copies(&d), ["a.png"]);
    d.keys(&["esc", "esc"]);
    assert!(draft_dirs(&d).is_empty(), "{:?}", copies(&d));
}

#[test]
fn enter_after_leaving_a_review_note_cannot_send_without_it() {
    if !pinned("paste::enter_after_leaving_a_review_note_cannot_send_without_it") {
        return;
    }
    let mut d = Drv::open("review-drop", "rich");
    d.sql("DELETE FROM decisions WHERE id = '570.g'");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "b", "c", "n", "type:wait", "esc"]);
    d.key("enter");
    assert_eq!(d.app.scr, Screen::ReviewNote, "{}", d.view());
    d.shows("wait");
    assert!(d.fake.w().sends.is_empty());

    // A box emptied by hand leaves the cursor on Send and says nothing.
    d.keys(&["ctrl+u", "esc"]);
    d.hides("typed note");
    assert_eq!(d.app.cursor, 0);
}

#[test]
fn every_box_that_takes_files_names_the_paste_key() {
    if !pinned("paste::every_box_that_takes_files_names_the_paste_key") {
        return;
    }
    let boxes: &[(&str, &str, &[&str])] = &[
        ("free", "#570 ", &["enter", "enter", "f"]),
        ("reply", "Swept", &["f"]),
        ("chief", "", &["c"]),
        ("review", "#570 ", &["enter", "enter", "b", "a", "s", "n"]),
        ("talk", "#570 ", &["enter", "t", "enter", "space", "enter"]),
    ];
    for (name, row, keys) in boxes {
        let mut d = Drv::open(&format!("hint-{name}"), "rich");
        if !row.is_empty() {
            d.focus_on(row);
        }
        d.keys(keys);
        d.shows("ctrl+v paste");
        d.resize(44, 24);
        d.shows("ctrl+v paste");
    }
}
