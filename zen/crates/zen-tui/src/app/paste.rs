//! Pasting into a text box: files become chips, the clipboard is read off the
//! UI thread, and a line under the header says why nothing went in.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Local;
use crossterm::event::Event;
use nanduti_vim::{Mode, Paste as Where};
use zen_inbox::send::SEND_MARGIN;

use super::{App, Msg, Screen};
use crate::clipboard::{Cancel, Data, Error};
use crate::input::{clean_line, pasted_paths};
use crate::textbox::TextBox;

const READING: &str = "reading clipboard…";
const EMPTY: &str = "nothing to paste: the clipboard has no image, file or text";
const SSH: &str = "over ssh this reads the Mac's clipboard, not yours: paste a path instead";

#[derive(Debug, Default)]
pub(super) struct Paste {
    /// The read in flight: its number and the way to end it.
    read: Option<(u64, Cancel)>,
    seq: u64,
    /// Where the read in flight goes.
    at: Where,
    /// Keys and pastes that wait for it: in normal and visual mode they would
    /// change what it replaces.
    held: Option<Vec<Event>>,
    note: String,
    /// Esc was refused as over the limit: the next one leaves.
    leave: bool,
    /// agent-manager's message cap, asked at start and after each refusal.
    limit: Option<usize>,
}

/// A finished clipboard read; `dir` holds the image it wrote.
pub(crate) struct Clip {
    token: u64,
    dir: PathBuf,
    data: Result<Data, Error>,
}

fn temp_dir() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("zen-paste-{}-{n}", std::process::id()))
}

/// Adds that an ssh panel reads the machine's own clipboard.
fn with_ssh(line: String, set: impl Fn(&str) -> bool) -> String {
    if ["SSH_CONNECTION", "SSH_TTY"].iter().any(|v| set(v)) {
        format!("{line}; {SSH}")
    } else {
        line
    }
}

impl App {
    pub(super) fn on_paste(&mut self, text: &str) {
        if !self.busy.is_empty() || self.text_box().is_none() {
            return;
        }
        if self.hold(|| Event::Paste(text.to_owned())) {
            return;
        }
        self.paste.note.clear();
        self.paste.leave = false;
        // What a terminal sends for a clipboard with no text on it.
        if text.is_empty() {
            self.read_clipboard(Where::Terminal);
        } else {
            self.put_text(text, Where::Terminal);
        }
    }

    /// Existing files become chips, anything else goes in as it is.
    fn put_text(&mut self, text: &str, at: Where) {
        if self.text_box().is_some_and(|b| b.paste_copied(text, at)) {
            self.note_refused();
            return;
        }
        let paths = pasted_paths(text, &self.home).filter(|_| self.scr != Screen::Model);
        match paths {
            Some(paths) => self.put_files(&paths, at),
            None => {
                if let Some(b) = self.text_box() {
                    b.paste(text, at);
                }
            }
        }
    }

    fn put_files(&mut self, paths: &[String], at: Where) {
        // Draft folders and screenshot names carry local time.
        let now = self.now().with_timezone(&Local);
        let done = match self.scr {
            Screen::Model => return,
            Screen::Refile => Err("a task takes text, not files".into()),
            _ => match self.text_box() {
                Some(b) => b.attach(paths, &now, at),
                None => return,
            },
        };
        if let Err(e) = done {
            self.note_paste(&format!("not pasted: {e}"));
        }
    }

    fn note_refused(&mut self) {
        if let Some(why) = self.text_box().and_then(TextBox::take_refused) {
            self.note_paste(&format!("not pasted: {why}"));
        }
    }

    /// What a vim key did beyond the box: a copy, or a put with no room.
    pub(super) fn after_box_key(&mut self) {
        self.note_refused();
        if let Some(text) = self.text_box().and_then(TextBox::take_copied) {
            (self.copy)(&text);
            self.copied = "copied".into();
        }
    }

    pub(super) fn ask_send_limit(&mut self) {
        self.cmd(|c| Some(Msg::SendLimit(c.client.send_limit())));
    }

    pub(super) fn on_send_limit(&mut self, limit: usize) {
        self.paste.limit = Some(limit);
    }

    pub(super) fn note_paste(&mut self, text: &str) {
        self.paste.note = clean_line(text);
    }

    /// Reads the clipboard off the UI thread, one read at a time.
    pub(super) fn read_clipboard(&mut self, at: Where) {
        if self.paste.read.is_some() {
            return;
        }
        self.paste.at = at;
        let mode = self.text_box().and_then(|b| b.mode());
        self.paste.held = mode.filter(|m| *m != Mode::Insert).map(|_| Vec::new());
        self.paste.seq += 1;
        let (token, cancel) = (self.paste.seq, Cancel::default());
        self.paste.read = Some((token, cancel.clone()));
        self.cmd(move |c| {
            let dir = temp_dir();
            let data = match DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => (c.clip)(&dir, &cancel),
                Err(e) => Err(Error::Failed(e.to_string())),
            };
            if cancel.cancelled() && data.is_err() {
                let _ = std::fs::remove_dir_all(&dir);
                return None;
            }
            Some(Msg::Clipboard(Clip { token, dir, data }))
        });
    }

    /// Puts a read in the box it started in; one for a box that was left or
    /// sent meanwhile is dropped. Its temp folder goes either way.
    pub(super) fn on_clipboard(&mut self, clip: Clip) {
        if self.paste.read.as_ref().is_some_and(|r| r.0 == clip.token) {
            self.paste.read = None;
            self.take_clip(clip.data);
        }
        let _ = std::fs::remove_dir_all(&clip.dir);
        self.replay();
    }

    /// Keeps an event for after the read; false when none holds them back.
    pub(super) fn hold(&mut self, event: impl FnOnce() -> Event) -> bool {
        let Some(held) = self
            .paste
            .held
            .as_mut()
            .filter(|_| self.paste.read.is_some())
        else {
            return false;
        };
        held.push(event());
        true
    }

    /// Runs what waited for the read, in the box it was typed in only.
    fn replay(&mut self) {
        if self.paste.read.is_some() {
            return;
        }
        let scr = self.scr;
        let mut held = self.paste.held.take().unwrap_or_default().into_iter();
        for e in held.by_ref() {
            // Why nothing came is still worth reading after those keys.
            let note = self.paste.note.clone();
            self.on_term(e);
            if self.scr == scr && self.paste.note.is_empty() {
                self.paste.note = note;
            }
            if self.scr != scr || !self.busy.is_empty() {
                return;
            }
            // Another read began: the rest waits for it.
            if self.paste.read.is_some() {
                self.paste.held.get_or_insert_default().extend(held);
                return;
            }
        }
    }

    /// Gives up the read for ctrl+c; what waited for it still counts.
    pub(super) fn stop_read(&mut self) {
        if self.paste.held.is_some() {
            if let Some((_, cancel)) = self.paste.read.take() {
                cancel.cancel();
            }
            self.replay();
        }
    }

    fn take_clip(&mut self, data: Result<Data, Error>) {
        self.paste.leave = false;
        let at = self.paste.at;
        let ssh = |line| with_ssh(line, |v| std::env::var_os(v).is_some_and(|v| !v.is_empty()));
        match data {
            Err(Error::Timeout) => {
                self.note_paste(&ssh("clipboard read timed out after 5 s".into()));
            }
            Err(Error::Failed(why)) => {
                self.note_paste(&ssh(format!("clipboard read failed: {why}")));
            }
            Ok(Data {
                image: Some(png), ..
            }) => {
                let time = self.now().with_timezone(&Local).format("%H%M%S");
                let name = format!("screenshot-{time}.png");
                let named = png.with_file_name(name);
                let png = if std::fs::rename(&png, &named).is_ok() {
                    named
                } else {
                    png
                };
                self.put_files(&[png.display().to_string()], at);
            }
            Ok(d) if !d.files.is_empty() => self.put_files(&d.files, at),
            Ok(d) if !d.text.is_empty() => self.put_text(&d.text, at),
            Ok(_) => self.note_paste(&ssh(EMPTY.into())),
        }
    }

    pub(super) fn cancel_read(&mut self) {
        self.paste.held = None;
        if let Some((_, cancel)) = self.paste.read.take() {
            cancel.cancel();
        }
    }

    /// A key in a box clears the line, and any but esc disarms the leave.
    pub(super) fn box_key(&mut self, name: &str) {
        self.paste.note.clear();
        self.paste.leave &= name == "esc";
    }

    /// Whether the next esc leaves the free answer unsaved.
    pub(super) fn leaving(&self) -> bool {
        self.paste.leave
    }

    /// Esc on a free answer saves it. One too long to save says so, and the
    /// next esc leaves without saving.
    pub(super) fn esc_free(&mut self) {
        if self.free_gone() {
            self.ta.reset();
            self.advance();
        } else if std::mem::take(&mut self.paste.leave) {
            self.scr = Screen::Walk;
            self.hush();
        } else if self.fits() {
            self.save_free(false);
        } else {
            self.paste.leave = true;
            self.paste.note += "; esc again leaves without saving";
        }
    }

    /// Esc resolves without a note; typed text takes a second press.
    pub(super) fn esc_talk_note(&mut self) {
        if !self.ti.is_blank() && !std::mem::replace(&mut self.paste.leave, true) {
            self.note_paste("esc again resolves without this note");
            return;
        }
        // No note: what was pasted for it goes now.
        self.ti.reset();
        self.resolve(String::new());
    }

    pub(super) fn reading(&self) -> bool {
        self.paste.read.is_some()
    }

    /// Esc on a changed one-line vim field takes a second press.
    pub(super) fn holds_change(&mut self) -> bool {
        let was = match self.scr {
            Screen::Refile => self.refile_note.task.clone(),
            _ => zen_am::field(&self.agents.target, "model").to_owned(),
        };
        let changed = self.ti.mode().is_some() && self.ti.value() != was;
        if changed && !std::mem::replace(&mut self.paste.leave, true) {
            self.note_paste("esc again drops the change");
            return true;
        }
        false
    }

    /// The screen changed: no read lands on another one, and a box whose chips
    /// were edited away gives up their copies.
    pub(super) fn paste_moved(&mut self) {
        self.cancel_read();
        self.paste.note.clear();
        self.paste.leave = false;
        for b in [
            &mut self.ta,
            &mut self.ti,
            &mut self.reply.now,
            &mut self.review_note.now,
            &mut self.chief_box.now,
        ] {
            b.leave();
        }
    }

    pub(super) fn paste_line(&self) -> &str {
        if self.paste.read.is_some() {
            READING
        } else {
            &self.paste.note
        }
    }

    /// Why this box's text with attachments cannot go. The chat and a reply go
    /// as a file when long; the other boxes share a message with other text, so
    /// they get half the limit.
    fn too_long(&self) -> Option<String> {
        let b = match self.scr {
            Screen::Free => &self.ta,
            Screen::TalkNote => &self.ti,
            Screen::ReviewNote => &self.review_note.now,
            _ => return None,
        };
        let text = b.value();
        let limit = self.paste.limit.unwrap_or(zen_am::LEGACY_MAX_MESSAGE);
        let budget = limit.saturating_sub(usize::try_from(SEND_MARGIN).unwrap_or(0)) / 2;
        (text.len() > budget && text.contains("[Attached: ")).then(|| {
            format!(
                "message with attachments is {} bytes, over the {budget} byte limit here: remove a file or shorten it",
                text.len()
            )
        })
    }

    /// Whether the box may send or save now; says why not.
    pub(super) fn fits(&mut self) -> bool {
        match self.too_long() {
            Some(why) => {
                self.note_paste(&why);
                // A failed first ask left the legacy cap.
                self.ask_send_limit();
                false
            }
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_ssh_the_line_says_whose_clipboard_it_read() {
        let line = || "nothing".to_owned();
        assert_eq!(with_ssh(line(), |_| false), "nothing");
        for var in ["SSH_CONNECTION", "SSH_TTY"] {
            assert_eq!(with_ssh(line(), |v| v == var), format!("nothing; {SSH}"));
        }
    }
}
