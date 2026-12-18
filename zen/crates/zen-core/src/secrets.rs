//! Secrets from the environment, else from `export NAME=...` lines in the
//! untracked `~/.zshrc.local` (the rules board.py's `load_token` uses).

use std::{env, fs};

use crate::paths;

/// `$name` when non-blank, else the last `[export ]NAME=value` line of
/// `~/.zshrc.local` whose value is a non-empty word.
pub fn get(name: &str) -> Option<String> {
    if let Ok(v) = env::var(name) {
        let v = v.trim();
        if !v.is_empty() {
            return Some(v.to_string());
        }
    }
    let text = fs::read_to_string(paths::home().join(".zshrc.local")).ok()?;
    from_rc(&text, name)
}

fn from_rc(text: &str, name: &str) -> Option<String> {
    let mut found = None;
    for line in text.lines() {
        let Some(value) = assignment(line, name) else {
            continue;
        };
        if let Some(word) = split(value)
            .and_then(|w| w.into_iter().next())
            .filter(|w| !w.is_empty())
        {
            found = Some(word);
        }
    }
    found
}

/// The text after `NAME=` when the line is `\s*(export\s+)?NAME=`.
fn assignment<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = line.trim_start();
    if let Some(after) = rest.strip_prefix("export")
        && after.starts_with(char::is_whitespace)
    {
        rest = after.trim_start();
    }
    rest.strip_prefix(name)?.strip_prefix('=')
}

/// POSIX `shlex.split(s, comments=True)`; `None` where Python raises.
fn split(s: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '#' => break,
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\') => word.push(c),
                            c => {
                                word.push('\\');
                                word.push(c);
                            }
                        },
                        c => word.push(c),
                    }
                }
            }
            '\\' => {
                in_word = true;
                word.push(chars.next()?);
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_quoted_values_and_last_line_wins() {
        let rc =
            "export OTHER=1\nNOTION_TOKEN=first\n  export NOTION_TOKEN=\"se cr\\\"et\" # note\n";
        assert_eq!(from_rc(rc, "NOTION_TOKEN"), Some("se cr\"et".into()));
    }

    #[test]
    fn skips_empty_and_broken_values() {
        let rc = "export NOTION_TOKEN='abc'\nexport NOTION_TOKEN=''\nexport NOTION_TOKEN='open\n";
        assert_eq!(from_rc(rc, "NOTION_TOKEN"), Some("abc".into()));
        assert_eq!(
            from_rc("exportNOTION_TOKEN=x\nNOTION_TOKEN_2=y\n", "NOTION_TOKEN"),
            None
        );
    }

    #[test]
    fn split_matches_shlex() {
        assert_eq!(split("a'b c'd e#f"), Some(vec!["ab cd".into(), "e".into()]));
        assert_eq!(
            split(r#""x\ny" \q"#),
            Some(vec![r"x\ny".into(), "q".into()])
        );
        assert_eq!(split("'' x"), Some(vec![String::new(), "x".into()]));
        assert_eq!(split("trailing\\"), None);
    }
}
