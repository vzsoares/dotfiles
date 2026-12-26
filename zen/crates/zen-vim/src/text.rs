//! Positions in a text: byte offsets that rest on a cell, which is a grapheme,
//! a line break, or a whole atom.

use std::ops::Range;

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};
use unicode_width::UnicodeWidthStr;

/// A text and its atoms: ranges, in order and apart, that act as one cell.
pub struct Doc<'a> {
    pub text: &'a str,
    pub atoms: Vec<Range<usize>>,
}

/// The class of a blank cell and of a line's end.
pub const BLANK: usize = 0;
const PUNCT: usize = 1;
const WORD: usize = 2;
/// Classes from here on are one atom each, so no two of them make a word.
const ATOM: usize = 1 << 32;

/// Vim's word classes: each CJK script and emoji is one of its own.
fn class_of(c: char) -> usize {
    match u32::from(c) {
        0x3000 => BLANK,
        _ if c.is_whitespace() => BLANK,
        0x2000..=0x206f | 0x20a0..=0x20cf | 0x2190..=0x25ff | 0x2900..=0x2bff | 0x3001..=0x3020 => {
            PUNCT
        }
        0x2600..=0x27bf | 0x1f000..=0x1faff => 3,
        n @ 0x3040..=0x30ff => 0x3040 + usize::from(n > 0x309f),
        0x3400..=0x9fff | 0x20000..=0x323af => 0x4e00,
        0xac00..=0xd7a3 => 0xac00,
        n if c == '_' || c.is_alphanumeric() || n >= 0x100 => WORD,
        _ => PUNCT,
    }
}

impl<'a> Doc<'a> {
    pub fn new(text: &'a str, atoms: Vec<Range<usize>>) -> Self {
        Doc { text, atoms }
    }

    /// The first atom that ends after `i`.
    fn atom_after(&self, i: usize) -> Option<&Range<usize>> {
        self.atoms.get(self.atoms.partition_point(|a| a.end <= i))
    }

    fn atom_before(&self, i: usize) -> Option<&Range<usize>> {
        let n = self.atoms.partition_point(|a| a.start < i);
        n.checked_sub(1).and_then(|n| self.atoms.get(n))
    }

    /// The atom that starts at `i`.
    pub fn atom(&self, i: usize) -> Option<&Range<usize>> {
        self.atom_after(i).filter(|a| a.start == i)
    }

    /// The end of the cell at `i`.
    pub fn next(&self, i: usize) -> usize {
        let to = match self.atom_after(i) {
            Some(a) if a.start <= i => return a.end,
            Some(a) => a.start,
            None => self.text.len(),
        };
        match self.text[i..to].graphemes(true).next() {
            Some("\r\n") => i + 1,
            g => i + g.map_or(0, str::len),
        }
    }

    /// The start of the cell that ends at `i`.
    pub fn prev(&self, i: usize) -> usize {
        let from = match self.atom_before(i) {
            Some(a) if a.end >= i => return a.start,
            Some(a) => a.end,
            None => 0,
        };
        match self.text[from..i].graphemes(true).next_back() {
            Some("\r\n") => i - 1,
            g => i - g.map_or(0, str::len),
        }
    }

    /// Whether `i` is between two cells.
    pub fn is_edge(&self, i: usize) -> bool {
        if !self.text.is_char_boundary(i) {
            return false;
        }
        if self.text[i..].starts_with('\n') {
            return !self.atoms.iter().any(|a| a.start < i && i < a.end);
        }
        let from = self.atom_before(i).map_or(0, |a| a.end);
        if from >= i {
            return from == i;
        }
        let to = self.atom_after(i).map_or(self.text.len(), |a| a.start);
        i == to
            || GraphemeCursor::new(i - from, to - from, true)
                .is_boundary(&self.text[from..to], 0)
                .unwrap_or(true)
    }

    /// `i`, or the start of the cell it is inside.
    pub fn snap(&self, i: usize) -> usize {
        let mut i = i.min(self.text.len());
        if let Some(a) = self.atom_after(i).filter(|a| a.start < i) {
            return a.start;
        }
        while !self.is_edge(i) {
            i -= 1;
        }
        i
    }

    /// `i`, or the end of the cell it is inside.
    pub fn snap_end(&self, i: usize) -> usize {
        let at = self.snap(i);
        if at < i { self.next(at) } else { at }
    }

    pub fn line_start(&self, i: usize) -> usize {
        self.text[..i].rfind('\n').map_or(0, |n| n + 1)
    }

    pub fn line_end(&self, i: usize) -> usize {
        self.text[i..].find('\n').map_or(self.text.len(), |n| i + n)
    }

    /// The start of the next line.
    pub fn below(&self, i: usize) -> Option<usize> {
        let end = self.line_end(i);
        (end < self.text.len()).then_some(end + 1)
    }

    /// The start of the line above.
    pub fn above(&self, i: usize) -> Option<usize> {
        let start = self.line_start(i);
        (start > 0).then(|| self.line_start(start - 1))
    }

    pub fn at_end(&self, i: usize) -> bool {
        i == self.text.len() || self.text.as_bytes()[i] == b'\n'
    }

    /// The last cell of the line, or its start when empty.
    pub fn last(&self, i: usize) -> usize {
        let (start, end) = (self.line_start(i), self.line_end(i));
        if start == end { start } else { self.prev(end) }
    }

    /// Where a normal mode cursor at `i` rests.
    pub fn rest(&self, i: usize) -> usize {
        let i = self.snap(i);
        if self.at_end(i) { self.last(i) } else { i }
    }

    /// The end of the line's leading blanks.
    pub fn indent(&self, i: usize) -> usize {
        let (start, end) = (self.line_start(i), self.line_end(i));
        let line = &self.text[start..end];
        start + line.len() - line.trim_start().len()
    }

    /// The first non-blank, else the last cell.
    pub fn first(&self, i: usize) -> usize {
        self.rest(self.indent(i))
    }

    /// Whether nothing but blanks is before `i` on its line.
    pub fn in_indent(&self, i: usize) -> bool {
        self.indent(i) >= i
    }

    pub fn class(&self, i: usize, big: bool) -> usize {
        if self.at_end(i) {
            return BLANK;
        }
        if self.atom(i).is_some() {
            return ATOM + i;
        }
        match self.text[i..].chars().next().map_or(BLANK, class_of) {
            BLANK => BLANK,
            _ if big => WORD,
            c => c,
        }
    }

    fn cells(&self, r: Range<usize>) -> usize {
        self.text[r].width()
    }

    /// The display column of `i`.
    pub fn col(&self, i: usize) -> usize {
        self.cells(self.line_start(i)..i)
    }

    /// The cell of the line at `start` that covers display column `col`.
    pub fn at_col(&self, start: usize, col: usize) -> usize {
        let (mut i, mut used) = (start, 0);
        while !self.at_end(i) {
            let n = self.next(i);
            used += self.cells(i..n);
            if used > col {
                return i;
            }
            i = n;
        }
        i
    }
}
