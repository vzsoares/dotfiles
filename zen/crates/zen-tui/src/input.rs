//! What the chief chat input inserts for a paste, and what it sends.
//!
//! A big paste goes in as a `[Pasted text #N +L lines]` chip and [`Input::expand`]
//! puts the pasted bytes back on send. An image (clipboard bytes, or a dropped
//! file path) is saved under the cache dir and goes in as `[Image #N: <path>]`,
//! which stays in the message so chief can Read the file. [`fit`] turns a body
//! over the send budget into a file and a pointer line.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zen_core::paths;

/// A paste longer than this, in bytes or lines, becomes a chip.
pub const CHIP_BYTES: usize = 800;
pub const CHIP_LINES: usize = 3;

/// Room left under the send limit for the late "(written … ago)" note.
pub const SEND_MARGIN: usize = 200;

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

/// Where the input saves images and spilled messages.
pub fn cache_dir() -> PathBuf {
    paths::home().join(".cache/zen/cockpit")
}

/// The body budget of a chief chat: agent-manager's `limit` less the margin
/// and the `[#task title] ` header the chat gains.
pub fn chat_budget(limit: usize, header_len: usize) -> usize {
    limit.saturating_sub(SEND_MARGIN + header_len)
}

/// One message being written: the chips pasted into it and the next `#N`.
#[derive(Debug)]
pub struct Input {
    dir: PathBuf,
    next: u32,
    pastes: Vec<(String, String)>,
    images: Vec<String>,
}

impl Input {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            next: 0,
            pastes: Vec::new(),
            images: Vec::new(),
        }
    }

    /// The text a paste inserts at the cursor: an image pointer for a dropped
    /// image path, a chip for a big paste, else the paste itself.
    pub fn paste(&mut self, text: &str) -> io::Result<String> {
        if let Some(src) = dropped_image(text) {
            let ext = extension(&src).unwrap_or_default();
            let bytes = fs::read(&src)?;
            return self.save_image(&bytes, &ext);
        }
        let lines = line_count(text);
        if text.len() <= CHIP_BYTES && lines <= CHIP_LINES {
            return Ok(text.to_owned());
        }
        self.next += 1;
        let label = format!("[Pasted text #{} +{lines} lines]", self.next);
        self.pastes.push((label.clone(), text.to_owned()));
        Ok(label)
    }

    /// The pointer for clipboard image bytes; InvalidData when they are not
    /// a PNG, JPEG, GIF or WebP image.
    pub fn paste_image(&mut self, bytes: &[u8]) -> io::Result<String> {
        let ext = image_kind(bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not an image"))?;
        self.save_image(bytes, ext)
    }

    fn save_image(&mut self, bytes: &[u8], ext: &str) -> io::Result<String> {
        self.next += 1;
        let path = save(&self.dir, &format!("image-{}", self.next), ext, bytes)?;
        let pointer = format!("[Image #{}: {}]", self.next, path.display());
        self.images.push(pointer.clone());
        Ok(pointer)
    }

    /// `text` with each chip label replaced by its pasted bytes. A label the
    /// user edited no longer matches and stays as typed.
    pub fn expand(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        loop {
            let first = self
                .pastes
                .iter()
                .filter_map(|(label, body)| rest.find(label.as_str()).map(|at| (at, label, body)))
                .min_by_key(|(at, _, _)| *at);
            let Some((at, label, body)) = first else {
                out.push_str(rest);
                return out;
            };
            out.push_str(&rest[..at]);
            out.push_str(body);
            rest = &rest[at + label.len()..];
        }
    }

    /// The length of the chip or image pointer that ends `text`, so one
    /// backspace takes it whole.
    pub fn label_before(&self, text: &str) -> Option<usize> {
        self.pastes
            .iter()
            .map(|(label, _)| label)
            .chain(&self.images)
            .find(|l| text.ends_with(l.as_str()))
            .map(String::len)
    }

    /// Forgets the chips once their message is sent; numbering restarts.
    pub fn clear(&mut self) {
        self.next = 0;
        self.pastes.clear();
        self.images.clear();
    }
}

/// `body` when it fits `budget` bytes, else a pointer to a file under `dir`
/// holding it byte for byte; InvalidInput when even the pointer does not fit.
pub fn fit(body: &str, budget: usize, dir: &Path) -> io::Result<String> {
    if body.len() <= budget {
        return Ok(body.to_owned());
    }
    let path = save(dir, "message", "txt", body.as_bytes())?;
    let ptr = format!(
        "[Long message: {} ({} bytes, over the {budget} byte send limit). Read the file for the full text.]",
        path.display(),
        body.len()
    );
    if ptr.len() > budget {
        let _ = fs::remove_file(&path);
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the send limit is too small even for a file pointer",
        ));
    }
    Ok(ptr)
}

/// Like `str::lines().count()`, but a lone `\r` also breaks a line: terminals
/// often send pasted newlines as CR.
fn line_count(text: &str) -> usize {
    let b = text.as_bytes();
    let breaks = b
        .iter()
        .enumerate()
        .filter(|&(i, &c)| c == b'\n' || (c == b'\r' && b.get(i + 1) != Some(&b'\n')))
        .count();
    let open_tail = b.last().is_some_and(|&c| c != b'\n' && c != b'\r');
    breaks + usize::from(open_tail)
}

/// Writes `bytes` to a new `<stem>-<unix ms>-<pid>[-k].<ext>` under `dir`;
/// never overwrites, and removes a file it failed to finish.
fn save(dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let base = format!("{stem}-{ms}-{}", std::process::id());
    for k in 0..100 {
        let name = if k == 0 {
            format!("{base}.{ext}")
        } else {
            format!("{base}-{k}.{ext}")
        };
        let path = dir.join(name);
        let mut f = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        return Ok(path.canonicalize().unwrap_or(path));
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free file name",
    ))
}

fn image_kind(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if b.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("gif")
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn extension(p: &Path) -> Option<String> {
    p.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// The image file a paste names, as terminals drop it: one line, maybe
/// quoted, backslash-escaped or a `file://` URL, `~/` expanded.
fn dropped_image(text: &str) -> Option<PathBuf> {
    let t = text.trim();
    if t.is_empty() || t.contains(['\n', '\r']) {
        return None;
    }
    let unquoted = ['\'', '"']
        .iter()
        .find_map(|&q| t.strip_prefix(q).and_then(|s| s.strip_suffix(q)));
    let raw = match (unquoted, t.strip_prefix("file://")) {
        (Some(s), _) => s.to_owned(),
        (None, Some(url)) => percent_decode(url)?,
        (None, None) => unescape(t),
    };
    let path = match raw.strip_prefix("~/") {
        Some(rest) => paths::home().join(rest),
        None => PathBuf::from(raw),
    };
    let ok = path.is_absolute()
        && extension(&path).is_some_and(|e| IMAGE_EXTS.contains(&e.as_str()))
        && path.is_file();
    ok.then_some(path)
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            _ => out.push(c),
        }
    }
    out
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRfake";

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zen-tui-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    /// The path inside an `[Image #N: <path>]` pointer.
    fn pointer_path(pointer: &str, n: u32) -> PathBuf {
        let prefix = format!("[Image #{n}: ");
        let inner = pointer
            .strip_prefix(prefix.as_str())
            .and_then(|s| s.strip_suffix(']'));
        assert!(inner.is_some(), "not an image pointer: {pointer}");
        PathBuf::from(inner.unwrap_or_default())
    }

    #[test]
    fn small_paste_goes_in_as_typed() {
        let mut inp = Input::new(tmp("small"));
        assert_eq!(inp.paste("a\nb\nc").ok().as_deref(), Some("a\nb\nc"));
        assert_eq!(inp.expand("x a\nb\nc"), "x a\nb\nc");
    }

    #[test]
    fn chip_expands_to_the_exact_pasted_bytes() {
        let mut inp = Input::new(tmp("chip"));
        let big = "line one\r\n\ttabbed  \n\n[Pasted text #2 +1 lines]\nünïcode ✓\n".repeat(40);
        let lines = big.lines().count();
        let chip = inp.paste(&big).unwrap_or_default();
        assert_eq!(chip, format!("[Pasted text #1 +{lines} lines]"));
        let wide = "w".repeat(CHIP_BYTES + 1);
        let chip2 = inp.paste(&wide).unwrap_or_default();
        assert_eq!(chip2, "[Pasted text #2 +1 lines]");

        let typed = format!("see {chip} and {chip2}, {chip} again");
        let sent = inp.expand(&typed);
        assert_eq!(sent, format!("see {big} and {wide}, {big} again"));
        assert_eq!(
            inp.expand("[Pasted text #1 +3 line"),
            "[Pasted text #1 +3 line"
        );

        inp.clear();
        assert_eq!(inp.expand(&chip), chip);
        assert_eq!(
            inp.paste(&wide).unwrap_or_default(),
            "[Pasted text #1 +1 lines]"
        );
    }

    #[test]
    fn clipboard_image_is_saved_and_pointed_at() {
        let dir = tmp("clip");
        let mut inp = Input::new(dir.clone());
        let ptr = inp.paste_image(PNG).unwrap_or_default();
        let path = pointer_path(&ptr, 1);
        assert!(path.starts_with(dir.canonicalize().unwrap_or(dir)));
        assert_eq!(extension(&path).as_deref(), Some("png"));
        assert_eq!(fs::read(&path).ok().as_deref(), Some(PNG));
        assert_eq!(inp.expand(&ptr), ptr);

        let again = pointer_path(&inp.paste_image(PNG).unwrap_or_default(), 2);
        assert_ne!(again, path);
        assert!(inp.paste_image(b"plain text").is_err());
    }

    #[test]
    fn dropped_path_is_copied_and_pointed_at() {
        let dir = tmp("drop");
        let src_dir = tmp("drop-src").join("my shots");
        assert!(fs::create_dir_all(&src_dir).is_ok());
        let src = src_dir.join("Shot 1.PNG");
        assert!(fs::write(&src, PNG).is_ok());
        let s = src.display().to_string();
        let drops = [
            s.clone(),
            format!("  '{s}'\n"),
            format!("\"{s}\""),
            s.replace(' ', "\\ "),
            format!("file://{}", s.replace(' ', "%20")),
        ];
        let mut inp = Input::new(dir);
        for (i, drop) in drops.iter().enumerate() {
            let n = u32::try_from(i + 1).unwrap_or(u32::MAX);
            let ptr = inp.paste(drop).unwrap_or_default();
            let path = pointer_path(&ptr, n);
            assert_ne!(path, src, "{drop}: the image is copied, not referenced");
            assert_eq!(fs::read(&path).ok().as_deref(), Some(PNG), "{drop}");
        }
        assert!(fs::remove_file(&src).is_ok());
        let missing = inp.paste(&s).unwrap_or_default();
        assert_eq!(missing, s, "a path to no file pastes as text");
        let not_image = "/etc/hosts";
        assert_eq!(inp.paste(not_image).unwrap_or_default(), not_image);
    }

    #[test]
    fn over_cap_message_spills_to_a_file_with_the_same_bytes() {
        let dir = tmp("spill");
        let fits = "x".repeat(100);
        assert_eq!(fit(&fits, 100, &dir).unwrap_or_default(), fits);
        assert!(!dir.exists(), "a message that fits writes nothing");

        let body = "über ✓\n".repeat(2000);
        let budget = chat_budget(8000, 30);
        assert_eq!(budget, 7770);
        let ptr = fit(&body, budget, &dir).unwrap_or_default();
        assert!(ptr.len() <= budget, "{ptr}");
        let path = ptr
            .strip_prefix("[Long message: ")
            .and_then(|s| s.split(" (").next())
            .map(PathBuf::from)
            .unwrap_or_default();
        assert!(path.starts_with(dir.canonicalize().unwrap_or(dir)));
        assert_eq!(fs::read(&path).ok(), Some(body.into_bytes()));
        assert!(ptr.contains(&format!("over the {budget} byte send limit")));
    }

    #[test]
    fn chips_then_spill_carries_the_expanded_text() {
        let dir = tmp("chip-spill");
        let mut inp = Input::new(dir.clone());
        let big = "0123456789\n".repeat(1000);
        let chip = inp.paste(&big).unwrap_or_default();
        let body = inp.expand(&format!("look: {chip}"));
        let ptr = fit(&body, 8000, &dir).unwrap_or_default();
        let path = ptr
            .strip_prefix("[Long message: ")
            .and_then(|s| s.split(" (").next())
            .unwrap_or_default();
        assert_eq!(fs::read_to_string(path).ok(), Some(format!("look: {big}")));
    }

    #[test]
    fn save_never_overwrites() {
        let dir = tmp("collide");
        let a = save(&dir, "same", "txt", b"a").unwrap_or_default();
        let b = save(&dir, "same", "txt", b"b").unwrap_or_default();
        assert_ne!(a, b);
        assert_eq!(fs::read(&a).ok().as_deref(), Some(&b"a"[..]));
        assert_eq!(fs::read(&b).ok().as_deref(), Some(&b"b"[..]));
    }

    #[test]
    fn cr_breaks_count_as_lines() {
        assert_eq!(line_count(""), 0);
        assert_eq!(line_count("a"), 1);
        assert_eq!(line_count("a\r\nb\n"), 2);
        assert_eq!(line_count("a\rb\rc\rd"), 4);
        let mut inp = Input::new(tmp("cr"));
        assert_eq!(
            inp.paste("a\rb\rc\rd").unwrap_or_default(),
            "[Pasted text #1 +4 lines]"
        );
    }

    #[test]
    fn pointer_over_budget_is_refused() {
        let dir = tmp("tiny");
        assert!(fit(&"x".repeat(50), 40, &dir).is_err());
        let left = fs::read_dir(&dir).map_or(0, |d| d.count());
        assert_eq!(left, 0, "the spilled file is removed");
    }

    #[test]
    fn percent_decode_rejects_bad_escapes() {
        assert_eq!(percent_decode("/a%20b").as_deref(), Some("/a b"));
        assert_eq!(percent_decode("/a%2"), None);
        assert_eq!(percent_decode("/a%zz"), None);
    }
}
