//! Attachments of an ask or a note: copies under `~/.cache/zen/attach` and
//! their rows. Notes and asks take only image and diagram types; a cockpit
//! paste takes any regular file, so the allowed types are an argument.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, TimeZone};
use regex::Regex;
use serde_json::{Value, json};
use zen_flowdb::os_err;
use zen_flowdb::rusqlite::{Params, params};

use super::notes::{Target, parse_target};
use super::store::{Error, Inbox, Result, digits, err, stamp};

pub const MAX_FILE: u64 = 10 << 20;
pub const MAX_COUNT: usize = 12;
pub const MAX_TOTAL: u64 = 25 << 20;
pub const DRAFT_KEEP: Duration = Duration::from_secs(14 * 24 * 3600);
const MAX_NAME: usize = 120;
const DRAFT_STAMP: &str = "%Y%m%d-%H%M%S";

/// The extensions a note or an ask takes, with their kind.
pub const ITEM_TYPES: &[(&str, &str)] = &[
    (".png", "image"),
    (".jpg", "image"),
    (".jpeg", "image"),
    (".gif", "image"),
    (".webp", "image"),
    (".svg", "image"),
    (".mmd", "diagram"),
];

pub type Types = Option<&'static [(&'static str, &'static str)]>;

/// Why a source was refused.
#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    Missing,
    NotRegular,
    BadType,
    TooBig,
    TooMany,
    TooLarge,
    Unreadable(String),
    EmptyDir,
}

/// A refusal naming the file.
#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub name: String,
    pub reason: Reason,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = &self.name;
        match &self.reason {
            Reason::Missing => write!(f, "{name}: missing"),
            Reason::NotRegular => write!(f, "{name}: not a regular file"),
            Reason::BadType => write!(
                f,
                "{name}: type not allowed (png jpg jpeg gif webp svg mmd)"
            ),
            Reason::TooBig => write!(f, "{name}: over the per-file cap ({} MiB)", MAX_FILE >> 20),
            Reason::TooMany => write!(f, "{name}: over the file count cap ({MAX_COUNT} files)"),
            Reason::TooLarge => write!(
                f,
                "{name}: over the total size cap ({} MiB)",
                MAX_TOTAL >> 20
            ),
            Reason::Unreadable(why) => write!(f, "{name}: unreadable: {why}"),
            Reason::EmptyDir => write!(f, "{name}: no allowed files in folder"),
        }
    }
}

fn refuse<T>(name: &str, reason: Reason) -> std::result::Result<T, Refusal> {
    Err(Refusal {
        name: name.to_owned(),
        reason,
    })
}

/// A checked source, ready to copy.
#[derive(Debug)]
pub struct Source {
    /// Resolved path of a regular file.
    pub src: PathBuf,
    /// `src` as an error names it: relative when the given path was.
    shown: String,
    /// Sanitized base name, before collision handling.
    pub name: String,
    pub kind: &'static str,
    pub bytes: u64,
}

/// A copy in the attach folder.
#[derive(Debug, PartialEq)]
pub struct Stored {
    pub name: String,
    pub path: PathBuf,
    pub kind: &'static str,
    pub bytes: u64,
}

/// What an item already holds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub count: usize,
    pub bytes: u64,
}

pub fn root(home: &Path) -> PathBuf {
    home.join(".cache/zen/attach")
}

/// Go's `filepath.Base`: trailing slashes dropped, `.` for an empty path.
fn base(p: &str) -> &str {
    if p.is_empty() {
        return ".";
    }
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return "/";
    }
    t.rsplit('/').next().unwrap_or(t)
}

/// Go's `filepath.Ext`: from the last dot of the last element, dot included.
fn ext(p: &str) -> &str {
    let name = p.rsplit('/').next().unwrap_or(p);
    name.rfind('.').map_or("", |i| &name[i..])
}

fn kind_of(types: &[(&str, &'static str)], path: &str) -> Option<&'static str> {
    let e: String = ext(path)
        .chars()
        .filter_map(|c| c.to_lowercase().next())
        .collect();
    types.iter().find(|(t, _)| *t == e).map(|(_, k)| *k)
}

/// `p` without `.` and doubled slashes, `..` left alone.
fn tidy(p: &str) -> String {
    let parts: Vec<&str> = p
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let joined = parts.join("/");
    match (p.starts_with('/'), joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".into(),
        (false, false) => joined,
    }
}

struct Real {
    path: PathBuf,
    shown: String,
}

fn resolve_links(p: &str) -> io::Result<Real> {
    let p = if p.is_empty() { "." } else { p };
    let path = fs::canonicalize(p)?;
    let plain = tidy(p);
    let same = !p.starts_with('/') && std::env::current_dir().is_ok_and(|d| d.join(&plain) == path);
    let shown = if same {
        plain
    } else {
        path.display().to_string()
    };
    Ok(Real { path, shown })
}

/// Checks every source and every cap and touches nothing. `types` None takes
/// any regular file; otherwise only those extensions (case-insensitive), and a
/// folder expands to its allowed files, non-recursive, sorted by name.
pub fn resolve(
    paths: &[String],
    types: Types,
    have: Usage,
) -> std::result::Result<Vec<Source>, Refusal> {
    let mut out = Vec::new();
    for p in paths {
        out.extend(resolve_one(p, types)?);
    }
    let (mut count, mut total) = (have.count, have.bytes);
    for f in &out {
        count += 1;
        total += f.bytes;
        if count > MAX_COUNT {
            return refuse(&f.name, Reason::TooMany);
        }
        if total > MAX_TOTAL {
            return refuse(&f.name, Reason::TooLarge);
        }
    }
    Ok(out)
}

/// Why `p` could not be resolved or read, worded like Go's path errors.
fn unreadable(op: &str, p: &str, e: &io::Error) -> Reason {
    Reason::Unreadable(format!("{op} {p}: {}", os_err(e)))
}

fn resolve_one(p: &str, types: Types) -> std::result::Result<Vec<Source>, Refusal> {
    let name = base(p);
    let real = match resolve_links(p) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return refuse(name, Reason::Missing),
        Err(e) if e.kind() == io::ErrorKind::NotADirectory => {
            return refuse(name, Reason::Unreadable(os_err(&e)));
        }
        Err(e) => return refuse(name, unreadable("lstat", p, &e)),
    };
    let st = match fs::metadata(&real.path) {
        Ok(st) => st,
        Err(e) => return refuse(name, unreadable("stat", &real.shown, &e)),
    };
    if !st.is_dir() {
        return Ok(vec![check_file(real, name, &st, types)?]);
    }
    match types {
        None => refuse(name, Reason::NotRegular),
        Some(t) => resolve_dir(&real, name, t),
    }
}

fn check_file(
    real: Real,
    name: &str,
    st: &fs::Metadata,
    types: Types,
) -> std::result::Result<Source, Refusal> {
    if !st.is_file() {
        return refuse(name, Reason::NotRegular);
    }
    let mut kind = "file";
    if let Some(t) = types {
        // The link's own name and its target must agree on the kind.
        match kind_of(t, &real.path.to_string_lossy()) {
            Some(k) if kind_of(t, name) == Some(k) => kind = k,
            _ => return refuse(name, Reason::BadType),
        }
    }
    if st.len() > MAX_FILE {
        return refuse(name, Reason::TooBig);
    }
    Ok(Source {
        src: real.path,
        shown: real.shown,
        name: sanitize_name(name),
        kind,
        bytes: st.len(),
    })
}

fn resolve_dir(
    dir: &Real,
    name: &str,
    types: &'static [(&'static str, &'static str)],
) -> std::result::Result<Vec<Source>, Refusal> {
    let listed = fs::read_dir(&dir.path).and_then(|rd| {
        rd.map(|e| e.map(|e| e.file_name()))
            .collect::<io::Result<Vec<_>>>()
    });
    let mut names = match listed {
        Ok(n) => n,
        Err(e) => return refuse(name, unreadable("open", &dir.shown, &e)),
    };
    names.retain(|n| kind_of(types, &n.to_string_lossy()).is_some());
    names.sort();
    let mut out = Vec::new();
    for n in names {
        let shown_name = n.to_string_lossy().into_owned();
        let full = dir.path.join(&n);
        let shown = tidy(&format!("{}/{shown_name}", dir.shown));
        let path = match fs::canonicalize(&full) {
            Ok(p) => p,
            Err(e) => return refuse(&shown_name, unreadable("lstat", &shown, &e)),
        };
        let st = match fs::metadata(&path) {
            Ok(st) => st,
            Err(e) => return refuse(&shown_name, unreadable("stat", &shown, &e)),
        };
        if st.is_dir() {
            continue;
        }
        let shown = if path == full {
            shown
        } else {
            path.display().to_string()
        };
        out.push(check_file(
            Real { path, shown },
            &shown_name,
            &st,
            Some(types),
        )?);
    }
    if out.is_empty() {
        return refuse(name, Reason::EmptyDir);
    }
    Ok(out)
}

/// A base name safe as one path element: no separators, control characters or
/// leading dots, at most 120 bytes, extension kept.
pub fn sanitize_name(s: &str) -> String {
    let slashed = s.replace('\\', "/");
    let cleaned: String = base(&slashed)
        .chars()
        .map(|c| match c {
            '\u{fffd}' | '\0'..='\u{1f}' | '\u{7f}' | '/' | '\\' | ':' => '_',
            c => c,
        })
        .collect();
    let s = cleaned
        .trim_start_matches(['.', ' '])
        .trim_end_matches([' ', '.']);
    if s.is_empty() {
        return "file".into();
    }
    if s.len() <= MAX_NAME {
        return s.into();
    }
    let e = Some(ext(s)).filter(|e| e.len() <= 16).unwrap_or_default();
    let mut cut = MAX_NAME - e.len();
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    let stem = &s[..cut];
    format!("{stem}{e}")
}

/// What `copy` can fail with: a refusal (exit 2) or a system error (exit 4).
#[derive(Debug)]
pub enum CopyError {
    Refused(Refusal),
    Io(String),
}

fn mkdir_all(dir: &Path) -> std::result::Result<(), CopyError> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| {
            let blocked = dir
                .ancestors()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .find(|p| p.exists() && !p.is_dir());
            let at = blocked.unwrap_or(dir);
            let why = match blocked {
                Some(_) => "not a directory".into(),
                None => os_err(&e),
            };
            CopyError::Io(format!("mkdir {}: {why}", at.display()))
        })
}

/// Writes files into `dir` (0700), each 0600, never overwriting: a taken name
/// gets -2, -3 before the extension. On failure it removes what it wrote.
pub fn copy(dir: &Path, files: &[Source]) -> std::result::Result<Vec<Stored>, CopyError> {
    mkdir_all(dir)?;
    let mut out: Vec<Stored> = Vec::new();
    for f in files {
        match copy_one(dir, f) {
            Ok(s) => out.push(s),
            Err(e) => {
                for w in &out {
                    let _ = fs::remove_file(&w.path);
                }
                let _ = fs::remove_dir(dir);
                return Err(e);
            }
        }
    }
    Ok(out)
}

fn copy_one(dir: &Path, f: &Source) -> std::result::Result<Stored, CopyError> {
    let e = ext(&f.name);
    let stem = &f.name[..f.name.len() - e.len()];
    let src = File::open(&f.src).map_err(|x| {
        CopyError::Refused(Refusal {
            name: f.name.clone(),
            reason: unreadable("open", &f.shown, &x),
        })
    })?;
    let mut n = 1;
    let (name, path, mut dst) = loop {
        let name = match n {
            1 => f.name.clone(),
            _ => format!("{stem}-{n}{e}"),
        };
        let path = dir.join(&name);
        let made = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        match made {
            Ok(dst) => break (name, path, dst),
            Err(x) if x.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(x) => {
                return Err(CopyError::Io(format!(
                    "open {}: {}",
                    path.display(),
                    os_err(&x)
                )));
            }
        }
    };
    // The source may have grown since it was checked.
    let failed = match io::copy(&mut src.take(MAX_FILE + 1), &mut dst) {
        Ok(written) if written <= MAX_FILE => {
            return Ok(Stored {
                name,
                path,
                kind: f.kind,
                bytes: written,
            });
        }
        Ok(_) => CopyError::Refused(Refusal {
            name: f.name.clone(),
            reason: Reason::TooBig,
        }),
        Err(x) => CopyError::Io(format!("copy {}: {}", f.shown, os_err(&x))),
    };
    let _ = fs::remove_file(&path);
    Err(failed)
}

static OWNER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(d[A-Za-z0-9_-]+\.(g|g?[0-9]+)|n[0-9]+)$").ok());

fn is_owner(owner: &str) -> bool {
    OWNER.as_ref().is_some_and(|re| re.is_match(owner))
}

/// The folder of one owner key (d1399.1, n12) under `root`.
pub fn owner_dir(root: &Path, owner: &str) -> Option<PathBuf> {
    is_owner(owner).then(|| root.join(owner))
}

/// Deletes the stored paths of one owner's rows. Only a regular file directly
/// inside an `attach/<owner>/` folder for that same owner goes; any other path
/// is left alone. The owner folder goes too once empty.
pub fn remove_stored(owner: &str, paths: &[String]) {
    if !is_owner(owner) {
        return;
    }
    for p in paths {
        let path = Path::new(p);
        let Some(dir) = path.parent() else { continue };
        if !path.is_absolute()
            || tidy(p) != *p
            || p.split('/').any(|s| s == "..")
            || dir.file_name().is_none_or(|n| n != owner)
            || dir
                .parent()
                .and_then(Path::file_name)
                .is_none_or(|n| n != "attach")
        {
            continue;
        }
        if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
            || !fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
        {
            continue;
        }
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(dir);
    }
}

/// Makes `draft/<yyyymmdd-hhmmss>-<n>/` under `root` and returns it.
pub fn new_draft<Tz: TimeZone>(root: &Path, now: &DateTime<Tz>) -> io::Result<PathBuf>
where
    Tz::Offset: std::fmt::Display,
{
    let drafts = root.join("draft");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&drafts)?;
    let at = now.format(DRAFT_STAMP).to_string();
    let mut n = 1;
    loop {
        let dir = drafts.join(format!("{at}-{n}"));
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// The time in a draft folder's name, read in `tz`.
fn draft_time<Tz: TimeZone>(name: &str, tz: &Tz) -> Option<DateTime<Tz>> {
    let (at, n) = name.rsplit_once('-')?;
    let shape = at.len() == 15
        && at
            .bytes()
            .enumerate()
            .all(|(i, b)| (i == 8 && b == b'-') || (i != 8 && b.is_ascii_digit()));
    if !shape || !digits(n) {
        return None;
    }
    let naive = NaiveDateTime::parse_from_str(at, DRAFT_STAMP).ok()?;
    tz.from_local_datetime(&naive).earliest()
}

/// Removes draft folders older than `DRAFT_KEEP` by the time in their name;
/// anything else under `root` is left alone. Returns the count.
pub fn prune_drafts<Tz: TimeZone>(root: &Path, now: &DateTime<Tz>) -> io::Result<usize> {
    let drafts = root.join("draft");
    let entries = match fs::read_dir(&drafts) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        // A symlink is not a dir here, so it is never followed.
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let Some(at) = entry
            .file_name()
            .to_str()
            .and_then(|n| draft_time(n, &now.timezone()))
        else {
            continue;
        };
        let age = now.clone().signed_duration_since(at).to_std();
        if age.is_ok_and(|a| a > DRAFT_KEEP) {
            fs::remove_dir_all(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// What `dir` already holds (regular files only, non-recursive), for a folder
/// with no table behind it such as a paste draft. A missing dir is empty.
pub fn used(dir: &Path) -> io::Result<Usage> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Usage::default()),
        Err(e) => return Err(e),
    };
    let mut u = Usage::default();
    for entry in entries {
        match entry?.metadata() {
            Ok(m) if m.is_file() => {
                u.count += 1;
                u.bytes += m.len();
            }
            _ => {}
        }
    }
    Ok(u)
}

/// One stored picture of an item. The owner is `d<ask id>` or `n<note id>`.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub path: String,
    pub bytes: i64,
}

impl Attachment {
    /// Whether the stored path is no longer a regular file.
    pub fn missing(&self) -> bool {
        !fs::metadata(&self.path).is_ok_and(|m| m.is_file())
    }

    /// The `--json` shape; key order is part of the output.
    pub fn json(&self) -> Value {
        json!({"id": self.id, "kind": self.kind, "name": self.name, "path": self.path,
            "bytes": self.bytes, "missing": self.missing()})
    }
}

fn refused(r: Refusal) -> Error {
    Error {
        msg: r.to_string(),
        code: 2,
    }
}

fn system(why: String) -> Error {
    Error {
        msg: format!("attach: {why}"),
        code: 4,
    }
}

/// Refuses a bad source or cap before anything is written.
pub(crate) fn check(paths: &[String], have: Usage) -> Result<Vec<Source>> {
    resolve(paths, Some(ITEM_TYPES), have).map_err(refused)
}

/// Deletes the files a call copied when its transaction failed, by their
/// stored paths; the owner folder is never removed wholesale.
pub(crate) fn remove_copies(added: &[Attachment]) {
    for a in added {
        let _ = fs::remove_file(&a.path);
        if let Some(dir) = Path::new(&a.path).parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

/// Whether two readable files hold the same bytes.
pub(crate) fn same_bytes(a: &Path, b: &Path) -> bool {
    matches!((fs::read(a), fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

/// Stored paths by owner, read before their rows go.
pub(crate) type StoredPaths = BTreeMap<String, Vec<String>>;

/// Removes the copies of rows that are gone.
pub(crate) fn drop_stored(stored: &StoredPaths) {
    for (owner, paths) in stored {
        remove_stored(owner, paths);
    }
}

impl Inbox {
    pub(crate) fn attach_usage(&self, owner: &str) -> Result<Usage> {
        let (count, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM attachments WHERE owner = ?1",
            [owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Usage {
            count: usize::try_from(count).unwrap_or(0),
            bytes: u64::try_from(bytes).unwrap_or(0),
        })
    }

    /// Copies files into the owner's folder and records them, inside the
    /// caller's transaction. Every copy made is pushed to `added` first, so the
    /// caller can remove them if the transaction fails.
    pub(crate) fn store_attachments(
        &self,
        owner: &str,
        files: &[Source],
        added: &mut Vec<Attachment>,
    ) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let Some(dir) = owner_dir(&root(&self.home), owner) else {
            return Err(system(format!("bad attach owner {owner:?}")));
        };
        let stored = copy(&dir, files).map_err(|e| match e {
            CopyError::Refused(r) => refused(r),
            CopyError::Io(why) => system(why),
        })?;
        let first = added.len();
        added.extend(stored.into_iter().map(|s| Attachment {
            id: 0,
            kind: s.kind.into(),
            name: s.name,
            path: s.path.display().to_string(),
            bytes: i64::try_from(s.bytes).unwrap_or(i64::MAX),
        }));
        let at = stamp();
        for a in &mut added[first..] {
            self.exec(
                "INSERT INTO attachments (owner, kind, name, path, bytes, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![owner, a.kind, a.name, a.path, a.bytes, at],
            )?;
            a.id = self.conn.last_insert_rowid();
        }
        Ok(())
    }

    /// Adds to `kept` the files of the ask `id` that neither `new` nor `kept`
    /// has, within the caps. Returns how many the caps left out; a copy that
    /// is gone from the disk is skipped.
    pub(crate) fn carry_files(
        &self,
        id: &str,
        new: &[Source],
        kept: &mut Vec<Source>,
    ) -> Result<usize> {
        let mut left = 0;
        for f in self.sources(id)? {
            let mut all = new.iter().chain(&*kept);
            if all.any(|x| same_bytes(&x.src, &f.src)) {
                continue;
            }
            let bytes: u64 = new.iter().chain(&*kept).map(|x| x.bytes).sum();
            if new.len() + kept.len() >= MAX_COUNT || bytes + f.bytes > MAX_TOTAL {
                left += 1;
            } else {
                kept.push(f);
            }
        }
        Ok(left)
    }

    /// The copies the ask `id` holds that are still on the disk.
    pub(crate) fn sources(&self, id: &str) -> Result<Vec<Source>> {
        let one = |a: Attachment| resolve(&[a.path], Some(ITEM_TYPES), Usage::default()).ok();
        Ok(self
            .attachments(id)?
            .into_iter()
            .filter_map(one)
            .flatten()
            .collect())
    }

    pub(crate) fn stored_paths(&self, cond: &str, p: impl Params) -> Result<StoredPaths> {
        let mut q = self.conn.prepare(&format!(
            "SELECT owner, path FROM attachments WHERE {cond} ORDER BY id"
        ))?;
        let mut rows = q.query(p)?;
        let mut out = StoredPaths::new();
        while let Some(r) = rows.next()? {
            out.entry(r.get(0)?).or_default().push(r.get(1)?);
        }
        Ok(out)
    }

    /// Maps an ask id, nN or a bare note number to an owner key; it must exist.
    fn owner_of(&self, id: &str) -> Result<String> {
        let id = if digits(id) {
            format!("n{id}")
        } else {
            id.to_owned()
        };
        match parse_target(&id)? {
            Target::Decision(key) => {
                if self.select_any("id = ?1", [&key])?.is_empty() {
                    return err(2, format!("no decision {key}"));
                }
                Ok(format!("d{key}"))
            }
            Target::Note(n) => {
                if self.notes_any("id = ?1", [n])?.is_empty() {
                    return err(2, format!("no note n{n}"));
                }
                Ok(format!("n{n}"))
            }
            Target::Chat(_) => err(
                2,
                format!("{id} takes no attachments: use an ask or note id"),
            ),
        }
    }

    /// An item's attachments in attach order.
    pub fn attachments(&self, id: &str) -> Result<Vec<Attachment>> {
        let owner = self.owner_of(id)?;
        let mut q = self.conn.prepare(
            "SELECT id, kind, name, path, bytes FROM attachments WHERE owner = ?1 ORDER BY id",
        )?;
        let rows = q.query_map([&owner], |r| {
            Ok(Attachment {
                id: r.get(0)?,
                kind: r.get(1)?,
                name: r.get(2)?,
                path: r.get(3)?,
                bytes: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<zen_flowdb::rusqlite::Result<_>>()?)
    }

    /// Adds files to an existing ask or note and returns what it stored. The
    /// ownership rule is amend's: an open ask of the caller's session, or a
    /// note the caller sent, unless `force`.
    pub fn attach(
        &self,
        id: &str,
        caller: &str,
        force: bool,
        paths: &[String],
    ) -> Result<Vec<Attachment>> {
        if paths.is_empty() {
            return err(2, "give a file or folder to attach");
        }
        let mut added = Vec::new();
        let done = self.immediate(|ib| {
            let owner = ib.owner_of(id)?;
            ib.may_attach(&owner, caller, force)?;
            let files = check(paths, ib.attach_usage(&owner)?)?;
            ib.store_attachments(&owner, &files, &mut added)?;
            if let Some(ask) = owner.strip_prefix('d').filter(|_| !added.is_empty()) {
                ib.exec(
                    "UPDATE decisions SET updated_at = ?1, rev = rev + 1 WHERE id = ?2",
                    params![stamp(), ask],
                )?;
            }
            Ok(())
        });
        match done {
            Ok(()) => Ok(added),
            Err(e) => {
                remove_copies(&added);
                Err(e)
            }
        }
    }

    fn may_attach(&self, owner: &str, caller: &str, force: bool) -> Result<()> {
        if let Some(ask) = owner.strip_prefix('d') {
            let d = self.live_owned(ask, caller, force)?;
            if d.prod.is_some() {
                return err(
                    1,
                    format!("{ask} is a prod-action ask; withdraw and re-ask"),
                );
            }
            return Ok(());
        }
        let n = owner.trim_start_matches('n').parse::<i64>().unwrap_or(0);
        let note = self.note(n)?;
        if !force && caller != note.session_id {
            return err(
                1,
                format!(
                    "{owner} was sent by session {}; --force overrides",
                    note.session_id
                ),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "attach_tests.rs"]
mod tests;
