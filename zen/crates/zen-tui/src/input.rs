//! What a text box inserts for a paste, and what it sends.
//!
//! A big paste goes in as a `[Pasted text #N +L lines]` chip and [`Input::expand`]
//! puts the pasted bytes back on send. Pasted files are copied into the message's
//! draft folder and go in as `[Image #N: name · size]` chips, sent as
//! `[Attached: <path> (size)]` lines. [`fit`] turns a body over the send budget
//! into a file and a pointer line.

use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, TimeZone};
use nanduti_vim::Register;
use zen_core::paths;
use zen_inbox::attach;

/// A paste longer than this, in bytes or lines, becomes a chip.
pub const CHIP_BYTES: usize = 800;
pub const CHIP_LINES: usize = 3;

/// Room left under the send limit for the late "(written … ago)" note.
pub const SEND_MARGIN: usize = 200;

/// The most paths one paste may name.
const MAX_PASTED: usize = 64;
/// The longest file name a chip shows.
const LABEL_NAME: usize = 48;
/// Stands around an expanded chip until its line is split.
const MARK: char = '\0';

/// Where spilled messages are saved.
pub fn cache_dir() -> PathBuf {
    paths::home().join(".cache/zen/cockpit")
}

/// The body budget of a chief chat: agent-manager's `limit` less the margin
/// and the `[#task title] ` header the chat gains.
pub fn chat_budget(limit: usize, header_len: usize) -> usize {
    limit.saturating_sub(SEND_MARGIN + header_len)
}

/// A pasted file's copy, `kept` once its message left, so the receiver can
/// read it. Boxes and registers share it.
#[derive(Debug)]
struct FileCopy {
    path: PathBuf,
    kept: Cell<bool>,
}

/// Lets go of a copy: the last holder removes one no message names, and its
/// folder once empty.
fn release(copy: Rc<FileCopy>) {
    if let Some(c) = Rc::into_inner(copy)
        && !c.kept.get()
    {
        let _ = fs::remove_file(&c.path);
        if let Some(dir) = c.path.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

/// One pasted file.
#[derive(Clone, Debug)]
struct FileChip {
    label: String,
    copy: Rc<FileCopy>,
    bytes: u64,
    /// Put back from a saved message, which still names the copy.
    saved: bool,
}

/// One message being written: the chips pasted into it and the next `#N`.
#[derive(Debug)]
pub struct Input {
    /// The attach folder that holds the draft folders.
    root: PathBuf,
    next: u32,
    pastes: Vec<(String, String)>,
    draft: Option<PathBuf>,
    files: Vec<FileChip>,
    /// Saved copies removed from the box, to go once it is saved again.
    dropped: Vec<PathBuf>,
    /// Whether a removed chip's copy stays until the message is sent or left,
    /// so an undo can bring it back.
    lazy: bool,
    /// Names this message: its labels mean nothing in another.
    id: u64,
}

/// A register's text and what its chips stand for.
#[derive(Clone, Debug)]
struct Held {
    reg: Register,
    from: u64,
    pastes: Vec<(String, String)>,
    files: Vec<FileChip>,
}

impl Held {
    fn release(self) {
        for f in self.files {
            release(f.copy);
        }
    }
}

/// The vim registers every box of the panel shares.
#[derive(Debug, Default)]
pub struct Registers {
    own: Option<Held>,
    /// What a box last put on the system clipboard, as the text that went out.
    clip: Option<(String, Held)>,
}

/// Which of the [`Registers`] to put.
#[derive(Clone, Copy, PartialEq)]
pub enum Which {
    Own,
    Clip,
}

impl Registers {
    /// Whether `text`, read off the clipboard, is what a box put there with
    /// files in it: the register then carries the files themselves.
    pub fn is_clip(&self, text: &str) -> bool {
        let trim = |t: &str| {
            t.replace("\r\n", "\n")
                .replace('\r', "\n")
                .trim_end()
                .to_owned()
        };
        self.clip
            .as_ref()
            .is_some_and(|(out, held)| !held.files.is_empty() && trim(out) == trim(text))
    }

    fn held(&mut self, which: Which) -> Option<&mut Held> {
        match which {
            Which::Own => self.own.as_mut(),
            Which::Clip => self.clip.as_mut().map(|(_, h)| h),
        }
    }
}

fn next_id() -> u64 {
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

impl Input {
    pub fn new(root: PathBuf) -> Self {
        Self {
            lazy: false,
            id: next_id(),
            root,
            next: 0,
            pastes: Vec::new(),
            draft: None,
            files: Vec::new(),
            dropped: Vec::new(),
        }
    }

    /// The text a paste inserts at the cursor: a chip for a big paste, else
    /// the paste itself.
    pub fn paste(&mut self, text: &str) -> String {
        let lines = line_count(text);
        if text.len() <= CHIP_BYTES && lines <= CHIP_LINES {
            return text.to_owned();
        }
        self.chip(text)
    }

    fn chip(&mut self, text: &str) -> String {
        let lines = line_count(text);
        self.next += 1;
        let noun = if lines == 1 { "line" } else { "lines" };
        let label = format!("[Pasted text #{} +{lines} {noun}]", self.next);
        self.pastes.push((label.clone(), text.to_owned()));
        label
    }

    /// Copies files into the message's draft folder and returns what to
    /// insert for them. `text` is the box as it stands, whose `[Attached:`
    /// lines count against the file cap. A refusal copies and inserts nothing.
    pub fn attach<Tz: TimeZone>(
        &mut self,
        paths: &[String],
        text: &str,
        now: &DateTime<Tz>,
    ) -> Result<String, String>
    where
        Tz::Offset: std::fmt::Display,
    {
        let labels = self.attach_all(paths, text, now)?;
        Ok(labels.iter().map(|l| format!("{l} ")).collect())
    }

    /// [`Input::attach`], returning each file's label.
    fn attach_all<Tz: TimeZone>(
        &mut self,
        paths: &[String],
        text: &str,
        now: &DateTime<Tz>,
    ) -> Result<Vec<String>, String>
    where
        Tz::Offset: std::fmt::Display,
    {
        let mut have = match &self.draft {
            // The folder still holds the copies of removed chips.
            Some(_) if self.lazy => self.in_text(text),
            Some(d) => attach::used(d).map_err(|e| e.to_string())?,
            None => attach::Usage::default(),
        };
        have.count += text.matches("[Attached: ").count();
        let mut files = attach::resolve(paths, None, have).map_err(|r| r.to_string())?;
        for f in &mut files {
            f.name = clean_name(&f.name);
        }
        let dir = match &self.draft {
            Some(d) => d.clone(),
            None => attach::new_draft(&self.root, now).map_err(|e| e.to_string())?,
        };
        let stored = match attach::copy(&dir, &files) {
            Ok(s) => s,
            Err(e) => {
                if self.files.is_empty() {
                    let _ = fs::remove_dir(&dir);
                }
                return Err(match e {
                    attach::CopyError::Refused(r) => r.to_string(),
                    attach::CopyError::Io(why) => why,
                });
            }
        };
        self.draft = Some(dir);
        let mut out = Vec::new();
        for s in stored {
            let label = self.new_label(&s.name, s.bytes);
            out.push(label.clone());
            self.files.push(FileChip {
                label,
                copy: Rc::new(FileCopy {
                    path: s.path,
                    kept: Cell::new(false),
                }),
                bytes: s.bytes,
                saved: false,
            });
        }
        Ok(out)
    }

    fn in_text(&self, text: &str) -> attach::Usage {
        let mut have = attach::Usage::default();
        for f in self.files.iter().filter(|f| text.contains(&f.label)) {
            have.count += 1;
            have.bytes += f.bytes;
        }
        have
    }

    pub fn set_lazy(&mut self, lazy: bool) {
        self.lazy = lazy;
    }

    /// Shares the copies a register already holds, so that this message's end
    /// does not remove them under it.
    pub fn adopt(&mut self, regs: &Registers) {
        let clip = regs.clip.as_ref().map(|(_, h)| h);
        let held = || regs.own.iter().chain(clip).flat_map(|h| &h.files);
        for f in &mut self.files {
            if let Some(h) = held().find(|h| h.copy.path == f.copy.path) {
                f.copy = Rc::clone(&h.copy);
            }
        }
    }

    fn labels(&self) -> impl Iterator<Item = &String> {
        let pastes = self.pastes.iter().map(|(label, _)| label);
        pastes.chain(self.files.iter().map(|f| &f.label))
    }

    /// Where the chips are in `text`, in order.
    pub fn chips(&self, text: &str) -> Vec<Range<usize>> {
        let mut out: Vec<Range<usize>> = self
            .labels()
            .flat_map(|l| text.match_indices(l.as_str()))
            .map(|(at, l)| at..at + l.len())
            .collect();
        out.sort_by_key(|r| r.start);
        out
    }

    fn hold(&self, reg: Register) -> Held {
        let has = |label: &String| reg.text.contains(label.as_str());
        Held {
            from: self.id,
            pastes: self.pastes.iter().filter(|p| has(&p.0)).cloned().collect(),
            files: self
                .files
                .iter()
                .filter(|f| has(&f.label))
                .cloned()
                .collect(),
            reg,
        }
    }

    pub fn store(&self, reg: Register, regs: &mut Registers) {
        if let Some(old) = regs.own.replace(self.hold(reg)) {
            old.release();
        }
    }

    /// Notes what went to the system clipboard and returns it: `text` with its
    /// chips expanded.
    pub fn copy_out(&self, text: &str, regs: &mut Registers) -> String {
        let out = self.expand(text);
        let held = self.hold(Register {
            text: text.to_owned(),
            lines: false,
        });
        if let Some((_, old)) = regs.clip.replace((out.clone(), held)) {
            old.release();
        }
        out
    }

    /// The register as this message can hold it: chips of another message
    /// become chips of this one, their files copied. `text` is the box.
    pub fn load<Tz: TimeZone>(
        &mut self,
        regs: &mut Registers,
        which: Which,
        text: &str,
        now: &DateTime<Tz>,
    ) -> Result<Option<Register>, String>
    where
        Tz::Offset: std::fmt::Display,
    {
        let Some(held) = regs.held(which) else {
            return Ok(None);
        };
        let known = |label: &String| self.labels().any(|l| l == label);
        let ours =
            held.pastes.iter().all(|p| known(&p.0)) && held.files.iter().all(|f| known(&f.label));
        if held.from == self.id && ours {
            return Ok(Some(held.reg.clone()));
        }
        let mut names = Vec::new();
        if !held.files.is_empty() {
            let paths: Vec<String> = held
                .files
                .iter()
                .map(|f| f.copy.path.display().to_string())
                .collect();
            let new = self.attach_all(&paths, text, now)?;
            names.extend(held.files.iter().map(|f| f.label.clone()).zip(new));
        }
        for (label, body) in &held.pastes {
            names.push((label.clone(), self.chip(body)));
        }
        let reg = Register {
            text: renamed(&held.reg.text, &names),
            lines: held.reg.lines,
        };
        std::mem::replace(held, self.hold(reg.clone())).release();
        Ok(Some(reg))
    }

    /// `text` with each intact chip replaced by what it stands for: a file by
    /// its own `[Attached:` line, a big paste by its bytes. A label the user
    /// edited no longer matches and stays as typed.
    pub fn expand(&self, text: &str) -> String {
        let text = self.attached_lines(text);
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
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

    /// `text` as an editor gets it: pasted texts in full, file chips as their
    /// labels.
    pub fn expand_pastes(&self, text: &str) -> String {
        renamed(text, &self.pastes)
    }

    /// `edited` with the pasted texts that `text` held as chips, and that came
    /// back whole, as those chips again.
    pub fn collapse(&self, edited: &str, text: &str) -> String {
        let mut held: Vec<&(String, String)> = self
            .pastes
            .iter()
            .flat_map(|p| text.matches(p.0.as_str()).map(move |_| p))
            .collect();
        // A short paste may be part of a longer one.
        held.sort_by_key(|p| std::cmp::Reverse(p.1.len()));
        let mut out = edited.to_owned();
        let mark = |n: usize| format!("{MARK}{n}{MARK}");
        for (n, (_, body)) in held.iter().enumerate() {
            out = out.replacen(body.as_str(), &mark(n), 1);
        }
        out = out.replace("\r\n", "\n");
        for (n, (label, _)) in held.iter().enumerate() {
            out = out.replace(&mark(n), label);
        }
        out
    }

    /// Whether the register names files.
    pub fn holds_files(regs: &mut Registers, which: Which) -> bool {
        regs.held(which).is_some_and(|h| !h.files.is_empty())
    }

    fn attached_lines(&self, text: &str) -> String {
        let mut marked = text.to_owned();
        for f in &self.files {
            let line = format!(
                "{MARK}[Attached: {} ({})]{MARK}",
                f.copy.path.display(),
                size_text(f.bytes)
            );
            // A copied chip attaches at each place it was put.
            let n = if self.lazy { usize::MAX } else { 1 };
            marked = marked.replacen(&f.label, &line, n);
        }
        let mut out = Vec::new();
        for line in marked.split('\n') {
            if !line.contains(MARK) {
                out.push(line);
                continue;
            }
            for (i, part) in line.split(MARK).enumerate() {
                let part = part.trim();
                if i % 2 == 1 || !part.is_empty() {
                    out.push(part);
                }
            }
        }
        out.join("\n")
    }

    /// A saved message put back in the box: each `[Attached:` line naming a
    /// draft copy is a chip again.
    pub fn restore(&mut self, text: &str) -> String {
        let lines: Vec<String> = text
            .split('\n')
            .map(|line| self.chip_of(line).unwrap_or_else(|| line.to_owned()))
            .collect();
        lines.join("\n")
    }

    fn chip_of(&mut self, line: &str) -> Option<String> {
        let (path, size) = attached_line(line)?;
        let path = PathBuf::from(path);
        let dir = path.parent()?;
        if dir.parent() != Some(self.root.join("draft").as_path()) {
            return None;
        }
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || size_text(meta.len()) != size {
            return None;
        }
        let dir = dir.to_path_buf();
        let label = self.new_label(path.file_name()?.to_str()?, meta.len());
        self.draft.get_or_insert(dir);
        // Two lines may name one copy, which goes with the last of them.
        let same = self.files.iter().find(|f| f.copy.path == path);
        let copy = same.map_or_else(
            || {
                Rc::new(FileCopy {
                    path,
                    kept: Cell::new(true),
                })
            },
            |f| Rc::clone(&f.copy),
        );
        self.files.push(FileChip {
            label: label.clone(),
            copy,
            bytes: meta.len(),
            saved: true,
        });
        Some(label)
    }

    fn new_label(&mut self, name: &str, bytes: u64) -> String {
        self.next += 1;
        format!(
            "[{} #{}: {} · {}]",
            word(name),
            self.next,
            short_name(name),
            size_text(bytes)
        )
    }

    /// The length of the chip that ends `text`, so the cursor takes it whole.
    pub fn label_before(&self, text: &str) -> Option<usize> {
        self.labels()
            .find(|l| text.ends_with(l.as_str()))
            .map(String::len)
    }

    /// A backspace right after a file chip, or the space that follows it:
    /// drops the chip and its copy and returns the length to delete.
    pub fn take_file(&mut self, text: &str) -> Option<usize> {
        let (at, len) = self.files.iter().enumerate().find_map(|(at, f)| {
            let spaced = text
                .strip_suffix(' ')
                .is_some_and(|t| t.ends_with(&f.label));
            let len = f.label.len() + usize::from(spaced);
            (spaced || text.ends_with(&f.label)).then_some((at, len))
        })?;
        if self.lazy {
            return Some(len);
        }
        let f = self.files.remove(at);
        if f.saved {
            self.dropped.push(f.copy.path.clone());
        } else {
            release(f.copy);
        }
        self.drop_empty_draft();
        Some(len)
    }

    /// The message left or was saved: the copies `text` still names stay for
    /// good, the rest go.
    pub fn keep(&mut self, text: &str) {
        if self.lazy {
            // A copy no longer named goes when the box is left.
            let in_text = |f: &&FileChip| text.contains(&f.label);
            for f in &self.files {
                f.copy.kept.set(f.copy.kept.get() && !f.saved);
            }
            for f in self.files.iter().filter(in_text) {
                f.copy.kept.set(true);
            }
            return;
        }
        let mut gone = std::mem::take(&mut self.dropped);
        self.files.retain(|f| {
            let removed = f.saved && !text.contains(&f.label);
            if removed {
                gone.push(f.copy.path.clone());
            }
            !removed
        });
        gone.retain(|p| self.files.iter().all(|f| f.copy.path != *p));
        for path in gone {
            // Its folder goes too once empty.
            let _ = fs::remove_file(&path);
            if let Some(dir) = path.parent() {
                let _ = fs::remove_dir(dir);
            }
        }
        self.retain(|f| {
            let kept = f.copy.kept.get() || text.contains(&f.label);
            f.copy.kept.set(kept);
            kept
        });
    }

    /// The box was left, or emptied: a message none of whose chips are still
    /// in `text` is discarded. One with a chip in it may still be sent.
    pub fn leave(&mut self, text: &str) {
        if self.lazy {
            self.retain(|f| f.copy.kept.get() || text.contains(&f.label));
        } else if !self.files.iter().any(|f| text.contains(&f.label)) {
            self.retain(|f| f.copy.kept.get());
        }
    }

    /// Starts a new message; numbering restarts.
    pub fn clear(&mut self) {
        self.retain(|f| f.copy.kept.get());
        self.id = next_id();
        self.next = 0;
        self.pastes.clear();
        self.files.clear();
        self.dropped.clear();
        self.draft = None;
    }

    fn retain(&mut self, stays: impl Fn(&FileChip) -> bool) {
        let mut at = 0;
        while at < self.files.len() {
            if stays(&self.files[at]) {
                at += 1;
            } else {
                release(self.files.remove(at).copy);
            }
        }
        self.drop_empty_draft();
    }

    fn drop_empty_draft(&mut self) {
        if self.files.is_empty()
            && let Some(d) = self.draft.take()
        {
            // Fails, and stays, while a sent copy is in it.
            let _ = fs::remove_dir(d);
        }
    }
}

/// `text` with each old name replaced by its new one, in one pass: a new name
/// may be another's old one.
fn renamed(text: &str, names: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, old, new)) = names
        .iter()
        .filter_map(|(old, new)| rest.find(old.as_str()).map(|at| (at, old, new)))
        .min_by_key(|(at, ..)| *at)
    {
        out += &rest[..at];
        out += new;
        rest = &rest[at + old.len()..];
    }
    out + rest
}

/// The path and size of a line that is one `[Attached: <path> (<size>)]`.
fn attached_line(line: &str) -> Option<(&str, &str)> {
    let inner = line.strip_prefix("[Attached: ")?.strip_suffix(")]")?;
    inner.rsplit_once(" (")
}

/// `text` for a preview: each attached draft copy by its name and size, not
/// its path.
pub fn short_attached(text: &str) -> String {
    let short = |line: &str| {
        let (path, size) = attached_line(line)?;
        let (_, copy) = path.split_once("/.cache/zen/attach/draft/")?;
        let name = copy.rsplit('/').next()?;
        Some(format!("[{}: {} · {size}]", word(name), short_name(name)))
    };
    // A space around a chip keeps it apart where a preview drops the breaks.
    let mut out = String::new();
    let mut chip_before = None;
    for line in text.split('\n') {
        let chip = short(line);
        if let Some(before) = chip_before {
            out += if before || chip.is_some() {
                " \n"
            } else {
                "\n"
            };
        }
        chip_before = Some(chip.is_some());
        out += chip.as_deref().unwrap_or(line);
    }
    out
}

fn word(name: &str) -> &'static str {
    if is_image(name) { "Image" } else { "File" }
}

fn is_image(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_lowercase()));
    ext.is_some_and(|ext| {
        attach::ITEM_TYPES
            .iter()
            .any(|(e, kind)| *e == ext && *kind == "image")
    })
}

/// Printing characters and the other spaces (Go's `unicode.IsGraphic`).
fn graphic(c: char) -> bool {
    zen_inbox::text::is_print(c)
        || matches!(
            c,
            '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
        )
}

/// Outside text made safe for one screen line.
pub fn clean_line(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c != '\u{fffd}' && graphic(c) {
                c
            } else {
                ' '
            }
        })
        .collect()
}

/// A file name the chip label and the `[Attached:` line can carry.
fn clean_name(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '[' | ']' | '\u{fffd}' => '_',
            c if graphic(c) => c,
            _ => '_',
        })
        .collect()
}

/// A long name's start and its extension.
fn short_name(s: &str) -> String {
    if s.chars().count() <= LABEL_NAME {
        return s.to_owned();
    }
    let ext = s.rfind('.').map_or("", |i| &s[i..]);
    let ext = if ext.chars().count() > 8 { "" } else { ext };
    let stem = &s[..s.len() - ext.len()];
    let keep = LABEL_NAME.saturating_sub(ext.chars().count() + 1).max(1);
    let stem: String = stem.chars().take(keep).collect();
    format!("{stem}…{ext}")
}

pub fn size_text(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{} KB", (n + 512) >> 10),
        _ => {
            let tenths = (n * 10 + (1 << 19)) >> 20;
            format!("{}.{} MB", tenths / 10, tenths % 10)
        }
    }
}

/// A paste read as absolute paths of things that exist: one per line, or
/// several on a line split by unescaped spaces; quotes, backslash escapes,
/// `file://` and `~/` all work. None for anything else: it is text.
pub fn pasted_paths(text: &str, home: &Path) -> Option<Vec<String>> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: Vec<String> = Vec::new();
    for line in text
        .trim()
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        let found = match existing_path(line, home) {
            Some(p) => vec![p],
            None => split_words(line)?
                .iter()
                .map(|w| existing_path(w, home))
                .collect::<Option<_>>()?,
        };
        for p in found {
            if !out.contains(&p) {
                out.push(p);
            }
        }
        if out.len() > MAX_PASTED {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn existing_path(word: &str, home: &Path) -> Option<String> {
    let url = word
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("file://"));
    let path = if url {
        PathBuf::from(file_url_path(word)?)
    } else if let Some(rest) = word.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(word)
    };
    let path = path.to_str()?;
    if !path.starts_with('/') || path.contains('\0') {
        return None;
    }
    let path = lexical_clean(path);
    fs::symlink_metadata(&path).is_ok().then_some(path)
}

/// Go's `filepath.Clean` for an absolute path.
fn lexical_clean(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// The decoded path of a `file:` URL on this machine.
pub fn file_url_path(s: &str) -> Option<String> {
    if !s.get(..5)?.eq_ignore_ascii_case("file:") || s.chars().any(|c| c.is_ascii_control()) {
        return None;
    }
    let rest = &s[5..];
    let rest = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    let path = match rest.strip_prefix("//") {
        Some(auth) => {
            let at = auth.find('/')?;
            if !matches!(&auth[..at], "" | "localhost") {
                return None;
            }
            &auth[at..]
        }
        None => rest,
    };
    path.starts_with('/').then(|| percent_decode(path))?
}

/// Splits on unescaped spaces, honouring `'...'`, `"..."` and `\x`; None for an
/// open quote or no word at all.
fn split_words(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut open = false;
    let mut quote = None;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => match chars.next_if(|n| matches!(n, '"' | '\\' | '$' | '`')) {
                Some(n) => word.push(n),
                None => word.push(c),
            },
            (Some(_), c) => word.push(c),
            (None, '\\') if chars.peek().is_some() => {
                word.extend(chars.next());
                open = true;
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                open = true;
            }
            (None, ' ' | '\t') => {
                if std::mem::take(&mut open) {
                    out.push(std::mem::take(&mut word));
                }
            }
            (None, c) => {
                word.push(c);
                open = true;
            }
        }
    }
    if open {
        out.push(word);
    }
    (quote.is_none() && !out.is_empty()).then_some(out)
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
#[path = "input_tests.rs"]
mod tests;
