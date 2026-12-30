//! Fits a screen to the pane: what scrolls, what stays pinned, the menus, the
//! key footers and the ? help.

use nanduti_vim::Mode;
use ratatui::text::{Line, Span};
use zen_inbox::ask::force_warnings;
use zen_inbox::store::Decision;
use zen_inbox::text::blank;

use super::Screen;
use crate::line::{
    BOLD, CURSOR, FAINT, L, PLAIN, cells, clip, clip_line, line, lines, wrap, wrap_rest,
};
use crate::textbox::TextBox;
use crate::view::{self, Brief, Painter};

/// One screen: `top` stays pinned, `body` scrolls, and the menu and key
/// footer stay pinned below it.
#[derive(Default)]
pub(super) struct Frame {
    /// Whose footer and help it shows.
    pub s: Option<Screen>,
    pub top: Vec<L>,
    pub body: Vec<L>,
    pub menu: Vec<L>,
    /// The body row to keep in view after the cursor moves.
    pub cur: Option<usize>,
    /// How far under `cur` to show as well, when `cur` can stay in view.
    pub tail: usize,
    /// Whether ? puts its help at the end of the body.
    pub help: bool,
}

/// A frame cut to the pane.
pub(super) struct Layout {
    pub rows: Vec<L>,
    pub scroll: usize,
    pub shown: usize,
    pub body_rows: usize,
    pub blocks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Item {
    pub label: String,
    pub value: String,
}

pub(super) fn item(label: impl Into<String>, value: impl Into<String>) -> Item {
    Item {
        label: label.into(),
        value: value.into(),
    }
}

impl super::App {
    /// The rows left for a screen under the header row.
    pub(super) fn rows(&self) -> usize {
        if self.h < 2 { self.h } else { self.h - 1 }
    }

    pub(super) fn foot_rows(&self, s: Screen) -> usize {
        self.footer(s, false).len()
    }

    /// A screen's key rows; the list's follow the cursor.
    pub(super) fn footer(&self, s: Screen, scroll: bool) -> Vec<L> {
        if s != Screen::List {
            let extra: &[Key] = if self.has_pictures(s) {
                &[("o", "pictures")]
            } else {
                &[]
            };
            let hidden: &[&str] = if self.no_dismiss(s) {
                &["r", "R", "x"]
            } else if self.no_resend(s) {
                &["r", "R"]
            } else {
                &[]
            };
            let mut keys = match self.shown_box().and_then(TextBox::mode) {
                Some(mode) if is_box(s) => vim_keys(s, mode),
                _ => footer_keys(s).to_vec(),
            };
            // A closed recipient takes f where r would fail.
            if self.shut_entry(s)
                && let Some(r) = keys.iter_mut().find(|k| k.0 == "r")
            {
                *r = ("f", "forward");
            }
            if matches!(s, Screen::Delivery | Screen::DeliveryEntry) && self.chief_stopped() {
                let at = keys.iter().position(|k| k.0 == "x").unwrap_or(keys.len());
                keys.insert(at, ("B", "bring chief back"));
            }
            return footer_lines(s, keys, self.w, scroll, extra, hidden);
        }
        let mut keys = self.list_keys();
        if scroll {
            keys.extend(scroll_keys(s).iter().map(|k| (*k, 8)));
        }
        vec![paint_keys(&fit_keys(keys, self.w))]
    }

    /// Whether a Delivery screen's entry has a closed recipient.
    pub(super) fn shut_entry(&self, s: Screen) -> bool {
        matches!(s, Screen::Delivery | Screen::DeliveryEntry)
            && self
                .cursor_entry()
                .is_some_and(|e| self.shut_of(&e).is_some())
    }

    /// Whether a Delivery screen has no open entry to act on.
    pub(super) fn no_dismiss(&self, s: Screen) -> bool {
        matches!(s, Screen::Delivery | Screen::DeliveryEntry)
            && !self.cursor_entry().is_some_and(|e| e.is_open())
    }

    /// Whether a Delivery screen's entry has nothing r or R could resend.
    pub(super) fn no_resend(&self, s: Screen) -> bool {
        matches!(s, Screen::Delivery | Screen::DeliveryEntry)
            && !self
                .cursor_entry()
                .is_some_and(|e| e.is_open() && !e.body.is_empty())
    }

    pub(super) fn layout(&self, follow: bool) -> Layout {
        let f = self.frame();
        let s = f.s.unwrap_or(self.scr);
        let mut blocks = Vec::new();
        let (mut top, mut body, mut menu) = (f.top, f.body, f.menu);
        if matches!(s, Screen::ConfirmManual | Screen::ConfirmManualKept) {
            // y confirms here, so a "[n] copy" label would invite a wrong y.
            crate::md::Md::unlabel(&mut body);
        }
        for part in [&mut top, &mut body, &mut menu] {
            self.md.number(part, &mut blocks);
        }
        if f.help && self.show_help {
            body.extend(lines(self.help_for(s), FAINT));
        }
        let cut = |v: Vec<L>| {
            v.into_iter()
                .map(|l| clip_line(l, self.w))
                .collect::<Vec<L>>()
        };
        let (mut top, body, mut menu) = (cut(top), cut(body), cut(menu));
        let mut foot = cut(self.footer(s, false));
        let rows = self.rows();
        let room = |top: usize, menu: usize, foot: usize| rows.saturating_sub(top + menu + foot);
        if body.len() > room(top.len(), menu.len(), foot.len()) {
            foot = cut(self.footer(s, true));
        }
        // On a pane too short for everything the keys go first, then the
        // pinned top: what is being answered stays.
        while room(top.len(), menu.len(), foot.len()) == 0 && !body.is_empty() {
            if foot.pop().is_none()
                && top.pop().is_none()
                && (menu.len() < 2 || menu.pop().is_none())
            {
                break;
            }
        }
        let room = room(top.len(), menu.len(), foot.len());
        let cur = f.cur.filter(|_| follow);
        let mut off = self.scroll;
        if let Some(c) = cur {
            off = span(body.len(), room, off, Some(c + f.tail)).0.min(c);
        }
        let (start, end) = span(body.len(), room, off, cur);
        let n = body.len();
        let marks = end - start < room && n > room;
        let mut out = top;
        let more = |arrow: &str, n: usize| line(clip(&format!("{arrow} {n} more"), self.w), FAINT);
        if marks && start > 0 {
            out.push(more("↑", start));
        }
        out.extend(body.into_iter().take(end).skip(start));
        if marks && end < n {
            out.push(more("↓", n - end));
        }
        out.extend(menu);
        // The footer stays on the last rows.
        if out.len() + foot.len() < rows {
            out.resize(rows - foot.len(), L::default());
        }
        out.extend(foot);
        Layout {
            rows: out,
            scroll: start,
            shown: end - start,
            body_rows: n,
            blocks,
        }
    }
}

/// The body rows [start, end) shown in `room` rows from `off`; a marker row
/// is taken at each clipped edge once there are three. `cur` is kept in view.
fn span(n: usize, room: usize, off: usize, cur: Option<usize>) -> (usize, usize) {
    if n <= room {
        return (0, n);
    }
    if room < 3 {
        let mut off = off;
        if let Some(c) = cur {
            off = off.min(c).max((c + 1).saturating_sub(room));
        }
        off = off.min(n - room);
        return (off, off + room);
    }
    let bounds = |off: usize| {
        let mut k = room - usize::from(off > 0);
        if off + k < n {
            k -= 1;
        }
        (off, off + k)
    };
    let mut off = off.min(n - room + 1);
    if let Some(c) = cur {
        off = off.min(c);
        loop {
            let (_, end) = bounds(off);
            if c < end || end >= n {
                break;
            }
            off += 1;
        }
    }
    bounds(off)
}

// ------------------------------------------------------------------ menus --

pub(super) fn question_menu(d: &Decision, locked: bool) -> Vec<Item> {
    let mut out = Vec::new();
    if !locked {
        for (letter, _) in &d.options {
            let mark = if *letter == d.rec { "  ← rec" } else { "" };
            out.push(item(format!("{letter}{mark}"), letter.clone()));
        }
        out.push(item("Free text", "free"));
    }
    for (label, value) in [
        ("Skip", "skip"),
        ("Talk", "talk"),
        ("View full", "full"),
        ("Back", "back"),
    ] {
        out.push(item(label, value));
    }
    out
}

/// The menu's height: every item when that leaves the body min(body, 3)
/// rows, else what is left, at least one.
pub(super) fn menu_rows(items: usize, body: usize, room: usize) -> usize {
    items.min(room.saturating_sub(body.min(3))).max(1)
}

/// `n` rows of items around the cursor; a cut menu says where it is.
pub(super) fn menu(items: &[Item], cursor: usize, n: usize, width: usize) -> Vec<L> {
    // A cursor past the last item marks none.
    let at = (cursor < items.len()).then_some(cursor);
    let start = at.map_or(0, |c| (c + 1).saturating_sub(n));
    let mut out = Vec::new();
    for (i, it) in items.iter().enumerate().skip(start).take(n) {
        let mut label = it.label.clone();
        if i == start && n < items.len() {
            let at = at.map_or_else(|| "-".into(), |c| (c + 1).to_string());
            label += &format!("  ({at}/{})", items.len());
        }
        let (lead, st) = if i == cursor {
            ("› ", CURSOR)
        } else {
            ("  ", PLAIN)
        };
        let label = clip(&label, width.saturating_sub(2).max(1));
        out.push(line(format!("{lead}{label}"), st));
    }
    out
}

// ------------------------------------------------------------------- walk --

/// A question screen fitted to the pane.
#[derive(Debug, Default)]
pub(super) struct WalkFit {
    pub top: Vec<L>,
    pub body: Vec<L>,
    pub menu: usize,
    pub help: bool,
}

pub(super) struct WalkRoom {
    pub width: usize,
    pub height: usize,
    pub items: usize,
    pub footer: usize,
    pub help: usize,
}

/// Gives up the brief, then clips the context, then the asked-by line, the
/// help, menu rows and the brief's title until the question and its options
/// fit; when those alone overflow, all of it scrolls, so no option is clipped.
/// The banner's later rows go before that; its first row only on a pane too
/// short to pin it.
pub(super) fn fit_walk(
    d: &Decision,
    b: &Brief,
    banner: &[L],
    notice: &str,
    r: &WalkRoom,
    p: Painter,
) -> WalkFit {
    let w = r.width;
    let head: Vec<L> = [
        banner.to_vec(),
        lines(wrap_rest(&b.head(), w, "", "  "), PLAIN),
    ]
    .concat();
    let text = view::brief_text(&b.task, &b.text, w, p);
    let asked = if b.asked_by.is_empty() {
        Vec::new()
    } else {
        lines(wrap(&b.asked_by, w, ""), PLAIN)
    };
    let mut question = view::ask_lines(d, w, p);
    if !notice.is_empty() {
        question.extend(lines(wrap_rest(notice, w, "", "  "), PLAIN));
    }
    let ctx = view::context_lines(d, w, p);
    // The force push warnings lead the context, and the clip mark cuts into a row.
    let gutter = w.saturating_sub(2);
    let warned = force_warnings(d).into_iter();
    let least = 1 + warned.map(|l| wrap(&l, gutter, "").len()).sum::<usize>();
    let opts = view::option_lines(d, w, p);
    let gap = vec![L::default()];
    let left = |top: usize| r.height.saturating_sub(r.footer + 1 + top);
    // A pinned top leaves three body rows.
    let pin = |rows: &[L]| (left(rows.len()) >= 3).then(|| rows.to_vec());
    let lead = pin(&banner[..banner.len().min(1)]).unwrap_or_default();
    let kept = pin(banner).unwrap_or_else(|| lead.clone());
    let all = r.items..=r.items;
    let paged = 1..=r.items.saturating_sub(1);
    let stages = [
        (
            [&head[..], &text, &asked, &gap].concat(),
            false,
            true,
            all.clone(),
        ),
        ([&head[..], &asked, &gap].concat(), false, true, all.clone()),
        ([&head[..], &asked].concat(), true, true, all.clone()),
        (head.clone(), true, true, all.clone()),
        (head.clone(), true, false, all),
        (head.clone(), true, false, paged.clone()),
        (kept.clone(), true, false, paged.clone()),
        (lead, true, false, paged),
    ];
    for (top, clips, help, heights) in stages {
        // Help that was asked for is shown, by scrolling when it has to.
        if !help && r.help > 0 {
            continue;
        }
        for h in heights.rev() {
            let used = r.footer
                + if help { r.help } else { 0 }
                + h
                + top.len()
                + question.len()
                + opts.len();
            let need = if clips {
                ctx.len().min(least)
            } else {
                ctx.len()
            };
            if r.height < used + need {
                continue;
            }
            let shown = if clips {
                view::clip_lines(ctx, r.height - used, w)
            } else {
                ctx
            };
            return WalkFit {
                top,
                body: [question, shown, opts].concat(),
                menu: h,
                help,
            };
        }
    }
    // The title stays pinned while the rest scrolls, when that leaves room.
    let top = if left(head.len()) >= 3 { head } else { kept };
    WalkFit {
        // Room for three body rows, their two markers and a scroll-hint row.
        menu: r.items.min(left(top.len()).saturating_sub(5)).max(1),
        top,
        body: [question, ctx, opts].concat(),
        help: true,
    }
}

// ---------------------------------------------------------------- footers --

pub(super) type Key = (&'static str, &'static str);

fn footer_keys(s: Screen) -> &'static [Key] {
    match s {
        Screen::List => &[],
        Screen::Yolo => &[
            ("↑↓", "move"),
            ("enter", "select"),
            ("esc", "cancel"),
            ("?", "help"),
        ],
        Screen::YoloConfirm => &[("y", "enable"), ("n/esc", "back")],
        Screen::Model => &[("ctrl+d", "save"), ("esc", "cancel")],
        Screen::Effort => &[
            ("↑↓", "move"),
            ("enter", "apply"),
            ("esc", "cancel"),
            ("?", "help"),
        ],
        Screen::Agents => &[
            ("↑↓", "move"),
            ("enter/a", "account"),
            ("p", "provider"),
            ("y", "YOLO"),
            ("m", "model"),
            ("e", "effort"),
            ("x", "cancel"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Screen::SwitchTools | Screen::SwitchProfiles => &[
            ("↑↓", "move"),
            ("enter", "switch"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Screen::Session => &[
            ("↑↓", ""),
            ("enter", ""),
            ("r", "review"),
            ("t", "talk"),
            ("S", "account"),
            ("p", "provider"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Screen::Walk => &[
            ("↑↓", ""),
            ("enter", ""),
            ("a-d", "pick"),
            ("f", "free"),
            ("s", "skip"),
            ("t", "talk"),
            ("v", "full"),
            ("y", "copy"),
            ("←→", "move"),
            ("esc", "list"),
            ("?", "help"),
        ],
        Screen::Review => &[
            ("↑↓", ""),
            ("enter", ""),
            ("n", "note"),
            ("←", "prev"),
            ("l", "list"),
            ("esc", "cancel"),
            ("?", "help"),
        ],
        Screen::Jump => &[
            ("↑↓", ""),
            ("enter", "open"),
            ("esc", "back"),
            ("?", "help"),
        ],
        // A box that takes files names the clipboard key.
        // ctrl+d only drafts the answer: Send on the review sends it.
        Screen::Free => &[
            ("ctrl+d", "next"),
            ("enter", "newline"),
            ("esc", "keep"),
            ("ctrl+v", "paste"),
        ],
        Screen::FreeBlank => &[
            ("ctrl+d", "next"),
            ("enter", "newline"),
            ("esc", "back"),
            ("ctrl+v", "paste"),
        ],
        Screen::Reply | Screen::ReviewNote => &[
            ("ctrl+d", "send"),
            ("enter", "newline"),
            ("esc", "back"),
            ("ctrl+v", "paste"),
        ],
        Screen::Full => &[("↑↓", "scroll"), ("esc", "back")],
        Screen::All => &[
            ("↑↓", "move"),
            ("enter", "walk"),
            ("t", "talk"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Screen::TalkWho => &[
            ("↑↓", ""),
            ("space", "mark"),
            ("enter", "talk"),
            ("esc", "back"),
        ],
        Screen::TalkPick => &[
            ("↑↓", ""),
            ("space", "mark"),
            ("enter", "done"),
            ("esc", "none"),
        ],
        Screen::TalkNote => &[
            ("ctrl+d", "done"),
            ("enter", "newline"),
            ("esc", "no note"),
            ("ctrl+v", "paste"),
        ],
        Screen::Confirm => &[("y", "approve"), ("n/esc", "back")],
        Screen::ConfirmManual => &[("y", "I ran it"), ("n/esc", "back"), ("↑↓", "scroll")],
        Screen::ConfirmKept => &[("y", "approve"), ("n", "drop"), ("esc", "keep")],
        Screen::ConfirmManualKept => &[
            ("y", "I ran it"),
            ("n", "drop"),
            ("esc", "keep"),
            ("↑↓", "scroll"),
        ],
        Screen::Note => &[
            ("↑↓", ""),
            ("enter", "read · back"),
            ("m", "mark"),
            ("f", "reply"),
            ("T", "refile"),
            ("y", "copy"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Screen::Chief => &[
            ("ctrl+d", "send"),
            ("enter", "newline"),
            ("esc", "cancel"),
            ("ctrl+v", "paste"),
        ],
        Screen::ChiefKept => &[
            ("ctrl+d", "send"),
            ("enter", "newline"),
            ("esc", "back"),
            ("ctrl+v", "paste"),
        ],
        Screen::Thread => &[
            ("↑↓", ""),
            ("tab", "next"),
            ("enter", "open"),
            ("f", "reply"),
            ("a", "answer"),
            ("m", "read"),
            ("c", "chief"),
            ("T", "refile"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Screen::Refile => &[("ctrl+d", "save"), ("enter", "newline"), ("esc", "cancel")],
        Screen::Delivery => &[
            ("↑↓", ""),
            ("enter", "open"),
            ("r", "resend"),
            ("R", "to chief"),
            ("x", "dismiss"),
            ("a", "closed"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Screen::DeliveryEntry => &[
            ("r", "resend"),
            ("R", "to chief"),
            ("x", "dismiss"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Screen::Locked => &[
            ("↑↓", ""),
            ("enter", ""),
            ("s", "skip"),
            ("t", "talk"),
            ("v", "full"),
            ("y", "copy"),
            ("←→", "move"),
            ("esc", "list"),
            ("?", "help"),
        ],
    }
}

/// Dropped when a footer would take more than two rows.
const SPARE: &[Key] = &[
    ("t", "talk"),
    ("v", "full"),
    ("T", "refile"),
    ("c", "chief"),
];

/// ctrl+u and ctrl+d edit text in the boxes, and a box follows its cursor.
fn scroll_keys(s: Screen) -> &'static [Key] {
    if is_box(s) {
        &[]
    } else {
        &[("^u/^d J/K", "scroll"), ("g/G", "top/bottom")]
    }
}

fn is_box(s: Screen) -> bool {
    matches!(
        s,
        Screen::Free
            | Screen::FreeBlank
            | Screen::TalkNote
            | Screen::ReviewNote
            | Screen::Reply
            | Screen::Chief
            | Screen::ChiefKept
            | Screen::Refile
            | Screen::Model
    )
}

fn keys_width(keys: &[Key]) -> usize {
    let each = keys
        .iter()
        .map(|(k, l)| cells(k) + if l.is_empty() { 0 } else { cells(l) + 1 });
    each.sum::<usize>() + 3 * keys.len().saturating_sub(1)
}

fn paint_keys(keys: &[Key]) -> L {
    let mut out = Vec::new();
    for (i, (k, label)) in keys.iter().enumerate() {
        if i > 0 {
            out.push(Span::styled(" · ", FAINT));
        }
        out.push(Span::styled(*k, BOLD));
        if !label.is_empty() {
            out.push(Span::raw(format!(" {label}")));
        }
    }
    Line::from(out)
}

/// Fills rows of `width` with whole keys, never splitting one.
fn pack_keys(keys: &[Key], width: usize) -> Vec<Vec<Key>> {
    let mut rows: Vec<Vec<Key>> = Vec::new();
    for k in keys {
        match rows.last_mut() {
            Some(row) if keys_width(row) + keys_width(&[*k]) + 3 <= width => row.push(*k),
            _ => rows.push(vec![*k]),
        }
    }
    rows
}

/// A box's keys in `mode`: esc leaves the box only from normal mode.
fn vim_keys(s: Screen, mode: Mode) -> Vec<Key> {
    const EDITOR: Key = ("ctrl+g", "editor");
    // In a one-line field enter saves in every mode.
    if matches!(s, Screen::Refile | Screen::Model) {
        let mut keys = vec![("enter", "save")];
        if mode == Mode::Normal {
            keys.extend([("i", "insert"), ("esc", "cancel")]);
        } else {
            keys.push(("esc", "normal"));
        }
        keys.push(EDITOR);
        return keys;
    }
    let swap = |k: &Key| match (k.0, mode) {
        ("esc", Mode::Insert | Mode::Visual | Mode::VisualLine) => vec![("esc", "normal")],
        ("enter", Mode::Normal) => vec![("i", "insert")],
        ("enter", Mode::Visual | Mode::VisualLine) => vec![("y", "copy"), ("d", "cut")],
        _ => vec![*k],
    };
    let mut out: Vec<Key> = footer_keys(s).iter().flat_map(swap).collect();
    out.push(EDITOR);
    out
}

fn footer_lines(
    s: Screen,
    mut keys: Vec<Key>,
    width: usize,
    scroll: bool,
    extra: &[Key],
    hidden: &[&str],
) -> Vec<L> {
    keys.retain(|(k, _)| !hidden.contains(k));
    keys.extend(extra);
    if scroll {
        keys.extend(scroll_keys(s));
    }
    let mut rows = pack_keys(&keys, width);
    if rows.len() > 2 {
        keys.retain(|k| !SPARE.contains(k));
        rows = pack_keys(&keys, width);
    }
    rows.iter().map(|r| paint_keys(r)).collect()
}

/// Keeps keys in order, dropping the highest-ranked (the last of a tie)
/// until they fit one row.
fn fit_keys(mut keys: Vec<(Key, u8)>, width: usize) -> Vec<Key> {
    loop {
        let plain: Vec<Key> = keys.iter().map(|(k, _)| *k).collect();
        if plain.len() <= 1 || keys_width(&plain) <= width {
            return plain;
        }
        let drop = keys
            .iter()
            .enumerate()
            .max_by_key(|(_, (_, rank))| *rank)
            .map_or(0, |(i, _)| i);
        keys.remove(drop);
    }
}

/// What the help of a screen that opens a text box adds with vim keys.
pub(super) const BOX_HELP: &str = "Text boxes take vim keys: esc to normal mode, esc again to leave, ctrl+d sends, ctrl+g opens the text in your editor. In the refile and model fields enter saves, and dropping a change takes one more esc.";

fn help_text(s: Screen) -> &'static str {
    match s {
        Screen::List => {
            "Failed deliveries, one thread per task (prod first) holding its asks and notes, notes without a task, then held answers, most urgent first. S opens every agent session, including roles without an open ask. enter opens the row under the cursor (a thread opens its timeline), z or →← folds a thread, a answers a session's asks (on a header offering it, that thread's), f replies to a note, m marks a note read or unread (a thread: all its notes read), M marks them all read, T moves a note to another task, r retries a failed delivery, c writes to chief (about the thread under the cursor). R on an answer or reply that failed or waits sends it to chief instead; on the messages waiting for chief it sends them now. When chief has stopped and something waits for it, B brings chief back (so does enter on its waiting messages) and what waits is then sent."
        }
        Screen::Thread => {
            "Everything about this task, oldest first: notes with their replies, decisions with their answers, your messages to chief. tab and shift+tab move the › mark; enter opens the marked note or open ask; f replies to the marked note (else the newest), m marks the thread's notes read, a answers its open asks, c writes to chief about it, T moves the marked note to another task. J/K scroll 3 lines; g and G jump to the top and end; y then a number copies that code block."
        }
        Screen::Yolo => {
            "Choose Cancel or the YOLO change. Enabling asks for a typed y; disabling needs only enter. The restart resumes the same conversation once the session is idle."
        }
        Screen::Effort => {
            "Choose an effort level. The restart resumes the same conversation once the session is idle."
        }
        Screen::Agents => {
            "y changes YOLO, m the model, e the effort: the session restarts on the same conversation once it is idle, and a change waiting for idle shows on its row (x cancels it; it is lost if this panel exits). All active and stopped agent sessions, chief and orchestrator first. Enter or a picks another account profile for the same CLI and resumes the conversation; p changes provider and starts a fresh conversation with an automatic handoff."
        }
        Screen::SwitchTools => {
            "Choose a different provider. Nanduti starts a fresh provider conversation and passes the original task and latest request as handoff context."
        }
        Screen::SwitchProfiles => {
            "Choose another account profile. Nanduti restarts the same CLI and resumes the current conversation."
        }
        Screen::Session => {
            "Answer walks the questions one by one; Review all shows every open decision on one screen; Talk opens the agent in a popup. S changes account profile; p changes provider. y then a number copies that code block."
        }
        Screen::All => {
            "Every open decision of this session. ↑↓ moves the › mark, pgup/pgdn or J/K scroll; enter walks from the marked one, t talks to the agent about picked ones; y then a number copies that code block."
        }
        Screen::Walk => {
            "a-d picks, f writes free text (never an approval), s skips, t talks to the agent, v shows everything, y then a number copies that code block. ← or shift+tab goes back a question, → forward, esc or l lists them all. Answers are recorded only at Send and kept as drafts across restarts, a confirmed Approve or Done only while this panel runs. J/K scroll the question. Approve on a prod ask asks y/N first, and Done on a manual ask asks whether you ran it."
        }
        Screen::Jump => {
            "Every decision of this round: ○ open, ● drafted, – skipped; changed: review means it was amended after you drafted it, so it is asked again before Send. Dimmed ones closed meanwhile. enter opens one on its draft; esc goes back."
        }
        Screen::Review => {
            "Send records the staged answers; n or Send with note adds one note to every answer, delivered once; Cancel keeps them, unsent, an Approve or Done only while the panel runs; Change one or l lists the questions to jump to one; ← goes back to the last."
        }
        Screen::Locked => {
            "This panel runs inside an agent session, so it cannot answer a prod ask; answer it from the cockpit terminal. y then a number copies that code block."
        }
        Screen::Note => {
            "enter marks this note read and goes back; m toggles read or unread; opening it does not mark it. f writes a reply to the sender (as many as you like) and marks it read. T moves it to another task. J/K scroll the text. y then a number copies that code block."
        }
        Screen::Delivery => {
            "Messages between you and the agents that did not arrive, newest first: lost (it never reached the agent), held (still waiting after 5 minutes), refused (turned away when it was sent), unverified (nobody can tell whether it arrived), waits for chief (sent when chief is back). enter shows one in full; r resends it to its recipient, else to the one live session with its name; R sends it to chief instead, at once: one still queued is taken back first, and when that fails it is sent anyway and may arrive twice; when chief has stopped, the message waits for it and B brings chief back; x dismisses it; a shows the closed ones, false drops included. An agent's message to a closed session is forwarded by itself; yours stays, and f forwards it to the receiver the screen names. A message its sender withdrew or replaced, or that was returned to its sender, closes by itself and is never resent."
        }
        Screen::DeliveryEntry => {
            "r resends this message to its recipient, else to the one live session with its name; R sends it to chief instead, at once: a message still queued is taken back first and its sender is told; when that fails it is sent anyway and may arrive twice. When chief has stopped, the message waits for it and B brings chief back. r leaves a queued one alone. When the recipient is closed, f forwards it to the receiver the screen names. x dismisses it. J/K scroll."
        }
        // ? is a character in the text boxes and "no" on the confirm screens.
        _ => "",
    }
}

/// The last words of a screen's help, unwrapped.
#[cfg(test)]
pub(super) fn help_tail(s: Screen) -> &'static str {
    let t = help_text(s);
    t.rmatch_indices(' ').nth(2).map_or(t, |(i, _)| &t[i + 1..])
}

/// The help of a Delivery screen with no open entry to act on.
pub(super) fn closed_help(s: Screen) -> &'static str {
    if s == Screen::Delivery {
        "Messages between you and the agents that did not arrive, newest first. enter shows one in full; a shows or hides the closed ones, false drops included. A message its sender withdrew or replaced, or that was returned to its sender, closes by itself and is never resent."
    } else {
        "This entry is closed: nothing is left to do. J/K scroll."
    }
}

/// The help of a Delivery screen whose entry cannot be resent.
pub(super) fn no_resend_help(s: Screen) -> &'static str {
    if s == Screen::Delivery {
        "Messages between you and the agents that did not arrive, newest first. enter shows one in full; x dismisses it; a shows the closed ones, false drops included. A message its sender withdrew or replaced, or that was returned to its sender, closes by itself and is never resent."
    } else {
        "x dismisses this message. J/K scroll."
    }
}

pub(super) fn help_lines(s: Screen, width: usize) -> Vec<String> {
    match help_text(s) {
        t if blank(t) => Vec::new(),
        t => wrap(t, width, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::text_of;
    use crate::md::Md;

    #[test]
    fn no_help_names_the_command_line_program() {
        use Screen::*;
        for s in [
            List,
            Agents,
            Yolo,
            Model,
            Effort,
            SwitchTools,
            SwitchProfiles,
            Session,
            Full,
            All,
            Walk,
            Jump,
            Review,
            Locked,
            Note,
            Thread,
            Delivery,
            DeliveryEntry,
        ] {
            for help in [help_text(s), closed_help(s), no_resend_help(s)] {
                assert!(!help.contains("agent-manager"), "{s:?}: {help}");
            }
        }
    }

    #[test]
    fn a_tight_walk_gives_up_the_banners_later_rows_not_its_first() {
        let d = Decision {
            id: "1.1".into(),
            question: "Push?".into(),
            options: vec![("a".into(), "yes".into()), ("b".into(), "no".into())],
            ..Decision::default()
        };
        let md = Md::default();
        let banner: Vec<L> = ["lead", "hint", "more"].map(|t| line(t, PLAIN)).into();
        // Lead, three question rows, one menu row and the footer fill six.
        for height in 6..20 {
            let room = WalkRoom {
                width: 40,
                height,
                items: 7,
                footer: 1,
                help: 0,
            };
            let f = fit_walk(&d, &Brief::default(), &banner, "", &room, &md);
            let top: Vec<String> = f.top.iter().map(text_of).collect();
            assert_eq!(top.first().map(String::as_str), Some("lead"), "{height}");
            let used = top.len() + f.body.len() + f.menu + 1;
            assert!(used <= height, "{height} scrolls: {top:?}");
        }
    }

    #[test]
    fn spans_keep_the_cursor_and_never_leave_the_body() {
        for n in 0..12 {
            for room in 0..9 {
                for off in [0, 1, 3, 7, 20, usize::MAX] {
                    for cur in std::iter::once(None).chain((0..n).map(Some)) {
                        let (s, e) = span(n, room, off, cur);
                        assert!(s <= e && e <= n, "{n} {room} {off} {cur:?}");
                        let marks = usize::from(n > room && room >= 3 && s > 0)
                            + usize::from(n > room && room >= 3 && e < n);
                        assert!(e - s + marks <= room.max(n.min(room)), "{n} {room} {off}");
                        if let Some(c) = cur.filter(|_| room > 0) {
                            assert!(s <= c && c < e, "{c} not in {s}..{e} of {n} in {room}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn footers_drop_whole_keys_and_fit() {
        for w in 24..120 {
            for s in [Screen::Walk, Screen::Thread, Screen::Delivery, Screen::Note] {
                let f = footer_lines(s, footer_keys(s).to_vec(), w, true, &[], &[]);
                assert!(f.iter().all(|l| l.width() <= w), "{s:?} at {w}");
                assert!(w < 44 || f.len() <= 3, "{s:?} at {w}: {}", f.len());
            }
        }
        let keys = vec![
            (("a", "one"), 1),
            (("b", "two"), 5),
            (("c", "six"), 5),
            (("d", ""), 0),
        ];
        assert_eq!(fit_keys(keys.clone(), 40).len(), 4);
        assert_eq!(
            fit_keys(keys.clone(), 18),
            [("a", "one"), ("b", "two"), ("d", "")]
        );
        assert_eq!(fit_keys(keys, 1), [("d", "")]);
    }

    #[test]
    fn a_paged_menu_shows_the_cursor_and_its_place() {
        let items: Vec<Item> = (0..5).map(|i| item(format!("row{i}"), "")).collect();
        let at = |c: usize, n: usize| -> Vec<String> {
            menu(&items, c, n, 20).iter().map(text_of).collect()
        };
        assert_eq!(at(0, 2), ["› row0  (1/5)", "  row1"]);
        assert_eq!(at(4, 2), ["  row3  (5/5)", "› row4"]);
        assert_eq!(at(3, 1), ["› row3  (4/5)"]);
        assert_eq!(at(1, 5).len(), 5);
        assert_eq!(
            (
                menu_rows(4, 10, 12),
                menu_rows(4, 10, 5),
                menu_rows(4, 10, 1)
            ),
            (4, 2, 1)
        );
    }

    #[test]
    fn a_question_gives_up_its_brief_first_and_its_options_never() {
        let words = "lorem ipsum dolor sit amet ".repeat(12);
        let d = Decision {
            id: "570.1".into(),
            question: "Where do briefs live?".into(),
            context: words.clone(),
            options: vec![("a".into(), words.clone()), ("b".into(), "memory".into())],
            ..Decision::default()
        };
        let b = Brief {
            task: "570".into(),
            title: "Board".into(),
            text: words,
            asked_by: "asked by x".into(),
        };
        let md = Md::default();
        let fit = |height| {
            let room = WalkRoom {
                width: 60,
                height,
                items: 7,
                footer: 2,
                help: 0,
            };
            let f = fit_walk(&d, &b, &[], "", &room, &md);
            let texts = |ls: &[L]| ls.iter().map(text_of).collect::<Vec<String>>();
            (texts(&f.top), texts(&f.body), f.menu)
        };
        let (top, whole, _) = fit(59);
        assert_eq!(top.last().map(String::as_str), Some(""));
        let mut last = top.len();
        let mut no_brief = false;
        for height in (4..60).rev() {
            let (top, body, menu) = fit(height);
            assert!(body.iter().any(|l| l == "b) memory"), "{height}: {body:?}");
            assert!(body[0].starts_with("570.1"), "{height}");
            // Without room for the question and its options, all of it scrolls.
            let fits = top.len() + body.len() + menu + 2 <= height;
            assert!(fits || body == whole, "{height}");
            if fits {
                assert!(top.len() <= last, "{height}");
                last = top.len();
                no_brief |= top.len() == 3 && body == whole && menu == 7;
            }
        }
        assert!(no_brief, "the brief goes before the context is touched");
    }
}
