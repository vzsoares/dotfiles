//! Undo: each unit is the span one change replaced.

use std::collections::VecDeque;

const MAX_UNITS: usize = 1000;
const MAX_BYTES: usize = 16 << 20;

struct Unit {
    at: usize,
    old: String,
    new: String,
    /// The cursor before the change.
    cursor: usize,
}

#[derive(Default)]
pub struct History {
    undo: VecDeque<Unit>,
    redo: Vec<Unit>,
    bytes: usize,
}

/// A replacement and where the cursor goes after it.
pub struct Swap<'a> {
    pub at: usize,
    pub len: usize,
    pub with: &'a str,
    pub cursor: usize,
}

/// The bytes `a` and `b` share at their start, whole characters only.
pub fn shared_start(a: &str, b: &str) -> usize {
    let mut n = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    while !(a.is_char_boundary(n) && b.is_char_boundary(n)) {
        n -= 1;
    }
    n
}

fn shared_end(a: &str, b: &str) -> usize {
    let pairs = a.bytes().rev().zip(b.bytes().rev());
    let mut n = pairs.take_while(|(x, y)| x == y).count();
    while !(a.is_char_boundary(a.len() - n) && b.is_char_boundary(b.len() - n)) {
        n -= 1;
    }
    n
}

impl History {
    /// Records the change from `before` to `after`, if there was one.
    pub fn push(&mut self, before: &str, after: &str, cursor: usize) {
        if before == after {
            return;
        }
        let at = shared_start(before, after);
        let end = shared_end(&before[at..], &after[at..]);
        let unit = Unit {
            at,
            old: before[at..before.len() - end].to_owned(),
            new: after[at..after.len() - end].to_owned(),
            cursor,
        };
        self.redo.clear();
        self.bytes += unit.old.len() + unit.new.len();
        self.undo.push_back(unit);
        while self.undo.len() > MAX_UNITS || (self.bytes > MAX_BYTES && self.undo.len() > 1) {
            if let Some(u) = self.undo.pop_front() {
                self.bytes -= u.old.len() + u.new.len();
            }
        }
    }

    pub fn undo(&mut self) -> Option<Swap<'_>> {
        let u = self.undo.pop_back()?;
        self.bytes -= u.old.len() + u.new.len();
        self.redo.push(u);
        self.redo.last().map(|u| Swap {
            at: u.at,
            len: u.new.len(),
            with: &u.old,
            cursor: u.cursor,
        })
    }

    pub fn redo(&mut self) -> Option<Swap<'_>> {
        let u = self.redo.pop()?;
        self.bytes += u.old.len() + u.new.len();
        self.undo.push_back(u);
        self.undo.back().map(|u| Swap {
            at: u.at,
            len: u.old.len(),
            with: &u.new,
            cursor: u.at.min(u.cursor),
        })
    }
}
