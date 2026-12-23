//! The one free-text box: multi-line, soft wrapped, enter adds a line. A big
//! paste and pasted files go in as chips (see [`Input`]).

use std::cell::Cell;
use std::ops::Range;
use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use crate::input::Input;
use crate::line::{FAINT, L, PLAIN, cells, head};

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
}

/// What a key asked of the box's screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit {
    Submit,
    Cancel,
    /// ctrl+v: the terminal sends no paste for an image.
    Clipboard,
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
        }
    }

    /// The text as typed, chips included.
    #[cfg(test)]
    pub fn shown(&self) -> &str {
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
    }

    pub fn reset(&mut self) {
        self.set("");
    }

    pub fn insert(&mut self, s: &str) {
        self.text.insert_str(self.at, s);
        self.at += s.len();
    }

    /// Inserts a pasted text.
    pub fn paste(&mut self, text: &str) {
        // Most terminals send a pasted newline as CR.
        let s = if text.contains('\n') {
            self.input.paste(text)
        } else {
            self.input.paste(&text.replace('\r', "\n"))
        };
        self.insert(&s);
    }

    /// Inserts a chip for each file; a refusal inserts nothing.
    pub fn attach<Tz: TimeZone>(
        &mut self,
        paths: &[String],
        now: &DateTime<Tz>,
    ) -> Result<(), String>
    where
        Tz::Offset: std::fmt::Display,
    {
        let chips = self.input.attach(paths, &self.text, now)?;
        self.insert(&chips);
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
        let text = &self.text[..self.at];
        let n = self
            .input
            .label_before(text)
            .or_else(|| text.graphemes(true).next_back().map(str::len));
        self.at - n.unwrap_or(0)
    }

    fn after(&self) -> usize {
        let next = self.text[self.at..].graphemes(true).next();
        self.at + next.map_or(0, str::len)
    }

    fn word_before(&self) -> usize {
        let text = self.text[..self.at].trim_end();
        if let Some(n) = self.input.label_before(text) {
            return text.len() - n;
        }
        text.rfind(char::is_whitespace).map_or(0, |i| {
            i + text[i..].chars().next().map_or(0, char::len_utf8)
        })
    }

    fn word_after(&self) -> usize {
        let rest = &self.text[self.at..];
        let skip = rest.len() - rest.trim_start().len();
        let word = rest[skip..].find(char::is_whitespace);
        self.at + word.map_or(rest.len(), |n| skip + n)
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
    /// the pane's width, for moving by row.
    pub fn key(&mut self, k: KeyEvent, w: usize) -> Edit {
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
        if self.is_blank() {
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
    pub fn view(&self, w: usize, h: usize) -> Vec<L> {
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
        t.paste(big);
        assert_eq!(t.shown(), "see [Pasted text #1 +5 lines]");
        assert_eq!(t.value(), format!("see {big}"));
        press(&mut t, 80, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(t.shown(), "see ");
        t.paste("a\rb");
        assert_eq!(t.value(), "see a\nb");
    }
}
