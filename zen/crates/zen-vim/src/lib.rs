//! Vim editing for one text box, like the user's nvim: a key goes in, edits
//! come out through [`Buffer`]. Knows nothing of terminals or panels.
//!
//! In insert mode the box does its own keys ([`Act::Host`]); only esc and
//! ctrl+c are vim's.

mod history;
mod motions;
mod objects;
mod parser;
mod text;
mod vim;

use std::ops::Range;

pub use text::Doc;
pub use vim::Vim;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Alt(char),
    Esc,
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    Home,
    End,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Insert,
    Normal,
    Visual,
    VisualLine,
}

/// What the box does after a key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Done,
    /// Not vim's: the box handles the key itself.
    Host,
    /// Esc in normal mode with nothing pending.
    Leave,
    /// `"+p`: read the system clipboard, then call [`Vim::paste`].
    Clipboard(Paste),
}

/// Where a paste goes in normal mode; a selection is always replaced.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Paste {
    /// The terminal's or ctrl+v's: after the cursor, which ends on its last cell.
    #[default]
    Terminal,
    /// `"+p` and `"+P`: a trailing line break makes it whole lines.
    After,
    Before,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Register {
    pub text: String,
    /// Whole lines; the last break is not in `text`.
    pub lines: bool,
}

/// The box: its text, cursor and atoms, and the registers it shares.
pub trait Buffer {
    fn text(&self) -> &str;
    fn cursor(&self) -> usize;
    fn set_cursor(&mut self, at: usize);
    fn replace(&mut self, range: Range<usize>, with: &str);
    /// The ranges no edit may split, in order and apart.
    fn atoms(&self) -> Vec<Range<usize>>;
    fn store(&mut self, reg: Register);
    /// The register as this box can hold it; None when empty or refused.
    fn load(&mut self) -> Option<Register>;
    /// Puts `text` on the system clipboard.
    fn copy(&mut self, text: &str);
}
