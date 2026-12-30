//! One task's timeline: its notes, decisions and chats, oldest first.

use ratatui::text::Span;
use zen_inbox::notes::Note;
use zen_inbox::panel::{Thread, ThreadItem};
use zen_inbox::store::Decision;

use super::list::{Kind, lead};
use super::pictures::{PicItem, add_mark, marker};
use super::{App, Screen};
use crate::line::{CURSOR, L, MIN_WIDTH, PLAIN, prefixed};
use crate::view;

/// The open thread and its screen's own state, kept while a note, walk or
/// message opened from it is up.
#[derive(Debug, Default)]
pub(super) struct ThreadView {
    pub task: String,
    pub data: Thread,
    pub loaded: bool,
    /// Set once the screen opened at the first unread.
    placed: bool,
    /// The user moved from where it opened; until then a resize opens it again.
    pub moved: bool,
    /// Keeps the focused entry in view after tab moves it.
    pub follow: bool,
    cursor: usize,
    scroll: usize,
}

impl ThreadView {
    /// Returning to the thread lands on the ask a walk was opened for.
    pub(super) fn focus_ask(&mut self, sid: &str, id: Option<&str>) {
        let at = self.data.items.iter().position(|it| {
            ask_of(it).is_some_and(|d| d.session_id == sid && id.is_none_or(|id| d.id == id))
        });
        if let Some(i) = at {
            self.cursor = i;
        }
    }
}

pub(super) fn note_of(it: &ThreadItem) -> Option<&Note> {
    match it {
        ThreadItem::Note(n) => Some(n),
        _ => None,
    }
}

fn ask_of(it: &ThreadItem) -> Option<&Decision> {
    match it {
        ThreadItem::Decision(d) if d.status == "open" => Some(d),
        _ => None,
    }
}

fn wants(it: &ThreadItem) -> bool {
    ask_of(it).is_some() || note_of(it).is_some_and(Note::unread)
}

impl App {
    pub(super) fn open_thread(&mut self, task: &str) {
        self.thread = ThreadView {
            task: task.to_owned(),
            ..ThreadView::default()
        };
        self.scr = Screen::Thread;
        self.cursor = 0;
        self.scroll = 0;
        self.hush();
        // An unchanged read is skipped, so the last thread read must not stand.
        self.snap.thread = None;
        self.reload();
    }

    /// Shows the thread again where it was left and reloads it.
    pub(super) fn back_to_thread(&mut self, flash: String) {
        self.scr = Screen::Thread;
        self.p = None;
        self.known.clear();
        self.markers.clear();
        self.talk_open.clear();
        self.cursor = self.thread.cursor;
        self.scroll = self.thread.scroll;
        self.pass_from = Screen::List;
        self.note_from = Screen::List;
        self.chief_from = Screen::List;
        self.say(flash, false);
        self.reload();
    }

    /// Keeps where the thread was, for a screen opened from it.
    pub(super) fn leave_thread(&mut self) {
        self.thread.cursor = self.cursor;
        self.thread.scroll = self.scroll;
    }

    /// Takes the open thread's timeline from the snapshot; the first time it
    /// opens at the first unread note or open ask, else at the end.
    pub(super) fn refresh_thread(&mut self) {
        let Some(mut th) = self.snap.thread.clone() else {
            return;
        };
        if th.task != self.thread.task {
            return;
        }
        let last = th.items.len().saturating_sub(1);
        for it in &mut th.items {
            if let ThreadItem::Chat(c) = it {
                c.error = self.in_words(&c.error);
            }
        }
        self.thread.data = th;
        self.thread.loaded = true;
        if self.scr != Screen::Thread {
            return;
        }
        if !self.thread.placed {
            self.place_thread();
        }
        self.cursor = self.cursor.min(last);
    }

    /// Goes to the first unread note or open ask, else to the end.
    fn place_thread(&mut self) {
        self.thread.placed = true;
        let items = &self.thread.data.items;
        let first = items.iter().position(wants);
        self.cursor = first.unwrap_or(items.len().saturating_sub(1));
        self.scroll = match first {
            Some(i) => self.thread_body().1.get(i).copied().unwrap_or(0),
            None => usize::MAX,
        };
    }

    /// Rewrapped entries start on other rows.
    pub(super) fn thread_resized(&mut self) {
        if self.scr == Screen::Thread && self.thread.loaded && !self.thread.moved {
            self.place_thread();
        }
    }

    /// The timeline with a › gutter on the focused entry, and the row each
    /// entry starts on.
    pub(super) fn thread_body(&self) -> (Vec<L>, Vec<usize>) {
        let w = self.w.saturating_sub(2).max(MIN_WIDTH);
        let head = |d: &Decision| {
            let mut spans = lead(self.project_of(&d.task), Kind::of(d), self.dark);
            let mark = marker(self.ask_pics(d).n);
            if !mark.is_empty() {
                spans.push(Span::raw(mark));
            }
            spans
        };
        let entries = view::thread_lines(
            &self.thread.data,
            w,
            self.now(),
            &self.md,
            &head,
            self.chief_stopped(),
        );
        let (mut body, mut starts) = (Vec::new(), Vec::new());
        for (i, ls) in entries.into_iter().enumerate() {
            if i > 0 {
                body.push(L::default());
            }
            starts.push(body.len());
            body.extend(ls.into_iter().enumerate().map(|(j, mut l)| {
                if j == 0 {
                    let it = self.thread.data.items.get(i);
                    // A decision's lead already holds its mark.
                    let it = it.filter(|it| !matches!(it, ThreadItem::Decision(_)));
                    let n = it.map_or(0, |it| self.entry_pics(it).n);
                    add_mark(&mut l, n, w);
                }
                if i == self.cursor && j == 0 {
                    prefixed("› ", CURSOR, l)
                } else if l.width() == 0 {
                    l
                } else {
                    prefixed("  ", PLAIN, l)
                }
            }));
        }
        (body, starts)
    }

    pub(super) fn entry_pics(&self, it: &ThreadItem) -> PicItem {
        match it {
            ThreadItem::Decision(d) => self.ask_pics(d),
            ThreadItem::Note(n) => self.note_pics(n),
            ThreadItem::Chat(_) => PicItem::default(),
        }
    }

    /// The thread's open asks, unread notes and entries.
    pub(super) fn thread_counts(&self) -> String {
        let items = &self.thread.data.items;
        let open = items.iter().filter_map(ask_of).count();
        let unread = items
            .iter()
            .filter_map(note_of)
            .filter(|n| n.unread())
            .count();
        let mut parts = Vec::new();
        if open > 0 {
            parts.push(format!("{open} open"));
        }
        if unread > 0 {
            parts.push(format!("{unread} unread"));
        }
        parts.push(format!("{} entries", items.len()));
        parts.join(" · ")
    }

    /// Opens the entry after the focused one when it is an unread note or an
    /// open ask of another session than `skip`.
    pub(super) fn open_next_in_thread(&mut self, skip: &str) {
        let at = self.thread.cursor + 1;
        match self.thread.data.items.get(at).cloned() {
            Some(ThreadItem::Note(n)) if n.unread() => {
                self.cursor = at;
                self.leave_thread();
                self.show_note(n, Screen::Thread);
            }
            Some(ThreadItem::Decision(d))
                if d.session_id != skip
                    && self.decision(&d.id).is_some_and(|d| d.status == "open") =>
            {
                self.cursor = at;
                self.walk_from_thread(&d.session_id, Some(&d.id));
            }
            _ => {}
        }
    }

    pub(super) fn key_thread(&mut self, k: &str) {
        self.thread.moved |= matches!(k, "tab" | "shift+tab" | "g" | "G");
        let items = &self.thread.data.items;
        let last = items.len().saturating_sub(1);
        let focused = items.get(self.cursor).cloned();
        match k {
            "tab" => {
                self.cursor = (self.cursor + 1).min(last);
                self.thread.follow = true;
            }
            "shift+tab" => {
                self.cursor = self.cursor.saturating_sub(1);
                self.thread.follow = true;
            }
            "g" | "G" => {
                self.scroll = if k == "g" { 0 } else { usize::MAX };
                self.thread.follow = false;
            }
            "esc" | "q" => {
                let task = self.thread.task.clone();
                self.show_list("");
                let row = self.threads().into_iter().find(|t| t.task == task);
                if let Some(t) = row {
                    self.focus(t.target());
                }
            }
            "enter" => match focused {
                Some(ThreadItem::Note(n)) => {
                    self.leave_thread();
                    self.show_note(n, Screen::Thread);
                }
                Some(ThreadItem::Decision(d)) if d.status == "open" => {
                    self.walk_from_thread(&d.session_id, Some(&d.id));
                }
                _ => {}
            },
            "f" => {
                let marked = focused.as_ref().and_then(note_of);
                let newest = items.iter().rev().find_map(note_of);
                if let Some(n) = marked.or(newest).cloned() {
                    self.leave_thread();
                    self.show_note(n, Screen::Thread);
                    self.reply_from_row();
                }
            }
            "m" => {
                let unread = items.iter().filter_map(note_of).filter(|n| n.unread());
                let ids = unread.map(|n| n.id).collect();
                self.mark(ids, true);
            }
            "a" => {
                let mut asks: Vec<&Decision> = items.iter().filter_map(ask_of).collect();
                asks.sort_by_key(|d| d.prod.is_none());
                if let Some(sid) = asks.first().map(|d| d.session_id.clone()) {
                    self.walk_from_thread(&sid, None);
                }
            }
            "B" => self.bring_chief_back(),
            "c" => {
                self.leave_thread();
                self.open_chief(self.thread.task.clone(), Screen::Thread);
            }
            "T" => {
                if let Some(ThreadItem::Note(n)) = focused {
                    self.leave_thread();
                    self.open_refile(n, Screen::Thread);
                }
            }
            _ => {}
        }
    }
}
