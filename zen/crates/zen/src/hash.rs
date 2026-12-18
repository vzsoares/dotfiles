//! zen-hash: sha256 of files given as arguments, or of files picked with gum
//! (port of scripts/hash.sh). Hashing stays with `sha256sum`, picking with `gum`.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use zen_core::out::print;
use zen_core::paths::which;

pub fn run(args: Vec<OsString>) -> i32 {
    if args.first().is_some_and(|a| Path::new(a).is_file()) {
        sha256sum(&args);
        return 0;
    }
    if which("gum").is_none() {
        eprintln!("Usage: zen-hash [file ...]");
        eprintln!("       zen-hash [dir]      # interactive file picker (requires gum)");
        return 1;
    }
    let dir = args.into_iter().next().unwrap_or_else(|| ".".into());
    let mut files = Vec::new();
    find_files(Path::new(&dir), &mut files);
    let mut files: Vec<String> = files
        .iter()
        .map(|f| f.to_string_lossy().into_owned())
        .collect();
    files.sort();
    if files.is_empty() {
        gum_style(&format!("No files found in {}", dir.to_string_lossy()));
        return 1;
    }
    let picked = match gum_choose(&files) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let picked: Vec<OsString> = picked
        .lines()
        .filter(|l| !l.is_empty())
        .map(OsString::from)
        .collect();
    if picked.is_empty() {
        gum_style("No files selected.");
        return 0;
    }
    sha256sum(&picked);
    0
}

/// `sha256sum FILES | sort`: errors go to stderr and, as in the pipeline, never
/// change the exit code.
fn sha256sum(files: &[OsString]) {
    let out = match Command::new("sha256sum")
        .args(files)
        .stderr(Stdio::inherit())
        .output()
    {
        Ok(o) => o.stdout,
        Err(e) => {
            eprintln!("zen-hash: sha256sum: {e}");
            return;
        }
    };
    let text = String::from_utf8_lossy(&out);
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    print(&lines.iter().map(|l| format!("{l}\n")).collect::<String>());
}

/// `find DIR -type f`: regular files, symlinks not followed (not even DIR).
fn find_files(path: &Path, out: &mut Vec<PathBuf>) {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => return find_error(path, &e),
    };
    if meta.is_file() {
        out.push(path.to_path_buf());
    } else if meta.is_dir() {
        match fs::read_dir(path) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    find_files(&path.join(entry.file_name()), out);
                }
            }
            Err(e) => find_error(path, &e),
        }
    }
}

fn find_error(path: &Path, e: &std::io::Error) {
    eprintln!("find: {}: {e}", path.display());
}

fn gum_style(msg: &str) {
    let _ = Command::new("gum")
        .args([
            OsStr::new("style"),
            "--foreground".as_ref(),
            "196".as_ref(),
            msg.as_ref(),
        ])
        .status();
}

/// The picked lines, or the exit code gum failed with (a cancel ends the run).
fn gum_choose(files: &[String]) -> Result<String, i32> {
    let mut child = Command::new("gum")
        .args(["choose", "--no-limit", "--header", "Pick files to hash:"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| {
            eprintln!("zen-hash: gum: {e}");
            127
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{}\n", files.join("\n")).as_bytes());
    }
    let out = child.wait_with_output().map_err(|_| 1)?;
    if !out.status.success() {
        return Err(out.status.code().unwrap_or(1));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
