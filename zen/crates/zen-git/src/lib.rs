//! Git CLI and process conventions shared by the three workflow commands.
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs, io,
    path::Path,
    process::{Command, Output, Stdio},
};

#[derive(Debug)]
pub struct Error(pub i32, pub String);
pub type Result<T> = std::result::Result<T, Error>;

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self(1, e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self(1, e.to_string())
    }
}

pub fn finish(r: Result<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(Error(code, msg)) => {
            if !msg.is_empty() {
                eprintln!("{msg}");
            }
            code
        }
    }
}

#[derive(Default)]
pub struct Run {
    pub code: i32,
    pub out: String,
    pub err: String,
}
impl From<Output> for Run {
    fn from(o: Output) -> Self {
        Self {
            code: o.status.code().unwrap_or(1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
}
impl Run {
    pub fn checked(self) -> Result<String> {
        if self.code == 0 {
            Ok(self.out.trim_end().to_string())
        } else {
            Err(Error(1, self.err.trim().into()))
        }
    }
    pub fn tail(&self, n: usize) -> String {
        let text = format!("{}{}", self.out, self.err);
        let lines: Vec<_> = text.trim().lines().collect();
        lines[lines.len().saturating_sub(n)..].join("\n")
    }
}
pub fn capture(dir: impl AsRef<Path>, cmd: &[&str]) -> Result<Run> {
    invoke(dir, cmd[0], &cmd[1..])
}
pub fn git_at(dir: impl AsRef<Path>, args: &[&str]) -> Result<Run> {
    invoke(dir, "git", args)
}
fn invoke(dir: impl AsRef<Path>, program: &str, args: &[&str]) -> Result<Run> {
    Ok(Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()?
        .into())
}
pub fn git(args: &[&str]) -> Result<Run> {
    git_at(".", args)
}
pub fn checked(args: &[&str]) -> Result<String> {
    git(args)?.checked()
}
pub fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(data) => Ok(Some(serde_json::from_slice(&data)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let data = serde_json::to_string_pretty(value)? + "\n";
    fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    fs::write(&tmp, data)?;
    fs::rename(tmp, path)?;
    Ok(())
}
pub fn clear(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
pub fn target(dir: &Path) -> Result<String> {
    let cfg: Option<serde_json::Value> = read(&dir.join("zen-release.json"))?;
    Ok(cfg
        .and_then(|v| v["branches"]["target"].as_str().map(String::from))
        .unwrap_or_default())
}
pub fn style(text: &str, flags: &[&str]) {
    if let Err(e) = Command::new("gum")
        .arg("style")
        .args(flags)
        .arg(text)
        .status()
    {
        eprintln!("gum: {e}");
    }
}
pub fn banner(text: &str, color: &str) {
    style(
        text,
        &[
            "--bold",
            "--border",
            "double",
            "--padding",
            "0 2",
            "--border-foreground",
            color,
        ],
    );
}
pub fn info(text: &str) {
    style(text, &["--faint"]);
}
pub fn good(text: &str) {
    style(text, &["--foreground", "82"]);
}
pub fn warn(text: &str) {
    style(text, &["--foreground", "214"]);
}
pub fn fail(text: &str) {
    style(text, &["--foreground", "196"]);
}
pub fn abort(text: &str) -> Error {
    fail(text);
    Error(1, String::new())
}
pub fn gum(args: &[&str]) -> Result<String> {
    let r = Command::new("gum")
        .args(args)
        .stdin(Stdio::inherit())
        .stderr(Stdio::inherit())
        .output()?;
    if !r.status.success() {
        return Err(Error(1, "Aborted.".into()));
    }
    Ok(String::from_utf8_lossy(&r.stdout).trim().into())
}
pub fn choose(header: &str, options: &[&str]) -> Result<String> {
    gum(&[&["choose", "--header", header][..], options].concat())
}

/// Click accepts grouped flags and the remainder of a short value option as its value.
pub fn expand_short(args: Vec<String>, values: &[&str]) -> Vec<String> {
    let mut expanded = Vec::new();
    let mut next_value = false;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if next_value {
            expanded.push(arg);
            next_value = false;
        } else if arg == "--" {
            expanded.push(arg);
            expanded.extend(it);
            break;
        } else if arg.starts_with("--") || !arg.starts_with('-') || arg == "-" {
            next_value = values.contains(&arg.as_str());
            expanded.push(arg);
        } else {
            let mut chars = arg[1..].chars();
            while let Some(ch) = chars.next() {
                let flag = format!("-{ch}");
                let takes_value = values.contains(&flag.as_str());
                expanded.push(if flag == "-m" && takes_value {
                    "--message".into()
                } else {
                    flag
                });
                if takes_value {
                    let tail = chars.as_str();
                    if tail.is_empty() {
                        next_value = true;
                    } else {
                        expanded.push(tail.into());
                    }
                    break;
                }
            }
        }
    }
    expanded
}
