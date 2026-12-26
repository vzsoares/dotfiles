//! The system clipboard. A terminal paste carries only text, so ctrl+v and an
//! empty paste ask the system for what it holds: an image, then files, then
//! text.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;

use crate::input::file_url_path;

pub const TIMEOUT: Duration = Duration::from_secs(5);
/// The most a clipboard program may write.
const MAX: usize = 16 << 20;

/// What the clipboard held: a PNG written under the read's folder, file paths,
/// or text. All empty means nothing usable.
#[derive(Debug, Default, PartialEq)]
pub struct Data {
    pub image: Option<PathBuf>,
    pub files: Vec<String>,
    pub text: String,
}

#[derive(Debug, PartialEq)]
pub enum Error {
    Timeout,
    Failed(String),
}

/// Ends a read from another thread: the program it runs is killed with its
/// whole process group.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<Mutex<Running>>);

#[derive(Debug, Default)]
struct Running {
    cancelled: bool,
    group: Option<Pid>,
}

impl Cancel {
    fn running(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn cancel(&self) {
        self.running().cancelled = true;
        self.kill();
    }

    /// Kills the running program; the read itself still answers.
    fn kill(&self) {
        if let Some(g) = self.running().group.take() {
            let _ = kill_process_group(g, Signal::KILL);
        }
    }

    pub fn cancelled(&self) -> bool {
        self.running().cancelled
    }
}

/// One read: its programs share the deadline and the cancel handle.
pub struct Read1<'a> {
    pub dir: &'a Path,
    pub cancel: &'a Cancel,
    pub until: Instant,
}

/// Reads the clipboard, writing any image under `dir`. macOS: one osascript;
/// Linux: wl-paste under Wayland, else xclip.
pub fn read(dir: &Path, cancel: &Cancel) -> Result<Data, Error> {
    let r = Read1 {
        dir,
        cancel,
        until: Instant::now() + TIMEOUT,
    };
    if cfg!(target_os = "macos") {
        return r.mac(Path::new("osascript"));
    }
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    if wayland && on_path("wl-paste") {
        return r.linux(&Tool::wl(Path::new("wl-paste")));
    }
    if on_path("xclip") {
        return r.linux(&Tool::xclip(Path::new("xclip")));
    }
    Err(Error::Failed(
        "no clipboard tool: install wl-clipboard or xclip".into(),
    ))
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// Reads the general pasteboard in the order image, files, text and prints one
/// JSON object. argv[0] is the PNG path.
const PASTEBOARD_JS: &str = r"ObjC.import('AppKit');
function run(argv) {
  var pb = $.NSPasteboard.generalPasteboard;
  var png = pb.dataForType($.NSPasteboardTypePNG);
  if (png && png.length > 0) {
    png.writeToFileAtomically($(argv[0]), true);
    return JSON.stringify({image: true});
  }
  var opts = $({NSPasteboardURLReadingFileURLsOnlyKey: true});
  var urls = pb.readObjectsForClassesOptions($([$.NSURL]), opts);
  var files = [];
  if (urls) {
    for (var i = 0; i < urls.count; i++) { files.push(ObjC.unwrap(urls.objectAtIndex(i).path)); }
  }
  if (files.length > 0) { return JSON.stringify({files: files}); }
  var s = pb.stringForType($.NSPasteboardTypeString);
  return JSON.stringify({text: s ? ObjC.unwrap(s) : ''});
}";

/// A Linux clipboard program: how it lists the types and reads one.
pub struct Tool<'a> {
    bin: &'a Path,
    list: &'static [&'static str],
    get: (&'static [&'static str], &'static [&'static str]),
}

impl<'a> Tool<'a> {
    pub fn wl(bin: &'a Path) -> Self {
        Tool {
            bin,
            list: &["--list-types"],
            get: (&["--no-newline", "--type"], &[]),
        }
    }

    pub fn xclip(bin: &'a Path) -> Self {
        Tool {
            bin,
            list: &["-selection", "clipboard", "-t", "TARGETS", "-o"],
            get: (&["-selection", "clipboard", "-t"], &["-o"]),
        }
    }
}

impl Read1<'_> {
    pub fn mac(&self, osascript: &Path) -> Result<Data, Error> {
        let png = self.dir.join("clip.png");
        let mut cmd = Command::new(osascript);
        cmd.args(["-l", "JavaScript", "-e", PASTEBOARD_JS])
            .arg(&png);
        let out = self.run(&mut cmd)?;
        let v: Value = serde_json::from_slice(out.trim_ascii())
            .map_err(|e| Error::Failed(format!("unreadable answer from osascript: {e}")))?;
        if v["image"] == Value::Bool(true) {
            return Ok(Data {
                image: Some(png),
                ..Data::default()
            });
        }
        let files = v["files"].as_array().into_iter().flatten();
        Ok(Data {
            image: None,
            files: files
                .filter_map(|f| f.as_str().map(str::to_owned))
                .collect(),
            text: v["text"].as_str().unwrap_or_default().to_owned(),
        })
    }

    pub fn linux(&self, tool: &Tool) -> Result<Data, Error> {
        let get = |typ: &str| {
            let mut cmd = Command::new(tool.bin);
            cmd.args(tool.get.0).arg(typ).args(tool.get.1);
            self.run(&mut cmd)
        };
        let types = match self.run(Command::new(tool.bin).args(tool.list)) {
            Ok(t) => t,
            Err(Error::Timeout) => return Err(Error::Timeout),
            // Both tools fail on an empty clipboard.
            Err(Error::Failed(_)) => return Ok(Data::default()),
        };
        let types = String::from_utf8_lossy(&types);
        let has = |t: &str| types.split_whitespace().any(|have| have == t);
        if has("image/png") {
            let bytes = get("image/png")?;
            if !bytes.is_empty() {
                let png = self.dir.join("clip.png");
                std::fs::write(&png, bytes).map_err(|e| Error::Failed(e.to_string()))?;
                return Ok(Data {
                    image: Some(png),
                    ..Data::default()
                });
            }
        }
        for typ in ["text/uri-list", "x-special/gnome-copied-files"] {
            if !has(typ) {
                continue;
            }
            let list = get(typ)?;
            let files: Vec<String> = String::from_utf8_lossy(&list)
                .lines()
                .filter_map(|l| file_url_path(l.trim()))
                .collect();
            if !files.is_empty() {
                return Ok(Data {
                    files,
                    ..Data::default()
                });
            }
        }
        let typ = [
            "text/plain;charset=utf-8",
            "text/plain",
            "UTF8_STRING",
            "STRING",
        ]
        .into_iter()
        .find(|t| has(t));
        let text = match typ {
            Some(t) => String::from_utf8_lossy(&get(t)?).into_owned(),
            None => String::new(),
        };
        Ok(Data {
            text,
            ..Data::default()
        })
    }

    /// The program's stdout; its process group dies at the deadline or a cancel.
    fn run(&self, cmd: &mut Command) -> Result<Vec<u8>, Error> {
        let name = Path::new(cmd.get_program())
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let (mut child, out, err) = {
            // Held across the spawn, so a cancel cannot miss the child.
            let mut running = self.cancel.running();
            if running.cancelled {
                return Err(Error::Timeout);
            }
            let mut child = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .process_group(0)
                .spawn()
                .map_err(|e| Error::Failed(format!("{name}: {e}")))?;
            running.group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
            let out = drain(child.stdout.take());
            let err = drain(child.stderr.take());
            (child, out, err)
        };
        let status = self.wait(&mut child);
        self.cancel.running().group = None;
        let left =
            |r: Receiver<Vec<u8>>| r.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
        let status = status?;
        if !status.success() {
            let why = String::from_utf8_lossy(&left(err)).into_owned();
            let why = why.trim().lines().next().unwrap_or_default();
            let code = status.code().unwrap_or(-1);
            return Err(Error::Failed(format!("{name} exited {code}: {why}")));
        }
        let out = left(out);
        if out.len() > MAX {
            return Err(Error::Failed(format!(
                "clipboard is over {} MiB",
                MAX >> 20
            )));
        }
        Ok(out)
    }

    fn wait(&self, child: &mut Child) -> Result<std::process::ExitStatus, Error> {
        loop {
            match child.try_wait() {
                Ok(Some(s)) if !self.cancel.cancelled() => return Ok(s),
                Ok(None) if Instant::now() < self.until && !self.cancel.cancelled() => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(Error::Failed(e.to_string())),
                _ => {
                    self.cancel.kill();
                    let _ = child.wait();
                    return Err(Error::Timeout);
                }
            }
        }
    }
}

/// Reads a pipe to its end, keeping one byte past [`MAX`] at most.
fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = (&mut p).take(MAX as u64 + 1).read_to_end(&mut buf);
            let _ = std::io::copy(&mut p, &mut std::io::sink());
        }
        let _ = tx.send(buf);
    });
    rx
}

/// Marks the one unit-test process that may run [`copy`].
#[cfg(test)]
const CHILD: &str = "ZEN_CLIP_CHILD";

/// Sets the terminal clipboard by OSC 52, which tmux (set-clipboard on) and
/// SSH carry through, and also pbcopy on a local Mac.
pub fn copy(s: &str) {
    // A test must reach neither the user's terminal nor their clipboard.
    #[cfg(test)]
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let osc = format!("\x1b]52;c;{}\x07", base64(s.as_bytes()));
    let mut out = std::io::stdout();
    let _ = out.write_all(osc.as_bytes()).and_then(|()| out.flush());
    if !cfg!(target_os = "macos") || zen_inbox::client::remote() {
        return;
    }
    // Without a UTF-8 locale pbcopy reads the bytes as MacRoman.
    let child = Command::new("pbcopy")
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(s.as_bytes());
        }
        let _ = child.wait();
    }
}

fn base64(b: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        for i in 0..4 {
            if i <= c.len() {
                out.push(char::from(SET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "clipboard_tests.rs"]
mod tests;
