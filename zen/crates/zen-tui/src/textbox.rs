//! The one free-text box: multi-line, soft wrapped, enter adds a line. A big
//! paste and pasted files go in as chips (see [`Input`]).

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use chrono::{DateTime, Local, TimeZone};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nanduti_vim::{Act, Buffer, Doc, Key, Mode, Paste, Register, Vim};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use crate::input::{Input, Registers, Which};
use crate::line::{FAINT, L, PLAIN, SELECTED, cells, clip, head};

/// The widest the text wraps; narrower panes wrap at their width.
const COLS: usize = 92;
const PROMPT: &str = "┃ ";

pub struct TextBox {
    text: String,
    /// The cursor, a byte offset on a grapheme boundary.
    at: usize,
    /// The first row shown; drawing settles it.
    top: Cell<usize>,
    pub placeholder: &'static str,
    input: Input,
    vim: Option<Editor>,
    /// A one-line field: enter submits, a line break is a space and no file
    /// goes in. Only with vim; a plain box is one as it always was.
    line: bool,
}

pub type SharedRegisters = Rc<RefCell<Registers>>;

/// The vim side of an open box.
struct Editor {
    vim: Vim,
    regs: SharedRegisters,
    /// Text a key put on the system clipboard, and why a register was refused.
    copied: Option<String>,
    refused: Option<String>,
}

/// The box as nanduti-vim edits it.
struct Port<'a> {
    text: &'a mut String,
    at: &'a mut usize,
    input: &'a mut Input,
    regs: &'a SharedRegisters,
    copied: &'a mut Option<String>,
    refused: &'a mut Option<String>,
    line: bool,
}

/// What a one-line field holds for `s`, byte for byte as long.
fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

impl Buffer for Port<'_> {
    fn text(&self) -> &str {
        self.text
    }

    fn cursor(&self) -> usize {
        *self.at
    }

    fn set_cursor(&mut self, at: usize) {
        *self.at = at;
    }

    fn replace(&mut self, range: Range<usize>, with: &str) {
        if self.line {
            self.text.replace_range(range, &one_line(with));
        } else {
            self.text.replace_range(range, with);
        }
    }

    fn atoms(&self) -> Vec<Range<usize>> {
        self.input.chips(self.text)
    }

    fn store(&mut self, reg: Register) {
        self.input.store(reg, &mut self.regs.borrow_mut());
    }

    fn load(&mut self) -> Option<Register> {
        self.register(Which::Own)
    }

    fn copy(&mut self, text: &str) {
        *self.copied = Some(self.input.copy_out(text, &mut self.regs.borrow_mut()));
    }
}

impl Port<'_> {
    fn register(&mut self, which: Which) -> Option<Register> {
        let regs = &mut self.regs.borrow_mut();
        if self.line && Input::holds_files(regs, which) {
            *self.refused = Some("this field takes text, not files".into());
            return None;
        }
        match self.input.load(regs, which, self.text, &Local::now()) {
            // Whole lines have nowhere to go in one.
            Ok(reg) => reg.map(|r| match self.line {
                false => r,
                true => Register {
                    text: self.input.expand_pastes(&r.text),
                    lines: false,
                },
            }),
            Err(why) => {
                *self.refused = Some(why);
                None
            }
        }
    }
}

fn vim_key(k: &KeyEvent) -> Key {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    match k.code {
        KeyCode::Esc => Key::Esc,
        KeyCode::Char(c) if ctrl => Key::Ctrl(c),
        KeyCode::Char(c) if alt => Key::Alt(c),
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Left if ctrl || alt => Key::WordLeft,
        KeyCode::Right if ctrl || alt => Key::WordRight,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        _ => Key::Other,
    }
}

/// What a key asked of the box's screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit {
    Submit,
    Cancel,
    /// ctrl+v: the terminal sends no paste for an image.
    Clipboard,
    /// `"+p`: read the clipboard and put it there.
    Put(Paste),
    Typed,
}

impl TextBox {
    /// `root` is the attach folder pasted files are copied under.
    pub fn new(placeholder: &'static str, root: PathBuf) -> Self {
        TextBox {
            text: String::new(),
            at: 0,
            top: Cell::new(0),
            placeholder,
            input: Input::new(root),
            vim: None,
            line: false,
        }
    }

    /// The box came on screen: with registers its keys are vim's, in insert
    /// mode at the end of the text; without, a plain box's. `line` makes a
    /// vim box a one-line field.
    pub fn open(&mut self, regs: Option<&SharedRegisters>, line: bool) {
        self.line = line && regs.is_some();
        self.input.set_lazy(regs.is_some());
        self.vim = regs.map(|regs| Editor {
            vim: Vim::new(),
            regs: Rc::clone(regs),
            copied: None,
            refused: None,
        });
        self.adopt();
        if self.vim.is_some() {
            if self.line {
                self.text = one_line(&self.text);
            }
            self.at = self.text.len();
        }
    }

    fn adopt(&mut self) {
        if let Some(e) = &self.vim {
            self.input.adopt(&e.regs.borrow());
        }
    }

    /// The vim mode, None in a plain box.
    pub fn mode(&self) -> Option<Mode> {
        self.vim.as_ref().map(|e| e.vim.mode())
    }

    /// Leaves insert or visual mode, or an unfinished command, as ctrl+c does;
    /// false when there was none.
    pub fn escape(&mut self) -> bool {
        let Some(e) = &self.vim else { return false };
        if e.vim.mode() == Mode::Normal && e.vim.pending().is_empty() {
            return false;
        }
        self.with_vim(|vim, port| vim.key(port, Key::Esc));
        true
    }

    /// What the last key put on the system clipboard.
    pub fn take_copied(&mut self) -> Option<String> {
        self.vim.as_mut()?.copied.take()
    }

    /// Why the last put or paste put nothing.
    pub fn take_refused(&mut self) -> Option<String> {
        self.vim.as_mut()?.refused.take()
    }

    fn with_vim<T>(&mut self, f: impl FnOnce(&mut Vim, &mut Port) -> T) -> Option<T> {
        let e = self.vim.as_mut()?;
        let mut port = Port {
            text: &mut self.text,
            at: &mut self.at,
            input: &mut self.input,
            regs: &e.regs,
            copied: &mut e.copied,
            refused: &mut e.refused,
            line: self.line,
        };
        Some(f(&mut e.vim, &mut port))
    }

    fn doc(&self) -> Doc<'_> {
        Doc::new(&self.text, self.input.chips(&self.text))
    }

    /// The text as typed, chips included.
    #[cfg(test)]
    pub fn shown(&self) -> &str {
        &self.text
    }

    /// The text as edited, chips as their labels.
    #[cfg(test)]
    pub fn raw(&self) -> &str {
        &self.text
    }

    /// The text to send: each chip replaced by what was pasted.
    pub fn value(&self) -> String {
        self.input.expand(&self.text)
    }

    pub fn is_blank(&self) -> bool {
        zen_inbox::text::blank(&self.text)
    }

    pub fn set(&mut self, text: &str) {
        self.input.clear();
        self.text = self.input.restore(text);
        self.at = self.text.len();
        self.top.set(0);
        // Another text: nothing before it can be undone.
        if let Some(e) = &mut self.vim {
            e.vim = Vim::new();
        }
        self.adopt();
    }

    /// The text for an external editor: pasted texts in full.
    pub fn for_editor(&self) -> String {
        self.input.expand_pastes(&self.text)
    }

    /// Puts what the editor saved in place of the text, as one undo step.
    /// False when the box holds that already.
    pub fn edited(&mut self, saved: &str) -> bool {
        let mut new = self.input.collapse(saved, &self.text);
        if self.line {
            new = one_line(new.trim_end_matches(['\n', '\r']));
        }
        if new == self.text {
            return false;
        }
        if self
            .with_vim(|vim, port| vim.replace_all(port, &new))
            .is_none()
        {
            self.at = new.len();
            self.text = new;
        }
        true
    }

    pub fn reset(&mut self) {
        self.set("");
    }

    pub fn insert(&mut self, s: &str) {
        self.text.insert_str(self.at, s);
        self.at += s.len();
    }

    /// Puts `s` at the cursor, or where `how` says in normal and visual mode.
    fn put(&mut self, s: &str, how: Paste) {
        if self.with_vim(|vim, port| vim.paste(port, s, how)).is_none() {
            self.insert(s);
        }
    }

    /// Inserts a pasted text.
    pub fn paste(&mut self, text: &str, how: Paste) {
        if self.line {
            let text = text.replace("\r\n", "\n");
            // Never a chip, which would carry its line breaks to the send.
            let s = one_line(text.trim_end_matches(['\n', '\r']));
            return self.put(&s, how);
        }
        // Most terminals send a pasted newline as CR.
        let mut s = if text.contains('\n') {
            self.input.paste(text)
        } else {
            self.input.paste(&text.replace('\r', "\n"))
        };
        if self.vim.is_some() {
            s = s.replace("\r\n", "\n");
        }
        self.put(&s, how);
    }

    /// Puts back what a box of this panel copied to the clipboard, its files
    /// with it; false when `text` is not that.
    pub fn paste_copied(&mut self, text: &str, how: Paste) -> bool {
        let ours = |e: &Editor| e.regs.borrow().is_clip(text);
        if !self.vim.as_ref().is_some_and(ours) {
            return false;
        }
        self.with_vim(|vim, port| {
            if let Some(reg) = port.register(Which::Clip) {
                vim.paste(port, &reg.text, how);
            }
        });
        true
    }

    /// Inserts a chip for each file; a refusal inserts nothing.
    pub fn attach<Tz: TimeZone>(
        &mut self,
        paths: &[String],
        now: &DateTime<Tz>,
        how: Paste,
    ) -> Result<(), String>
    where
        Tz::Offset: std::fmt::Display,
    {
        let chips = self.input.attach(paths, &self.text, now)?;
        self.put(&chips, how);
        Ok(())
    }

    /// The message left or was saved: its files stay for the receiver.
    pub fn keep(&mut self) {
        self.input.keep(&self.text);
    }

    /// The box was left.
    pub fn leave(&mut self) {
        self.input.leave(&self.text);
    }

    fn backspace(&mut self) {
        let from = match self.input.take_file(&self.text[..self.at]) {
            Some(n) => self.at - n,
            None => self.before(),
        };
        self.delete(from..self.at);
    }

    fn before(&self) -> usize {
        if self.vim.is_some() {
            return if self.at > 0 {
                self.doc().prev(self.at)
            } else {
                0
            };
        }
        let text = &self.text[..self.at];
        let n = self
            .input
            .label_before(text)
            .or_else(|| text.graphemes(true).next_back().map(str::len));
        self.at - n.unwrap_or(0)
    }

    fn after(&self) -> usize {
        if self.vim.is_some() && self.at < self.text.len() {
            return self.doc().next(self.at);
        }
        let next = self.text[self.at..].graphemes(true).next();
        self.at + next.map_or(0, str::len)
    }

    fn word_before(&self) -> usize {
        let text = self.text[..self.at].trim_end();
        if let Some(n) = self.input.label_before(text) {
            return text.len() - n;
        }
        let at = text.rfind(char::is_whitespace).map_or(0, |i| {
            i + text[i..].chars().next().map_or(0, char::len_utf8)
        });
        // The blank may be inside a chip that touches the word.
        if self.vim.is_some() {
            self.doc().snap_end(at)
        } else {
            at
        }
    }

    fn word_after(&self) -> usize {
        let rest = &self.text[self.at..];
        let skip = rest.len() - rest.trim_start().len();
        let word = rest[skip..].find(char::is_whitespace);
        let at = self.at + word.map_or(rest.len(), |n| skip + n);
        if self.vim.is_none() {
            return at;
        }
        let doc = self.doc();
        match doc.snap(at) {
            start if start > self.at + skip => start,
            _ => doc.snap_end(at),
        }
    }

    fn line_start(&self) -> usize {
        self.text[..self.at].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.at..]
            .find('\n')
            .map_or(self.text.len(), |i| self.at + i)
    }

    fn delete(&mut self, r: Range<usize>) {
        self.at = r.start;
        self.text.replace_range(r, "");
    }

    /// Routes a key: ctrl+d submits, esc cancels, anything else edits; `w` is
    /// the pane's width, for moving by row. With vim, esc cancels only from
    /// normal mode, and insert mode edits as a plain box does.
    pub fn key(&mut self, k: KeyEvent, w: usize) -> Edit {
        let inserting = self.mode() == Some(Mode::Insert);
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if self.line
            && (k.code == KeyCode::Enter || ctrl && matches!(k.code, KeyCode::Char('m' | 'j')))
        {
            return Edit::Submit;
        }
        match self.with_vim(|vim, port| vim.key(port, vim_key(&k))) {
            None => self.plain_key(k, w),
            Some(Act::Done) => Edit::Typed,
            Some(Act::Leave) => Edit::Cancel,
            Some(Act::Clipboard(how)) => Edit::Put(how),
            Some(Act::Host) if inserting => {
                let edit = self.plain_key(k, w);
                self.at = self.doc().snap_end(self.at);
                edit
            }
            Some(Act::Host) => match vim_key(&k) {
                Key::Ctrl('d') => Edit::Submit,
                Key::Ctrl('v') => Edit::Clipboard,
                _ => Edit::Typed,
            },
        }
    }

    fn plain_key(&mut self, k: KeyEvent, w: usize) -> Edit {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        match (k.code, ctrl, alt) {
            (KeyCode::Char('d'), true, _) => return Edit::Submit,
            (KeyCode::Esc, ..) => return Edit::Cancel,
            (KeyCode::Char('v'), true, _) => return Edit::Clipboard,
            (KeyCode::Enter, ..) | (KeyCode::Char('m' | 'j'), true, _) => self.insert("\n"),
            (KeyCode::Tab, ..) => self.insert("    "),
            (KeyCode::Backspace, false, false) | (KeyCode::Char('h'), true, _) => self.backspace(),
            (KeyCode::Backspace, ..) | (KeyCode::Char('w'), true, _) => {
                self.delete(self.word_before()..self.at);
            }
            (KeyCode::Delete, false, false) => self.delete(self.at..self.after()),
            (KeyCode::Delete, ..) | (KeyCode::Char('d'), false, true) => {
                self.delete(self.at..self.word_after());
            }
            (KeyCode::Char('k'), true, _) => {
                let end = match self.line_end() {
                    e if e == self.at => self.after(),
                    e => e,
                };
                self.delete(self.at..end);
            }
            (KeyCode::Char('u'), true, _) => {
                let start = match self.line_start() {
                    s if s == self.at => self.before(),
                    s => s,
                };
                self.delete(start..self.at);
            }
            (KeyCode::Left, false, false) | (KeyCode::Char('b'), true, _) => {
                self.at = self.before();
            }
            (KeyCode::Right, false, false) | (KeyCode::Char('f'), true, _) => {
                self.at = self.after();
            }
            (KeyCode::Left, ..) | (KeyCode::Char('b'), false, true) => self.at = self.word_before(),
            (KeyCode::Right, ..) | (KeyCode::Char('f'), false, true) => {
                self.at = self.word_after();
            }
            (KeyCode::Up, ..) | (KeyCode::Char('p'), true, _) => self.move_row(w, false),
            (KeyCode::Down, ..) | (KeyCode::Char('n'), true, _) => self.move_row(w, true),
            (KeyCode::Home, true, _) | (KeyCode::Char('<'), false, true) => self.at = 0,
            (KeyCode::End, true, _) | (KeyCode::Char('>'), false, true) => {
                self.at = self.text.len();
            }
            (KeyCode::Home, ..) | (KeyCode::Char('a'), true, _) => self.at = self.line_start(),
            (KeyCode::End, ..) | (KeyCode::Char('e'), true, _) => self.at = self.line_end(),
            (KeyCode::Char(c), false, false) => self.insert(c.encode_utf8(&mut [0; 4])),
            _ => {}
        }
        if self.vim.is_none() && self.is_blank() {
            self.input.leave(&self.text);
        }
        Edit::Typed
    }

    fn move_row(&mut self, w: usize, down: bool) {
        let rows = self.rows(w);
        let y = self.cursor_row(&rows);
        let to = if down { y + 1 } else { y.wrapping_sub(1) };
        let Some(r) = rows.get(to) else {
            self.at = if down { self.text.len() } else { 0 };
            return;
        };
        let col = cells(&self.text[rows[y].start..self.at]);
        let kept = head(&self.text[r.clone()], col).len();
        // The end of a soft-wrapped row is the start of the next one.
        let soft = rows.get(to + 1).is_some_and(|n| n.start == r.end);
        self.at = r.start + kept;
        if soft && self.at == r.end {
            self.at = self.before().max(r.start);
        }
        if self.vim.is_some() {
            let doc = self.doc();
            let start = doc.snap(self.at);
            // Down onto the rest of a wrapped chip goes past it.
            self.at = if down && start < r.start {
                doc.snap_end(self.at)
            } else {
                start
            };
        }
    }

    /// The text's rows at pane width `w`, breaking after spaces where it can.
    fn rows(&self, w: usize) -> Vec<Range<usize>> {
        let width = w.min(COLS).saturating_sub(cells(PROMPT)).max(1);
        let mut out = Vec::new();
        let mut start = 0;
        for line in self.text.split('\n') {
            let end = start + line.len();
            let mut from = start;
            loop {
                let rest = &self.text[from..end];
                let mut n = head(rest, width).len();
                if n == rest.len() {
                    break;
                }
                if n == 0 {
                    n = rest.graphemes(true).next().map_or(rest.len(), str::len);
                }
                let fitted = &rest[..n];
                // Spaces at the break hang past the edge.
                let hang = rest[n..].len() - rest[n..].trim_start_matches(' ').len();
                let cut = if hang > 0 {
                    n + hang
                } else {
                    fitted.rfind(' ').map_or(n, |i| i + 1)
                };
                out.push(from..from + cut);
                from += cut;
                if from == end {
                    break;
                }
            }
            out.push(from..end);
            // The cursor needs a cell after a full last row.
            if cells(&self.text[from..end]) >= width {
                out.push(end..end);
            }
            start = end + 1;
        }
        out
    }

    fn cursor_row(&self, rows: &[Range<usize>]) -> usize {
        rows.iter().rposition(|r| r.start <= self.at).unwrap_or(0)
    }

    /// The box in `h` rows, scrolled so the cursor's row shows.
    /// With vim the last row, unless it is the only one, names the mode.
    pub fn view(&self, w: usize, h: usize) -> Vec<L> {
        let Some(e) = self.vim.as_ref().filter(|_| h > 1) else {
            return self.text_rows(w, h);
        };
        let mode = match e.vim.mode() {
            Mode::Insert => "-- INSERT --",
            Mode::Normal => "-- NORMAL --",
            Mode::Visual => "-- VISUAL --",
            Mode::VisualLine => "-- VISUAL LINE --",
        };
        let row = format!("{mode} {}", e.vim.pending());
        let mut out = self.text_rows(w, h - 1);
        out.push(Line::styled(clip(row.trim_end(), w), FAINT));
        out
    }

    fn text_rows(&self, w: usize, h: usize) -> Vec<L> {
        let h = h.max(1);
        let rows = self.rows(w);
        let y = self.cursor_row(&rows);
        let top = self.top.get().min(y).max((y + 1).saturating_sub(h));
        let top = top.min(rows.len().saturating_sub(h));
        self.top.set(top);
        let prompt = || Span::styled(PROMPT, PLAIN);
        let room = w.min(COLS).saturating_sub(cells(PROMPT)).max(1);
        let cursor = PLAIN.add_modifier(Modifier::REVERSED);
        if self.text.is_empty() {
            let hint = head(self.placeholder, room);
            let first = hint.graphemes(true).next().unwrap_or(" ");
            let rest = hint.get(first.len()..).unwrap_or_default();
            let mut out = vec![Line::from(vec![
                prompt(),
                Span::styled(first.to_owned(), cursor),
                Span::styled(rest.to_owned(), FAINT),
            ])];
            out.resize_with(h, || Line::from(prompt()));
            return out;
        }
        if self.mode().is_some_and(|m| m != Mode::Insert) {
            let marks = self.marks();
            let row = |i| {
                rows.get(i)
                    .map_or_else(Vec::new, |r| self.marked_row(r, &marks, room))
            };
            return (top..top + h)
                .map(|i| [vec![prompt()], row(i)].concat().into())
                .collect();
        }
        (top..top + h)
            .map(|i| {
                let Some(r) = rows.get(i) else {
                    return Line::from(prompt());
                };
                let row = &self.text[r.clone()];
                if i != y {
                    return Line::from(vec![prompt(), Span::raw(head(row, room).to_owned())]);
                }
                let (left, right) = row.split_at(self.at - r.start);
                let under = right.graphemes(true).next().unwrap_or(" ");
                let tail = right.get(under.len()..).unwrap_or_default();
                Line::from(vec![
                    prompt(),
                    Span::raw(head(left, room.saturating_sub(1)).to_owned()),
                    Span::styled(under.to_owned(), cursor),
                    Span::raw(
                        head(tail, room.saturating_sub(cells(left) + cells(under))).to_owned(),
                    ),
                ])
            })
            .collect()
    }

    /// The cell under a normal or visual mode cursor, and the selection.
    fn marks(&self) -> [Range<usize>; 2] {
        let doc = self.doc();
        let end = if doc.at_end(self.at) {
            self.at
        } else {
            doc.next(self.at)
        };
        let vim = self.vim.as_ref();
        let picked = vim.and_then(|e| e.vim.selection(&doc, self.at));
        [self.at..end, picked.unwrap_or(0..0)]
    }

    /// The row `r` of the text with the cursor and the selection painted.
    fn marked_row(
        &self,
        r: &Range<usize>,
        [cursor, picked]: &[Range<usize>; 2],
        room: usize,
    ) -> Vec<Span<'static>> {
        let reversed = PLAIN.add_modifier(Modifier::REVERSED);
        let mut cuts = [
            r.start,
            r.end,
            cursor.start,
            cursor.end,
            picked.start,
            picked.end,
        ]
        .map(|i| i.clamp(r.start, r.end));
        cuts.sort_unstable();
        let ends = r.end == self.text.len() || self.text[r.end..].starts_with('\n');
        let has_cursor = r.contains(&cursor.start) || (ends && cursor.start == r.end);
        let mut left = room;
        let mut out = Vec::new();
        for c in cuts.windows(2).filter(|c| c[0] < c[1]) {
            let on = cursor.contains(&c[0]);
            // Blanks past the edge must leave the cursor a cell.
            let spare = usize::from(has_cursor && c[1] <= cursor.start);
            let mut part = head(&self.text[c[0]..c[1]], left.saturating_sub(spare));
            if on && part.is_empty() {
                part = self.text[c[0]..c[1]].graphemes(true).next().unwrap_or(" ");
            }
            left = left.saturating_sub(cells(part));
            let style = match on {
                true => reversed,
                false if picked.contains(&c[0]) => SELECTED,
                false => PLAIN,
            };
            out.push(Span::styled(part.to_owned(), style));
        }
        // A line's end shows as a cell where the cursor or a selected break is.
        if ends && cursor.is_empty() && cursor.start == r.end {
            out.push(Span::styled(" ", reversed));
        } else if ends && left > 0 && !picked.is_empty() && picked.contains(&r.end) {
            out.push(Span::styled(" ", SELECTED));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::text_of;

    fn tb(text: &str) -> TextBox {
        let dir = std::env::temp_dir().join(format!("zen-tui-box-{}", std::process::id()));
        let mut t = TextBox::new("hint", dir);
        t.set(text);
        t
    }

    fn press(t: &mut TextBox, w: usize, code: KeyCode, m: KeyModifiers) -> Edit {
        t.key(KeyEvent::new(code, m), w)
    }

    fn shown(t: &mut TextBox, w: usize, h: usize) -> Vec<String> {
        t.view(w, h)
            .iter()
            .map(|l| text_of(l).trim_end().to_owned())
            .collect()
    }

    #[test]
    fn wraps_at_words_and_keeps_every_character() {
        let mut t = tb("alpha beta gamma\n\nabcdefghijklmnop");
        assert_eq!(
            shown(&mut t, 12, 8),
            [
                "┃ alpha beta",
                "┃ gamma",
                "┃",
                "┃ abcdefghij",
                "┃ klmnop",
                "┃",
                "┃",
                "┃"
            ]
        );
        for w in 1..40 {
            let rows = t.rows(w);
            let joined: String = rows.iter().map(|r| &t.text[r.clone()]).collect();
            assert_eq!(joined, t.text.replace('\n', ""), "width {w}");
        }
    }

    #[test]
    fn the_cursor_row_stays_in_view_at_every_size() {
        let mut t = tb(&"word ".repeat(200));
        for (w, h) in (1..100).flat_map(|w| (1..20).step_by(3).map(move |h| (w, h))) {
            for at in [0, t.text.len() / 2, t.text.len()] {
                t.at = at;
                let v = t.view(w, h);
                assert_eq!(v.len(), h);
                let marked = v
                    .iter()
                    .flat_map(|l| &l.spans)
                    .filter(|s| s.style.add_modifier.contains(Modifier::REVERSED))
                    .count();
                assert_eq!(marked, 1, "{w}x{h} at {at}");
                assert!(v.iter().all(|l| l.width() <= w.max(3)), "{w}x{h}");
            }
        }
    }

    #[test]
    fn edits_like_a_shell_line() {
        let (none, ctrl, alt) = (KeyModifiers::NONE, KeyModifiers::CONTROL, KeyModifiers::ALT);
        let mut t = tb("one two");
        press(&mut t, 80, KeyCode::Char('w'), ctrl);
        assert_eq!(t.shown(), "one ");
        press(&mut t, 80, KeyCode::Char('é'), none);
        press(&mut t, 80, KeyCode::Enter, none);
        press(&mut t, 80, KeyCode::Char('x'), none);
        assert_eq!(t.shown(), "one é\nx");
        press(&mut t, 80, KeyCode::Up, none);
        press(&mut t, 80, KeyCode::Char('k'), ctrl);
        assert_eq!(t.shown(), "o\nx");
        press(&mut t, 80, KeyCode::Char('u'), ctrl);
        assert_eq!(t.shown(), "\nx");
        press(&mut t, 80, KeyCode::Delete, none);
        assert_eq!(t.shown(), "x");
        press(&mut t, 80, KeyCode::Char('f'), alt);
        press(&mut t, 80, KeyCode::Backspace, none);
        assert_eq!(t.shown(), "");
        assert_eq!(press(&mut t, 80, KeyCode::Char('d'), ctrl), Edit::Submit);
        assert_eq!(press(&mut t, 80, KeyCode::Esc, none), Edit::Cancel);
    }

    #[test]
    fn rows_move_the_cursor_through_wrapped_text() {
        let none = KeyModifiers::NONE;
        let mut t = tb("alpha beta gamma delta");
        t.at = 0;
        let mut rows = Vec::new();
        for _ in 0..4 {
            rows.push(t.cursor_row(&t.rows(9)));
            press(&mut t, 9, KeyCode::Down, none);
        }
        assert_eq!(rows, [0, 1, 2, 3]);
        assert_eq!(t.at, t.text.len());
        for _ in 0..5 {
            press(&mut t, 9, KeyCode::Up, none);
        }
        assert_eq!(t.at, 0);
    }

    #[test]
    fn one_backspace_takes_a_chip_whole() {
        let mut t = tb("see ");
        let big = "x\ny\rz\n1\n2";
        t.paste(big, Paste::Terminal);
        assert_eq!(t.shown(), "see [Pasted text #1 +5 lines]");
        assert_eq!(t.value(), format!("see {big}"));
        press(&mut t, 80, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(t.shown(), "see ");
        t.paste("a\rb", Paste::Terminal);
        assert_eq!(t.value(), "see a\nb");
    }
}
