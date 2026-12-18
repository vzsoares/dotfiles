//! Branch and dirty flag, cached per cwd. A warm tick forks nothing; a refresh
//! reads `HEAD` itself and forks git only for dirty (and a detached sha).

use crate::state;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// FNV-1a of the cwd's characters (low byte each), as the bash script keys it.
pub fn cache_key(cwd: &str) -> u32 {
    cwd.chars().fold(2_166_136_261u32, |h, c| {
        (h ^ (c as u32 & 255)).wrapping_mul(16_777_619)
    })
}

/// The cached `(branch, dirty)` if fresh (under 3 s old), else recomputed and
/// stored.
pub fn cached(dir: &Path, cwd: &str, now: i64) -> (String, bool) {
    let file = state::path_in(dir, format!("git-{}", cache_key(cwd)).as_bytes(), "");
    if let Some(m) = state::mtime(&file)
        && (0..3).contains(&(now - m))
        && let Ok(text) = fs::read_to_string(&file)
    {
        return parse_cache(&text);
    }
    let branch = branch(cwd);
    let dirty = !branch.is_empty() && is_dirty(cwd);
    let _ = fs::create_dir_all(dir);
    let line = format!("{branch}\t{}\n", if dirty { "1" } else { "" });
    let _ = state::atomic_write(&file, line.as_bytes());
    (branch, dirty)
}

fn parse_cache(text: &str) -> (String, bool) {
    let line = text.lines().next().unwrap_or("");
    let line = line.trim_start_matches('\t');
    match line.split_once('\t') {
        Some((b, d)) => (b.to_owned(), !d.trim_matches('\t').is_empty()),
        None => (line.to_owned(), false),
    }
}

fn git(cwd: &str, args: &[&str]) -> Option<std::process::Output> {
    Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
}

fn via_git(cwd: &str) -> String {
    for args in [
        &["symbolic-ref", "--short", "HEAD"][..],
        &["rev-parse", "--short", "HEAD"],
    ] {
        if let Some(out) = git(cwd, args).filter(|o| o.status.success()) {
            return String::from_utf8_lossy(&out.stdout)
                .trim_end_matches('\n')
                .to_owned();
        }
    }
    String::new()
}

fn is_dirty(cwd: &str) -> bool {
    ["diff", "diff --cached"].iter().any(|a| {
        let mut args: Vec<&str> = a.split(' ').collect();
        args.push("--quiet");
        git(cwd, &args).is_some_and(|o| !o.status.success())
    })
}

/// The git directory for `start`, following a `.git` file (worktrees).
fn git_dir(start: &Path) -> Option<PathBuf> {
    for dir in start.ancestors() {
        let dot = dir.join(".git");
        let Ok(meta) = fs::metadata(&dot) else {
            continue;
        };
        if meta.is_dir() {
            return Some(dot);
        }
        let text = fs::read_to_string(&dot).ok()?;
        let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
        return Some(dir.join(target));
    }
    None
}

fn branch(cwd: &str) -> String {
    let Ok(real) = fs::canonicalize(cwd) else {
        return String::new();
    };
    let Some(gd) = git_dir(&real) else {
        return String::new();
    };
    let Ok(head) = fs::read_to_string(gd.join("HEAD")) else {
        return via_git(cwd);
    };
    let head = head.trim_end_matches('\n');
    if let Some(name) = head.strip_prefix("ref: refs/heads/")
        && !name.is_empty()
        && name != ".invalid"
    {
        return name.to_owned();
    }
    let detached = matches!(head.len(), 40 | 64) && head.bytes().all(|b| b.is_ascii_hexdigit());
    if detached {
        return git(cwd, &["rev-parse", "--short", "HEAD"])
            .filter(|o| o.status.success())
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .trim_end_matches('\n')
                    .to_owned()
            })
            .unwrap_or_default();
    }
    via_git(cwd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_matches_bash_for_ascii() {
        assert_eq!(cache_key(""), 2_166_136_261);
        // `a`: (2166136261 ^ 97) * 16777619 mod 2^32
        assert_eq!(cache_key("a"), 0xe40c292c);
    }

    #[test]
    fn cache_line_parsing() {
        assert_eq!(parse_cache("main\t1\n"), ("main".into(), true));
        assert_eq!(parse_cache("main\t\n"), ("main".into(), false));
        assert_eq!(parse_cache("\t\n"), (String::new(), false));
        assert_eq!(parse_cache(""), (String::new(), false));
    }

    #[test]
    fn head_and_gitfile_resolution() {
        let t = std::env::temp_dir().join(format!("clawd-git-{}", std::process::id()));
        let repo = t.join("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        assert_eq!(branch(repo.to_str().unwrap()), "feature/x");

        let wt = t.join("wt/deep");
        let wgd = repo.join(".git/worktrees/wt");
        fs::create_dir_all(&wgd).unwrap();
        fs::create_dir_all(&wt).unwrap();
        fs::write(wgd.join("HEAD"), "ref: refs/heads/wt-branch\n").unwrap();
        fs::write(t.join("wt/.git"), format!("gitdir: {}\n", wgd.display())).unwrap();
        assert_eq!(branch(wt.to_str().unwrap()), "wt-branch");

        assert_eq!(branch(t.to_str().unwrap()), "");
        fs::remove_dir_all(&t).unwrap();
    }
}
