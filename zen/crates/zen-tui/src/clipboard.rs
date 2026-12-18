//! Reads an image off the system clipboard: a terminal paste carries only
//! text, so the input asks for the image itself on its paste key.

use std::ffi::OsStr;
use std::fs;
use std::process::Command;
use std::time::Duration;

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

fn stdout_of(cmd: &mut Command) -> Option<Vec<u8>> {
    let out = cmd.stdin(std::process::Stdio::null()).output().ok()?;
    (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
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
