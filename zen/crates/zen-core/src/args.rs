//! The option grammar of the Python tools' click parser: options anywhere,
//! `--x value` or `--x=value`, `--` ends them, and a value option takes the
//! next argument whatever it looks like.

use std::ffi::OsString;

#[derive(Debug, Default)]
pub struct Parsed {
    pub pos: Vec<String>,
    given: Vec<(String, String)>,
}

impl Parsed {
    pub fn flag(&self, name: &str) -> bool {
        self.given.iter().any(|(n, _)| n == name)
    }

    /// The last value of `name`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.given
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn values(&self, name: &str) -> Vec<String> {
        self.given
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .collect()
    }
}

/// `flags` take no value, `values` take one; both are spelled with dashes.
pub fn parse(args: &[String], flags: &[&str], values: &[&str]) -> Result<Parsed, String> {
    let mut out = Parsed::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--" {
            out.pos.extend(it.cloned());
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            out.pos.push(arg.clone());
            continue;
        }
        let (name, attached) = match arg.split_once('=') {
            Some((n, v)) if arg.starts_with("--") => (n, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        if values.contains(&name) {
            let value = match attached {
                Some(v) => v,
                None => it
                    .next()
                    .cloned()
                    .ok_or_else(|| format!("option {name} requires an argument"))?,
            };
            out.given.push((name.to_string(), value));
        } else if flags.contains(&name) && attached.is_none() {
            out.given.push((name.to_string(), String::new()));
        } else {
            return Err(format!("no such option: {name}"));
        }
    }
    Ok(out)
}

/// Arguments as text; bytes that are not UTF-8 become U+FFFD.
pub fn text(args: Vec<OsString>) -> Vec<String> {
    args.into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(a: &[&str]) -> Result<Parsed, String> {
        let a: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        parse(&a, &["--json"], &["--note", "-x"])
    }

    #[test]
    fn options_anywhere_and_dash_values() {
        let p = run(&["a", "--note", "--json", "--json", "b", "--", "--note"]).unwrap_or_default();
        assert_eq!(p.pos, ["a", "b", "--note"]);
        assert_eq!(p.value("--note"), Some("--json"));
        assert!(p.flag("--json"));
        assert_eq!(
            run(&["--note=x=y", "-x", "1", "-x", "2"])
                .map(|p| (p.value("--note").map(String::from), p.values("-x"))),
            Ok((Some("x=y".into()), vec!["1".into(), "2".into()]))
        );
        assert!(run(&["--nope"]).is_err());
        assert!(run(&["--note"]).is_err());
        assert!(run(&["--json=1"]).is_err());
    }
}
