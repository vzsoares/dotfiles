//! Shared runtime state: the files the bash fallback and `bin/clawd-status`
//! also read. Formats and names must not change.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Seconds before a "working" state is assumed dead.
const STALE_AFTER: i64 = 180;

pub fn clawd_dir() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/tmp".into());
    Path::new(&base).join("clawd-status")
}

/// `<dir>/<name><suffix>`; the name is appended, never joined, so a session id
/// starting with `/` cannot escape the directory.
pub fn path_in(dir: &Path, name: &[u8], suffix: &str) -> PathBuf {
    let mut p = dir.as_os_str().to_owned();
    p.push("/");
    let mut n = name.to_vec();
    n.extend_from_slice(suffix.as_bytes());
    p.push(OsString::from_vec(n));
    PathBuf::from(p)
}

/// Writes through a temp file in the same directory and renames it into
/// place, so a concurrent reader never sees a torn file.
pub fn atomic_write(path: &Path, data: &[u8]) -> io::Result<()> {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = PathBuf::from(tmp);
    let res = fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(data))
        .and_then(|()| fs::rename(&tmp, path));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

pub fn mtime(path: &Path) -> Option<i64> {
    fs::metadata(path).ok().map(|m| m.mtime())
}

fn first_line(path: &Path) -> Option<Vec<u8>> {
    let data = fs::read(path).ok()?;
    let end = data.iter().position(|&b| b == b'\n').unwrap_or(data.len());
    Some(data[..end].to_vec())
}

/// `idle`, `working` or `waiting` (any other stored word passes through). A
/// "working" older than 180 s decays to idle so a missed Stop hook cannot
/// leave the sprite running forever.
pub fn get_state(dir: &Path, session: &[u8], now: i64) -> String {
    let file = path_in(dir, session, ".state");
    let st = first_line(&file)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "idle".into());
    if st == "working" && now - mtime(&file).unwrap_or(0) > STALE_AFTER {
        return "idle".into();
    }
    st
}

pub fn set_state(dir: &Path, session: &[u8], state: &str) {
    if fs::create_dir_all(dir).is_ok() {
        let _ = atomic_write(&path_in(dir, session, ".state"), state.as_bytes());
    }
}

/// Bumps and returns the per-session frame counter (mod 100000).
pub fn next_tick(dir: &Path, session: &[u8]) -> u64 {
    if !dir.is_dir() && fs::create_dir_all(dir).is_err() {
        return 0;
    }
    let file = path_in(dir, session, ".tick");
    let prev = first_line(&file)
        .and_then(|b| String::from_utf8(b).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let n = (prev + 1) % 100_000;
    let _ = atomic_write(&file, n.to_string().as_bytes());
    n
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// Every position after `"key"\s*:\s*`, mirroring the bash regexes that scan
/// raw text instead of parsing JSON.
fn after_key<'a>(hay: &'a [u8], key: &str) -> impl Iterator<Item = &'a [u8]> {
    let needle = format!("\"{key}\"").into_bytes();
    let mut from = 0;
    std::iter::from_fn(move || {
        while from + needle.len() <= hay.len() {
            let at = from;
            from += 1;
            if hay[at..].starts_with(&needle) {
                let mut rest = &hay[at + needle.len()..];
                rest = skip_space(rest);
                if let Some((&b':', tail)) = rest.split_first() {
                    return Some(skip_space(tail));
                }
            }
        }
        None
    })
}

fn skip_space(mut s: &[u8]) -> &[u8] {
    while let Some((&b, tail)) = s.split_first() {
        if !is_space(b) {
            break;
        }
        s = tail;
    }
    s
}

/// The first `"session_id": "<non-empty>"` in a hook payload, else `default`.
pub fn session_from_payload(payload: &[u8]) -> Vec<u8> {
    for rest in after_key(payload, "session_id") {
        if let Some((&b'"', tail)) = rest.split_first()
            && let Some(end) = tail.iter().position(|&b| b == b'"')
            && end > 0
        {
            return tail[..end].to_vec();
        }
    }
    b"default".to_vec()
}

/// `CLAWD_HIDDEN` wins; otherwise `"hidden": true` anywhere in the config.
pub fn hidden() -> bool {
    match std::env::var("CLAWD_HIDDEN").as_deref() {
        Ok("1" | "true" | "yes") => return true,
        Ok("0" | "false" | "no") => return false,
        _ => {}
    }
    let cfg = match std::env::var_os("CLAWD_CONFIG").filter(|v| !v.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => {
            let home = std::env::var_os("HOME").unwrap_or_default();
            Path::new(&home).join(".claude/clawd-status.json")
        }
    };
    let Ok(data) = fs::read(cfg) else {
        return false;
    };
    after_key(&data, "hidden").any(|rest| rest.starts_with(b"true"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_regex_semantics() {
        assert_eq!(session_from_payload(br#"{"session_id":"abc"}"#), b"abc");
        assert_eq!(
            session_from_payload(b"{\"session_id\" :\n \"x y\"}"),
            b"x y"
        );
        assert_eq!(session_from_payload(br#"{"session_id":""}"#), b"default");
        assert_eq!(session_from_payload(br#"{"session_id":"#), b"default");
        assert_eq!(session_from_payload(b"not json"), b"default");
        // A failed first match falls through to the next occurrence.
        assert_eq!(
            session_from_payload(br#"{"session_id":1,"session_id":"two"}"#),
            b"two"
        );
        // Raw scan: malformed JSON still yields the id.
        assert_eq!(session_from_payload(br#"{{"session_id":"m""#), b"m");
    }

    #[test]
    fn hidden_key_scan() {
        let t = |s: &str| after_key(s.as_bytes(), "hidden").any(|r| r.starts_with(b"true"));
        assert!(t("{\n  \"hidden\": true\n}"));
        assert!(!t("{\"hidden\": false}"));
        assert!(!t("{\"hid\": true}"));
    }

    #[test]
    fn path_in_never_escapes() {
        let p = path_in(Path::new("/run/c"), b"/etc/x", ".state");
        assert_eq!(p, Path::new("/run/c//etc/x.state"));
    }
}
