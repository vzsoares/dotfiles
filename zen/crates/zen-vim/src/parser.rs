//! Reads the keys typed so far as one command, or asks for more.

use crate::motions::{self, Find, Go};
use crate::objects;

/// The most a count asks for.
const MAX_COUNT: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Delete,
    Change,
    Yank,
    Right,
    Left,
}

/// Where a command's text goes to or comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Reg {
    #[default]
    Own,
    /// `"+`, the system clipboard.
    Clipboard,
    /// `"_`: kept nowhere.
    Drop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Move(Go),
    Object {
        around: bool,
        key: char,
    },
    /// A doubled operator: whole lines.
    Lines,
    /// A command of one key.
    Do(char),
    Replace(char),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cmd {
    pub count: Option<usize>,
    pub reg: Reg,
    pub op: Option<Op>,
    pub what: What,
}

#[derive(Debug, PartialEq)]
pub enum Parsed {
    More,
    Bad,
    Done(Cmd),
}

const NORMAL: &str = "xXDCYSsJpPuiIaAoO.vV~";
const VISUAL: &str = "vVoyYdxXDcsSC><pPJK~uU";

struct Keys<'a> {
    keys: &'a [char],
    at: usize,
}

impl Keys<'_> {
    fn next(&mut self) -> Option<char> {
        let k = self.keys.get(self.at).copied();
        self.at += 1;
        k
    }

    fn count(&mut self) -> Option<usize> {
        let mut n = None;
        while let Some(d) = self.keys.get(self.at).and_then(|k| k.to_digit(10)) {
            if n.is_none() && d == 0 {
                break;
            }
            let digit = usize::try_from(d).unwrap_or(0);
            n = Some((n.unwrap_or(0) * 10 + digit).min(MAX_COUNT));
            self.at += 1;
        }
        n
    }
}

fn op_of(k: char) -> Option<Op> {
    Some(match k {
        'd' => Op::Delete,
        'c' => Op::Change,
        'y' => Op::Yank,
        '>' => Op::Right,
        '<' => Op::Left,
        _ => return None,
    })
}

fn go(k: char, keys: &mut Keys) -> Result<Go, Parsed> {
    match k {
        'f' | 'F' | 't' | 'T' => {
            let ch = keys.next().ok_or(Parsed::More)?;
            Ok(Go::Find(Find { kind: k, ch }))
        }
        'g' => match keys.next().ok_or(Parsed::More)? {
            'g' => Ok(Go::Top),
            _ => Err(Parsed::Bad),
        },
        k if motions::KEYS.contains(k) => Ok(Go::Key(k)),
        _ => Err(Parsed::Bad),
    }
}

/// Whether the next key is a character to find or to put, not a command.
pub fn wants_char(keys: &[char]) -> bool {
    keys.last().is_some_and(|k| "fFtTr".contains(*k)) && parse(keys, false) == Parsed::More
}

pub fn parse(keys: &[char], visual: bool) -> Parsed {
    read(&mut Keys { keys, at: 0 }, visual).unwrap_or_else(|p| p)
}

fn read(keys: &mut Keys, visual: bool) -> Result<Parsed, Parsed> {
    let next = |keys: &mut Keys| keys.next().ok_or(Parsed::More);
    let first = keys.count();
    let mut k = next(keys)?;
    let mut reg = Reg::Own;
    let mut again = None;
    if k == '"' {
        reg = match next(keys)? {
            '+' | '*' => Reg::Clipboard,
            '_' => Reg::Drop,
            c if c.is_ascii_alphanumeric() || c == '"' => Reg::Own,
            _ => return Err(Parsed::Bad),
        };
        again = keys.count();
        k = next(keys)?;
    }
    let times = |a: Option<usize>, b: Option<usize>| match (a, b) {
        (None, b) => b,
        (a, None) => a,
        (Some(a), Some(b)) => Some((a * b).min(MAX_COUNT)),
    };
    let count = times(first, again);
    let done = |count, reg, op, what| {
        Ok(Parsed::Done(Cmd {
            count,
            reg,
            op,
            what,
        }))
    };
    // Their leader maps are the plain commands on another register.
    if k == ' ' {
        k = next(keys)?;
        reg = match k {
            'y' | 'Y' => Reg::Clipboard,
            'd' => Reg::Drop,
            'p' if visual => return done(count, Reg::Own, None, What::Do('P')),
            _ => return Err(Parsed::Bad),
        };
        if k == 'Y' && !visual {
            return done(count, reg, Some(Op::Yank), What::Lines);
        }
    }
    if visual {
        if VISUAL.contains(k) {
            return done(count, reg, None, What::Do(k));
        }
        if k == 'i' || k == 'a' {
            let key = next(keys)?;
            if !objects::KEYS.contains(key) {
                return Err(Parsed::Bad);
            }
            let around = k == 'a';
            return done(count, reg, None, What::Object { around, key });
        }
    }
    if k == 'r' {
        return done(count, reg, None, What::Replace(next(keys)?));
    }
    if let Some(op) = op_of(k).filter(|_| !visual) {
        let count = times(count, keys.count());
        let t = next(keys)?;
        if t == k {
            return done(count, reg, Some(op), What::Lines);
        }
        if t == 'i' || t == 'a' {
            let key = next(keys)?;
            if !objects::KEYS.contains(key) {
                return Err(Parsed::Bad);
            }
            let around = t == 'a';
            return done(count, reg, Some(op), What::Object { around, key });
        }
        return done(count, reg, Some(op), What::Move(go(t, keys)?));
    }
    if !visual && NORMAL.contains(k) {
        return done(count, reg, None, What::Do(k));
    }
    done(count, reg, None, What::Move(go(k, keys)?))
}
