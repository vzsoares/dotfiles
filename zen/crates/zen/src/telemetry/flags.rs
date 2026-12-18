//! The subset of Go's `flag` package the Go zen-telemetry uses: `-name`,
//! `--name`, `-name=value`, `-name value`, bools without a value, `--` ends
//! flags, the first non-flag argument ends them too. Errors and `-h` print
//! Go's messages and usage text to stderr.

use super::gofmt;

#[derive(Clone, Debug)]
pub enum Val {
    Bool(bool),
    Int(i64),
    /// Milliseconds.
    Duration(i64),
    Multi(Vec<String>),
}

struct Def {
    name: &'static str,
    val: Val,
    default: String,
    usage: &'static str,
}

pub struct FlagSet {
    name: &'static str,
    defs: Vec<Def>,
}

pub struct Parsed {
    vals: Vec<(&'static str, Val)>,
    pub args: Vec<String>,
}

impl Parsed {
    fn get(&self, name: &str) -> Option<&Val> {
        self.vals.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
    }

    pub fn bool(&self, name: &str) -> bool {
        matches!(self.get(name), Some(Val::Bool(true)))
    }

    pub fn int(&self, name: &str) -> i64 {
        match self.get(name) {
            Some(Val::Int(n)) => *n,
            _ => 0,
        }
    }

    pub fn duration_ms(&self, name: &str) -> i64 {
        match self.get(name) {
            Some(Val::Duration(n)) => *n,
            _ => 0,
        }
    }

    pub fn multi(&self, name: &str) -> &[String] {
        match self.get(name) {
            Some(Val::Multi(v)) => v,
            _ => &[],
        }
    }
}

impl FlagSet {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            defs: Vec::new(),
        }
    }

    pub fn add(&mut self, name: &'static str, val: Val, usage: &'static str) {
        let default = match &val {
            Val::Bool(b) => b.to_string(),
            Val::Int(n) => n.to_string(),
            Val::Duration(ms) => gofmt::go_duration(*ms),
            Val::Multi(v) => v.join(","),
        };
        self.defs.push(Def {
            name,
            val,
            default,
            usage,
        });
    }

    fn usage(&self) {
        let mut defs: Vec<&Def> = self.defs.iter().collect();
        defs.sort_by_key(|d| d.name);
        let mut b = format!("Usage of {}:\n", self.name);
        for d in defs {
            let mut line = format!("  -{}", d.name);
            let (kind, zero) = match d.val {
                Val::Bool(_) => ("", "false"),
                Val::Int(_) => ("int", "0"),
                Val::Duration(_) => ("duration", "0s"),
                Val::Multi(_) => ("value", ""),
            };
            if !kind.is_empty() {
                line.push(' ');
                line.push_str(kind);
            }
            line.push_str(if line.len() <= 4 { "\t" } else { "\n    \t" });
            line.push_str(&d.usage.replace('\n', "\n    \t"));
            if d.default != zero {
                line.push_str(&format!(" (default {})", d.default));
            }
            b.push_str(&line);
            b.push('\n');
        }
        eprint!("{b}");
    }

    fn fail(&self, msg: &str) -> Option<Parsed> {
        eprintln!("{msg}");
        self.usage();
        None
    }

    /// The flags and the arguments left after them; None (after printing
    /// Go's message) on a usage error or `-h`.
    pub fn parse(&self, args: &[String]) -> Option<Parsed> {
        let mut vals: Vec<(&'static str, Val)> =
            self.defs.iter().map(|d| (d.name, d.val.clone())).collect();
        let mut i = 0;
        while i < args.len() {
            let s = &args[i];
            if s.len() < 2 || !s.starts_with('-') {
                break;
            }
            let mut minuses = 1;
            if s.as_bytes()[1] == b'-' {
                minuses = 2;
                if s.len() == 2 {
                    i += 1;
                    break;
                }
            }
            let name = &s[minuses..];
            if name.is_empty() || name.starts_with('-') || name.starts_with('=') {
                return self.fail(&format!("bad flag syntax: {s}"));
            }
            i += 1;
            let (name, value) = match name.bytes().skip(1).position(|b| b == b'=') {
                Some(at) => (&name[..=at], Some(name[at + 2..].to_owned())),
                None => (name, None),
            };
            let Some(slot) = vals.iter_mut().find(|(n, _)| *n == name) else {
                if name == "help" || name == "h" {
                    self.usage();
                    return None;
                }
                return self.fail(&format!("flag provided but not defined: -{name}"));
            };
            if let Val::Bool(b) = &mut slot.1 {
                match value.as_deref().map(parse_bool) {
                    None => *b = true,
                    Some(Some(v)) => *b = v,
                    Some(None) => {
                        return self.fail(&format!(
                            "invalid boolean value {:?} for -{name}: parse error",
                            value.unwrap_or_default()
                        ));
                    }
                }
                continue;
            }
            let value = match value {
                Some(v) => v,
                None if i < args.len() => {
                    i += 1;
                    args[i - 1].clone()
                }
                None => return self.fail(&format!("flag needs an argument: -{name}")),
            };
            let set = match &mut slot.1 {
                Val::Int(n) => parse_int(&value).map(|v| *n = v),
                Val::Duration(ms) => gofmt::parse_duration_ms(&value)
                    .map(|v| *ms = v)
                    .ok_or("parse error"),
                Val::Multi(v) => {
                    v.push(value.clone());
                    Ok(())
                }
                Val::Bool(_) => Ok(()),
            };
            if let Err(why) = set {
                return self.fail(&format!("invalid value {value:?} for flag -{name}: {why}"));
            }
        }
        Some(Parsed {
            vals,
            args: args[i..].to_vec(),
        })
    }
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

/// strconv.ParseInt(s, 0, 64): sign, then a 0x, 0o, 0b or leading-0 octal
/// prefix; underscores only with a prefix.
fn parse_int(s: &str) -> Result<i64, &'static str> {
    let (neg, body) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let lower = body.to_ascii_lowercase();
    let (radix, digits, prefixed) = if let Some(d) = lower.strip_prefix("0x") {
        (16, d, true)
    } else if let Some(d) = lower.strip_prefix("0o") {
        (8, d, true)
    } else if let Some(d) = lower.strip_prefix("0b") {
        (2, d, true)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..], true)
    } else {
        (10, lower.as_str(), false)
    };
    if digits.is_empty()
        || (!prefixed && digits.contains('_'))
        || digits.starts_with('_') && radix == 10
        || digits.ends_with('_')
        || digits.contains("__")
    {
        return Err("parse error");
    }
    let clean: String = digits.chars().filter(|&c| c != '_').collect();
    if clean.is_empty() || !clean.chars().all(|c| c.is_digit(radix)) {
        return Err("parse error");
    }
    let mag = u64::from_str_radix(&clean, radix).map_err(|_| "value out of range")?;
    if neg {
        0i64.checked_sub_unsigned(mag).ok_or("value out of range")
    } else {
        i64::try_from(mag).map_err(|_| "value out of range")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set() -> FlagSet {
        let mut fs = FlagSet::new("report");
        fs.add("days", Val::Int(7), "window in days before now");
        fs.add("slow", Val::Duration(30_000), "slow-call threshold");
        fs.add("json", Val::Bool(false), "print JSON");
        fs.add("fold", Val::Multi(Vec::new()), "fold");
        fs
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn go_flag_forms() {
        let p = set().parse(&args(&[
            "--days=3", "-slow", "1m30s", "-json", "--fold", "a", "-fold=b", "x",
        ]));
        let Some(p) = p else { panic!("parse failed") };
        assert_eq!(p.int("days"), 3);
        assert_eq!(p.duration_ms("slow"), 90_000);
        assert!(p.bool("json"));
        assert_eq!(p.multi("fold"), ["a", "b"]);
        assert_eq!(p.args, ["x"]);
        let p = set().parse(&args(&["--", "-json"]));
        assert!(p.is_some_and(|p| !p.bool("json") && p.args == ["-json"]));
        assert!(set().parse(&args(&["-json=nope"])).is_none());
        assert!(set().parse(&args(&["-days"])).is_none());
        assert!(set().parse(&args(&["-nope"])).is_none());
        assert!(set().parse(&args(&["---x"])).is_none());
        assert!(set().parse(&args(&["-h"])).is_none());
        assert!(set().parse(&args(&["-é"])).is_none());
        assert!(set().parse(&args(&["-é=1"])).is_none());
    }

    #[test]
    fn ints_like_strconv() {
        assert_eq!(parse_int("42"), Ok(42));
        assert_eq!(parse_int("-0x10"), Ok(-16));
        assert_eq!(parse_int("010"), Ok(8));
        assert_eq!(parse_int("1_000"), Err("parse error"));
        assert_eq!(parse_int("0x1_0"), Ok(16));
        assert_eq!(parse_int("abc"), Err("parse error"));
        assert_eq!(parse_int("99999999999999999999"), Err("value out of range"));
        assert_eq!(parse_int("-9223372036854775808"), Ok(i64::MIN));
    }
}
