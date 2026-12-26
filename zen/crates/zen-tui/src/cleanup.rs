//! What the panel removes when it starts: paste drafts past their keep time,
//! and, for the user's panel, old proof pictures and database copies. Anything
//! uncertain stays.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use chrono::Local;
use serde_json::Value;
use zen_inbox::attach;

use crate::input::size_text;

/// How long a proof folder rests before it goes.
const PROOF_KEEP: Duration = attach::DRAFT_KEEP;
/// Copies kept of each database.
const COPIES: usize = 5;
const BOARD_TIMEOUT: Duration = Duration::from_secs(30);

/// One thing to remove.
#[derive(Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    /// The path under `~/.cache/zen`, as the log names it.
    pub name: String,
    pub bytes: u64,
    pub age: Duration,
}

impl Item {
    pub fn line(&self) -> String {
        let days = self.age.as_secs() / 86_400;
        format!("{} {} {days}d", self.name, size_text(self.bytes))
    }
}

pub fn at_start(home: &Path, disk: bool) {
    let now = zen_inbox::store::now().with_timezone(&Local);
    let _ = attach::prune_drafts(&attach::root(home), &now);
    crate::editor::prune(&home.join(".cache/zen/cockpit"), SystemTime::now());
    if disk {
        let bin = std::env::var("ZEN_BOARD_BIN")
            .ok()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "zen-board".into());
        sweep(home, || open_tasks(&bin), SystemTime::now());
    }
}

/// The board's open tasks; None when it cannot be read whole. An empty board
/// is taken as unread too.
fn open_tasks(bin: &str) -> Option<HashSet<u64>> {
    let mut cmd = Command::new(bin);
    cmd.args(["check", "--json"]);
    let out = zen_am::run(&mut cmd, Some(BOARD_TIMEOUT)).ok()?;
    if out.code != 0 {
        return None;
    }
    let tasks: Vec<Value> = serde_json::from_str(&out.stdout).ok()?;
    let ids: Option<HashSet<u64>> = tasks.iter().map(|t| t["id"].as_u64()).collect();
    ids.filter(|i| !i.is_empty())
}

/// Removes what [`plan`] lists, one log line each; nothing without the board's
/// answer or a log to write.
fn sweep(home: &Path, board: impl FnOnce() -> Option<HashSet<u64>>, now: SystemTime) {
    let Some(open) = board() else {
        return;
    };
    let items = plan(home, &open, now);
    if items.is_empty() {
        return;
    }
    let log = OpenOptions::new()
        .append(true)
        .create(true)
        .open(home.join(".cache/zen/cleanup.log"));
    let Ok(mut log) = log else {
        return;
    };
    for item in items {
        // `remove_dir_all` removes a link, never what it points at.
        let done = match fs::symlink_metadata(&item.path) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(&item.path),
            Ok(m) if m.is_file() => fs::remove_file(&item.path),
            _ => continue,
        };
        if done.is_ok() {
            let at = Local::now().format("%Y-%m-%d %H:%M:%S");
            let _ = writeln!(log, "{at} removed {}", item.line());
        }
    }
}

pub fn plan(home: &Path, open: &HashSet<u64>, now: SystemTime) -> Vec<Item> {
    let zen = home.join(".cache/zen");
    let mut out = old_proofs(&zen.join("proof"), open, now);
    out.extend(extra_copies(&zen.join("backups"), now));
    out
}

/// The entries of a real folder; none for a link or anything unreadable.
fn entries(dir: &Path) -> Vec<(String, PathBuf, fs::Metadata)> {
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return Vec::new();
    }
    let mut out: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let meta = fs::symlink_metadata(e.path()).ok()?;
            Some((name, e.path(), meta))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The task a proof folder belongs to: `1053`, `1053-9-10`, `329-home-review`.
fn task_of(name: &str) -> Option<u64> {
    let head = name.split('-').next()?;
    let number = (1..=6).contains(&head.len()) && head.bytes().all(|b| b.is_ascii_digit());
    number.then(|| head.parse().ok())?
}

fn old_proofs(dir: &Path, open: &HashSet<u64>, now: SystemTime) -> Vec<Item> {
    let mut out = Vec::new();
    for (name, path, meta) in entries(dir) {
        let closed = task_of(&name).is_some_and(|t| !open.contains(&t));
        if !meta.is_dir() || !closed {
            continue;
        }
        let Some((newest, bytes)) = tree(&path) else {
            continue;
        };
        if let Ok(age) = now.duration_since(newest)
            && age >= PROOF_KEEP
        {
            out.push(Item {
                path,
                name: format!("proof/{name}"),
                bytes,
                age,
            });
        }
    }
    out
}

/// The latest change anywhere in a folder and the bytes of its files; None for
/// a tree holding a link or anything that is not a file or folder, or one that
/// cannot be read whole.
fn tree(dir: &Path) -> Option<(SystemTime, u64)> {
    let mut newest = fs::symlink_metadata(dir).ok()?.modified().ok()?;
    let mut bytes = 0;
    for entry in fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        let meta = fs::symlink_metadata(&path).ok()?;
        let (at, size) = if meta.is_dir() {
            tree(&path)?
        } else if meta.is_file() {
            (meta.modified().ok()?, meta.len())
        } else {
            return None;
        };
        newest = newest.max(at);
        bytes += size;
    }
    Some((newest, bytes))
}

/// The database a copy's name belongs to, and the stamp in it. Only these
/// names are copies: `<database>[-tag]-YYYYMMDD[-HHMM].db|dump`.
fn copy_of(name: &str) -> Option<(String, String)> {
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    let (stem, ext) = name.rsplit_once('.')?;
    let parts: Vec<&str> = stem.split('-').collect();
    let (rest, stamp) = match parts.as_slice() {
        [rest @ .., day, time] if digits(day, 8) && digits(time, 4) => {
            (rest, format!("{day}{time}"))
        }
        [rest @ .., day] if digits(day, 8) => (rest, format!("{day}0000")),
        _ => return None,
    };
    let database = match (rest, ext) {
        (["zen", "flow", tag @ ..], "db") if tag.len() <= 1 => "zen-flow".into(),
        (["nanduti"], "db") => "nanduti".into(),
        (["nanduti", "state"], "db") => "nanduti-state".into(),
        (["core", "local"], "dump") => "core-local".into(),
        (["core", "wt", task], "dump") if task_of(task).is_some() => format!("core-wt-{task}"),
        _ => return None,
    };
    Some((database, stamp))
}

fn extra_copies(dir: &Path, now: SystemTime) -> Vec<Item> {
    let listed = entries(dir);
    let mut by_database: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for (name, path, meta) in &listed {
        if let Some((database, stamp)) = copy_of(name)
            && meta.is_file()
            && let Ok(at) = meta.modified()
        {
            by_database
                .entry(database)
                .or_default()
                .push((stamp, at, name, path, meta.len()));
        }
    }
    let mut out = Vec::new();
    let mut push = |name: &str, path: &Path, bytes: u64, at: SystemTime| {
        out.push(Item {
            path: path.to_path_buf(),
            name: format!("backups/{name}"),
            bytes,
            age: now.duration_since(at).unwrap_or_default(),
        });
    };
    for mut copies in by_database.into_values() {
        // Newest first.
        copies.sort_by(|a, b| (&b.0, b.1, b.2).cmp(&(&a.0, a.1, a.2)));
        for (_, at, name, path, bytes) in copies.into_iter().skip(COPIES) {
            push(name, path, bytes, at);
            // Its sqlite side files are part of the copy.
            for end in ["-wal", "-shm"] {
                let side = format!("{name}{end}");
                if let Some((_, path, meta)) = listed.iter().find(|(n, ..)| *n == side)
                    && meta.is_file()
                {
                    push(&side, path, meta.len(), at);
                }
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "cleanup_tests.rs"]
mod tests;
