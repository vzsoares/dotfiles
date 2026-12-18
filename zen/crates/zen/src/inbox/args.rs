//! A pflag-style parser: flags anywhere among the arguments, `--name=value`,
//! `--name value`, `-q value`, `-qvalue`, repeatable array flags, `--` to end
//! flags. Errors read like cobra's.

use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Str,
    Array,
    Bool,
}

pub struct Flag {
    pub long: &'static str,
    pub short: Option<char>,
    pub kind: Kind,
    pub help: &'static str,
}

pub const fn s(long: &'static str, help: &'static str) -> Flag {
    Flag {
        long,
        short: None,
        kind: Kind::Str,
        help,
    }
}

pub const fn b(long: &'static str, help: &'static str) -> Flag {
    Flag {
        long,
        short: None,
        kind: Kind::Bool,
        help,
    }
}

pub const fn short(mut f: Flag, c: char) -> Flag {
    f.short = Some(c);
    f
}

pub const fn array(mut f: Flag) -> Flag {
    f.kind = Kind::Array;
    f
}

#[derive(Default)]
pub struct Parsed {
    pub args: Vec<String>,
    values: HashMap<&'static str, Vec<String>>,
    pub help: bool,
}

impl Parsed {
    pub fn changed(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    /// The last value given, or "".
    pub fn str(&self, name: &str) -> String {
        self.values
            .get(name)
            .and_then(|v| v.last())
            .cloned()
            .unwrap_or_default()
    }

    pub fn opt(&self, name: &str) -> Option<String> {
        self.changed(name).then(|| self.str(name))
    }

    pub fn array(&self, name: &str) -> Vec<String> {
        self.values.get(name).cloned().unwrap_or_default()
    }

    pub fn flag(&self, name: &str) -> bool {
        self.values
            .get(name)
            .and_then(|v| v.last())
            .is_some_and(|v| v == "true")
    }
}

fn parse_bool(v: &str) -> Option<&'static str> {
    match v {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some("true"),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some("false"),
        _ => None,
    }
}

pub fn parse(argv: &[String], flags: &[Flag]) -> Result<Parsed, String> {
    let mut p = Parsed::default();
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        i += 1;
        if a == "--" {
            p.args.extend(argv[i..].iter().cloned());
            break;
        }
        if let Some(rest) = a.strip_prefix("--") {
            let (name, inline) = match rest.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (rest, None),
            };
            if name == "help" {
                p.help = true;
                continue;
            }
            let Some(f) = flags.iter().find(|f| f.long == name) else {
                return Err(format!("unknown flag: --{name}"));
            };
            let value = match (f.kind, inline) {
                (Kind::Bool, None) => "true".to_owned(),
                (Kind::Bool, Some(v)) => match parse_bool(&v) {
                    Some(b) => b.to_owned(),
                    None => {
                        return Err(format!(
                            "invalid argument \"{v}\" for \"--{name}\" flag: strconv.ParseBool: parsing \"{v}\": invalid syntax"
                        ));
                    }
                },
                (_, Some(v)) => v,
                (_, None) if i < argv.len() => {
                    i += 1;
                    argv[i - 1].clone()
                }
                (_, None) => return Err(format!("flag needs an argument: --{name}")),
            };
            p.values.entry(f.long).or_default().push(value);
            continue;
        }
        if a.len() > 1 && a.starts_with('-') {
            let chars = a[1..].char_indices();
            for (at, c) in chars {
                if c == 'h' {
                    p.help = true;
                    continue;
                }
                let Some(f) = flags.iter().find(|f| f.short == Some(c)) else {
                    return Err(format!("unknown shorthand flag: '{c}' in {a}"));
                };
                if f.kind == Kind::Bool {
                    p.values.entry(f.long).or_default().push("true".into());
                    continue;
                }
                let rest = &a[1 + at + c.len_utf8()..];
                let value = if let Some(v) = rest.strip_prefix('=') {
                    v.to_owned()
                } else if !rest.is_empty() {
                    rest.to_owned()
                } else if i < argv.len() {
                    i += 1;
                    argv[i - 1].clone()
                } else {
                    return Err(format!("flag needs an argument: '{c}' in -{c}"));
                };
                p.values.entry(f.long).or_default().push(value);
                break;
            }
            continue;
        }
        p.args.push(a.clone());
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAGS: &[Flag] = &[
        short(s("question", ""), 'q'),
        short(array(s("option", "")), 'o'),
        b("json", ""),
        s("body", ""),
    ];

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn flags_anywhere() {
        let p = parse(
            &argv(&[
                "7",
                "-q",
                "Q?",
                "-oa",
                "--option=b",
                "-o",
                "-c",
                "--json",
                "--body",
                "-",
            ]),
            FLAGS,
        );
        assert!(p.is_ok());
        let Ok(p) = p else { return };
        assert_eq!(p.args, vec!["7"]);
        assert_eq!(p.str("question"), "Q?");
        assert_eq!(p.array("option"), vec!["a", "b", "-c"]);
        assert!(p.flag("json") && p.changed("body") && p.str("body") == "-");
        assert!(!p.changed("rec"));
    }

    #[test]
    fn errors_read_like_cobra() {
        let e = |a: &[&str]| parse(&argv(a), FLAGS).err().unwrap_or_default();
        assert_eq!(e(&["--bogus"]), "unknown flag: --bogus");
        assert_eq!(e(&["-x"]), "unknown shorthand flag: 'x' in -x");
        assert_eq!(e(&["--body"]), "flag needs an argument: --body");
        assert_eq!(e(&["-q"]), "flag needs an argument: 'q' in -q");
        let p = parse(&argv(&["--", "-q", "x"]), FLAGS);
        assert!(p.is_ok_and(|p| p.args == vec!["-q", "x"] && !p.changed("question")));
    }
}
