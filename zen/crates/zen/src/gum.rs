//! The few gum calls the interactive tools share. Only stdout is captured:
//! gum draws its widgets on stderr and reads the tty.

use std::process::{Command, Stdio};

/// `gum style FLAGS TEXT`; a missing gum or a failure is ignored.
pub fn style(text: &str, flags: &[&str]) {
    let _ = Command::new("gum")
        .arg("style")
        .args(flags)
        .arg(text)
        .status();
}

/// gum's stdout with surrounding whitespace removed, or `None` when gum
/// exits non-zero (the user pressed Esc or Ctrl-C) or cannot run.
pub fn capture(args: &[&str]) -> Option<String> {
    let out = Command::new("gum")
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `gum confirm PROMPT FLAGS` answered yes.
pub fn confirm(prompt: &str, flags: &[&str]) -> bool {
    Command::new("gum")
        .arg("confirm")
        .arg(prompt)
        .args(flags)
        .status()
        .is_ok_and(|s| s.success())
}

/// Python's `Path.suffix`: the last dot of the name, unless it leads or ends it.
pub fn py_suffix(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => &name[i..],
        _ => "",
    }
}

/// `Path(s)` as text: repeated slashes and `.` parts dropped.
pub fn py_path(s: &str) -> String {
    let parts: Vec<&str> = s
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let body = parts.join("/");
    match (s.starts_with('/'), body.is_empty()) {
        (true, _) => format!("/{body}"),
        (false, true) => ".".into(),
        (false, false) => body,
    }
}

/// `Path.expanduser()` for a leading `~` or `~/`.
pub fn expanduser(s: &str) -> String {
    let home = zen_core::paths::home().to_string_lossy().into_owned();
    match s {
        "~" => home,
        _ => match s.strip_prefix("~/") {
            Some(rest) => py_path(&format!("{home}/{rest}")),
            None => s.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_path_rules() {
        assert_eq!(py_suffix("a.tar.gz"), ".gz");
        assert_eq!(py_suffix(".gpg"), "");
        assert_eq!(py_suffix("a."), "");
        assert_eq!(py_suffix("noext"), "");
        assert_eq!(py_path("./a//b/./c/"), "a/b/c");
        assert_eq!(py_path("/"), "/");
        assert_eq!(py_path(""), ".");
        assert_eq!(py_path("//x"), "/x");
    }
}
