//! Reads an image off the system clipboard: a terminal paste carries only
//! text, so the input asks for the image itself on its paste key.

use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use zen_am::run;

const TIMEOUT: Duration = Duration::from_secs(5);

/// writes the clipboard's PNG to the file named by its argument
const OSASCRIPT: [&str; 7] = [
    "on run argv",
    "set png to (the clipboard as «class PNGf»)",
    "set fh to open for access (POSIX file (item 1 of argv)) with write permission",
    "set eof fh to 0",
    "write png to fh",
    "close access fh",
    "end run",
];

/// The clipboard image as PNG bytes; None when it holds no image or no
/// clipboard tool is installed. macOS: osascript; Linux: wl-paste under
/// Wayland, else xclip.
pub fn image() -> Option<Vec<u8>> {
    if cfg!(target_os = "macos") {
        return macos(OsStr::new("osascript"));
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && let Some(png) =
            stdout_of(Command::new("wl-paste").args(["--no-newline", "--type", "image/png"]))
    {
        return Some(png);
    }
    stdout_of(Command::new("xclip").args(["-selection", "clipboard", "-t", "image/png", "-o"]))
}

/// The clipboard's text; None when it holds none or no tool is installed.
pub fn text() -> Option<String> {
    let raw = if cfg!(target_os = "macos") {
        stdout_of(&mut Command::new("pbpaste"))
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        stdout_of(Command::new("wl-paste").arg("--no-newline"))
    } else {
        stdout_of(Command::new("xclip").args(["-selection", "clipboard", "-o"]))
    };
    raw.and_then(|b| String::from_utf8(b).ok())
}

/// Sets the terminal clipboard by OSC 52, which tmux (set-clipboard on) and
/// SSH carry through, and also pbcopy on a local Mac.
pub fn copy(s: &str) {
    let osc = format!("\x1b]52;c;{}\x07", base64(s.as_bytes()));
    let mut out = std::io::stdout();
    let _ = out.write_all(osc.as_bytes()).and_then(|()| out.flush());
    if !cfg!(target_os = "macos") || zen_inbox::client::remote() {
        return;
    }
    let child = Command::new("pbcopy")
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

fn macos(osascript: &OsStr) -> Option<Vec<u8>> {
    let tmp = std::env::temp_dir().join(format!("zen-clip-{}.png", std::process::id()));
    let mut cmd = Command::new(osascript);
    for line in OSASCRIPT {
        cmd.args(["-e", line]);
    }
    let ok = run(cmd.arg(&tmp), Some(TIMEOUT)).is_ok_and(|o| o.code == 0);
    let png = fs::read(&tmp).ok();
    let _ = fs::remove_file(&tmp);
    png.filter(|b| ok && !b.is_empty())
}

/// Raw stdout bytes (`run` decodes to a String); killed after [`TIMEOUT`],
/// as xclip can hang on an unresponsive clipboard owner.
fn stdout_of(cmd: &mut Command) -> Option<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < TIMEOUT => thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let out = reader.join().ok()?;
    (status.success() && !out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn stub(name: &str, body: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zen-tui-clip-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(fs::create_dir_all(&dir).is_ok());
        let p = dir.join(name);
        assert!(fs::write(&p, format!("#!/bin/sh\n{body}\n")).is_ok());
        assert!(fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).is_ok());
        p
    }

    #[test]
    fn macos_reads_the_file_osascript_writes() {
        let ok = stub(
            "osa-ok",
            r#"for a; do last="$a"; done; printf 'PNGDATA' > "$last""#,
        );
        assert_eq!(macos(ok.as_os_str()).as_deref(), Some(&b"PNGDATA"[..]));
        let fail = stub(
            "osa-fail",
            r#"for a; do last="$a"; done; printf 'x' > "$last"; exit 1"#,
        );
        assert_eq!(macos(fail.as_os_str()), None);
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
    }

    #[test]
    fn stdout_tool_needs_success_and_bytes() {
        let ok = stub("xclip-ok", "printf 'IMG'");
        assert_eq!(
            stdout_of(&mut Command::new(&ok)).as_deref(),
            Some(&b"IMG"[..])
        );
        let empty = stub("xclip-empty", "exit 0");
        assert_eq!(stdout_of(&mut Command::new(&empty)), None);
        let fail = stub("xclip-fail", "printf 'IMG'; exit 1");
        assert_eq!(stdout_of(&mut Command::new(&fail)), None);
        assert_eq!(stdout_of(&mut Command::new("/nonexistent/xclip")), None);
    }
}
