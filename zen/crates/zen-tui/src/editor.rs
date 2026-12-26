//! ctrl+g: a box's text in the user's editor, in a tmux popup or with the panel
//! suspended. The temp file holds what the user typed: 0600, removed on return.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use zen_inbox::attach;

/// Starts the temp files' names.
const PREFIX: &str = "edit-";
/// What a panel that died left behind goes after this.
const KEEP: Duration = Duration::from_secs(86_400);
/// Starts the names of saves no box took.
const KEPT: &str = "kept-";
/// Their config would hard-wrap the message, and keep copies of it.
const VIM_SET: &str = "setlocal textwidth=0 wrapmargin=0 noswapfile noundofile";
/// The popup's server has its own environment: these follow the panel's.
const FORWARD: [&str; 6] = [
    "PATH",
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
];

/// What came back.
#[derive(Debug, PartialEq)]
pub enum Edited {
    Saved(String),
    Same,
    /// Why the text stays as it was.
    Failed(String),
    /// The editor died after a save: the text stays, and the save is in `file`.
    Kept {
        why: String,
        file: PathBuf,
    },
}

/// `$VISUAL`, else `$EDITOR`, else nvim.
pub fn command() -> String {
    ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "nvim".into())
}

/// The files of one edit; they go when it ends, however it ends.
struct Temp {
    text: PathBuf,
    status: PathBuf,
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.text);
        let _ = fs::remove_file(&self.status);
    }
}

impl Temp {
    fn write(dir: &Path, content: &str) -> io::Result<Temp> {
        static N: AtomicU64 = AtomicU64::new(0);
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let name = format!(
            "{PREFIX}{}-{}-{}",
            std::process::id(),
            now.map_or(0, |d| d.as_nanos()),
            N.fetch_add(1, Ordering::Relaxed)
        );
        let temp = Temp {
            text: dir.join(format!("{name}.md")),
            status: dir.join(format!("{name}.status")),
        };
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp.text)?;
        // The editor's final newline, which reading takes off again.
        if !content.is_empty() {
            file.write_all(content.as_bytes())?;
            file.write_all(b"\n")?;
        }
        Ok(temp)
    }

    fn read(&self, was: &str) -> Edited {
        let bytes = match fs::read(&self.text) {
            Ok(b) => b,
            Err(e) => return Edited::Failed(format!("cannot read the edited file ({e})")),
        };
        let mut saved = String::from_utf8_lossy(&bytes).into_owned();
        if saved.ends_with('\n') {
            saved.pop();
        }
        if saved == was {
            Edited::Same
        } else {
            Edited::Saved(saved)
        }
    }
}

impl Temp {
    /// The editor did not end by itself, so what it saved was not given up.
    fn died(&self, why: &str, was: &str) -> Edited {
        let why = why.to_owned();
        if !matches!(self.read(was), Edited::Saved(s) if !s.is_empty()) {
            return Edited::Failed(why);
        }
        let name = self.text.file_name().unwrap_or_default().to_string_lossy();
        let file = self.text.with_file_name(name.replacen(PREFIX, KEPT, 1));
        match fs::rename(&self.text, &file) {
            Ok(()) => Edited::Kept { why, file },
            Err(_) => Edited::Failed(why),
        }
    }

    /// What an editor that ended with `code` left; a shell reports a signal
    /// as 128 and up, or as no code at all.
    fn ended(&self, code: Option<i32>, was: &str) -> Edited {
        match code {
            Some(0) => self.read(was),
            Some(n) if n <= 128 => Edited::Failed(format!("the editor exited {n}")),
            _ => self.died("the editor was killed", was),
        }
    }
}

/// The arguments the editor gets: the file, after the vim settings.
fn arguments(editor: &str, file: &Path) -> Vec<String> {
    let program = editor.split_whitespace().next().unwrap_or_default();
    let name = Path::new(program).file_name().and_then(|n| n.to_str());
    let mut args = Vec::new();
    if matches!(name, Some("vi" | "vim" | "nvim" | "gvim" | "mvim")) {
        args.extend(["-c".to_owned(), VIM_SET.to_owned()]);
    }
    args.push(file.display().to_string());
    args
}

/// Runs `editor` on `content`. `popup` tries a tmux popup first; `terminal`
/// runs a command with the panel out of the way.
pub fn edit(
    content: &str,
    dir: &Path,
    editor: &str,
    popup: bool,
    terminal: &mut dyn FnMut(&mut Command) -> io::Result<ExitStatus>,
) -> Edited {
    let temp = match Temp::write(dir, content) {
        Ok(t) => t,
        Err(e) => return Edited::Failed(format!("cannot write the temp file ({e})")),
    };
    let args = arguments(editor, &temp.text);
    if popup && let Some(done) = in_popup(editor, &args, &temp, content) {
        return done;
    }
    // As git does: the editor may carry arguments of its own.
    let mut cmd = Command::new("sh");
    cmd.args(["-c", &format!("{editor} \"$@\""), "zen-edit"]);
    cmd.args(&args);
    match terminal(&mut cmd) {
        Err(e) => Edited::Failed(format!("cannot run the editor ({e})")),
        Ok(s) => temp.ended(s.code(), content),
    }
}

/// None when no popup could open, so the editor never ran.
fn in_popup(editor: &str, args: &[String], temp: &Temp, content: &str) -> Option<Edited> {
    let mut run = vec!["env".to_owned()];
    for name in FORWARD {
        if let Ok(v) = std::env::var(name) {
            run.push(format!("{name}={v}"));
        }
    }
    let script = format!("s=$1; shift; echo >\"$s\"; {editor} \"$@\"; echo $? >\"$s\"");
    run.extend([
        "sh".to_owned(),
        "-c".to_owned(),
        script,
        "zen-edit".to_owned(),
    ]);
    run.push(temp.status.display().to_string());
    run.extend_from_slice(args);
    let argv = zen_inbox::client::popup_command(&run).ok()?;
    let (program, rest) = argv.split_first()?;
    let out = Command::new(program)
        .args(rest)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let Ok(status) = fs::read_to_string(&temp.status) else {
        // tmux says nothing when a popup is already up.
        return out
            .status
            .success()
            .then(|| Edited::Failed("the editor popup did not open".into()));
    };
    Some(match status.trim().parse::<i32>() {
        Ok(code) => temp.ended(Some(code), content),
        Err(_) => temp.died("the editor closed before it finished", content),
    })
}

/// Removes the temp files of panels that died with an editor open, and old
/// kept saves.
pub fn prune(dir: &Path, now: SystemTime) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let keep = if name.starts_with(PREFIX) {
            KEEP
        } else if name.starts_with(KEPT) {
            attach::DRAFT_KEEP
        } else {
            continue;
        };
        let age = entry.metadata().and_then(|m| m.modified());
        if age.is_ok_and(|t| now.duration_since(t).is_ok_and(|a| a > keep)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_vim_is_told_not_to_wrap() {
        let file = Path::new("/tmp/a.md");
        for vim in ["nvim", "/usr/bin/vim -u NONE", "vi"] {
            assert_eq!(arguments(vim, file), ["-c", VIM_SET, "/tmp/a.md"], "{vim}");
        }
        for other in ["nano", "code -w", "emacsclient -nw", ""] {
            assert_eq!(arguments(other, file), ["/tmp/a.md"], "{other}");
        }
    }

    #[test]
    fn only_old_edit_files_are_pruned() {
        let dir = std::env::temp_dir().join(format!("zen-tui-prune-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(fs::create_dir_all(&dir).is_ok());
        for name in ["edit-1.md", "edit-1.status", "kept-2.md", "message-1.md"] {
            assert!(fs::write(dir.join(name), "x").is_ok());
        }
        let left = || fs::read_dir(&dir).map_or(0, Iterator::count);
        prune(&dir, SystemTime::now());
        assert_eq!(left(), 4);
        prune(&dir, SystemTime::now() + KEEP * 2);
        assert_eq!(left(), 2);
        prune(&dir, SystemTime::now() + attach::DRAFT_KEEP * 2);
        assert_eq!(left(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
