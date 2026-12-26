//! Where a motion key takes the cursor. The word motions follow vim's
//! `fwd_word`, `end_word` and `bck_word`, a line's end being a blank position.

use crate::text::{BLANK, Doc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Span {
    Exclusive,
    Inclusive,
    Lines,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub to: usize,
    pub span: Span,
}

/// A `f F t T` and its character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Find {
    pub kind: char,
    pub ch: char,
}

impl Find {
    fn reversed(self) -> Find {
        let kind = match self.kind {
            'f' => 'F',
            'F' => 'f',
            't' => 'T',
            _ => 't',
        };
        Find { kind, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Go {
    /// A one-key motion.
    Key(char),
    Top,
    Find(Find),
}

/// The keys [`Go::Key`] takes: enter goes a line down, `\u{8}` is backspace.
pub const KEYS: &str = "hjklwbeWBE0^$HLG;,%\n\u{8}";

enum Step {
    /// Now on this position; true when it is a line's end.
    To(usize, bool),
    NextLine(usize),
    End,
}

fn inc(d: &Doc, i: usize) -> Step {
    if i == d.text.len() {
        Step::End
    } else if d.at_end(i) {
        Step::NextLine(i + 1)
    } else {
        let n = d.next(i);
        Step::To(n, d.at_end(n))
    }
}

fn is_empty_line(d: &Doc, i: usize) -> bool {
    d.at_end(i) && (i == 0 || d.text.as_bytes()[i - 1] == b'\n')
}

/// `w`; `op` stops the last one at the end of its line.
fn forward(d: &Doc, from: usize, count: usize, big: bool, op: bool) -> usize {
    let mut i = from;
    for left in (0..count).rev() {
        let stop = op && left == 0;
        let class = d.class(i, big);
        let last = d.line_end(i) == d.text.len();
        i = match inc(d, i) {
            Step::End => return i,
            Step::NextLine(n) if stop => return n,
            Step::To(n, true) if last || stop => return n,
            Step::To(n, _) | Step::NextLine(n) => n,
        };
        while class != BLANK && d.class(i, big) == class {
            i = match inc(d, i) {
                Step::End => return i,
                Step::NextLine(n) | Step::To(n, true) if stop => return n,
                Step::To(n, _) | Step::NextLine(n) => n,
            };
        }
        while d.class(i, big) == BLANK && !is_empty_line(d, i) {
            i = match inc(d, i) {
                Step::End => return i,
                Step::NextLine(_) if stop => return i,
                Step::To(n, _) | Step::NextLine(n) => n,
            };
        }
    }
    i
}

/// `e`; `stop` lets the first one stay on a word's last cell, as `cw` does.
fn word_end(d: &Doc, from: usize, count: usize, big: bool, mut stop: bool) -> usize {
    let len = d.text.len();
    let mut i = from;
    for _ in 0..count {
        let class = d.class(i, big);
        if i == len {
            return i;
        }
        let was = i;
        i = after(d, i);
        if class != BLANK && d.class(i, big) == class {
            while i < len && d.class(i, big) == class {
                i = after(d, i);
            }
        } else if !stop || class == BLANK {
            while d.class(i, big) == BLANK {
                if i == len {
                    return i;
                }
                i = after(d, i);
            }
            let class = d.class(i, big);
            while i < len && d.class(i, big) == class {
                i = after(d, i);
            }
        } else {
            i = was;
            stop = false;
            continue;
        }
        i = d.prev(i);
        stop = false;
    }
    i
}

fn after(d: &Doc, i: usize) -> usize {
    if d.at_end(i) { i + 1 } else { d.next(i) }
}

fn back(d: &Doc, from: usize, count: usize, big: bool) -> usize {
    let mut i = from;
    for _ in 0..count {
        if i == 0 {
            return 0;
        }
        i = d.prev(i);
        while d.class(i, big) == BLANK && !is_empty_line(d, i) {
            if i == 0 {
                return 0;
            }
            i = d.prev(i);
        }
        if is_empty_line(d, i) {
            continue;
        }
        let class = d.class(i, big);
        while i > 0 && d.class(d.prev(i), big) == class {
            i = d.prev(i);
        }
    }
    i
}

fn find(d: &Doc, from: usize, f: Find, count: usize, again: bool) -> Option<usize> {
    let (ahead, till) = (matches!(f.kind, 'f' | 't'), matches!(f.kind, 't' | 'T'));
    let is = |i: usize| d.atom(i).is_none() && d.text[i..d.next(i)].strip_prefix(f.ch) == Some("");
    let step = |i: usize| -> Option<usize> {
        if ahead {
            let n = if d.at_end(i) { return None } else { d.next(i) };
            (!d.at_end(n)).then_some(n)
        } else {
            (i > d.line_start(i)).then(|| d.prev(i))
        }
    };
    let (mut i, mut seen, mut first) = (from, 0, true);
    loop {
        let n = step(i)?;
        // A repeated t or T must not stay put before its own match.
        let stuck = first && again && till;
        first = false;
        if is(n) && !stuck {
            seen += 1;
        }
        if seen == count {
            return Some(if till { i } else { n });
        }
        i = n;
    }
}

const PAIRS: [(&str, &str); 3] = [("(", ")"), ("[", "]"), ("{", "}")];

/// The text of the cell at `i`, "" for an atom: its brackets are not text.
fn cell<'a>(d: &Doc<'a>, i: usize) -> &'a str {
    if i == d.text.len() || d.atom(i).is_some() {
        return "";
    }
    &d.text[i..d.next(i)]
}

/// The partner of the bracket at `i`.
fn partner(d: &Doc, i: usize, open: &str, close: &str) -> Option<usize> {
    let ahead = cell(d, i) == open;
    let (this, other) = if ahead { (open, close) } else { (close, open) };
    let (mut i, mut depth) = (i, 0usize);
    loop {
        let c = cell(d, i);
        if c == this {
            depth += 1;
        } else if c == other {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        if ahead {
            if i == d.text.len() {
                return None;
            }
            i = d.next(i);
        } else {
            if i == 0 {
                return None;
            }
            i = d.prev(i);
        }
    }
}

fn matching(d: &Doc, from: usize) -> Option<usize> {
    let mut i = from;
    while !d.at_end(i) {
        let c = cell(d, i);
        if let Some((open, close)) = PAIRS.iter().find(|(o, s)| c == *o || c == *s) {
            return partner(d, i, open, close);
        }
        i = d.next(i);
    }
    None
}

/// The pair of brackets around `i`, or the one it is on.
pub fn enclosing(d: &Doc, i: usize, open: &str, close: &str) -> Option<(usize, usize)> {
    if cell(d, i) == open {
        return Some((i, partner(d, i, open, close)?));
    }
    if cell(d, i) == close {
        return Some((partner(d, i, open, close)?, i));
    }
    outer(d, i, open, close)
}

/// The next `open` after `i`.
pub fn seek(d: &Doc, mut i: usize, open: &str) -> Option<usize> {
    while i < d.text.len() {
        if cell(d, i) == open {
            return Some(i);
        }
        i = d.next(i);
    }
    None
}

/// The pair that opens before `i` and closes after it.
pub fn outer(d: &Doc, i: usize, open: &str, close: &str) -> Option<(usize, usize)> {
    let (mut at, mut depth) = (i, 0usize);
    while at > 0 {
        at = d.prev(at);
        let c = cell(d, at);
        if c == close {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                return Some((at, partner(d, at, open, close)?));
            }
            depth -= 1;
        }
    }
    None
}

/// What the motion is for: moving, an operator, or `c`.
#[derive(Clone, Copy, PartialEq)]
pub enum For {
    Move,
    Op,
    Change,
}

fn nth_line(d: &Doc, n: usize) -> usize {
    let mut at = 0;
    for _ in 1..n {
        match d.below(at) {
            Some(b) => at = b,
            None => break,
        }
    }
    at
}

/// Where `go` leads from `from`, None when it cannot move. `want` is the
/// column up and down keep to.
pub fn motion(
    d: &Doc,
    from: usize,
    go: Go,
    count: Option<usize>,
    last: Option<Find>,
    want: usize,
    how: For,
) -> Option<Motion> {
    let n = count.unwrap_or(1);
    let to = |to: usize, span: Span| Some(Motion { to, span });
    let find_to = |f: Find, again: bool| {
        let span = if matches!(f.kind, 'f' | 't') {
            Span::Inclusive
        } else {
            Span::Exclusive
        };
        to(find(d, from, f, n, again)?, span)
    };
    let key = match go {
        Go::Top => return to(d.at_col(nth_line(d, n), want), Span::Lines),
        Go::Find(f) => return find_to(f, false),
        Go::Key(k) => k,
    };
    match key {
        'h' => {
            let start = d.line_start(from);
            let mut i = from;
            for _ in 0..n {
                if i > start {
                    i = d.prev(i);
                }
            }
            (i < from || how != For::Move).then_some(())?;
            to(i, Span::Exclusive)
        }
        'l' => {
            let mut i = from;
            for _ in 0..n {
                if !d.at_end(i) {
                    i = d.next(i);
                }
            }
            (i > from || how != For::Move).then_some(())?;
            to(i, Span::Exclusive)
        }
        '\u{8}' => {
            let mut i = from;
            for _ in 0..n {
                if i > 0 {
                    i = d.prev(i);
                    if how == For::Move {
                        i = d.rest(i);
                    }
                }
            }
            (i < from).then_some(())?;
            to(i, Span::Exclusive)
        }
        'j' | 'k' | '\n' => {
            let mut at = d.line_start(from);
            let start = at;
            for _ in 0..n {
                match if key == 'k' { d.above(at) } else { d.below(at) } {
                    Some(b) => at = b,
                    None => break,
                }
            }
            (at != start).then_some(())?;
            let at = if key == '\n' {
                d.first(at)
            } else {
                d.at_col(at, want)
            };
            to(at, Span::Lines)
        }
        'w' | 'W' => {
            let big = key == 'W';
            if how == For::Change && d.class(from, big) != BLANK {
                return to(word_end(d, from, n, big, true), Span::Inclusive);
            }
            to(forward(d, from, n, big, how != For::Move), Span::Exclusive)
        }
        'e' | 'E' => to(word_end(d, from, n, key == 'E', false), Span::Inclusive),
        'b' | 'B' => {
            (from > 0).then_some(())?;
            to(back(d, from, n, key == 'B'), Span::Exclusive)
        }
        '0' => to(d.line_start(from), Span::Exclusive),
        '^' | 'H' => to(d.first(from), Span::Exclusive),
        '$' | 'L' => {
            let mut at = from;
            if n > 1 {
                at = d.below(at)?;
            }
            for _ in 2..n {
                at = d.below(at).unwrap_or(at);
            }
            to(d.last(at), Span::Inclusive)
        }
        'G' => {
            let at = match count {
                Some(n) => nth_line(d, n),
                None => d.line_start(d.text.len()),
            };
            to(d.at_col(at, want), Span::Lines)
        }
        '%' if count.is_none() => to(matching(d, from)?, Span::Inclusive),
        ';' => find_to(last?, true),
        ',' => find_to(last?.reversed(), true),
        _ => None,
    }
}
