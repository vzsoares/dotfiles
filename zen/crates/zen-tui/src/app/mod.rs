//! The panel's state and its update loop. Every db write and subprocess runs
//! in a [`Cmd`] off the UI thread and answers with a [`Msg`].

mod agents;
mod chief;
mod delivery;
mod edit;
mod help;
mod kept;
mod layout;
mod list;
mod notes;
mod pass;
mod paste;
mod pictures;
mod render;
mod state;
mod talk;
#[cfg(test)]
pub(crate) mod tests;
mod thread;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use zen_inbox::am::{self, Sessions};
use zen_inbox::client::{Client, Cockpit, Setting};
use zen_inbox::delivery::Entry;
use zen_inbox::notes::{Chat, Note};
use zen_inbox::panel::{Batch, Draft, Thread};
use zen_inbox::store::{self, Decision, Inbox, Result};

use crate::clipboard;
use crate::guard::Access;
use crate::line::L;
use crate::md::Md;
use crate::quota::{self, Quota};
use crate::textbox::{Edit, SharedRegisters, TextBox};
use crate::view::{self, Now};
use agents::Agents;
use chief::{BRING_BACK, ChiefMsg};
use kept::Kept;
use pass::Pass;
use thread::ThreadView;

/// The longest an unchanged db goes without a read: ages and visible notes move on.
const REREAD: i64 = 30;
/// How long a success flash or a final chief status stays.
const FLASH: i64 = 6;
const COLLECT_EVERY: i64 = 30;
const PASS_EVERY: i64 = 15;
const SCAN_EVERY: i64 = 60;
const FULL_SCAN_EVERY: i64 = 60 * 60;
const CHIEF_POLL_EVERY: i64 = 2;
/// The sessions poll while agent-manager's event stream is not up, and the
/// safety reread while it is.
const SESSIONS_POLL: i64 = 30;
const SESSIONS_SAFETY: i64 = 300;
/// How long a task the board failed on waits before it is asked again.
const PROJECT_RETRY: i64 = 5 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Screen {
    List,
    Agents,
    Yolo,
    YoloConfirm,
    Model,
    Effort,
    SwitchTools,
    SwitchProfiles,
    Session,
    Walk,
    Free,
    Full,
    Review,
    Jump,
    All,
    TalkWho,
    TalkPick,
    TalkNote,
    ReviewNote,
    Confirm,
    Note,
    Reply,
    Chief,
    Thread,
    Refile,
    Delivery,
    DeliveryEntry,
    /// The rest are never the current screen: they name the footer of a locked
    /// prod ask, an empty free-text box, a manual ask's confirm, a chief box
    /// and the two confirms of an ask already picked.
    Locked,
    FreeBlank,
    ConfirmManual,
    ChiefKept,
    ConfirmKept,
    ConfirmManualKept,
}

/// Work off the UI thread; None has nothing to report.
pub(crate) type Cmd = Box<dyn FnOnce(&Ctx) -> Option<Msg> + Send>;

type Verify = Box<dyn Fn(&dyn Client) -> (Cockpit, String) + Send + Sync>;

type Viewer = Box<dyn Fn(&str) -> std::result::Result<(), String> + Send + Sync>;
type ReadClip = Box<
    dyn Fn(&Path, &clipboard::Cancel) -> std::result::Result<clipboard::Data, clipboard::Error>
        + Send
        + Sync,
>;

/// What commands work with.
pub struct Ctx {
    pub db: PathBuf,
    pub client: Arc<dyn Client>,
    /// Whether the panel is the user's; shared with every store handle.
    pub user: Arc<AtomicBool>,
    pub self_id: String,
    pub verify: Verify,
    /// Refreshes quota.json.
    pub collect: Option<fn()>,
    /// quota.json and the statusline's claude-quota.json.
    pub quota: (PathBuf, PathBuf),
    /// Where over-cap messages are saved.
    pub cache: PathBuf,
    /// Pasted paths' `~/`, the attach copies and the cleanup are under it.
    pub home: PathBuf,
    /// Reads the clipboard, writing any image under the folder.
    pub clip: ReadClip,
    /// Whether to remove old files when the panel starts.
    pub housekeeping: bool,
    /// Whether to ask the board for projects.
    pub board: bool,
    /// Whether the text boxes take vim keys and ctrl+g.
    pub vim: bool,
    /// What ctrl+g runs, and whether it tries a tmux popup first.
    pub editor: String,
    pub popup: bool,
    /// Shows one owner's pictures; the error is one line.
    pub viewer: Viewer,
    /// Open for the panel's life: sqlite then never deletes the WAL file the
    /// watcher follows.
    reader: Mutex<Option<Inbox>>,
}

impl Ctx {
    pub fn new(db: PathBuf, client: Arc<dyn Client>, verify: Verify) -> Self {
        let cache = zen_core::paths::home().join(".cache/zen");
        Ctx {
            db,
            client,
            user: Arc::default(),
            self_id: String::new(),
            verify,
            collect: None,
            quota: (cache.join("quota.json"), cache.join("claude-quota.json")),
            cache: crate::input::cache_dir(),
            home: zen_core::paths::home(),
            clip: Box::new(clipboard::read),
            housekeeping: false,
            board: false,
            vim: false,
            editor: "nvim".into(),
            popup: false,
            viewer: Box::new(pictures::zen_view),
            reader: Mutex::default(),
        }
    }

    /// A store handle of the command's own, so a slow send blocks no read.
    pub(crate) fn inbox(&self) -> Result<Inbox> {
        let mut ib = Inbox::open(&self.db)?;
        ib.am = Arc::clone(&self.client);
        ib.user = Arc::clone(&self.user);
        ib.self_id.clone_from(&self.self_id);
        Ok(ib)
    }

    /// Runs `f` on the shared read handle.
    pub(crate) fn read<T>(&self, f: impl FnOnce(&Inbox) -> Result<T>) -> Result<T> {
        let mut slot = self
            .reader
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            let ib = self.inbox()?;
            // Another process's write empties the cache anyway.
            ib.exec("PRAGMA cache_size = -256", [])?;
            *slot = Some(ib);
        }
        match slot.as_ref() {
            Some(ib) => f(ib),
            None => store::err(4, "db unavailable"),
        }
    }

    pub(crate) fn load(&self, w: &Watch) -> Snap {
        self.read(|ib| load(ib, w)).map(Box::new).map_err(|e| e.msg)
    }
}

/// What a read fetches beyond the list.
#[derive(Clone, Debug, Default)]
pub(crate) struct Watch {
    ids: Vec<String>,
    /// The open thread's task.
    task: String,
}

/// One read of everything the panel shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Snapshot {
    open: Vec<Decision>,
    held: Vec<Decision>,
    undelivered: Vec<Batch>,
    by_id: HashMap<String, Decision>,
    drafts: HashMap<String, Draft>,
    notes: Vec<Note>,
    failed_notes: Vec<Note>,
    /// Kept for a session that is down; the delivery pass sends them.
    waiting: Vec<Batch>,
    waiting_notes: Vec<Note>,
    waiting_chats: Vec<Chat>,
    /// A task's board project, and the tasks the board has not answered for.
    projects: HashMap<String, String>,
    /// Attachments by owner key.
    pics: HashMap<String, usize>,
    unresolved: Vec<String>,
    titles: HashMap<String, String>,
    thread: Option<Thread>,
    /// Open ones first, newest first; the closed ones too, so that a reload
    /// never drops the selected row.
    delivery: Vec<Entry>,
    false_week: i64,
    /// Delivery entries closed in the last 24 hours.
    dl_closed: i64,
    /// Open entries whose recipient is closed.
    shut: HashMap<i64, zen_inbox::delivery::Shut>,
    /// The latest close or note read, for the empty list.
    last_closed: String,
    /// Whether a delivery pass has something to send or a chat to ask about.
    pass_due: bool,
}

type Snap = std::result::Result<Box<Snapshot>, String>;

/// The screens a message box opens over the list, the note it replies to too.
fn hides_list(s: Screen) -> bool {
    matches!(s, Screen::Chief | Screen::Reply | Screen::Note)
}

fn load(ib: &Inbox, w: &Watch) -> Result<Snapshot> {
    // One scan of the decisions for every list that needs few of them.
    let live = ib.select(
        "status = 'open' OR delivery IN ('held', 'waiting', 'sending', 'failed')",
        [],
    )?;
    let of = |f: fn(&Decision) -> bool| live.iter().filter(|d| f(d)).cloned().collect();
    let unsent = live
        .iter()
        .any(|d| !matches!(d.delivery.as_str(), "none" | "waiting"));
    let waiting = ib.waiting_answers()?;
    let waiting_notes = ib.waiting_notes()?;
    let delivery = zen_inbox::delivery::list(ib, true)?;
    let kept = delivery.iter().any(|e| e.for_chief().is_some());
    let mut s = Snapshot {
        // A failed read offers the plain keys; it must not hide the inbox.
        shut: zen_inbox::delivery::shut(ib, &delivery).unwrap_or_default(),
        open: of(|d| d.status == "open"),
        held: of(|d| d.delivery == "held"),
        undelivered: if unsent {
            ib.undelivered()?
        } else {
            Vec::new()
        },
        drafts: ib.drafts()?,
        // A failed read leaves rows untagged; it must not hide the inbox.
        projects: ib.projects().unwrap_or_default(),
        pics: ib.attachment_counts().unwrap_or_default(),
        unresolved: ib.unresolved().unwrap_or_default(),
        notes: ib.notes(false)?,
        failed_notes: ib.failed_notes()?,
        waiting_chats: ib.waiting_chats()?,
        titles: ib.task_titles()?,
        delivery,
        false_week: zen_inbox::delivery::false_drops_week(ib)?,
        dl_closed: zen_inbox::delivery::closed_lately(ib)?,
        pass_due: ib.blocked_due()?
            || !waiting.is_empty()
            || !waiting_notes.is_empty()
            || ib.chat_due()?
            || kept
            || !ib.pending_chats(chief::CHAT_DONE)?.is_empty(),
        waiting,
        waiting_notes,
        ..Snapshot::default()
    };
    if !w.task.is_empty() {
        s.thread = Some(ib.thread(&w.task)?);
    }
    if s.open.is_empty() && s.notes.is_empty() {
        s.last_closed = ib.last_closed()?;
    }
    for id in &w.ids {
        let mut id = id.clone();
        // And whatever replaced it in turn: the screen may never have shown those.
        while !id.is_empty() && !s.by_id.contains_key(&id) {
            let Ok(d) = ib.get(&id) else { break };
            id.clone_from(&d.replaced_by);
            s.by_id.insert(d.id.clone(), d);
        }
    }
    Ok(s)
}

/// What a verified cockpit check goes on to do, bound to what was on screen.
#[derive(Clone, Debug)]
pub(crate) enum Then {
    Send {
        pass: u64,
        note: String,
    },
    Stage {
        pass: u64,
        id: String,
        choice: String,
        rev: i64,
    },
    MarkRan {
        pass: u64,
        id: String,
        rev: i64,
    },
    OpenYolo {
        id: String,
        conversation: String,
    },
    QueueYolo {
        id: String,
        name: String,
        conversation: String,
        set: Setting,
    },
}

pub(crate) enum Msg {
    Term(Event),
    /// The terminal is gone.
    Hangup,
    /// zen-flow.db was written to.
    DbChanged,
    /// A deadline passed.
    Wake,
    /// The sessions changed: read them again.
    SessionsChanged,
    /// What came of bringing chief back.
    ChiefBack(std::result::Result<String, String>),
    /// One session's new status.
    Status(String, String),
    /// Whether agent-manager's event stream is up.
    Events(bool),
    Sessions(Sessions),
    Loaded {
        snap: Snap,
        /// The panel's draft generation when the read started.
        draft_gen: u64,
    },
    Quota(Quota),
    Projects,
    Verified {
        check: (Cockpit, String),
        /// Whether the panel rested on the cockpit check when it was asked.
        cockpit: bool,
        then: Then,
    },
    Sent(pass::Sent),
    DraftsSaved(std::result::Result<(), String>),
    Marked(String),
    /// zen-view ran for an owner.
    Opened {
        owner: String,
        res: std::result::Result<(), String>,
    },
    Talked(talk::Talked),
    Resolved {
        ids: Vec<String>,
        flash: String,
        snap: Snap,
    },
    Retried {
        flash: String,
        ok: bool,
        snap: Snap,
    },
    Choices(agents::Choices),
    Switched {
        flash: String,
        ok: bool,
        sessions: Sessions,
    },
    Configured(agents::Configured),
    ChiefSent(chief::ChiefSent),
    ChiefStatus {
        id: String,
        status: String,
        error: String,
    },
    ChiefPass(chief::PassDone),
    Notes {
        error: String,
        snap: Snap,
    },
    NoteSent {
        res: std::result::Result<zen_inbox::pass::NoteDelivery, String>,
        snap: Snap,
    },
    Refiled {
        res: std::result::Result<Note, String>,
        snap: Snap,
    },
    Scanned(std::result::Result<zen_inbox::delivery::ScanReport, String>),
    DeliveryDone {
        flash: String,
        ok: bool,
        snap: Snap,
    },
    /// The clipboard, read for ctrl+v or an empty paste.
    Clipboard(paste::Clip),
    /// agent-manager's message cap.
    SendLimit(usize),
}

/// The line of outcome a screen shows; a good one goes after [`FLASH`] seconds.
#[derive(Clone, Debug, Default)]
struct Flash {
    text: String,
    ok: bool,
    at: Now,
}

/// Presses of one key closer than this are a held key.
const REPEAT: Duration = Duration::from_millis(200);
/// How long a new question and a new review take no answer. Both are over a
/// held key's pause before it repeats (X11: 660 ms).
const QUESTION_WAIT: Duration = Duration::from_millis(800);
const REVIEW_WAIT: Duration = Duration::from_millis(1000);
const ROUND_CHANGED: &str = "the round changed: esc to see it; the note is kept";

/// Why the screen selects nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unmarked {
    Amended,
    Arrived,
    /// It was on screen earlier in this walk.
    Back,
}

pub(crate) struct App {
    /// Commands to start, drained by the runtime after each message.
    pub(crate) out: Vec<Cmd>,
    pub(crate) quit: bool,
    user: Arc<AtomicBool>,
    now: Box<dyn Fn() -> Now>,
    copy: Box<dyn Fn(&str)>,
    dark: bool,

    w: usize,
    h: usize,
    scr: Screen,
    show_help: bool,
    /// The first row the help box shows.
    help_scroll: usize,
    busy: String,
    spin: usize,

    snap: Snapshot,
    sessions: Sessions,
    loaded: bool,
    /// One read is in flight at a time; `again` asks for another after it.
    loading: bool,
    again: bool,
    loaded_at: Option<Now>,
    fetching: bool,
    fetch_again: bool,
    fetch_failed: bool,
    fetched_at: Option<Now>,
    events: bool,
    seen: Option<HashSet<String>>,

    cursor: usize,
    scroll: usize,
    /// The walk's offset kept while a screen opened from it is up.
    walk_scroll: usize,
    /// How many body rows the last layout showed (a page is half), and how
    /// many there were.
    shown: usize,
    body_rows: usize,
    flash: Flash,

    /// The raw code blocks of the last layout, and y pressed before a number.
    blocks: Vec<String>,
    yank: bool,
    copied: String,
    /// The clock that times Enter presses.
    mono: Box<dyn Fn() -> std::time::Instant>,
    /// The last key pressed, and when the question or review on screen came.
    last_press: Option<(String, std::time::Instant)>,
    appeared: Option<std::time::Instant>,
    /// The key that closed the help box ("" when the screen under it did), and
    /// when.
    help_shut: Option<(String, std::time::Instant)>,
    /// When B last started chief.
    chief_started: Option<view::Now>,
    /// No row is selected until a key picks: what is on screen came unasked.
    unmarked: Option<Unmarked>,
    /// The round changed under the review note box: a submit would miss it.
    changed_under_note: bool,
    /// Lines on dropped picks by ID, said once nothing is in flight.
    lost: Vec<(String, String)>,
    /// The same for picks whose ask was replaced, as (old, new).
    lost_swaps: Vec<(String, String)>,
    /// Questions of the round or session on screen that a read found
    /// replaced, until a line says so.
    replaced: Vec<String>,
    /// The questions listed when a message box or note hid the list, until it
    /// is back and can say which were replaced.
    unsaid: Vec<Decision>,
    /// The ids of the send in flight, which reports on them itself.
    flying: HashSet<String>,
    /// A snapshot arrived while busy, so the screen has not followed it.
    skipped_live: bool,
    /// The --agent-runs ask whose block was just copied, and its rev: the
    /// next key answers "Did you run it?".
    ran_ask: Option<(String, i64)>,

    sid: String,
    sname: String,
    known: HashMap<String, bool>,
    markers: Vec<String>,
    /// Every decision a pass showed, per session, so its list still names
    /// those closed while the user was away.
    visited: HashMap<String, Vec<String>>,
    p: Option<Pass>,
    passes: u64,
    drafts: HashMap<String, Draft>,
    /// Picks confirmed with y and not sent: in memory only, never written.
    picks: HashMap<String, Draft>,
    /// Counts local draft changes, so an older read cannot undo one.
    draft_gen: u64,
    draft_ops: Vec<pass::DraftOp>,
    saving: bool,
    quitting: bool,
    jump_from: Screen,

    /// Free text; talk and refile notes and the model.
    ta: TextBox,
    ti: TextBox,
    /// Unsent text stays with the note, session or task it was typed on.
    reply: Kept<i64>,
    review_note: Kept<String>,
    /// Per session, the thread of the round its note was typed in.
    note_task: HashMap<String, Option<String>>,
    chief_box: Kept<String>,
    /// A quit was refused once over unsent text or picks.
    quit_asked: bool,
    free_id: String,
    free_rev: i64,
    /// What the free-text box held when it opened.
    free_was: String,
    md: Md,
    home: PathBuf,
    paste: paste::Paste,
    editing: edit::Editing,
    /// The vim registers, None with plain boxes.
    registers: Option<SharedRegisters>,
    /// Old files still to be removed at start.
    housekeeping: bool,

    talk_from: Screen,
    talk_cursor: usize,
    talk_told: String,
    talk_open: Vec<Decision>,
    glance: pass::Glance,
    marked: HashSet<String>,

    /// Why prod asks are locked here while the panel is not the user's.
    prod_block: String,
    /// Set when the user's access rests on the verified-cockpit check, which
    /// runs again before each prod or YOLO action.
    cockpit: bool,
    confirm: String,
    confirm_rev: i64,
    confirm_id: String,

    note: Note,
    /// f opened the reply from a list or thread, so leaving it goes back there.
    reply_direct: bool,
    refile_note: Note,
    refile_from: Screen,
    chief: Option<ChiefMsg>,
    /// Where leaving a walk, a note or the chief box goes: list or thread.
    pass_from: Screen,
    note_from: Screen,
    chief_from: Screen,

    quota: Quota,
    collect: Option<fn()>,
    collect_at: Option<Now>,
    collecting: bool,
    board: bool,
    proj_tried: HashMap<String, Now>,
    proj_busy: bool,

    state_file: PathBuf,
    notes_folded: bool,
    threads_open: HashSet<String>,
    /// The flat Inbox list in place of the cockpit, and the row an item was
    /// opened from.
    inbox_open: bool,
    list_at: usize,

    passing: bool,
    pass_at: Option<Now>,
    chat_misses: Arc<Mutex<HashMap<i64, u32>>>,
    /// The down targets already bannered.
    nagged: HashSet<String>,
    thread: ThreadView,

    dl_all: bool,
    dl_entry: i64,
    /// The message the Delivery cursor is on, and whether it was open when
    /// chosen: rows leave by themselves, so a row number is not enough.
    dl_sel: Option<(i64, bool)>,
    dl_why: String,
    dl_scanning: bool,
    dl_at: Option<Now>,
    dl_full_at: Option<Now>,
    agents: Agents,
}

/// A key press named as the footers name it.
fn key_name(k: &KeyEvent) -> String {
    let base = match k.code {
        KeyCode::Char(' ') => "space".into(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "enter".into(),
        KeyCode::Esc => "esc".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::PageUp => "pgup".into(),
        KeyCode::PageDown => "pgdown".into(),
        KeyCode::Tab if k.modifiers.contains(KeyModifiers::SHIFT) => "shift+tab".into(),
        KeyCode::BackTab => "shift+tab".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::Backspace => "backspace".into(),
        _ => String::new(),
    };
    if base.is_empty() {
        return base;
    }
    let mut mods = String::new();
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        mods += "ctrl+";
    }
    if k.modifiers.contains(KeyModifiers::ALT) {
        mods += "alt+";
    }
    mods + &base
}

/// The guard's reason in the user's words: it names environment variables.
fn plain_why(why: &str) -> String {
    let mut parts: Vec<&str> = why.split("; ").collect();
    for p in &mut parts {
        if p.ends_with(" is set") {
            *p = "this panel runs inside an agent session";
        }
    }
    parts.dedup();
    in_words(&parts.join("; "), &None)
}

/// A stored reason or an error in the user's words: sessions by name, the
/// program by the name on its window, no command to run.
fn in_words(text: &str, sessions: &Sessions) -> String {
    // A path keeps its folder's name.
    let words = text.split(' ').filter(|w| *w != "agent-manager:");
    let words = words.map(|w| {
        if w.contains('/') {
            w.to_owned()
        } else {
            w.replace("agent-manager", "Nanduti")
        }
    });
    let mut out = words.collect::<Vec<_>>().join(" ");
    if let Some((head, rest)) = out.split_once("; revive it with `") {
        let after = rest.split_once('`').map_or("", |(_, after)| after);
        out = format!("{head}{}", after.strip_prefix(" first").unwrap_or(after));
    }
    for s in sessions.iter().flatten() {
        out = by_name(&out, zen_am::field(s, "id"), zen_am::field(s, "name"));
    }
    // An agent that ended has one word on every screen.
    out = out
        .replace("is not running (its agent has exited)", "has stopped")
        .replace("'s agent has exited", " has stopped");
    let resend = ": nothing resent";
    let (said, tail) = match out.strip_suffix(resend) {
        Some(said) => (said, resend),
        None => (&*out, ""),
    };
    // Only a whole reason: "is down" inside an error is another matter.
    if let Some(name) = said.strip_suffix(" is down")
        && !name.contains(' ')
    {
        out = format!("{name} has stopped{tail}");
    }
    // A session no longer listed has no name to give.
    let words: Vec<&str> = out.split(' ').collect();
    let id = |w: &str| {
        w.contains(|c: char| c.is_ascii_digit()) && w.chars().all(|c| c.is_ascii_alphanumeric())
    };
    let mut left: Vec<&str> = Vec::new();
    for (i, w) in words.iter().enumerate() {
        if id(w) && i > 0 && words[i - 1] == "session" && words.get(i + 1) == Some(&"is") {
            left.pop();
            left.extend(["the", "session"]);
        } else {
            left.push(w);
        }
    }
    left.join(" ")
}

/// `text` with "session `id`" as the session's name.
fn by_name(text: &str, id: &str, name: &str) -> String {
    let named = format!("session {id}");
    if id.is_empty() || name.is_empty() {
        return text.to_owned();
    }
    let mut parts = text.split(&named);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for p in parts {
        let longer = p.starts_with(|c: char| c.is_ascii_alphanumeric());
        out += if longer { &named } else { name };
        out += p;
    }
    out
}

fn since(at: Option<Now>, now: Now) -> i64 {
    at.map_or(i64::MAX, |t| (now - t).num_seconds())
}

impl App {
    pub(crate) fn new(ctx: &Ctx, access: &Access, state_file: PathBuf) -> Self {
        ctx.user.store(access.open, Ordering::Relaxed);
        let st = state::read(&state_file);
        let tb = |hint| TextBox::new(hint, zen_inbox::attach::root(&ctx.home));
        App {
            out: Vec::new(),
            quit: false,
            user: Arc::clone(&ctx.user),
            now: Box::new(store::now),
            copy: Box::new(crate::clipboard::copy),
            dark: true,
            w: 0,
            h: 0,
            scr: Screen::List,
            show_help: false,
            help_scroll: 0,
            busy: String::new(),
            spin: 0,
            snap: Snapshot::default(),
            sessions: None,
            loaded: false,
            loading: false,
            again: false,
            loaded_at: None,
            fetching: false,
            fetch_again: false,
            fetch_failed: false,
            fetched_at: None,
            events: false,
            seen: None,
            cursor: 0,
            scroll: 0,
            walk_scroll: 0,
            shown: 0,
            body_rows: 0,
            flash: Flash::default(),
            blocks: Vec::new(),
            yank: false,
            copied: String::new(),
            mono: Box::new(std::time::Instant::now),
            last_press: None,
            appeared: None,
            help_shut: None,
            chief_started: None,
            unmarked: None,
            changed_under_note: false,
            lost: Vec::new(),
            lost_swaps: Vec::new(),
            replaced: Vec::new(),
            unsaid: Vec::new(),
            flying: HashSet::new(),
            skipped_live: false,
            ran_ask: None,
            sid: String::new(),
            sname: String::new(),
            known: HashMap::new(),
            markers: Vec::new(),
            visited: HashMap::new(),
            p: None,
            passes: 0,
            drafts: HashMap::new(),
            picks: HashMap::new(),
            draft_gen: 0,
            draft_ops: Vec::new(),
            saving: false,
            quitting: false,
            jump_from: Screen::Walk,
            ta: tb(pass::FREE_HINT),
            ti: tb(pass::NOTE_HINT),
            reply: Kept::new(tb(notes::REPLY_HINT)),
            review_note: Kept::new(tb(pass::NOTE_HINT)),
            note_task: HashMap::new(),
            chief_box: Kept::new(tb(chief::HINT)),
            quit_asked: false,
            free_id: String::new(),
            free_rev: 0,
            free_was: String::new(),
            md: Md::default(),
            home: ctx.home.clone(),
            paste: paste::Paste::default(),
            editing: edit::Editing::default(),
            registers: ctx.vim.then(SharedRegisters::default),
            housekeeping: ctx.housekeeping,
            talk_from: Screen::Session,
            talk_cursor: 0,
            talk_told: String::new(),
            talk_open: Vec::new(),
            glance: pass::Glance::default(),
            marked: HashSet::new(),
            prod_block: plain_why(&access.reason),
            cockpit: access.via_cockpit,
            confirm: String::new(),
            confirm_rev: 0,
            confirm_id: String::new(),
            note: Note::default(),
            reply_direct: false,
            refile_note: Note::default(),
            refile_from: Screen::List,
            chief: None,
            pass_from: Screen::List,
            note_from: Screen::List,
            chief_from: Screen::List,
            quota: Quota::default(),
            collect: ctx.collect,
            collect_at: None,
            collecting: false,
            board: ctx.board,
            proj_tried: HashMap::new(),
            proj_busy: false,
            notes_folded: st.notes_folded,
            threads_open: st.threads_open.into_iter().collect(),
            state_file,
            inbox_open: false,
            list_at: 0,
            passing: false,
            pass_at: None,
            chat_misses: Arc::default(),
            nagged: HashSet::new(),
            thread: ThreadView::default(),
            dl_all: false,
            dl_entry: 0,
            dl_sel: None,
            dl_why: String::new(),
            dl_scanning: false,
            dl_at: None,
            dl_full_at: None,
            agents: Agents::default(),
        }
    }

    pub(crate) fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
    }

    /// Turns the delivery scan off: it reads the live agent-manager's db.
    #[cfg(test)]
    pub(crate) fn quiet_scans(&mut self) {
        self.dl_scanning = true;
    }

    /// The first reads.
    pub(crate) fn start(&mut self, w: usize, h: usize) {
        (self.w, self.h) = (w, h);
        if std::mem::take(&mut self.housekeeping) {
            // The disk cleanup is for the user's own panel alone.
            let disk = self.is_user();
            self.cmd(move |c| {
                crate::cleanup::at_start(&c.home, disk);
                None
            });
        }
        self.fetch();
        self.reload();
        self.ask_send_limit();
    }

    fn is_user(&self) -> bool {
        self.user.load(Ordering::Relaxed)
    }

    fn now(&self) -> Now {
        (self.now)()
    }

    fn cmd(&mut self, f: impl FnOnce(&Ctx) -> Option<Msg> + Send + 'static) {
        self.out.push(Box::new(f));
    }

    fn say(&mut self, text: impl Into<String>, ok: bool) {
        self.flash = Flash {
            text: self.in_words(&text.into()),
            ok,
            at: self.now(),
        };
    }

    fn in_words(&self, text: &str) -> String {
        in_words(text, &self.sessions)
    }

    fn hush(&mut self) {
        self.flash = Flash::default();
    }

    // ------------------------------------------------------------ loading --

    fn watch(&self) -> Watch {
        let mut ids: Vec<String> = self.known.keys().cloned().collect();
        if let Some(p) = &self.p {
            ids.extend(p.order.iter().cloned());
        }
        ids.extend(self.talk_open.iter().map(|d| d.id.clone()));
        // All open ones: a screen may open on any of them while a read is out.
        ids.extend(self.snap.open.iter().map(|d| d.id.clone()));
        ids.extend(self.glance.news().cloned());
        ids.extend(self.picks.keys().cloned());
        ids.extend(self.unsaid.iter().map(|d| d.id.clone()));
        ids.sort_unstable();
        ids.dedup();
        Watch {
            ids,
            task: self.thread.task.clone(),
        }
    }

    /// Whether the open Inbox or a thread, which show questions of every
    /// session, is on screen.
    fn lists_questions(&self) -> bool {
        self.scr == Screen::Thread || (self.scr == Screen::List && self.inbox_open)
    }

    /// Says which of the questions listed before a read it found replaced, and
    /// follows the line a closed question left here.
    fn say_replaced(&mut self, was: &[Decision]) {
        let listed = self.lists_questions();
        let task = (self.scr == Screen::Thread).then_some(&self.thread.task);
        let told = self.glance.holds(self.now())
            && !self.glance.line.is_empty()
            && self.flash.text.contains(&self.glance.line);
        let ours = |d: &&Decision| {
            (listed && task.is_none_or(|t| d.task == *t))
                || (told && self.glance.news().any(|id| *id == d.id))
        };
        let swaps: Vec<_> = was
            .iter()
            .filter(ours)
            .filter_map(|d| self.snap.by_id.get(&d.id))
            .filter(|d| !d.replaced_by.is_empty())
            .map(|d| self.swap(d))
            .collect();
        if !swaps.is_empty() {
            let (line, was) = self.tell_swaps(swaps);
            let text = if told {
                self.flash.text.replace(&was, &line)
            } else {
                line
            };
            self.say(text, false);
        }
    }

    /// Once the list is back, says what was replaced while it was hidden,
    /// after what closing the box said.
    fn say_unsaid(&mut self) {
        if self.unsaid.is_empty() || hides_list(self.scr) {
            return;
        }
        let was = std::mem::take(&mut self.unsaid);
        if !matches!(self.scr, Screen::List | Screen::Thread) {
            return;
        }
        let said = std::mem::take(&mut self.flash.text);
        let ok = self.flash.ok;
        self.say_replaced(&was);
        if self.flash.text.is_empty() {
            self.flash.text = said;
            self.flash.ok = ok;
        } else if !said.is_empty() && !self.flash.text.contains(&said) {
            self.flash.text = format!("{said}; {}", self.flash.text);
        }
    }

    fn reload(&mut self) {
        if self.loading {
            self.again = true;
            return;
        }
        self.loading = true;
        let (w, draft_gen) = (self.watch(), self.draft_gen);
        self.cmd(move |c| {
            Some(Msg::Loaded {
                snap: c.load(&w),
                draft_gen,
            })
        });
        self.read_quota();
    }

    /// Reads the quota on its own: a slow collect must not hold a db read up.
    fn read_quota(&mut self) {
        let now = self.now();
        if self.collecting || since(self.collect_at, now) < COLLECT_EVERY {
            return;
        }
        self.collect_at = Some(now);
        self.collecting = true;
        let collect = self.collect;
        self.cmd(move |c| {
            if let Some(f) = collect {
                f();
            }
            Some(Msg::Quota(quota::read(&c.quota.0, &c.quota.1)))
        });
    }

    /// Reads the sessions again.
    fn fetch(&mut self) {
        if self.fetching {
            self.fetch_again = true;
            return;
        }
        self.fetching = true;
        self.cmd(|c| Some(Msg::Sessions(c.client.sessions())));
    }

    /// The freshest copy of a decision: from the open list, else by id.
    fn decision(&self, id: &str) -> Option<&Decision> {
        self.snap
            .open
            .iter()
            .find(|d| d.id == id)
            .or_else(|| self.snap.by_id.get(id))
    }

    fn session_open(&self) -> Vec<Decision> {
        self.snap
            .open
            .iter()
            .filter(|d| d.session_id == self.sid)
            .cloned()
            .collect()
    }

    /// Takes a command's snapshot, keeping the list cursor on its row; a
    /// failed read keeps the old one and says so.
    fn take(&mut self, snap: Snap) {
        match snap {
            Ok(s) if self.loaded && *s == self.snap => {}
            Ok(s) => {
                let focused = self.focused_row();
                let had = self.inbox_count() != (0, 0);
                let followed = self.followed();
                let before = std::mem::replace(&mut self.snap, *s);
                self.loaded = true;
                self.drop_stale_picks(&before);
                let gone =
                    |id: &String| self.decision(id).is_some_and(|d| !d.replaced_by.is_empty());
                let gone: Vec<String> = followed.into_iter().filter(gone).collect();
                self.replaced.extend(gone);
                if had {
                    self.close_empty_inbox();
                }
                self.refresh_note();
                self.refresh_thread();
                self.refocus(&focused);
                if matches!(self.scr, Screen::List | Screen::Thread) {
                    self.say_replaced(&before.open);
                } else if hides_list(self.scr) && self.unsaid.is_empty() {
                    self.unsaid = before.open;
                }
            }
            Err(e) => self.say(e, false),
        }
    }

    fn on_loaded(&mut self, snap: Snap, draft_gen: u64) {
        self.loading = false;
        self.loaded_at = Some(self.now());
        let ok = snap.is_ok();
        self.take(snap);
        if ok {
            if draft_gen == self.draft_gen && !self.saving && self.draft_ops.is_empty() {
                self.drafts.clone_from(&self.snap.drafts);
            }
            self.ring();
            self.nag();
            self.projects_due();
            self.prune_threads_open();
            // A send or talk in flight changes the db under the pass; its own
            // answer reconciles the screen instead.
            if self.busy.is_empty() {
                self.follow();
            } else {
                self.skipped_live = true;
            }
            self.clamp_cursor();
        }
        if std::mem::take(&mut self.again) {
            self.reload();
        }
        self.tick();
    }

    /// Brings the round or the session on screen up to the snapshot.
    fn follow(&mut self) {
        self.skipped_live = false;
        if self.p.is_some() {
            self.live_pass();
        } else if matches!(
            self.scr,
            Screen::Session | Screen::All | Screen::TalkWho | Screen::TalkPick | Screen::TalkNote
        ) {
            self.live_session();
        }
    }

    /// The questions [`Self::follow`] still answers for.
    fn followed(&self) -> Vec<String> {
        match &self.p {
            Some(p) => {
                let live = p.order.iter().filter(|id| !p.gone.contains(*id));
                live.cloned().collect()
            }
            None => {
                let live = self.known.iter().filter(|(_, live)| **live);
                live.map(|(id, _)| id.clone()).collect()
            }
        }
    }

    /// Hands the replaced questions of a round or session that was left before
    /// it was followed to the line on dropped picks.
    fn lose_replaced(&mut self) {
        let followed = self.followed();
        for id in std::mem::take(&mut self.replaced) {
            if followed.contains(&id) {
                self.replaced.push(id);
            } else if !self.glance.told(&id)
                && let Some(d) = self.decision(&id)
            {
                let swap = self.swap(d);
                self.lost_swaps.push(swap);
            }
        }
    }

    /// Whether the screen shows the line on the replaced questions.
    fn shows_glance(&self) -> bool {
        let line = &self.glance.line;
        match self.scr {
            Screen::List | Screen::Thread | Screen::Note => self.flash.text.contains(line),
            Screen::Session => {
                self.copied.contains(line) || self.markers.iter().any(|m| m.contains(line))
            }
            _ if self.copied.is_empty() => self.event().contains(line),
            _ => self.copied.contains(line),
        }
    }

    /// The last thing that changed the walk, or the session off a walk.
    fn event(&self) -> String {
        let last = match &self.p {
            Some(p) => p.notes.last(),
            None => self.markers.last(),
        };
        last.cloned().unwrap_or_default()
    }

    /// What waited for the command in flight.
    fn once_idle(&mut self, was: &[String; 3], glance: &str) {
        if !self.busy.is_empty() {
            return;
        }
        if self.skipped_live {
            self.follow();
            self.clamp_cursor();
        }
        self.lose_replaced();
        self.say_unsaid();
        // Kept until a screen that draws them is up.
        let drawn = matches!(
            self.scr,
            Screen::List
                | Screen::Thread
                | Screen::Note
                | Screen::Session
                | Screen::Walk
                | Screen::Review
        );
        let mut lost = if drawn {
            self.take_lost()
        } else {
            String::new()
        };
        let line = &self.glance.line;
        // What the action itself had to say took the line's place.
        if drawn && line != glance && !lost.contains(line) && !self.shows_glance() {
            lost = if lost.is_empty() {
                line.clone()
            } else {
                format!("{line}; {lost}")
            };
        }
        if !lost.is_empty() {
            // Keep what this update said; an older line may still claim the pick.
            // The session screen shows its events beside this line.
            let event = if self.p.is_some() {
                self.event()
            } else {
                String::new()
            };
            let now = [&self.flash.text, &self.copied, &event];
            let new = now
                .into_iter()
                .zip(was)
                .find(|(now, was)| !now.is_empty() && now != was);
            let said = match new {
                Some((line, _)) => format!("{lost}; {line}"),
                None => lost,
            };
            // One of the two lines, whichever this screen shows.
            if matches!(self.scr, Screen::List | Screen::Thread | Screen::Note) {
                self.copied.clear();
                self.say(said, false);
            } else {
                self.hush();
                self.copied = said;
            }
        }
    }

    /// Whether the key is too early to be an answer to what is on screen: a
    /// held key, or a press made as the question or review came up.
    fn too_early(&mut self, key: &str) -> bool {
        let now = (self.mono)();
        let last = self.last_press.replace((key.to_owned(), now));
        let wait = match self.scr {
            Screen::Walk if ["enter", "a", "b", "c", "d", "f", "s", "t"].contains(&key) => {
                QUESTION_WAIT
            }
            Screen::Review if key == "enter" => REVIEW_WAIT,
            _ => return false,
        };
        last.is_some_and(|(was, at)| was == key && now.duration_since(at) < REPEAT)
            || self
                .appeared
                .is_some_and(|at| now.duration_since(at) < wait)
    }

    /// The revision of the question on screen.
    fn shown_rev(&self) -> Option<i64> {
        let cur = self.p.as_ref().map(|p| &*p.cur)?;
        self.decision(cur).map(|d| d.rev)
    }

    /// Times a question, or a new text of it, or a review, that has just come
    /// on screen.
    fn note_appeared(&mut self, ((scr, cur), rev): ((Screen, String), Option<i64>)) {
        let new = match self.scr {
            // Back from the question's own screens it is not new.
            Screen::Walk => {
                !(matches!(
                    scr,
                    Screen::Walk | Screen::Full | Screen::Free | Screen::Confirm
                ) && self.on_screen().1 == cur
                    && self.shown_rev() == rev)
            }
            Screen::Review => scr != Screen::Review,
            _ => false,
        };
        if new {
            self.appeared = Some((self.mono)());
        }
    }

    fn clamp_cursor(&mut self) {
        let n = self.menu_len();
        if n > 0 {
            self.cursor = self.cursor.min(n - 1);
        }
    }

    fn on_sessions(&mut self, sessions: Sessions) {
        self.fetching = false;
        self.fetched_at = Some(self.now());
        let had = self.sessions.is_some();
        self.set_sessions(sessions);
        self.apply_due();
        // A session that came back may be what a delivery waits for.
        if had && self.snap.pass_due {
            self.run_pass();
        }
        if std::mem::take(&mut self.fetch_again) {
            self.fetch();
        }
    }

    /// A failed read keeps the last list: no session ended because of it.
    fn set_sessions(&mut self, sessions: Sessions) {
        self.fetch_failed = sessions.is_none();
        if sessions.is_some() {
            self.sessions = sessions;
        }
    }

    /// One banner per decision or unread note not seen before; the first
    /// read only learns what is already there.
    fn ring(&mut self) {
        let new = match &self.seen {
            Some(seen) => view::notices(&self.snap.open, &self.snap.notes, seen),
            None => Vec::new(),
        };
        let seen = self.seen.get_or_insert_default();
        seen.extend(self.snap.open.iter().map(|d| d.id.clone()));
        seen.extend(self.snap.notes.iter().map(Note::label));
        for n in new {
            self.cmd(move |c| {
                c.client.notify(&n.title, &n.body);
                c.client.push(&n.push);
                None
            });
        }
    }

    /// Starts one board pass over the tasks without an answer that were not
    /// tried lately; rows show the answer once a later read finds it.
    fn projects_due(&mut self) {
        if !self.board || self.proj_busy {
            return;
        }
        let now = self.now();
        let tasks: Vec<String> = self
            .snap
            .unresolved
            .iter()
            .filter(|t| since(self.proj_tried.get(*t).copied(), now) >= PROJECT_RETRY)
            .cloned()
            .collect();
        if tasks.is_empty() {
            return;
        }
        self.proj_tried
            .extend(tasks.iter().map(|t| (t.clone(), now)));
        self.proj_busy = true;
        self.cmd(move |c| {
            if let Ok(ib) = c.inbox() {
                ib.resolve_projects(&tasks);
            }
            Some(Msg::Projects)
        });
    }

    // -------------------------------------------------------------- timers --

    /// Starts everything whose time has come.
    fn tick(&mut self) {
        let now = self.now();
        if !self.busy.is_empty() {
            self.spin += 1;
        }
        if self.flash.ok && since(Some(self.flash.at), now) >= FLASH {
            self.hush();
        }
        self.tick_chief(now);
        if since(self.loaded_at, now) >= REREAD {
            self.reload();
        }
        if !self.loaded {
            return;
        }
        if since(self.fetched_at, now) >= self.fetch_every() && !self.fetching {
            self.fetch();
        }
        if self.snap.pass_due && since(self.pass_at, now) >= PASS_EVERY {
            self.run_pass();
        }
        if !self.dl_scanning && since(self.dl_at, now) >= SCAN_EVERY {
            self.scan_delivery();
        }
        self.apply_due();
    }

    fn fetch_every(&self) -> i64 {
        if self.events && !self.fetch_failed {
            SESSIONS_SAFETY
        } else {
            SESSIONS_POLL
        }
    }

    /// How long the runtime may sleep before the next [`Msg::Wake`].
    pub(crate) fn next_wake(&self) -> Duration {
        let now = self.now();
        let mut due: Vec<i64> = Vec::new();
        let mut after = |at: Option<Now>, secs: i64| {
            if let Some(t) = at {
                due.push((t - now).num_milliseconds() + secs * 1000);
            }
        };
        if !self.loading {
            after(self.loaded_at, REREAD);
        }
        if self.flash.ok {
            after(Some(self.flash.at), FLASH);
        }
        if self.loaded && !self.fetching {
            after(self.fetched_at, self.fetch_every());
        }
        if self.snap.pass_due && !self.passing {
            after(self.pass_at.or(Some(now)), PASS_EVERY);
        }
        if self.loaded && !self.dl_scanning {
            after(self.dl_at, SCAN_EVERY);
        }
        match &self.chief {
            Some(c) if c.done_at.is_some() => after(c.done_at, FLASH),
            Some(c) if !c.checking => after(c.checked_at, CHIEF_POLL_EVERY),
            _ => {}
        }
        for at in self.agents.retries() {
            after(Some(at), 0);
        }
        if !self.busy.is_empty() {
            due.push(83);
        }
        // Never spin on a due item that something else is holding up.
        let ms = due.into_iter().min().unwrap_or(REREAD * 1000).max(50);
        Duration::from_millis(ms.unsigned_abs())
    }

    // ------------------------------------------------------- cockpit check --

    /// Runs `then` once agent-manager verified the cockpit again, or at once
    /// when `needed` is false.
    fn check_cockpit(&mut self, needed: bool, then: Then) {
        if !needed {
            self.go(then);
            return;
        }
        self.busy = "Verifying cockpit…".into();
        let cockpit = self.cockpit;
        self.cmd(move |c| {
            Some(Msg::Verified {
                check: (c.verify)(&*c.client),
                cockpit,
                then,
            })
        });
    }

    fn go(&mut self, then: Then) {
        match then {
            Then::Send { pass, note } => self.send_checked(pass, note),
            Then::Stage {
                pass,
                id,
                choice,
                rev,
            } => self.stage_confirmed(pass, &id, choice, rev),
            Then::MarkRan { pass, id, rev } => self.mark_ran(pass, id, rev),
            Then::OpenYolo { id, conversation } => self.open_yolo(&id, &conversation),
            Then::QueueYolo {
                id,
                name,
                conversation,
                set,
            } => self.queue_yolo(id, name, conversation, set),
        }
    }

    /// A refusal locks prod asks until a restart and drops the staged picks
    /// that rested on it; a failed check changes nothing.
    fn reject_cockpit(&mut self, (verdict, why): (Cockpit, String)) {
        let why = plain_why(&why);
        let text = if verdict == Cockpit::Refused {
            self.user.store(false, Ordering::Relaxed);
            self.cockpit = false;
            self.prod_block.clone_from(&why);
            let lost = if self.picks.is_empty() {
                ""
            } else {
                "; your picked Approve or Done was dropped, not sent"
            };
            self.unstage_confirmed();
            format!("cockpit no longer verified: {why}{lost}")
        } else {
            format!("cockpit check failed: {why}; try again")
        };
        self.copied.clone_from(&text);
        self.say(text, false);
    }

    // -------------------------------------------------------------- update --

    /// Handles one message; the runtime draws and drains `out` after it.
    pub(crate) fn update(&mut self, msg: Msg) {
        let (scr, cursor) = (self.scr, self.cursor);
        let resized = matches!(msg, Msg::Term(Event::Resize(..)));
        let key = matches!(msg, Msg::Term(_));
        let was = [self.flash.text.clone(), self.copied.clone(), self.event()];
        let glance = self.glance.line.clone();
        let before = (self.on_screen(), self.shown_rev());
        let before_help = before.clone();
        self.handle(msg);
        // Read before once_idle, which may move the cursor itself.
        let moved = key && scr == Screen::Delivery && self.cursor != cursor;
        self.once_idle(&was, &glance);
        self.sync_delivery(moved);
        self.note_appeared(before);
        self.quit_once_done();
        // Another screen or question than the box was asked on.
        if self.show_help && (self.on_screen(), self.shown_rev()) != before_help {
            self.show_help = false;
            self.help_shut = Some((String::new(), (self.mono)()));
        }
        if self.scr != scr {
            self.paste_moved();
            self.open_box();
            self.scroll = match (scr, self.scr) {
                // A thread places itself as it opens.
                (_, Screen::Thread) => self.scroll,
                (Screen::Walk, _) => {
                    self.walk_scroll = self.scroll;
                    0
                }
                (Screen::Full | Screen::Free | Screen::Confirm | Screen::TalkWho, Screen::Walk) => {
                    self.walk_scroll
                }
                _ => 0,
            };
        }
        if self.w == 0 || self.h == 0 || !self.busy.is_empty() {
            return;
        }
        let old = self.body_rows;
        let mut l = self.layout(self.scr != scr || self.cursor != cursor || resized);
        let kept = self.scr == Screen::Thread && !self.thread.moved;
        if resized && !kept && old > 0 && l.body_rows != old && self.scroll > 0 {
            // Rewrapped text has other row numbers: keep the same place in it.
            self.scroll = self.scroll.saturating_mul(l.body_rows) / old;
            l = self.layout(true);
        }
        (self.scroll, self.shown, self.body_rows) = (l.scroll, l.shown, l.body_rows);
        self.blocks = l.blocks;
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Term(e) => self.on_term(e),
            Msg::Hangup => self.quit = true,
            Msg::DbChanged => self.reload(),
            Msg::Wake => self.tick(),
            Msg::SessionsChanged => self.fetch(),
            Msg::Status(id, status) => {
                self.set_status(&id, status);
                self.apply_due();
            }
            Msg::Events(up) => {
                self.events = up;
                if up {
                    // Whatever changed while the stream was down.
                    self.fetch();
                }
            }
            Msg::Sessions(s) => self.on_sessions(s),
            Msg::Loaded { snap, draft_gen } => self.on_loaded(snap, draft_gen),
            Msg::Quota(q) => {
                self.collecting = false;
                self.quota = q;
            }
            Msg::Projects => {
                self.proj_busy = false;
                self.reload();
            }
            Msg::Verified {
                check,
                cockpit,
                then,
            } => {
                self.busy.clear();
                if check.0 != Cockpit::Verified {
                    self.reject_cockpit(check);
                } else if !self.quitting && cockpit == self.cockpit {
                    self.go(then);
                }
            }
            Msg::Sent(m) => self.on_sent(m),
            Msg::DraftsSaved(r) => self.on_drafts_saved(r),
            Msg::Marked(text) => {
                self.copied = text;
                self.reload();
            }
            Msg::Opened { owner, res } => self.on_opened(&owner, res),
            Msg::Talked(m) => self.on_talked(m),
            Msg::Resolved { ids, flash, snap } => {
                self.busy.clear();
                self.take(snap);
                let from = self.notes_len();
                self.finish_talk(&ids, flash);
                self.follow();
                self.one_note(from);
            }
            Msg::ChiefBack(done) => self.on_chief_back(done),
            Msg::Retried {
                mut flash,
                ok,
                snap,
            } => {
                self.busy.clear();
                self.take(snap);
                if !ok && flash.contains(&am::exited_text(am::CHIEF_NAME)) && self.chief_stopped() {
                    flash += &format!(" · {BRING_BACK}");
                }
                self.show_list(flash);
                self.flash.ok = ok;
            }
            Msg::Choices(c) => self.on_choices(c),
            Msg::Switched {
                flash,
                ok,
                sessions,
            } => {
                self.busy.clear();
                self.set_sessions(sessions);
                self.scr = Screen::Agents;
                self.cursor = 0;
                self.say(flash, ok);
            }
            Msg::Configured(c) => self.on_configured(c),
            Msg::ChiefSent(m) => self.on_chief_sent(m),
            Msg::ChiefStatus { id, status, error } => self.on_chief_status(&id, status, &error),
            Msg::ChiefPass(m) => self.on_chief_pass(m),
            Msg::Notes { error, snap } => {
                self.take(snap);
                if !error.is_empty() {
                    self.say(error, false);
                }
                self.clamp_cursor();
            }
            Msg::NoteSent { res, snap } => self.on_note_sent(res, snap),
            Msg::Refiled { res, snap } => self.on_refiled(res, snap),
            Msg::Scanned(r) => self.on_scanned(r),
            Msg::DeliveryDone { flash, ok, snap } => self.on_delivery_done(flash, ok, snap),
            Msg::Clipboard(clip) => self.on_clipboard(clip),
            Msg::SendLimit(n) => self.on_send_limit(n),
        }
    }

    fn set_status(&mut self, id: &str, status: String) {
        let found = self
            .sessions
            .iter_mut()
            .flatten()
            .find(|s| s.get("id").and_then(serde_json::Value::as_str) == Some(id));
        if let Some(s) = found {
            s.insert("status".into(), status.into());
        }
    }

    fn on_term(&mut self, e: Event) {
        // The terminal is the editor's until it returns.
        if self.editing != edit::Editing::Idle && !matches!(e, Event::Resize(..)) {
            return;
        }
        match e {
            Event::Resize(w, h) => {
                (self.w, self.h) = (w.into(), h.into());
                self.thread_resized();
            }
            Event::Mouse(m) if self.busy.is_empty() => match m.kind {
                MouseEventKind::ScrollUp if self.show_help => self.scroll_help(-3),
                MouseEventKind::ScrollDown if self.show_help => self.scroll_help(3),
                MouseEventKind::ScrollUp => self.scroll_by(-3),
                MouseEventKind::ScrollDown => self.scroll_by(3),
                _ => {}
            },
            Event::Paste(text) if !self.show_help => self.on_paste(&text),
            Event::Key(k) if k.kind != KeyEventKind::Release => self.on_key(k),
            _ => {}
        }
    }

    fn scroll_by(&mut self, n: isize) {
        self.scroll = self.scroll.saturating_add_signed(n);
        self.thread.follow = false;
        self.thread.moved = true;
    }

    /// The text box of the screen, None where keys are commands.
    fn text_box(&mut self) -> Option<&mut TextBox> {
        match self.scr {
            Screen::Free => Some(&mut self.ta),
            Screen::Reply => Some(&mut self.reply.now),
            Screen::ReviewNote => Some(&mut self.review_note.now),
            Screen::TalkNote | Screen::Refile | Screen::Model => Some(&mut self.ti),
            Screen::Chief => Some(&mut self.chief_box.now),
            _ => None,
        }
    }

    /// [`Self::text_box`], to read.
    fn shown_box(&self) -> Option<&TextBox> {
        match self.scr {
            Screen::Free => Some(&self.ta),
            Screen::Reply => Some(&self.reply.now),
            Screen::ReviewNote => Some(&self.review_note.now),
            Screen::TalkNote | Screen::Refile | Screen::Model => Some(&self.ti),
            Screen::Chief => Some(&self.chief_box.now),
            _ => None,
        }
    }

    /// The model and refile fields are one line.
    fn open_box(&mut self) {
        let line = matches!(self.scr, Screen::Model | Screen::Refile);
        let regs = self.registers.clone();
        if let Some(b) = self.text_box() {
            b.open(regs.as_ref(), line);
        }
    }

    fn on_key(&mut self, k: KeyEvent) {
        self.glance = pass::Glance::default();
        let name = key_name(&k);
        if !matches!(name.as_str(), "q" | "esc" | "ctrl+c")
            && std::mem::take(&mut self.quit_asked)
            && self.flash.text.contains(" again ")
        {
            // The warning no longer holds: the next quit asks again.
            self.hush();
        }
        if name == "ctrl+c" {
            self.stop_read();
            if self.quitting {
                self.quit = true;
            } else if self.busy.is_empty() && self.text_box().is_some_and(TextBox::escape) {
                self.quit_asked = false;
                self.copied.clear();
                self.box_key(&name);
            } else if self.ask_quit("ctrl+c") {
                // The warning would be under the box.
                self.show_help = false;
            } else {
                self.leave();
            }
            return;
        }
        // Timed before the busy check: a key held through a send stays held.
        let early = self.too_early(&name);
        if !self.busy.is_empty() {
            return;
        }
        if self.show_help {
            self.key_help(&name);
            if !self.show_help {
                self.help_shut = Some((name, (self.mono)()));
            }
            return;
        }
        if self.meant_for_help(&name) {
            return;
        }
        if early {
            self.copied = format!("press {name} again");
            return;
        }
        match self.scr {
            Screen::Confirm => return self.key_confirm(&name),
            Screen::YoloConfirm => return self.key_yolo_confirm(&name),
            _ => {}
        }
        // Opened before anything is cleared, so the screen under it stays put.
        if name == "?" && self.ran_ask.is_none() && self.text_box().is_none() && self.has_help() {
            if std::mem::take(&mut self.yank) {
                self.copied.clear();
            }
            (self.show_help, self.help_scroll) = (true, 0);
            return;
        }
        self.copied.clear();
        if self.key_yank(&name) {
            return;
        }
        let w = self.w;
        if name == "ctrl+g" && self.registers.is_some() && self.text_box().is_some() {
            self.box_key(&name);
            self.ask_editor();
            return;
        }
        if self.text_box().is_some() && self.hold(|| Event::Key(k)) {
            return;
        }
        if self.text_box().is_some() {
            self.box_key(&name);
        }
        if let Some(b) = self.text_box() {
            // pgup and pgdn have no use in a box that follows its cursor.
            match b.key(k, w) {
                Edit::Submit => self.submit(),
                Edit::Cancel => self.cancel(),
                Edit::Clipboard => self.read_clipboard(nanduti_vim::Paste::Terminal),
                Edit::Put(at) => self.read_clipboard(at),
                Edit::Typed => self.after_box_key(),
            }
            return;
        }
        if name == "o" && self.key_open() {
            return;
        }
        if self.jump_ends(&name) {
            return;
        }
        let n = self.scroll_step(&name);
        if n != 0 {
            self.scroll_by(n);
            return;
        }
        let last = self.menu_len().saturating_sub(1);
        match name.as_str() {
            "up" | "k" | "down" | "j"
                if matches!(self.scr, Screen::Walk | Screen::Review) && self.unmarked.is_some() =>
            {
                self.unmarked = None;
            }
            "up" | "k" if self.wraps() && self.cursor == 0 => self.cursor = last,
            "down" | "j" if self.wraps() && self.cursor >= last => self.cursor = 0,
            "up" | "k" => self.cursor = self.cursor.saturating_sub(1),
            "down" | "j" => self.cursor = (self.cursor + 1).min(last),
            k => self.key_screen(k),
        }
    }

    fn key_screen(&mut self, k: &str) {
        match self.scr {
            Screen::Agents => self.key_agents(k),
            Screen::Yolo | Screen::Effort | Screen::SwitchTools | Screen::SwitchProfiles => {
                self.key_choices(k);
            }
            Screen::List => self.key_list(k),
            Screen::Session => self.key_session(k),
            Screen::Walk => self.key_walk(k),
            Screen::Full => {
                if matches!(k, "esc" | "q" | "v") {
                    self.scr = Screen::Walk;
                }
            }
            Screen::Review => self.key_review(k),
            Screen::Jump => self.key_jump(k),
            Screen::All => self.key_all(k),
            Screen::TalkWho => self.key_talk_who(k),
            Screen::TalkPick => self.key_talk_pick(k),
            Screen::Note => self.key_note(k),
            Screen::Thread => self.key_thread(k),
            Screen::Delivery | Screen::DeliveryEntry => self.key_delivery(k),
            _ => {}
        }
    }

    /// ctrl+d in a text box.
    fn submit(&mut self) {
        if !self.fits() {
            return;
        }
        // A read still running must not join a later message.
        self.cancel_read();
        match self.scr {
            Screen::Free => self.save_free(true),
            Screen::Reply => self.send_reply(),
            Screen::TalkNote => {
                self.ti.keep();
                let note = self.ti.value().trim().to_owned();
                self.resolve(note);
            }
            Screen::ReviewNote if self.changed_under_note => {
                self.say(ROUND_CHANGED, false);
            }
            Screen::ReviewNote => {
                self.review_note.now.keep();
                let note = self.review_note.now.value().trim().to_owned();
                if let Some(p) = &mut self.p {
                    p.note.clone_from(&note);
                }
                self.send(note);
            }
            Screen::Refile => self.refile(),
            Screen::Model => self.submit_model(),
            Screen::Chief => self.send_chief(),
            _ => {}
        }
    }

    /// esc in a text box.
    fn cancel(&mut self) {
        if matches!(self.scr, Screen::Refile | Screen::Model) && self.holds_change() {
            return;
        }
        match self.scr {
            Screen::Free => self.esc_free(),
            Screen::Reply => self.close_reply(),
            Screen::TalkNote => self.esc_talk_note(),
            Screen::ReviewNote => self.leave_review_note(),
            Screen::Refile => self.leave_refile("", false),
            Screen::Model => {
                self.scr = Screen::Agents;
                self.cursor = 0;
            }
            Screen::Chief => self.leave_chief("", false),
            _ => {}
        }
    }

    fn menu_len(&self) -> usize {
        match self.scr {
            Screen::List => self.list_rows().len(),
            Screen::Agents => self.agent_items().len(),
            Screen::Yolo | Screen::Effort | Screen::SwitchTools | Screen::SwitchProfiles => {
                self.agents.choices.len()
            }
            Screen::Session => pass::SESSION_MENU.len(),
            Screen::Walk => self
                .walk_decision()
                .map_or(0, |d| layout::question_menu(d, self.locked(d)).len()),
            Screen::Review => pass::REVIEW_MENU.len(),
            Screen::Jump => self.jump_items().len(),
            Screen::All => self.session_open().len(),
            Screen::TalkWho => self.round_open().len(),
            Screen::TalkPick => self.talk_open.len(),
            Screen::Delivery => self.delivery_shown().len(),
            _ => 0,
        }
    }

    /// Whether up and down wrap around: only in the Inbox list.
    fn wraps(&self) -> bool {
        self.scr == Screen::List && self.inbox_open
    }

    /// g and G: the top and bottom of the cursor lists and the body screens.
    fn jump_ends(&mut self, k: &str) -> bool {
        if k != "g" && k != "G" {
            return false;
        }
        let bottom = k == "G";
        match self.scr {
            Screen::Full | Screen::Note | Screen::Confirm | Screen::DeliveryEntry => {
                self.scroll = if bottom { usize::MAX } else { 0 };
                return true;
            }
            Screen::Thread => return false,
            _ => {}
        }
        let n = self.menu_len();
        if n == 0 {
            return false;
        }
        self.cursor = if bottom { n - 1 } else { 0 };
        self.unmarked = None;
        self.scroll = 0;
        true
    }

    /// How far k scrolls the body, 0 when it does not scroll here.
    fn scroll_step(&self, k: &str) -> isize {
        let half = isize::try_from((self.shown / 2).max(1)).unwrap_or(1);
        let reads = matches!(
            self.scr,
            Screen::Full | Screen::Note | Screen::Thread | Screen::Confirm | Screen::DeliveryEntry
        );
        match k {
            "pgdown" | "ctrl+d" | "ctrl+f" => half,
            "pgup" | "ctrl+u" | "ctrl+b" => -half,
            "J" => 3,
            "K" => -3,
            "down" | "j" if reads => 1,
            "up" | "k" if reads => -1,
            _ => 0,
        }
    }

    /// Text typed but not sent or saved; the panel keeps it only while it runs.
    fn unsent(&self) -> bool {
        let flying = |s: Screen| self.sending() && self.scr == s;
        self.chief_box.unsent(flying(Screen::Chief))
            || self.reply.unsent(flying(Screen::Reply))
            || self.review_note.unsent(flying(Screen::ReviewNote))
            || match self.scr {
                Screen::Free => !self.ta.is_blank() && self.ta.value() != self.free_was,
                Screen::TalkNote => !self.ti.is_blank(),
                Screen::Refile => self.ti.value() != self.refile_note.task,
                Screen::Model => {
                    let was = zen_am::field(&self.agents.target, "model");
                    self.ti.mode().is_some() && self.ti.value() != was
                }
                _ => false,
            }
    }

    /// Refuses the first press of a key that quits while text is unsent, or,
    /// except ctrl+c, while confirmed picks are.
    fn ask_quit(&mut self, key: &str) -> bool {
        let typed = self.unsent();
        let picked = self.picks.len();
        if self.quit_asked || (!typed && (picked == 0 || key == "ctrl+c")) {
            return false;
        }
        self.quit_asked = true;
        let them = if picked == 1 { "it" } else { "them" };
        let what = if picked == 1 {
            "Approve or Done"
        } else {
            "Approves or Dones"
        };
        let drops =
            format!("{picked} confirmed {what} not sent: {key} again quits and drops {them}");
        let text = match (typed, picked) {
            (true, 0) => format!("unsent text: {key} again to quit"),
            (true, _) => format!("unsent text; {drops}"),
            (false, _) => drops,
        };
        if self.scr == Screen::List {
            self.say(text, false);
        } else {
            self.copied = text;
        }
        true
    }

    /// q: leaves once every queued draft write has landed.
    fn leave(&mut self) {
        self.quitting = true;
        self.cancel_read();
        self.write_drafts();
        self.quit_once_done();
        if !self.quit && self.sending() {
            let text = "Finishing a send; ctrl+c again leaves now…";
            if self.busy.is_empty() {
                self.say(text, false);
            } else {
                self.busy = text.into();
            }
        }
    }

    /// A send cut off after its message left would go out again later.
    fn sending(&self) -> bool {
        self.passing || !self.busy.is_empty()
    }

    fn quit_once_done(&mut self) {
        let saved = !self.saving && self.draft_ops.is_empty();
        self.quit |= self.quitting && saved && !self.sending();
    }

    fn project_of(&self, task: &str) -> &str {
        self.snap.projects.get(task).map_or("", String::as_str)
    }

    /// A prod-action ask this panel may not answer.
    fn locked(&self, d: &Decision) -> bool {
        d.prod.is_some() && !self.is_user()
    }

    // ---------------------------------------------------------------- copy --

    /// y then a block's number copies it; reports whether k was consumed. Any
    /// other key after y cancels the copy and acts as usual, but one that
    /// answers "Did you run it?" only closes the question.
    fn key_yank(&mut self, k: &str) -> bool {
        if let Some((id, rev)) = self.ran_ask.take() {
            if k != "y" {
                return true;
            }
            let pass = self.p.as_ref().map_or(0, |p| p.n);
            self.check_cockpit(self.cockpit, Then::MarkRan { pass, id, rev });
            return true;
        }
        let pending = std::mem::take(&mut self.yank);
        let copies = matches!(
            self.scr,
            Screen::Note
                | Screen::Walk
                | Screen::Full
                | Screen::Thread
                | Screen::Session
                | Screen::All
        );
        if !copies || (!pending && k != "y") {
            return false;
        }
        self.blocks = self.layout(false).blocks;
        if !pending {
            self.yank = !self.blocks.is_empty();
            self.copied = if self.yank {
                "copy which block? press its number".into()
            } else {
                "no code block here".into()
            };
            return true;
        }
        let Ok(n) = k.parse::<usize>() else {
            return false;
        };
        if let Some(src) = n.checked_sub(1).and_then(|i| self.blocks.get(i)) {
            (self.copy)(src);
            self.copied = format!("copied {k}");
            let runs = self
                .walk_decision()
                .filter(|_| self.scr == Screen::Walk)
                .filter(|d| d.kind == store::KIND_AGENT_RUNS && d.confirmed_at.is_empty())
                .map(|d| (d.id.clone(), d.rev));
            if runs.is_some() {
                self.copied += " · Did you run it? type y (any other key: no)";
                self.ran_ask = runs;
            }
        }
        true
    }

    fn mark_ran(&mut self, pass: u64, id: String, rev: i64) {
        let live = !self.cockpit || self.session_live(&id);
        let same = self.p.as_ref().map_or(0, |p| p.n) == pass;
        let now = match self.decision(&id) {
            Some(d) if d.status == "open" && live && same => d.rev,
            _ => return,
        };
        if now != rev {
            self.copied = format!("{id} changed: read it again before confirming");
            return;
        }
        self.cmd(move |c| {
            Some(Msg::Marked(
                match c.inbox().and_then(|ib| ib.mark_ran(&id, rev)) {
                    Ok(()) => "recorded: you ran it; the agent skips its run".into(),
                    Err(e) => e.msg,
                },
            ))
        });
    }

    /// Whether the session that asked `id` can still receive.
    fn session_live(&self, id: &str) -> bool {
        self.decision(id).is_some_and(|d| {
            zen_inbox::am::live(zen_inbox::am::find(&self.sessions, &d.session_id))
        })
    }

    /// The question on screen while walking.
    fn walk_decision(&self) -> Option<&Decision> {
        if !matches!(
            self.scr,
            Screen::Walk | Screen::Free | Screen::Full | Screen::Confirm
        ) {
            return None;
        }
        self.decision(&self.p.as_ref()?.cur)
    }

    /// The screen as rows of the pane.
    pub(crate) fn view(&self) -> Vec<L> {
        self.render()
    }
}
