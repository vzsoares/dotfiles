//! The key state machine: mode, pending keys, `.`, and the edits commands make.

use std::ops::Range;

use crate::history::{History, shared_start};
use crate::motions::{Find, For, Go, Motion, Span, motion};
use crate::objects::object;
use crate::parser::{self, Cmd, Op, Parsed, Reg, What};
use crate::text::Doc;
use crate::{Act, Buffer, Key, Mode, Paste, Register};

/// Their nvim's shiftwidth.
const INDENT: usize = 4;
/// The most one repeated insertion adds.
const MAX_GROW: usize = 1 << 20;

/// A visual command's size, to repeat it from the cursor.
#[derive(Clone, Copy, Debug)]
struct Shape {
    lines: bool,
    /// Line breaks inside it, and cells in its last line.
    down: usize,
    cells: usize,
}

/// The last change, for `.`.
#[derive(Clone, Debug)]
struct Dot {
    cmd: Cmd,
    shape: Option<Shape>,
    /// Cells the insertion erased before its start, then what it typed.
    back: usize,
    typed: String,
}

/// An insertion under way: the text and cursor it started from.
struct Typing {
    base: String,
    atoms: Vec<Range<usize>>,
    at: usize,
    /// The cursor was moved in insert mode, so `.` repeats only what follows.
    split: bool,
}

/// The range of an operator whose motion failed.
const NOWHERE: Range<usize> = usize::MAX..usize::MAX;

enum Cur {
    At(usize),
    /// The first non-blank of the line there.
    First(usize),
    /// A display column of the line there.
    Col(usize, usize),
}

struct Plan {
    /// In order and apart, in the text's own offsets.
    edits: Vec<(Range<usize>, String)>,
    /// In the edited text's offsets.
    cursor: Cur,
    insert: bool,
}

impl Plan {
    fn new(range: Range<usize>, with: impl Into<String>, cursor: Cur) -> Self {
        Plan {
            edits: vec![(range, with.into())],
            cursor,
            insert: false,
        }
    }

    fn insert_at(at: usize) -> Self {
        Plan {
            edits: Vec::new(),
            cursor: Cur::At(at),
            insert: true,
        }
    }
}

/// How often `len` bytes may repeat.
fn times(n: usize, len: usize) -> usize {
    n.min(MAX_GROW / len.max(1)).max(1)
}

fn doc(buf: &dyn Buffer) -> Doc<'_> {
    Doc::new(buf.text(), buf.atoms())
}

#[derive(Default)]
pub struct Vim {
    mode: Mode,
    anchor: usize,
    keys: Vec<char>,
    last: Option<Find>,
    /// The column up and down keep to.
    want: Option<usize>,
    dot: Option<Dot>,
    replaying: bool,
    history: History,
    /// The text and cursor before the change under way.
    open: Option<(String, usize)>,
    typing: Option<Typing>,
    /// Whether insert mode was entered by a command `.` can repeat.
    recording: bool,
    /// How often the insertion goes in, and whether each is a line of its own.
    repeat: (usize, bool),
}

fn go_key(key: Key) -> Option<char> {
    Some(match key {
        Key::Left => 'h',
        Key::Right => 'l',
        Key::Up => 'k',
        Key::Down => 'j',
        Key::Home => '0',
        Key::End => '$',
        Key::WordLeft => 'B',
        Key::WordRight => 'W',
        Key::Enter => '\n',
        Key::Backspace => '\u{8}',
        Key::Delete => 'x',
        _ => return None,
    })
}

fn toggled(c: char) -> String {
    let one = |mut it: std::vec::IntoIter<char>| match (it.next(), it.next()) {
        (Some(t), None) => t,
        _ => c,
    };
    let to = if c.is_uppercase() {
        one(c.to_lowercase().collect::<Vec<_>>().into_iter())
    } else {
        one(c.to_uppercase().collect::<Vec<_>>().into_iter())
    };
    to.to_string()
}

/// `r` with `f` over every character outside the atoms.
fn mapped(d: &Doc, r: Range<usize>, f: impl Fn(char) -> String) -> String {
    let mut out = String::new();
    let mut i = r.start;
    while i < r.end {
        let n = if d.at_end(i) { i + 1 } else { d.next(i) };
        let cell = &d.text[i..n];
        if d.atom(i).is_some() {
            out.push_str(cell);
        } else {
            out.extend(cell.chars().map(&f));
        }
        i = n;
    }
    out
}

impl Vim {
    /// A box just opened: insert mode, nothing to undo.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The keys of an unfinished command.
    pub fn pending(&self) -> String {
        let shown = |k: &char| if *k == ' ' { '␣' } else { *k };
        self.keys.iter().map(shown).collect()
    }

    /// What visual mode has selected.
    pub fn selection(&self, d: &Doc, cursor: usize) -> Option<Range<usize>> {
        let (a, b) = (d.snap(self.anchor), d.snap(cursor));
        let (a, b) = (a.min(b), a.max(b));
        match self.mode {
            Mode::Visual if b == d.text.len() => Some(a..b),
            Mode::Visual if d.at_end(b) => Some(a..b + 1),
            Mode::Visual => Some(a..d.next(b)),
            Mode::VisualLine => Some(d.line_start(a)..d.line_end(b)),
            Mode::Insert | Mode::Normal => None,
        }
    }

    pub fn key(&mut self, buf: &mut dyn Buffer, key: Key) -> Act {
        match self.mode {
            Mode::Insert => self.insert_key(buf, key),
            Mode::Normal => self.normal_key(buf, key),
            Mode::Visual | Mode::VisualLine => self.visual_key(buf, key),
        }
    }

    // ---------------------------------------------------------- insert --

    fn insert_key(&mut self, buf: &mut dyn Buffer, key: Key) -> Act {
        match key {
            Key::Esc | Key::Ctrl('c') => {
                self.leave_insert(buf);
                return Act::Done;
            }
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End => {
                self.moved(buf);
            }
            Key::WordLeft | Key::WordRight | Key::Alt('b' | 'f' | '<' | '>') => self.moved(buf),
            Key::Ctrl('a' | 'b' | 'e' | 'f' | 'n' | 'p') => self.moved(buf),
            _ => self.start_typing(buf),
        }
        self.begin(buf, buf.cursor());
        Act::Host
    }

    /// Opens an undo unit unless one is open.
    fn begin(&mut self, buf: &dyn Buffer, cursor: usize) {
        if self.open.is_none() {
            self.open = Some((buf.text().to_owned(), cursor));
        }
    }

    fn commit(&mut self, buf: &dyn Buffer) {
        if let Some((before, cursor)) = self.open.take() {
            self.history.push(&before, buf.text(), cursor);
        }
    }

    fn start_typing(&mut self, buf: &dyn Buffer) {
        if self.typing.is_none() && self.recording {
            self.typing = Some(Typing {
                base: buf.text().to_owned(),
                atoms: buf.atoms(),
                at: buf.cursor(),
                split: true,
            });
        }
    }

    fn moved(&mut self, buf: &dyn Buffer) {
        self.end_typing(buf);
        self.repeat = (1, false);
    }

    /// Gives `.` what the insertion typed.
    fn end_typing(&mut self, buf: &dyn Buffer) {
        let Some(t) = self.typing.take() else {
            return;
        };
        let now = buf.text();
        let rest = &t.base[t.at..];
        let Some(head) = now.strip_suffix(rest).filter(|_| !self.replaying) else {
            return;
        };
        let base = Doc::new(&t.base, t.atoms);
        let start = base.snap(shared_start(&t.base[..t.at], head));
        let typed = &head[start..];
        if t.split {
            if typed.is_empty() {
                return;
            }
            self.dot = Some(Dot {
                cmd: Cmd {
                    count: None,
                    reg: Reg::Own,
                    op: None,
                    what: What::Do('i'),
                },
                shape: None,
                back: 0,
                typed: String::new(),
            });
        }
        if let Some(dot) = &mut self.dot {
            let (mut i, mut back) = (start, 0);
            while i < t.at {
                i = base.next(i);
                back += 1;
            }
            dot.back = back;
            typed.clone_into(&mut dot.typed);
        }
    }

    fn leave_insert(&mut self, buf: &mut dyn Buffer) {
        self.end_typing(buf);
        let (n, lines) = std::mem::replace(&mut self.repeat, (1, false));
        if n > 1
            && let Some(dot) = self.dot.as_ref().filter(|d| d.back == 0)
        {
            let one = if lines {
                format!("\n{}", dot.typed)
            } else {
                dot.typed.clone()
            };
            let more = one.repeat(times(n, one.len()).saturating_sub(1));
            let at = buf.cursor();
            buf.replace(at..at, &more);
            buf.set_cursor(at + more.len());
        }
        self.commit(buf);
        self.recording = false;
        self.mode = Mode::Normal;
        self.want = None;
        let d = doc(buf);
        let at = d.snap(buf.cursor());
        let at = if at > d.line_start(at) {
            d.prev(at)
        } else {
            at
        };
        buf.set_cursor(at);
    }

    // ---------------------------------------------------------- normal --

    /// The command character a key stands for; None is not one.
    fn feeds(&mut self, key: Key) -> Option<char> {
        match key {
            Key::Char(c) => Some(c),
            Key::Enter if parser::wants_char(&self.keys) => Some('\n'),
            _ if parser::wants_char(&self.keys) => {
                self.keys.clear();
                go_key(key)
            }
            _ => go_key(key),
        }
    }

    fn normal_key(&mut self, buf: &mut dyn Buffer, key: Key) -> Act {
        let pending = !self.keys.is_empty();
        match key {
            Key::Esc | Key::Ctrl('c') if pending => {
                self.keys.clear();
                return Act::Done;
            }
            Key::Esc => return Act::Leave,
            Key::Ctrl('r') => {
                let n: String = std::mem::take(&mut self.keys).into_iter().collect();
                self.travel(buf, n.parse().unwrap_or(1), true);
                return Act::Done;
            }
            _ => {}
        }
        let Some(c) = self.feeds(key) else {
            self.keys.clear();
            return Act::Host;
        };
        self.keys.push(c);
        match parser::parse(&self.keys, false) {
            Parsed::More => Act::Done,
            Parsed::Bad => {
                self.keys.clear();
                Act::Done
            }
            Parsed::Done(cmd) => {
                self.keys.clear();
                self.run(buf, cmd)
            }
        }
    }

    /// `u`, or ctrl+r.
    fn travel(&mut self, buf: &mut dyn Buffer, n: usize, redo: bool) {
        for _ in 0..n {
            let h = &mut self.history;
            let Some(s) = (if redo { h.redo() } else { h.undo() }) else {
                break;
            };
            buf.replace(s.at..s.at + s.len, s.with);
            let at = doc(buf).rest(s.cursor);
            buf.set_cursor(at);
        }
        self.want = None;
    }

    fn record(&mut self, cmd: Cmd, shape: Option<Shape>) {
        if !self.replaying {
            self.dot = Some(Dot {
                cmd,
                shape,
                back: 0,
                typed: String::new(),
            });
        }
    }

    /// Makes the plan's edits; undo puts the cursor back at `from`.
    fn apply(&mut self, buf: &mut dyn Buffer, plan: Plan, from: usize) {
        let from = match plan.cursor {
            Cur::At(i) if plan.edits.is_empty() => i,
            _ => from,
        };
        self.begin(buf, from);
        for (range, with) in plan.edits.into_iter().rev() {
            if !range.is_empty() || !with.is_empty() {
                buf.replace(range, &with);
            }
        }
        self.want = None;
        let d = doc(buf);
        let at = match plan.cursor {
            Cur::At(i) if plan.insert => d.snap_end(i),
            Cur::At(i) => d.rest(i),
            Cur::First(i) => d.first(d.snap(i)),
            Cur::Col(i, col) => d.rest(d.at_col(d.line_start(d.snap(i)), col)),
        };
        buf.set_cursor(at);
        if plan.insert {
            self.mode = Mode::Insert;
            self.recording = true;
            self.typing = Some(Typing {
                base: buf.text().to_owned(),
                atoms: buf.atoms(),
                at,
                split: false,
            });
        } else {
            self.commit(buf);
        }
    }

    fn run(&mut self, buf: &mut dyn Buffer, cmd: Cmd) -> Act {
        let d = doc(buf);
        let at = d.rest(buf.cursor());
        let n = cmd.count.unwrap_or(1);
        match cmd.what {
            What::Move(go) if cmd.op.is_none() => {
                self.go(buf, go, cmd.count, at);
                return Act::Done;
            }
            What::Do('.') => return self.again(buf, cmd.count),
            What::Do('u') => {
                self.travel(buf, n, false);
                return Act::Done;
            }
            What::Do(k @ ('v' | 'V')) => {
                self.anchor = at;
                buf.set_cursor(at);
                self.mode = if k == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
                return Act::Done;
            }
            What::Do(k @ ('p' | 'P')) if cmd.reg == Reg::Clipboard => {
                self.record(cmd, None);
                return Act::Clipboard(if k == 'p' {
                    Paste::After
                } else {
                    Paste::Before
                });
            }
            _ => {}
        }
        let mut undo_at = at;
        let col = match cmd.what {
            What::Move(Go::Key('$' | 'L')) => usize::MAX,
            _ => self.want.unwrap_or_else(|| d.col(at)),
        };
        let plan = if let Some((op, range, lines, from)) = self.target(&d, cmd, at) {
            undo_at = if lines && op != Op::Change {
                from
            } else if lines {
                d.first(range.start)
            } else {
                range.start
            };
            let Some(plan) = operate(buf, op, cmd.reg, (range, lines), from, (1, col)) else {
                return Act::Done;
            };
            if op == Op::Yank {
                self.want = None;
                let d = doc(buf);
                if let Cur::At(i) = plan.cursor {
                    let i = d.rest(i);
                    buf.set_cursor(i);
                }
                return Act::Done;
            }
            plan
        } else {
            let plan = match cmd.what {
                What::Do('p' | 'P') => {
                    let reg = buf.load();
                    let d = doc(buf);
                    reg.and_then(|r| put(&d, at, &r, n, cmd.what == What::Do('P'), false))
                }
                What::Do(k) => simple(&d, at, k, n),
                What::Replace(c) => replace(&d, at, c, n),
                _ => None,
            };
            let Some(plan) = plan else {
                return Act::Done;
            };
            plan
        };
        self.record(cmd, None);
        self.repeat = match cmd.what {
            What::Do('i' | 'a' | 'I' | 'A') => (n, false),
            What::Do('o' | 'O') => (n, true),
            _ => (1, false),
        };
        self.apply(buf, plan, undo_at);
        Act::Done
    }

    fn go(&mut self, buf: &mut dyn Buffer, go: Go, count: Option<usize>, at: usize) {
        let d = doc(buf);
        let col = self.want.unwrap_or_else(|| d.col(at));
        if let Go::Find(f) = go {
            self.last = Some(f);
        }
        let Some(m) = motion(&d, at, go, count, self.last, col, For::Move) else {
            // A failed j or k keeps the column, as a move would.
            return;
        };
        let end = matches!(go, Go::Key('$' | 'L'));
        let selects = self.mode != Mode::Normal;
        // A selection may take in the line's break.
        let to = if selects && end {
            d.line_end(m.to)
        } else if selects {
            m.to
        } else {
            d.rest(m.to)
        };
        self.want = match m.span {
            _ if end => Some(usize::MAX),
            Span::Lines if go != Go::Key('\n') => Some(col),
            _ => None,
        };
        buf.set_cursor(to);
    }

    /// What an operator, or a key that is short for one, acts on: the range,
    /// whether it is whole lines, and where a yank leaves the cursor.
    fn target(&mut self, d: &Doc, cmd: Cmd, at: usize) -> Option<(Op, Range<usize>, bool, usize)> {
        let key = |op, k| Some((op, What::Move(Go::Key(k))));
        let (op, what) = match (cmd.op, cmd.what) {
            (Some(op), what) => (op, what),
            (None, What::Do('x')) => key(Op::Delete, 'l')?,
            (None, What::Do('X')) => key(Op::Delete, 'h')?,
            (None, What::Do('D')) => key(Op::Delete, '$')?,
            (None, What::Do('C')) => key(Op::Change, '$')?,
            (None, What::Do('s')) => key(Op::Change, 'l')?,
            (None, What::Do('Y')) => key(Op::Yank, '$')?,
            (None, What::Do('S')) => (Op::Change, What::Lines),
            _ => return None,
        };
        let line = |a: usize, b: usize| d.line_start(a)..d.line_end(b);
        match what {
            What::Lines => {
                let n = cmd.count.unwrap_or(1);
                if n > 1 && d.below(at).is_none() {
                    return Some((op, NOWHERE, false, at));
                }
                let mut last = at;
                for _ in 1..n {
                    last = d.below(last).unwrap_or(last);
                }
                Some((op, line(at, last), true, at))
            }
            What::Object { around, key } => {
                let o = object(d, at, around, key, cmd.count.unwrap_or(1));
                let Some(o) = o else {
                    return Some((op, NOWHERE, false, at));
                };
                let from = o.range.start;
                Some((op, o.range, o.lines, from))
            }
            What::Move(go) => {
                if let Go::Find(f) = go {
                    self.last = Some(f);
                }
                let how = if op == Op::Change {
                    For::Change
                } else {
                    For::Op
                };
                let want = self.want.unwrap_or_else(|| d.col(at));
                let m = motion(d, at, go, cmd.count, self.last, want, how);
                let Some(m) = m else {
                    return Some((op, NOWHERE, false, at));
                };
                let (range, lines) = span(d, at, m, op);
                Some((op, range, lines, at.min(m.to)))
            }
            _ => None,
        }
    }

    fn again(&mut self, buf: &mut dyn Buffer, count: Option<usize>) -> Act {
        let Some(mut dot) = self.dot.clone() else {
            return Act::Done;
        };
        dot.cmd.count = count.or(dot.cmd.count);
        self.replaying = true;
        let act = if let Some(s) = dot.shape {
            let d = doc(buf);
            let at = d.rest(buf.cursor());
            let mut end = at;
            for _ in 0..s.down {
                end = d.below(end).unwrap_or(end);
            }
            for _ in 1..s.cells {
                if !d.at_end(end) {
                    end = d.next(end);
                }
            }
            self.anchor = at;
            self.mode = if s.lines {
                Mode::VisualLine
            } else {
                Mode::Visual
            };
            let end = d.rest(end);
            buf.set_cursor(end);
            self.run_visual(buf, dot.cmd)
        } else {
            self.run(buf, dot.cmd)
        };
        if self.mode == Mode::Insert {
            let d = doc(buf);
            let at = buf.cursor();
            let mut from = at;
            for _ in 0..dot.back {
                if from > 0 {
                    from = d.prev(from);
                }
            }
            buf.replace(from..at, &dot.typed);
            buf.set_cursor(from + dot.typed.len());
            self.dot = Some(dot.clone());
            self.leave_insert(buf);
        }
        self.replaying = false;
        self.dot = Some(dot);
        act
    }

    // ---------------------------------------------------------- visual --

    fn leave_visual(&mut self, buf: &mut dyn Buffer) {
        self.mode = Mode::Normal;
        self.want = None;
        let at = doc(buf).rest(buf.cursor());
        buf.set_cursor(at);
    }

    fn visual_key(&mut self, buf: &mut dyn Buffer, key: Key) -> Act {
        if matches!(key, Key::Esc | Key::Ctrl('c')) {
            if self.keys.is_empty() {
                self.leave_visual(buf);
            }
            self.keys.clear();
            return Act::Done;
        }
        let Some(c) = self.feeds(key) else {
            self.keys.clear();
            return Act::Host;
        };
        self.keys.push(c);
        match parser::parse(&self.keys, true) {
            Parsed::More => Act::Done,
            Parsed::Bad => {
                self.keys.clear();
                Act::Done
            }
            Parsed::Done(cmd) => {
                self.keys.clear();
                self.run_visual(buf, cmd)
            }
        }
    }

    fn run_visual(&mut self, buf: &mut dyn Buffer, cmd: Cmd) -> Act {
        let d = doc(buf);
        let at = d.snap(buf.cursor());
        let k = match cmd.what {
            What::Move(go) => {
                self.go(buf, go, cmd.count, at);
                return Act::Done;
            }
            What::Object { around, key } => {
                self.select(buf, at, around, key, cmd.count.unwrap_or(1));
                return Act::Done;
            }
            What::Replace(_) => 'r',
            What::Lines => return Act::Done,
            What::Do(k) => k,
        };
        match k {
            'v' | 'V' => {
                let to = if k == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
                if self.mode == to {
                    self.leave_visual(buf);
                } else {
                    self.mode = to;
                }
                return Act::Done;
            }
            'o' => {
                let anchor = d.snap(self.anchor);
                self.anchor = at;
                self.want = None;
                buf.set_cursor(anchor);
                return Act::Done;
            }
            'J' | 'K' => {
                self.move_lines(buf, k == 'J');
                return Act::Done;
            }
            _ => {}
        }
        let Some(range) = self.selection(&d, at) else {
            return Act::Done;
        };
        let was_lines = self.mode == Mode::VisualLine;
        let shape = Shape {
            lines: was_lines,
            down: d.text[range.clone()]
                .trim_end_matches('\n')
                .matches('\n')
                .count(),
            cells: {
                let from = range.start.max(d.line_start(at.max(self.anchor)));
                let mut i = from;
                let mut n = 0;
                while i < range.end && !d.at_end(i) {
                    i = d.next(i);
                    n += 1;
                }
                n
            },
        };
        if matches!(k, 'p' | 'P') && cmd.reg == Reg::Clipboard {
            self.record(cmd, Some(shape));
            return Act::Clipboard(Paste::After);
        }
        let whole = was_lines || "XDSCY><".contains(k);
        let range = if whole {
            // A selected line break is the end of its own line.
            d.line_start(range.start)..d.line_end(at.max(self.anchor))
        } else {
            range
        };
        let n = cmd.count.unwrap_or(1);
        let op = match k {
            'd' | 'x' | 'X' | 'D' => Some(Op::Delete),
            'c' | 's' | 'S' | 'C' => Some(Op::Change),
            'y' | 'Y' => Some(Op::Yank),
            '>' => Some(Op::Right),
            '<' => Some(Op::Left),
            _ => None,
        };
        let from = if whole {
            range.start
        } else {
            at.min(self.anchor)
        };
        let col = self.want.unwrap_or_else(|| d.col(at));
        let plan = match op {
            Some(op) => operate(buf, op, cmd.reg, (range, whole), from, (n, col)),
            None if matches!(k, 'p' | 'P') => {
                let Some(reg) = buf.load() else {
                    return Act::Done;
                };
                Some(over(buf, range, whole, &reg, n, k == 'p', false))
            }
            None => {
                let text = mapped(&d, range.clone(), |c| match (k, cmd.what) {
                    (_, _) if c == '\n' => c.to_string(),
                    (_, What::Replace(r)) => r.to_string(),
                    ('u', _) => c.to_lowercase().to_string(),
                    ('U', _) => c.to_uppercase().to_string(),
                    _ => toggled(c),
                });
                Some(Plan::new(range.clone(), text, Cur::At(range.start)))
            }
        };
        self.mode = Mode::Normal;
        let Some(plan) = plan else {
            self.leave_visual(buf);
            return Act::Done;
        };
        if op == Some(Op::Yank) {
            if let Cur::At(i) = plan.cursor {
                buf.set_cursor(i);
            }
            self.leave_visual(buf);
            return Act::Done;
        }
        self.record(cmd, Some(shape));
        self.repeat = (1, false);
        self.apply(buf, plan, from);
        Act::Done
    }

    fn select(&mut self, buf: &mut dyn Buffer, at: usize, around: bool, key: char, n: usize) {
        let d = doc(buf);
        let Some(o) = object(&d, at, around, key, n).filter(|o| o.lines || !o.range.is_empty())
        else {
            return;
        };
        let end = if o.lines {
            d.line_start(o.range.end)
        } else {
            d.prev(o.range.end)
        };
        if self.anchor == at {
            self.anchor = o.range.start;
            buf.set_cursor(end);
        } else if self.anchor < at {
            buf.set_cursor(end);
        } else {
            buf.set_cursor(o.range.start);
        }
        self.mode = if key == 'p' {
            Mode::VisualLine
        } else {
            Mode::Visual
        };
        self.want = None;
    }

    /// Their visual J and K: the selected lines trade places with the next one.
    fn move_lines(&mut self, buf: &mut dyn Buffer, down: bool) {
        let d = doc(buf);
        let at = d.snap(buf.cursor());
        let (a, b) = (at.min(self.anchor), at.max(self.anchor));
        let (start, end) = (d.line_start(a), d.line_end(b));
        let block = &d.text[start..end];
        let (range, with, by) = if down {
            let Some(next) = d.below(b) else { return };
            let stop = d.line_end(next);
            let with = format!("{}\n{block}", &d.text[next..stop]);
            (start..stop, with, stop - end)
        } else {
            let Some(prev) = d.above(a) else { return };
            let with = format!("{block}\n{}", &d.text[prev..start - 1]);
            (prev..end, with, start - prev)
        };
        let shift = |i: usize| if down { i + by } else { i - by };
        let (at, anchor) = (shift(at), shift(self.anchor));
        self.begin(buf, buf.cursor());
        buf.replace(range, &with);
        self.commit(buf);
        self.anchor = anchor;
        buf.set_cursor(at);
    }

    /// Makes `text` the whole buffer as one undo step, the cursor at its end;
    /// visual mode ends.
    pub fn replace_all(&mut self, buf: &mut dyn Buffer, text: &str) {
        self.keys.clear();
        if self.mode == Mode::Insert {
            self.end_typing(buf);
            self.commit(buf);
            self.repeat = (1, false);
        } else {
            self.mode = Mode::Normal;
        }
        self.want = None;
        self.begin(buf, buf.cursor());
        buf.replace(0..buf.text().len(), text);
        let end = match self.mode {
            Mode::Insert => text.len(),
            _ => doc(buf).rest(text.len()),
        };
        buf.set_cursor(end);
        self.commit(buf);
    }

    // ----------------------------------------------------------- paste --

    /// Puts pasted text in, as one undo unit; the mode stays, but a selection
    /// is replaced and ends visual mode.
    pub fn paste(&mut self, buf: &mut dyn Buffer, text: &str, how: Paste) {
        self.keys.clear();
        match self.mode {
            Mode::Insert => {
                self.start_typing(buf);
                self.commit(buf);
                self.begin(buf, buf.cursor());
                let at = buf.cursor();
                buf.replace(at..at, text);
                let at = doc(buf).snap_end(at + text.len());
                buf.set_cursor(at);
                self.commit(buf);
            }
            Mode::Normal => {
                let reg = named(text, how);
                let d = doc(buf);
                let at = d.rest(buf.cursor());
                let end = how == Paste::Terminal;
                if let Some(p) = put(&d, at, &reg, 1, how == Paste::Before, end) {
                    self.apply(buf, p, at);
                }
            }
            Mode::Visual | Mode::VisualLine => {
                let d = doc(buf);
                let at = d.snap(buf.cursor());
                let whole = self.mode == Mode::VisualLine;
                let Some(range) = self.selection(&d, at).filter(|_| !text.is_empty()) else {
                    return;
                };
                let (end, from) = (how == Paste::Terminal, range.start);
                let p = over(buf, range, whole, &named(text, how), 1, true, end);
                self.mode = Mode::Normal;
                self.apply(buf, p, from);
            }
        }
    }
}

fn named(text: &str, how: Paste) -> Register {
    let lines = text.strip_suffix('\n').filter(|_| how != Paste::Terminal);
    Register {
        text: lines.unwrap_or(text).to_owned(),
        lines: lines.is_some(),
    }
}

/// The range an operator covers from `at` along `m`, and whether it is lines.
fn span(d: &Doc, at: usize, m: Motion, op: Op) -> (Range<usize>, bool) {
    let (start, mut end) = (at.min(m.to), at.max(m.to));
    if m.span == Span::Lines {
        return (d.line_start(start)..d.line_end(end), true);
    }
    if m.span == Span::Inclusive && !d.at_end(end) {
        end = d.next(end);
    } else if m.span == Span::Exclusive && end == d.line_start(end) && end > start {
        // An exclusive end at a line's start is the end of the line before.
        end -= 1;
        if d.in_indent(start) {
            return (d.line_start(start)..end, true);
        }
    }
    // A delete over several lines that leaves a blank one takes it too.
    let blank_after = d.text[end..d.line_end(end)].trim().is_empty();
    let several = d.text[start..end].contains('\n');
    if op == Op::Delete && several && blank_after && d.in_indent(start) {
        return (d.line_start(start)..d.line_end(end), true);
    }
    (start..end, false)
}

fn keep(buf: &mut dyn Buffer, reg: Reg, text: String, lines: bool) {
    if reg == Reg::Clipboard {
        buf.copy(&if lines {
            format!("{text}\n")
        } else {
            text.clone()
        });
    }
    if reg != Reg::Drop {
        buf.store(Register { text, lines });
    }
}

/// Runs `op` over a range, whole lines when the flag says so. `from` is where a
/// yank of lines leaves the cursor, `n` and `col` the shifts and the column of
/// what stays. None when there is nothing to act on.
fn operate(
    buf: &mut dyn Buffer,
    op: Op,
    reg: Reg,
    span: (Range<usize>, bool),
    from: usize,
    (n, col): (usize, usize),
) -> Option<Plan> {
    let (range, lines) = span;
    if range == NOWHERE {
        return None;
    }
    if matches!(op, Op::Right | Op::Left) {
        return Some(shift(&doc(buf), &range, op == Op::Right, n, col));
    }
    if range.is_empty() && !lines {
        let mut plan = Plan::insert_at(range.start);
        plan.insert = op == Op::Change;
        return plan.insert.then_some(plan);
    }
    let text = buf.text()[range.clone()].to_owned();
    keep(buf, reg, text, lines);
    let start = range.start;
    if op == Op::Yank {
        return Some(Plan {
            edits: Vec::new(),
            cursor: Cur::At(if lines { from } else { start }),
            insert: false,
        });
    }
    if op == Op::Change {
        let mut plan = Plan::new(range, "", Cur::At(start));
        plan.insert = true;
        return Some(plan);
    }
    if !lines {
        return Some(Plan::new(range, "", Cur::At(start)));
    }
    let len = buf.text().len();
    Some(if range.end < len {
        Plan::new(start..range.end + 1, "", Cur::Col(start, col))
    } else if start > 0 {
        Plan::new(start - 1..range.end, "", Cur::Col(start - 1, col))
    } else {
        Plan::new(range, "", Cur::At(0))
    })
}

fn shift(d: &Doc, range: &Range<usize>, right: bool, n: usize, col: usize) -> Plan {
    let by = INDENT * n.min(20);
    let mut edits = Vec::new();
    let mut at = Some(d.line_start(range.start));
    while let Some(i) = at.filter(|i| *i <= range.end) {
        let end = d.indent(i);
        let tab = |c: char| if c == '\t' { INDENT } else { 1 };
        let was: usize = d.text[i..end].chars().map(tab).sum();
        let now = if right {
            was + by
        } else {
            was.saturating_sub(by)
        };
        if !d.at_end(i) && now != was {
            edits.push((i..end, " ".repeat(now)));
        }
        at = d.below(i);
    }
    Plan {
        edits,
        cursor: Cur::Col(d.line_start(range.start), col),
        insert: false,
    }
}

/// `p` and `P`; `end` leaves the cursor on the last cell put in.
fn put(d: &Doc, at: usize, reg: &Register, n: usize, before: bool, end: bool) -> Option<Plan> {
    if reg.lines {
        let n = times(n, reg.text.len() + 1);
        let block = vec![&*reg.text; n].join("\n");
        return Some(if before {
            let at = d.line_start(at);
            Plan::new(at..at, format!("{block}\n"), Cur::First(at))
        } else {
            let at = d.line_end(at);
            Plan::new(at..at, format!("\n{block}"), Cur::First(at + 1))
        });
    }
    if reg.text.is_empty() {
        return None;
    }
    let at = if before || d.at_end(at) {
        at
    } else {
        d.next(at)
    };
    let text = reg.text.repeat(times(n, reg.text.len()));
    let cursor = if text.contains('\n') && !end {
        at
    } else {
        last_cell(d, &(at..at), &text)
    };
    Some(Plan::new(at..at, text, Cur::At(cursor)))
}

/// Where the last cell of `text` lands once it replaces `range`.
fn last_cell(d: &Doc, range: &Range<usize>, text: &str) -> usize {
    let end = range.start + text.len();
    match text.char_indices().next_back() {
        // On the break itself the cursor would fall back to the line above.
        Some((_, '\n')) => end,
        Some((i, _)) => range.start + i,
        None => d.snap(range.start),
    }
}

/// A selection replaced by `reg`; `kept` stores what it held.
fn over(
    buf: &mut dyn Buffer,
    range: Range<usize>,
    whole: bool,
    reg: &Register,
    n: usize,
    kept: bool,
    end: bool,
) -> Plan {
    let old = buf.text()[range.clone()].to_owned();
    if kept {
        keep(buf, Reg::Own, old, whole);
    }
    let d = doc(buf);
    let sep = if reg.lines { "\n" } else { "" };
    let n = times(n, reg.text.len() + 1);
    let block = vec![&*reg.text; n].join(sep);
    let start = range.start;
    if whole || !reg.lines {
        let cursor = if reg.lines {
            Cur::First(start)
        } else if block.contains('\n') && !end {
            Cur::At(start)
        } else {
            Cur::At(last_cell(&d, &range, &block))
        };
        return Plan::new(range, block, cursor);
    }
    // Whole lines put into a line split it.
    Plan::new(range, format!("\n{block}\n"), Cur::First(start + 1))
}

/// The commands that are neither an operator nor a put.
fn simple(d: &Doc, at: usize, key: char, n: usize) -> Option<Plan> {
    Some(match key {
        'i' => Plan::insert_at(at),
        'a' => Plan::insert_at(if d.at_end(at) { at } else { d.next(at) }),
        'I' => Plan::insert_at(d.indent(at)),
        'A' => Plan::insert_at(d.line_end(at)),
        'o' => {
            let end = d.line_end(at);
            let mut p = Plan::new(end..end, "\n", Cur::At(end + 1));
            p.insert = true;
            p
        }
        'O' => {
            let start = d.line_start(at);
            let mut p = Plan::new(start..start, "\n", Cur::At(start));
            p.insert = true;
            p
        }
        'J' => join(d, at, n)?,
        '~' => {
            if d.at_end(at) {
                return None;
            }
            let mut end = at;
            for _ in 0..n {
                if !d.at_end(end) {
                    end = d.next(end);
                }
            }
            let text = mapped(d, at..end, toggled);
            let cursor = at + text.len();
            Plan::new(at..end, text, Cur::At(cursor))
        }
        _ => return None,
    })
}

/// `J`, with the cursor kept in place as their nvim maps it.
fn join(d: &Doc, at: usize, n: usize) -> Option<Plan> {
    let mut edits = Vec::new();
    let mut i = at;
    // Whether the line so far is empty, or ends in a blank.
    let line = &d.text[d.line_start(at)..d.line_end(at)];
    let (mut empty, mut blank) = (line.is_empty(), line.ends_with([' ', '\t']));
    for _ in 1..n.max(2) {
        let Some(next) = d.below(i) else { break };
        let (from, stop) = (d.indent(next), d.line_end(next));
        let rest = &d.text[from..stop];
        let sep = if empty || blank || rest.is_empty() || rest.starts_with(')') {
            ""
        } else {
            " "
        };
        edits.push((next - 1..from, sep.to_owned()));
        if !rest.is_empty() {
            empty = false;
            blank = rest.ends_with([' ', '\t']);
        }
        i = next;
    }
    (!edits.is_empty()).then_some(Plan {
        edits,
        cursor: Cur::At(at),
        insert: false,
    })
}

fn replace(d: &Doc, at: usize, c: char, n: usize) -> Option<Plan> {
    let mut end = at;
    for _ in 0..n {
        if d.at_end(end) {
            return None;
        }
        end = d.next(end);
    }
    if c == '\n' {
        return Some(Plan::new(at..end, "\n", Cur::At(at + 1)));
    }
    let text = c.to_string().repeat(n);
    let cursor = at + text.len() - c.len_utf8();
    Some(Plan::new(at..end, text, Cur::At(cursor)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::BLANK;

    #[test]
    fn blank_is_a_class_of_its_own() {
        let d = Doc::new("a b", Vec::new());
        assert_eq!(d.class(1, false), BLANK);
        assert_eq!(toggled('é'), "É");
        assert_eq!(toggled('ß'), "ß");
    }
}
