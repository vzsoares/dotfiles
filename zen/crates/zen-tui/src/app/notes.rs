//! Notes: the note screen, marking read, replies and refiling to a task.

use zen_inbox::notes::Note;
use zen_inbox::pass::{NoteDelivery, reply_header};
use zen_inbox::send::{SEND_MARGIN, followup_text};

use super::list::Target;
use super::{App, Msg, Screen, Snap};
use crate::input::fit;
use crate::textbox::TextBox;

pub(super) const REPLY_HINT: &str = "reply (empty cancels)";

/// The store's line for a send, without the ids and the command that only
/// the command line takes.
pub(super) fn screen_line(s: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    for w in s.split(' ') {
        let id = w
            .strip_prefix(['n', 'c'])
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
        if !(id && matches!(words.last(), Some(&("reply" | "message")))) {
            words.push(w);
        }
    }
    let line = words.join(" ");
    match line.split_once("; zen-inbox retry ") {
        Some((head, _)) => format!("{head}; r retries it"),
        None => line,
    }
}

impl App {
    /// Takes the open note's latest row. A note the db no longer holds sends
    /// its screen back to where it was opened.
    pub(super) fn refresh_note(&mut self) {
        let id = self.note.id;
        let lists = self.snap.notes.iter().chain(&self.snap.failed_notes);
        // A note read over a day ago is only in its thread.
        let in_thread = self.snap.thread.iter().flat_map(|t| &t.items);
        let found = lists
            .chain(in_thread.filter_map(super::thread::note_of))
            .find(|n| n.id == id);
        if let Some(n) = found {
            self.note = n.clone();
        } else if self.scr == Screen::Note
            || (self.scr == Screen::Reply && self.reply.now.is_blank())
        {
            self.scr = self.note_from;
            self.say("note was deleted", false);
        }
    }

    pub(super) fn open_note(&mut self, id: i64) {
        if let Some(n) = self.note_by_id(id).cloned() {
            self.show_note(n, Screen::List);
        }
    }

    pub(super) fn show_note(&mut self, n: Note, from: Screen) {
        self.note = n;
        self.note_from = from;
        self.scr = Screen::Note;
        self.hush();
    }

    fn leave_note(&mut self, flash: &str, ok: bool) {
        if self.note_from == Screen::Thread {
            self.back_to_thread(flash.to_owned());
            self.flash.ok = ok;
            return;
        }
        self.scr = Screen::List;
        self.say(flash, ok);
        self.focus(Target::Note(self.note.id));
    }

    pub(super) fn mark(&mut self, ids: Vec<i64>, read: bool) {
        if !ids.is_empty() {
            self.mark_with(move |ib| ib.mark_notes(&ids, read));
        }
    }

    pub(super) fn mark_all_read(&mut self) {
        self.mark_with(|ib| ib.mark_all_notes(true));
    }

    fn mark_with(
        &mut self,
        f: impl FnOnce(&zen_inbox::store::Inbox) -> zen_inbox::store::Result<()> + Send + 'static,
    ) {
        let w = self.watch();
        self.cmd(move |c| {
            let done = c.inbox().and_then(|ib| f(&ib));
            Some(Msg::Notes {
                error: done.err().map(|e| e.msg).unwrap_or_default(),
                snap: c.load(&w),
            })
        });
    }

    pub(super) fn key_note(&mut self, k: &str) {
        let n = self.note.clone();
        match k {
            "m" => self.mark(vec![n.id], n.unread()),
            "f" if n.delivery == "waiting" => {
                let name = &n.session_name;
                self.say(
                    format!(
                        "this note has a reply waiting for {name}; it is sent when {name} is back"
                    ),
                    false,
                );
            }
            "f" if !n.can_reply() => {
                self.say(format!("reply {}: retry it first", n.delivery), false);
            }
            "f" => {
                let root = zen_inbox::attach::root(&self.home);
                self.reply.open(&n.id, || TextBox::new(REPLY_HINT, root));
                self.reply_direct = false;
                self.scr = Screen::Reply;
                self.hush();
            }
            "T" => self.open_refile(n, Screen::Note),
            "B" => self.bring_chief_back(),
            "enter" => {
                let from_thread = self.note_from == Screen::Thread;
                let next = self.next_after_note(n.id).filter(|_| !from_thread);
                self.leave_note("", false);
                if let Some(row) = next {
                    self.open_row(row);
                } else if from_thread {
                    self.open_next_in_thread("");
                }
                if n.unread() {
                    self.mark(vec![n.id], true);
                }
            }
            "esc" | "q" => self.leave_note("", false),
            _ => {}
        }
    }

    /// f on a list or thread row: the note screen is only passed through.
    pub(super) fn reply_from_row(&mut self) {
        self.key_note("f");
        self.reply_direct = self.scr == Screen::Reply;
    }

    /// Whether the note being replied to was deleted under the box.
    pub(super) fn note_gone(&self) -> bool {
        let id = self.note.id;
        let lists = self.snap.notes.iter().chain(&self.snap.failed_notes);
        let threaded = self.snap.thread.iter().flat_map(|t| &t.items);
        self.scr == Screen::Reply
            && !lists
                .chain(threaded.filter_map(super::thread::note_of))
                .any(|n| n.id == id)
    }

    pub(super) fn close_reply(&mut self) {
        if self.note_gone() {
            self.reply.now.reset();
            self.scr = self.note_from;
        } else if self.reply_direct {
            self.leave_note("", false);
        } else {
            self.scr = Screen::Note;
        }
    }

    pub(super) fn send_reply(&mut self) {
        if self.note_gone() {
            return;
        }
        if self.reply.now.is_blank() {
            self.close_reply();
            return;
        }
        let (n, text, w) = (self.note.clone(), self.reply.now.value(), self.watch());
        self.busy = format!("Sending reply to {}…", n.session_name);
        self.cmd(move |c| {
            let send = || {
                let ib = c.inbox().map_err(|e| e.msg)?;
                // The next reply's header, which counts the ones before it.
                let mut next = n.clone();
                next.replies.push((String::new(), String::new()));
                let used =
                    usize::try_from(SEND_MARGIN).unwrap_or(0) + reply_header(&next).len() + 1;
                let budget = c.client.send_limit().saturating_sub(used);
                let body = fit(&text, budget, &c.cache)
                    .map_err(|e| format!("could not save the long reply: {e}"))?;
                ib.reply(n.id, &body).map_err(|e| e.msg)
            };
            Some(Msg::NoteSent {
                res: send(),
                snap: c.load(&w),
            })
        });
    }

    pub(super) fn on_note_sent(&mut self, res: Result<NoteDelivery, String>, snap: Snap) {
        self.busy.clear();
        // Stored, whatever its delivery: the receiver reads the files by path.
        if res.is_ok() {
            self.reply.now.keep();
        }
        self.take(snap);
        let res = match res {
            Ok(r) => r,
            Err(e) => {
                self.scr = Screen::Note;
                self.say(e, false);
                return;
            }
        };
        self.reply.now.reset();
        let name = &self.note.session_name;
        let flash = if res.ok {
            format!(
                "reply sent to {name}{}",
                followup_text(&res.followup, &self.note.session_id)
            )
        } else if res.waiting {
            format!("reply queued: sent when {name} is back")
        } else {
            screen_line(&res.describe())
        };
        self.leave_note(&flash, res.ok || res.waiting);
        self.clamp_cursor();
    }

    // -------------------------------------------------------------- refile --

    pub(super) fn open_refile(&mut self, n: Note, from: Screen) {
        self.ti.placeholder = "task (- or empty clears)";
        self.ti.set(&n.task);
        self.refile_note = n;
        self.refile_from = from;
        self.scr = Screen::Refile;
        self.hush();
    }

    pub(super) fn refile(&mut self) {
        let typed = self.ti.value();
        let task = typed.trim().trim_start_matches('#');
        let task = task.split_whitespace().collect::<Vec<_>>().join(" ");
        let (id, w) = (self.refile_note.id, self.watch());
        self.cmd(move |c| {
            let res = c.inbox().and_then(|ib| ib.refile(id, &task));
            Some(Msg::Refiled {
                res: res.map_err(|e| e.msg),
                snap: c.load(&w),
            })
        });
    }

    pub(super) fn on_refiled(&mut self, res: Result<Note, String>, snap: Snap) {
        self.take(snap);
        match res {
            Err(e) => self.say(e, false),
            Ok(n) => {
                let to = if n.task.is_empty() {
                    "no task".to_owned()
                } else {
                    format!("#{}", n.task)
                };
                let flash = format!("note → {to}");
                if self.note.id == n.id {
                    self.note.task = n.task;
                }
                self.leave_refile(&flash, true);
            }
        }
    }

    /// Returns to the screen T was pressed on; the list follows the note.
    pub(super) fn leave_refile(&mut self, flash: &str, ok: bool) {
        match self.refile_from {
            Screen::Thread => {
                self.back_to_thread(flash.to_owned());
                self.flash.ok = ok;
            }
            Screen::Note => {
                self.scr = Screen::Note;
                self.say(flash, ok);
            }
            _ => {
                self.scr = Screen::List;
                self.say(flash, ok);
                self.focus(Target::Note(self.refile_note.id));
            }
        }
    }
}
