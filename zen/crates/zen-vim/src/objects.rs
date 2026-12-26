//! Text objects: words, quotes, brackets and paragraphs.

use std::ops::Range;

use crate::motions::{enclosing, outer, seek};
use crate::text::{BLANK, Doc};

pub const KEYS: &str = "wWp\"'`()b[]{}B<>";

/// What an object covers; whole lines when `lines`.
#[derive(Debug, PartialEq)]
pub struct Object {
    pub range: Range<usize>,
    pub lines: bool,
}

fn chars(range: Range<usize>) -> Object {
    Object {
        range,
        lines: false,
    }
}

/// The run of one class around `i`, on its line.
fn run(d: &Doc, i: usize, big: bool) -> Range<usize> {
    let class = d.class(i, big);
    let (mut start, mut end) = (i, i);
    while start > d.line_start(i) && d.class(d.prev(start), big) == class {
        start = d.prev(start);
    }
    while !d.at_end(end) && d.class(end, big) == class {
        end = d.next(end);
    }
    start..end
}

fn word(d: &Doc, i: usize, around: bool, big: bool, n: usize) -> Option<Object> {
    if d.at_end(i) {
        // `ciw` on an empty line starts typing there.
        return (!around && n == 1).then(|| chars(i..i));
    }
    let first = run(d, i, big);
    let (start, mut end) = (first.start, first.end);
    let blank = |at: usize| d.class(at, big) == BLANK;
    let more = |end: usize| (!d.at_end(end)).then(|| run(d, end, big).end);
    if !around {
        for _ in 1..n {
            end = more(end)?;
        }
        return Some(chars(start..end));
    }
    if blank(i) {
        end = more(end)?;
        for _ in 1..n {
            end = more(more(end)?)?;
        }
        return Some(chars(start..end));
    }
    for left in (0..n).rev() {
        let gap = more(end).filter(|_| blank(end));
        if left > 0 {
            end = more(gap.unwrap_or(end))?;
        } else if let Some(gap) = gap {
            return Some(chars(start..gap));
        }
    }
    // No blank after the last word: take the one before the first.
    let line = d.line_start(i);
    if start == line || !blank(d.prev(start)) {
        return Some(chars(start..end));
    }
    let before = run(d, d.prev(start), big).start;
    Some(chars(if before > line { before } else { start }..end))
}

/// The quotes around the cursor, else the next ones on the line.
fn quote(d: &Doc, i: usize, around: bool, q: char) -> Option<Object> {
    let mut marks = Vec::new();
    let mut at = d.line_start(i);
    while !d.at_end(at) {
        if d.atom(at).is_none() {
            if d.text[at..].starts_with('\\') {
                at = d.next(at);
                if d.at_end(at) {
                    break;
                }
            } else if d.text[at..d.next(at)].strip_prefix(q) == Some("") {
                marks.push(at);
            }
        }
        at = d.next(at);
    }
    let n = marks.partition_point(|m| *m < i);
    let first = if marks.get(n) == Some(&i) {
        n - n % 2
    } else {
        n.saturating_sub(1)
    };
    let (open, close) = (*marks.get(first)?, *marks.get(first + 1)?);
    if !around {
        return Some(chars(open + 1..close));
    }
    let end = close + 1;
    if !d.at_end(end) && d.class(end, false) == BLANK {
        return Some(chars(open..run(d, end, false).end));
    }
    let blank = open > d.line_start(i) && d.class(d.prev(open), false) == BLANK;
    let start = if blank {
        run(d, d.prev(open), false).start
    } else {
        open
    };
    Some(chars(start..end))
}

fn bracket(d: &Doc, i: usize, around: bool, pair: [&str; 2], n: usize) -> Option<Object> {
    let [open, close] = pair;
    let ahead = || enclosing(d, seek(d, i, open)?, open, close);
    let (mut from, mut to) = enclosing(d, i, open, close).or_else(ahead)?;
    for _ in 1..n {
        if from == 0 {
            return None;
        }
        (from, to) = outer(d, from, open, close)?;
    }
    if around {
        return Some(chars(from..to + 1));
    }
    let mut start = from + 1;
    if d.at_end(start) {
        start += 1;
    }
    if start >= to || !d.in_indent(to) || d.line_start(to) <= from {
        return Some(chars(start.min(to)..to));
    }
    // A closing bracket on a line of its own stays there.
    let end = d.line_start(to) - 1;
    Some(Object {
        lines: d.in_indent(start),
        range: start.min(end)..end,
    })
}

fn paragraph(d: &Doc, i: usize, around: bool, n: usize) -> Option<Object> {
    let blank = |at: usize| d.indent(at) == d.line_end(at);
    let grow = |mut at: usize| {
        let kind = blank(at);
        while let Some(b) = d.below(at).filter(|b| blank(*b) == kind) {
            at = b;
        }
        at
    };
    let up = |mut at: usize| {
        let kind = blank(at);
        while let Some(a) = d.above(at).filter(|a| blank(*a) == kind) {
            at = a;
        }
        at
    };
    let here = d.line_start(i);
    let (mut start, mut last) = (up(here), grow(here));
    let blocks = if around { 2 * n } else { n };
    for left in (1..blocks).rev() {
        match d.below(last) {
            Some(b) => last = grow(b),
            // The last paragraph takes the blank lines above it.
            None if around && left == 1 && !blank(last) => start = d.above(start).map_or(start, up),
            None => return None,
        }
    }
    Some(Object {
        range: start..d.line_end(last),
        lines: true,
    })
}

/// The object `key` names around the cursor, `n` of them.
pub fn object(d: &Doc, i: usize, around: bool, key: char, n: usize) -> Option<Object> {
    match key {
        'w' | 'W' => word(d, i, around, key == 'W', n),
        'p' => paragraph(d, i, around, n),
        '"' | '\'' | '`' => quote(d, i, around, key),
        '(' | ')' | 'b' => bracket(d, i, around, ["(", ")"], n),
        '[' | ']' => bracket(d, i, around, ["[", "]"], n),
        '<' | '>' => bracket(d, i, around, ["<", ">"], n),
        _ => bracket(d, i, around, ["{", "}"], n),
    }
}
