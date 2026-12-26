//! The `▣ n` marker and `o`: which items have pictures, and zen-view to show them.

use std::process::{Command, Stdio};
use std::time::Duration;

use ratatui::text::Span;
use zen_am::{RunError, run};
use zen_inbox::notes::Note;
use zen_inbox::store::Decision;

use super::list::Target;
use super::{App, Msg, Screen};
use crate::line::{L, cells};

pub(super) const NO_PICTURES: &str = "no pictures on this item";
pub(super) const NO_VIEWER: &str = "zen-view not installed: run ./link-bin";
const VIEWER: &str = "zen-view";
/// zen-view only builds a page and opens it.
const VIEWER_TIMEOUT: Duration = Duration::from_secs(60);
/// The fewest cells the marker leaves for a row's label.
const MIN_LABEL: usize = 8;

/// Counts the fences zen-view draws: a ```` ```mermaid ```` line up to a bare
/// closing one.
pub(super) fn fence_count(body: &str) -> usize {
    let (mut open, mut n) = (false, 0);
    for line in body.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let text = line.trim_start_matches([' ', '\t']);
        if !open {
            open = text.starts_with("```mermaid");
        } else if text.trim_end_matches([' ', '\t']) == "```" {
            (open, n) = (false, n + 1);
        }
    }
    n
}

/// " ▣ n" after a row or header, empty without pictures.
pub(super) fn marker(n: usize) -> String {
    if n == 0 {
        String::new()
    } else {
        format!(" ▣ {n}")
    }
}

/// Appends the marker to a head line when it fits `width`.
pub(super) fn add_mark(line: &mut L, n: usize, width: usize) {
    let mark = marker(n);
    if !mark.is_empty() && line.width() + cells(&mark) <= width {
        line.spans.push(Span::raw(mark));
    }
}

/// Drops the marker when too little would be left for the label.
pub(super) fn fit_mark(mark: String, room: usize) -> String {
    if room.saturating_sub(cells(&mark)) < MIN_LABEL {
        String::new()
    } else {
        mark
    }
}

/// One item that may hold pictures: its owner key, when it was written, its count.
#[derive(Clone, Debug, Default)]
pub(super) struct PicItem {
    pub owner: String,
    at: String,
    pub n: usize,
}

/// What `o` opens: the item, and how many items it was picked from.
#[derive(Debug, Default)]
pub(super) struct OpenTarget {
    pub item: PicItem,
    of: usize,
}

fn single(item: PicItem) -> OpenTarget {
    OpenTarget { item, of: 1 }
}

/// The newest item holding pictures; a tie takes the later one.
fn newest(items: Vec<PicItem>) -> OpenTarget {
    let of = items.len();
    let with = items.into_iter().filter(|it| it.n > 0);
    let item = with.max_by(|a, b| a.at.cmp(&b.at)).unwrap_or_default();
    OpenTarget { item, of }
}

/// An item as the user names it; a note's id is internal.
fn named(owner: &str) -> String {
    match owner.strip_prefix('d') {
        Some(id) => id.to_owned(),
        None => "a note".into(),
    }
}

impl App {
    pub(super) fn ask_pics(&self, d: &Decision) -> PicItem {
        self.pics_of(format!("d{}", d.id), &d.created_at, &d.body)
    }

    pub(super) fn note_pics(&self, n: &Note) -> PicItem {
        self.pics_of(format!("n{}", n.id), &n.created_at, &n.body)
    }

    fn pics_of(&self, owner: String, at: &str, body: &str) -> PicItem {
        let n = self.snap.pics.get(&owner).copied().unwrap_or(0) + fence_count(body);
        PicItem {
            owner,
            at: at.to_owned(),
            n,
        }
    }

    fn session_pics(&self, sid: &str) -> Vec<PicItem> {
        let mine = self.snap.open.iter().filter(|d| d.session_id == sid);
        mine.map(|d| self.ask_pics(d)).collect()
    }

    /// The pictures on a session's row.
    pub(super) fn session_count(&self, sid: &str) -> usize {
        self.session_pics(sid).iter().map(|it| it.n).sum()
    }

    /// What `o` acts on here; None where it is not this feature's key.
    pub(super) fn open_target(&self) -> Option<OpenTarget> {
        match self.scr {
            Screen::List => match self.focused_row()? {
                Target::Note(id) => self.note_by_id(id).map(|n| single(self.note_pics(n))),
                Target::Session(sid) => {
                    // The Inbox list has one row per ask.
                    let ask = self.snap.open.get(self.cursor).filter(|_| self.inbox_open);
                    Some(match ask {
                        Some(d) => single(self.ask_pics(d)),
                        None => newest(self.session_pics(&sid)),
                    })
                }
                _ => None,
            },
            Screen::Session => Some(newest(self.session_pics(&self.sid))),
            Screen::Walk => self.walk_decision().map(|d| single(self.ask_pics(d))),
            Screen::Note => Some(single(self.note_pics(&self.note))),
            Screen::Thread => Some(self.thread_target()),
            // Only the marked question's own.
            Screen::All => self
                .session_open()
                .get(self.cursor)
                .map(|d| single(self.ask_pics(d))),
            _ => None,
        }
    }

    fn thread_target(&self) -> OpenTarget {
        let items = self.thread.data.items.iter();
        self.marked_or_newest(items.map(|it| self.entry_pics(it)).collect())
    }

    /// The item under the › mark when it holds pictures, else the newest that does.
    fn marked_or_newest(&self, pics: Vec<PicItem>) -> OpenTarget {
        match pics.get(self.cursor).filter(|it| it.n > 0) {
            Some(it) => single(it.clone()),
            None => newest(pics),
        }
    }

    /// Handles `o`; false when it means something else here.
    pub(super) fn key_open(&mut self) -> bool {
        let Some(t) = self.open_target() else {
            return false;
        };
        if t.item.n == 0 {
            self.say_here(NO_PICTURES.into(), true);
            return true;
        }
        let owner = t.item.owner;
        self.cmd(move |c| {
            let res = (c.viewer)(&owner);
            Some(Msg::Opened { owner, res })
        });
        true
    }

    pub(super) fn on_opened(&mut self, owner: &str, res: Result<(), String>) {
        match res {
            Err(e) => self.say_here(e, false),
            Ok(()) => {
                let whose = match owner.strip_prefix('d') {
                    Some(id) => format!("the pictures of {id}"),
                    None => "the note's pictures".into(),
                };
                self.say_here(format!("opened {whose}"), true);
            }
        }
    }

    /// One line: the flash on the list, else the screens' banner.
    fn say_here(&mut self, text: String, ok: bool) {
        if self.scr == Screen::List {
            self.say(text, ok);
        } else {
            self.copied = text;
        }
    }

    /// The footer's `o`, only when the screen's item has pictures. `s` may be
    /// the locked footer of a walk.
    pub(super) fn has_pictures(&self, s: Screen) -> bool {
        (s == self.scr || s == Screen::Locked) && self.open_target().is_some_and(|t| t.item.n > 0)
    }

    /// The screen's ? help, with the `o` line when its item has pictures.
    pub(super) fn help_for(&self, s: Screen) -> Vec<String> {
        let mut out = if self.no_dismiss(s) {
            crate::line::wrap(super::layout::closed_help(s), self.w, "")
        } else if self.no_resend(s) {
            crate::line::wrap(super::layout::no_resend_help(s), self.w, "")
        } else {
            super::layout::help_lines(s, self.w)
        };
        let boxes = matches!(
            s,
            Screen::List
                | Screen::Thread
                | Screen::Session
                | Screen::Walk
                | Screen::Review
                | Screen::All
                | Screen::Note
                | Screen::Agents
        );
        if boxes && self.registers.is_some() {
            out.extend(crate::line::wrap(super::layout::BOX_HELP, self.w, ""));
        }
        if !self.has_pictures(s) {
            return out;
        }
        let Some(t) = self.open_target() else {
            return out;
        };
        let text = if t.of > 1 {
            format!(
                "o opens the pictures of the newest item that has some ({}).",
                named(&t.item.owner)
            )
        } else {
            "o opens this item's pictures in the browser.".into()
        };
        out.extend(crate::line::wrap(&text, self.w, ""));
        out
    }
}

/// Runs zen-view for `owner`; the error is the one line that says why it failed.
pub(super) fn zen_view(owner: &str) -> Result<(), String> {
    let mut cmd = Command::new(VIEWER);
    cmd.arg(owner).stdin(Stdio::null());
    match run(&mut cmd, Some(VIEWER_TIMEOUT)) {
        Ok(out) if out.code == 0 => Ok(()),
        Ok(out) => Err(last_line(&out.stderr, &format!("exit status {}", out.code))),
        Err(RunError::NotFound) => Err(NO_VIEWER.into()),
        Err(RunError::TimedOut) => Err("zen-view timed out".into()),
    }
}

/// The last non-empty line without control characters, else `fallback`.
fn last_line(s: &str, fallback: &str) -> String {
    let line = s.trim().rsplit('\n').next().unwrap_or_default();
    let line: String = line.chars().filter(|c| !c.is_control()).collect();
    match line.trim() {
        "" => fallback.to_owned(),
        l => l.to_owned(),
    }
}
