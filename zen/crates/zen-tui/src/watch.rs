//! Runs the panel: the terminal, the event sources and the loop between them.
//! Nothing polls the db. A write to its WAL file, a line of agent-manager's
//! event stream, a key or a deadline wakes the loop; else it sleeps.

use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::cursor::Show;
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use notify::{RecursiveMode, Watcher};
use ratatui::Terminal;
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::style::Style;
use rustix::termios::{self, OptionalActions, QueueSelector};
use serde_json::Value;
use signal_hook::consts::{SIGINT, SIGQUIT};
use signal_hook::flag;
use zen_inbox::store::Inbox;

use crate::app::{App, Ctx, Msg};
use crate::editor::{self, Edited};
use crate::guard;
use crate::line::L;

/// Writes to the db come in bursts, and other tools log to it: one read
/// covers all that land within the first, reads stay the second apart.
const DB_SETTLE: Duration = Duration::from_millis(60);
/// Agents' tool calls write to the db all day; a first write after a pause is
/// still read at once.
const DB_GAP: Duration = Duration::from_secs(2);
const SESSIONS_GAP: Duration = Duration::from_secs(1);
/// How long a lost event stream stays down before it is started again.
const STREAM_RETRY: Duration = Duration::from_secs(30);

/// Mouse clicks and the wheel, not motion: each report wakes the panel.
const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1006h";
const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1000l";
/// Modes an editor that was killed may leave on: motion and focus reports,
/// paste brackets, application keys, a scroll region, colours, key protocols.
const EDITOR_LEFT: &str = "\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?2004l\x1b[?1l\x1b>\x1b[r\x1b[0m\x1b[0 q\x1b[<u\x1b[>4;0m";

/// Puts the terminal back however the panel ends.
struct Screen;

impl Screen {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let s = Screen;
        Screen::modes()?;
        Ok(s)
    }

    fn modes() -> io::Result<()> {
        execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
        print!("{MOUSE_ON}");
        io::stdout().flush()
    }

    fn leave() {
        print!("{MOUSE_OFF}");
        let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        Screen::leave();
    }
}

/// SIGINT and SIGQUIT end the panel as ever, except while this is false: an
/// editor shares the terminal, and its ctrl+c must not take the panel along.
fn signals() -> Arc<AtomicBool> {
    static ENDS: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    Arc::clone(ENDS.get_or_init(|| {
        let ends = Arc::new(AtomicBool::new(true));
        for signal in [SIGINT, SIGQUIT] {
            let _ = flag::register_conditional_default(signal, Arc::clone(&ends));
        }
        ends
    }))
}

/// Runs `cmd` with the terminal as the shell left it, then takes it back
/// however the command ended.
fn suspended(cmd: &mut Command) -> io::Result<ExitStatus> {
    let ends = signals();
    ends.store(false, Ordering::SeqCst);
    Screen::leave();
    let _ = execute!(io::stdout(), Show);
    // An editor that dies in raw mode leaves it on, and raw mode would then
    // save that as the mode to go back to.
    let cooked = termios::tcgetattr(io::stdin()).ok();
    let status = cmd.status();
    print!("{EDITOR_LEFT}");
    if let Some(mode) = &cooked {
        let _ = termios::tcsetattr(io::stdin(), OptionalActions::Now, mode);
    }
    let _ = enable_raw_mode();
    // What arrived in cooked mode wakes no poll until the next key, so late
    // replies to the editor's terminal queries are waited for and flushed.
    thread::sleep(REPLIES);
    let _ = termios::tcflush(io::stdin(), QueueSelector::IFlush);
    let _ = Screen::modes();
    print!("\x1b[2J");
    let _ = io::stdout().flush();
    ends.store(true, Ordering::SeqCst);
    status
}

/// agent-manager's event stream; its child goes with the panel.
struct Stream {
    child: Arc<Mutex<Option<Child>>>,
    stop: Arc<AtomicBool>,
}

impl Stream {
    /// Follows `agent-manager __watch` (nanduti) and starts it again when it
    /// ends. While it is down, or on an agent-manager without it, the panel
    /// polls the sessions.
    fn start(tx: Sender<Msg>) -> Self {
        let s = Stream {
            child: Arc::default(),
            stop: Arc::default(),
        };
        let (child, stop) = (Arc::clone(&s.child), Arc::clone(&s.stop));
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                follow(&tx, &child, &stop);
                if tx.send(Msg::Events(false)).is_err() {
                    return;
                }
                thread::sleep(STREAM_RETRY);
            }
        });
        s
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let mut slot = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(mut c) = slot.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn follow(tx: &Sender<Msg>, slot: &Mutex<Option<Child>>, stop: &AtomicBool) {
    let spawned = Command::new("agent-manager")
        .arg("__watch")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = spawned else {
        return;
    };
    let out = child.stdout.take();
    {
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
        }
        *slot = Some(child);
    }
    for l in out
        .into_iter()
        .flat_map(|o| BufReader::new(o).lines())
        .map_while(Result::ok)
    {
        if let Some(m) = session_event(&l)
            && tx.send(m).is_err()
        {
            break;
        }
    }
    let ended = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(mut c) = ended {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// What one line of the stream means for the panel; None for nothing.
fn session_event(line: &str) -> Option<Msg> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("subscribed").and_then(Value::as_bool) == Some(true) {
        return Some(Msg::Events(true));
    }
    let text = |k: &str| v.get(k).and_then(Value::as_str);
    match (text("event")?, text("id"), text("status")) {
        ("status", Some(id), Some(status)) => Some(Msg::Status(id.into(), status.into())),
        ("changed" | "sessions" | "status", ..) => Some(Msg::SessionsChanged),
        _ => None,
    }
}

fn wal(db: &Path) -> PathBuf {
    let mut p = db.as_os_str().to_owned();
    p.push("-wal");
    p.into()
}

/// Wakes the panel on each commit. Only the WAL file is watched: a watch opens
/// it, and closing any handle on the db file itself would drop sqlite's locks.
fn watch_db(db: &Path, tx: Sender<Msg>) -> notify::Result<impl Watcher + use<>> {
    let mut w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        if e.is_ok_and(|e| !e.kind.is_access()) {
            let _ = tx.send(Msg::DbChanged);
        }
    })?;
    w.watch(&wal(db), RecursiveMode::NonRecursive)?;
    Ok(w)
}

/// Holds a kind of event back so a burst of them costs one read.
#[derive(Default)]
struct Hold {
    due: Option<Instant>,
    last: Option<Instant>,
}

impl Hold {
    fn note(&mut self, now: Instant, settle: Duration, gap: Duration) {
        let open = self.last.map_or(now, |t| t + gap);
        self.due.get_or_insert((now + settle).max(open));
    }

    fn take(&mut self, now: Instant) -> bool {
        let ready = self.due.is_some_and(|t| t <= now);
        if ready {
            self.due = None;
            self.last = Some(now);
        }
        ready
    }
}

pub(crate) fn draw<B: Backend>(
    term: &mut Terminal<B>,
    rows: &[L],
    colour: bool,
) -> Result<(), B::Error> {
    term.draw(|f| {
        let area = f.area();
        for (y, l) in (area.top()..area.bottom()).zip(rows) {
            f.buffer_mut().set_line(area.left(), y, l, area.width);
        }
        if !colour {
            f.buffer_mut().set_style(area, Style::reset());
        }
    })
    .map(drop)
}

/// Starts the commands the panel queued, each on a thread of its own.
fn start(app: &mut App, ctx: &Arc<Ctx>, tx: &Sender<Msg>) {
    for cmd in app.out.drain(..) {
        let (ctx, tx) = (Arc::clone(ctx), tx.clone());
        thread::spawn(move || {
            if let Some(m) = cmd(&ctx) {
                let _ = tx.send(m);
            }
        });
    }
}

/// How long the terminal must be still before an editor's late replies are
/// taken to be over, and the most that is waited for it.
const REPLIES: Duration = Duration::from_millis(100);
const REPLIES_CAP: Duration = Duration::from_secs(1);

/// Drops what the terminal sends until nothing comes for `quiet`.
fn drain(quiet: Duration) {
    let until = Instant::now() + REPLIES_CAP;
    while event::poll(quiet).unwrap_or(false) && event::read().is_ok() && Instant::now() < until {}
}

/// The key that may start an editor.
fn editor_key(e: &Event) -> bool {
    matches!(e, Event::Key(k) if k.kind != KeyEventKind::Release
        && k.code == KeyCode::Char('g')
        && k.modifiers.contains(KeyModifiers::CONTROL))
}

/// Sends what `read` gets. After an [`editor_key`] it reads nothing until the
/// loop answers on `go`, so an editor gets every byte typed for it.
fn forward(mut read: impl FnMut() -> io::Result<Event>, tx: &Sender<Msg>, go: &Receiver<()>) {
    while let Ok(e) = read() {
        let wait = editor_key(&e);
        if tx.send(Msg::Term(e)).is_err() || (wait && go.recv().is_err()) {
            return;
        }
    }
    // The terminal is gone.
    let _ = tx.send(Msg::Hangup);
}

fn read_keys(tx: Sender<Msg>, go: Receiver<()>) {
    thread::spawn(move || forward(event::read, &tx, &go));
}

/// A dark terminal unless `$COLORFGBG` names a light background; tmux, where
/// the cockpit runs, answers no colour query.
fn dark() -> bool {
    let v = std::env::var("COLORFGBG").unwrap_or_default();
    !matches!(v.rsplit(';').next(), Some("7" | "15"))
}

/// Runs the panel until the user quits.
pub fn run(mut ctx: Ctx) -> Result<(), String> {
    let access = guard::access(&*ctx.client);
    ctx.board = true;
    ctx.housekeeping = true;
    ctx.vim = std::env::var_os("ZEN_VIM").is_none_or(|v| v != "0");
    ctx.editor = editor::command();
    ctx.popup = true;
    // Fails before the screen changes, and leaves the WAL file in place.
    ctx.read(|ib: &Inbox| ib.notes(false).map(drop))
        .map_err(|e| e.msg)?;
    let state = zen_core::paths::home().join(".cache/zen/inbox-panel.json");
    let mut app = App::new(&ctx, &access, state);
    app.set_dark(dark());
    let (tx, rx) = mpsc::channel();
    let ctx = Arc::new(ctx);
    // Without a watcher the panel still reads every half minute.
    let _db = watch_db(&ctx.db, tx.clone());
    let _stream = Stream::start(tx.clone());
    let io = |e: io::Error| format!("terminal: {e}");
    let _screen = Screen::enter().map_err(io)?;
    let hook = std::panic::take_hook();
    // A command that panicked would leave the panel waiting for its answer.
    std::panic::set_hook(Box::new(move |info| {
        Screen::leave();
        hook(info);
        std::process::exit(101);
    }));
    let mut term = Terminal::new(CrosstermBackend::new(io::stdout())).map_err(io)?;
    let size = term.size().map_err(io)?;
    app.start(size.width.into(), size.height.into());
    let (go, parked) = mpsc::channel();
    read_keys(tx.clone(), parked);
    signals();
    let cx = Arc::clone(&ctx);
    let mut run_editor = move |text: &str| {
        let mut redraw = false;
        let out = editor::edit(text, &cx.cache, &cx.editor, cx.popup, &mut |cmd| {
            redraw = true;
            suspended(cmd)
        });
        // Typed at the panel meanwhile, or ahead of the editor: not for it.
        // After a suspended one, its terminal queries may still be answered.
        let quiet = if redraw { REPLIES } else { Duration::ZERO };
        drain(quiet);
        (out, redraw)
    };
    let keys = Keys {
        go: &go,
        editor: &mut run_editor,
    };
    pump(&mut app, &mut term, &ctx, &tx, &rx, keys).map_err(io)
}

/// What the loop needs for ctrl+g: the key reader's go-ahead, and the editor,
/// which says whether the screen must be drawn afresh.
struct Keys<'a> {
    go: &'a Sender<()>,
    editor: &'a mut dyn FnMut(&str) -> (Edited, bool),
}

fn pump<B: Backend>(
    app: &mut App,
    term: &mut Terminal<B>,
    ctx: &Arc<Ctx>,
    tx: &Sender<Msg>,
    rx: &Receiver<Msg>,
    keys: Keys,
) -> Result<(), B::Error> {
    let colour = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let (mut db, mut sessions) = (Hold::default(), Hold::default());
    let mut wake = Instant::now() + app.next_wake();
    let mut last: Vec<L> = Vec::new();
    // Held-back events alone change nothing on screen.
    let mut changed = true;
    loop {
        start(app, ctx, tx);
        if std::mem::take(&mut changed) {
            let rows = app.view();
            if rows != last {
                draw(term, &rows, colour)?;
                last = rows;
            }
        }
        if app.quit {
            return Ok(());
        }
        let until = [Some(wake), db.due, sessions.due];
        let until = until.into_iter().flatten().min().unwrap_or(wake);
        let first = match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        // A held key or a paste typed fast draws once.
        for m in first.into_iter().chain(rx.try_iter()) {
            let now = Instant::now();
            match m {
                Msg::DbChanged => db.note(now, DB_SETTLE, DB_GAP),
                Msg::SessionsChanged => sessions.note(now, DB_SETTLE, SESSIONS_GAP),
                Msg::Hangup => return Ok(()),
                Msg::Term(Event::Resize(..)) => {
                    // The size now: a drag queues many. Drawing at a new size
                    // clears the screen; `Terminal::clear` would ask for the
                    // cursor, and the key reader would eat the answer.
                    let s = term.size()?;
                    last.clear();
                    app.update(Msg::Term(Event::Resize(s.width, s.height)));
                    changed = true;
                }
                m => {
                    let edits = matches!(&m, Msg::Term(e) if editor_key(e));
                    app.update(m);
                    changed = true;
                    if !edits {
                        continue;
                    }
                    // Nothing else is handled until the editor returns, so the
                    // box it was opened from is still the one on screen.
                    if let Some(text) = app.take_edit() {
                        let (out, redraw) = (keys.editor)(&text);
                        app.edited(out);
                        if redraw {
                            // Both buffers empty: every cell is written again.
                            term.swap_buffers();
                            last.clear();
                        }
                        let s = term.size()?;
                        app.update(Msg::Term(Event::Resize(s.width, s.height)));
                    }
                    // The reader may be gone.
                    let _ = keys.go.send(());
                }
            }
        }
        let now = Instant::now();
        if db.take(now) {
            app.update(Msg::DbChanged);
            changed = true;
        }
        if sessions.take(now) {
            app.update(Msg::SessionsChanged);
            changed = true;
        }
        if now >= wake {
            app.update(Msg::Wake);
            changed = true;
        }
        wake = now + app.next_wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_lines_become_messages() {
        let kind = |l: &str| match session_event(l) {
            Some(Msg::Events(true)) => "up",
            Some(Msg::Status(id, st)) if id == "a" && st == "idle" => "status",
            Some(Msg::SessionsChanged) => "read",
            None => "",
            Some(_) => "other",
        };
        assert_eq!(kind(r#"{"subscribed":true}"#), "up");
        assert_eq!(
            kind(r#"{"event":"status","id":"a","status":"idle"}"#),
            "status"
        );
        assert_eq!(kind(r#"{"event":"changed","id":"a"}"#), "read");
        assert_eq!(kind(r#"{"event":"sessions"}"#), "read");
        assert_eq!(kind(r#"{"event":"message","id":4,"session":"a"}"#), "");
        assert_eq!(kind("usage: agent-manager"), "");
    }

    #[test]
    fn the_reader_reads_nothing_after_ctrl_g_until_told_to_go() {
        let key = |c, m| Event::Key(event::KeyEvent::new(KeyCode::Char(c), m));
        let mut typed = vec![
            key('a', KeyModifiers::NONE),
            key('g', KeyModifiers::CONTROL),
            key('x', KeyModifiers::NONE),
        ]
        .into_iter();
        let (tx, rx) = mpsc::channel();
        let (go, parked) = mpsc::channel();
        let reader = thread::spawn(move || {
            let read = move || typed.next().ok_or_else(|| io::Error::other("gone"));
            forward(read, &tx, &parked);
        });
        let next = || rx.recv_timeout(Duration::from_secs(5));
        assert!(matches!(next(), Ok(Msg::Term(e)) if !editor_key(&e)));
        assert!(matches!(next(), Ok(Msg::Term(e)) if editor_key(&e)));
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        assert!(go.send(()).is_ok());
        assert!(matches!(next(), Ok(Msg::Term(_))));
        assert!(matches!(next(), Ok(Msg::Hangup)));
        assert!(reader.join().is_ok());
    }

    #[test]
    fn a_burst_costs_one_read_and_reads_keep_apart() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut h = Hold::default();
        for i in 0..20 {
            h.note(t0 + ms(i), DB_SETTLE, DB_GAP);
        }
        assert!(!h.take(t0 + ms(59)));
        assert!(h.take(t0 + ms(60)));
        assert!(!h.take(t0 + ms(61)));
        h.note(t0 + ms(70), DB_SETTLE, DB_GAP);
        assert!(!h.take(t0 + ms(2059)));
        assert!(h.take(t0 + ms(2060)));
        h.note(t0 + ms(9000), DB_SETTLE, DB_GAP);
        assert!(h.take(t0 + ms(9060)));
    }

    /// The real watcher sees another connection's commit, and nothing while
    /// the db rests.
    #[test]
    fn a_commit_wakes_the_panel() {
        let dir = std::env::temp_dir().join(format!("zen-tui-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let db = dir.join("zen-flow.db");
        let open = || zen_flowdb::rusqlite::Connection::open(&db);
        let seeded = open().and_then(|c| c.execute_batch(zen_flowdb::INBOX_SCHEMA));
        assert!(seeded.is_ok());
        let reader = Inbox::open(&db);
        assert!(reader.as_ref().is_ok_and(|ib| ib.notes(false).is_ok()));
        let (tx, rx) = mpsc::channel();
        let w = watch_db(&db, tx);
        assert!(w.is_ok(), "{:?}", w.err());
        thread::sleep(Duration::from_millis(300));
        while rx.try_recv().is_ok() {}
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        for i in 0..2 {
            // Its own connection each time: closing one must not end the watch.
            let wrote = Inbox::open(&db).and_then(|ib| {
                ib.exec(
                    "INSERT INTO chats (task, text, sent_at) VALUES ('7', 'x', '')",
                    [],
                )
            });
            assert!(wrote.is_ok());
            let got = rx.recv_timeout(Duration::from_secs(5));
            assert!(matches!(got, Ok(Msg::DbChanged)), "commit {i}");
            thread::sleep(Duration::from_millis(200));
            while rx.try_recv().is_ok() {}
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A terminal whose size the test changes, and that answers no cursor
    /// query: in the real one the key reader would eat the reply.
    struct Tty {
        inner: ratatui::backend::TestBackend,
        size: Arc<Mutex<(u16, u16)>>,
        shown: Arc<Mutex<Vec<String>>>,
    }

    fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sure<T>(r: Result<T, std::convert::Infallible>) -> io::Result<T> {
        let Ok(v) = r;
        Ok(v)
    }

    impl Backend for Tty {
        type Error = io::Error;
        fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
        {
            sure(self.inner.draw(content))?;
            let b = self.inner.buffer();
            *held(&self.shown) = b
                .content
                .chunks(usize::from(b.area.width).max(1))
                .map(|r| {
                    let s: String = r.iter().map(ratatui::buffer::Cell::symbol).collect();
                    s.trim_end().to_owned()
                })
                .collect();
            Ok(())
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            sure(self.inner.hide_cursor())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            sure(self.inner.show_cursor())
        }
        fn get_cursor_position(&mut self) -> io::Result<ratatui::layout::Position> {
            Err(io::Error::other("the cursor position could not be read"))
        }
        fn set_cursor_position<P: Into<ratatui::layout::Position>>(
            &mut self,
            p: P,
        ) -> io::Result<()> {
            sure(self.inner.set_cursor_position(p))
        }
        fn clear(&mut self) -> io::Result<()> {
            sure(self.inner.clear())
        }
        fn clear_region(&mut self, t: ratatui::backend::ClearType) -> io::Result<()> {
            let (w, h) = *held(&self.size);
            self.inner.resize(w, h);
            sure(self.inner.clear_region(t))
        }
        fn size(&self) -> io::Result<ratatui::layout::Size> {
            let (w, h) = *held(&self.size);
            Ok(ratatui::layout::Size::new(w, h))
        }
        fn window_size(&mut self) -> io::Result<ratatui::backend::WindowSize> {
            sure(self.inner.window_size())
        }
        fn flush(&mut self) -> io::Result<()> {
            sure(self.inner.flush())
        }
    }

    /// The loop itself: it starts, resizes live, draws a db write it was only
    /// told of, takes a paste and quits.
    #[test]
    fn the_loop_runs_a_panel_through_resizes() {
        let dir = std::env::temp_dir().join(format!("zen-tui-loop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let db = dir.join("zen-flow.db");
        let conn = zen_flowdb::rusqlite::Connection::open(&db);
        assert!(
            conn.as_ref()
                .is_ok_and(|c| c.execute_batch(zen_flowdb::INBOX_SCHEMA).is_ok())
        );
        let client = Arc::new(crate::app::tests::Fake::default());
        let mut ctx = Ctx::new(db, client, Box::new(|c| c.verify_cockpit()));
        ctx.cache = dir.join("cache");
        ctx.quota = (dir.join("q"), dir.join("cq"));
        let ctx = Arc::new(ctx);
        let size = Arc::new(Mutex::new((92, 29)));
        let shown: Arc<Mutex<Vec<String>>> = Arc::default();
        let tty = Tty {
            inner: ratatui::backend::TestBackend::new(92, 29),
            size: Arc::clone(&size),
            shown: Arc::clone(&shown),
        };
        let (tx, rx) = mpsc::channel();
        let to = tx.clone();
        let state = dir.join("state.json");
        let panel = thread::spawn(move || {
            let mut app = App::new(&ctx, &guard::Access::default(), state);
            app.quiet_scans();
            app.start(92, 29);
            let mut term = Terminal::new(tty)?;
            let (go, _parked) = mpsc::channel();
            let keys = Keys {
                go: &go,
                editor: &mut |_| (Edited::Same, false),
            };
            pump(&mut app, &mut term, &ctx, &tx, &rx, keys)
        });
        let wait = |what: &str, rows: usize| {
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                let v = held(&shown).clone();
                if v.len() == rows && v.iter().any(|l| l.contains(what)) {
                    return;
                }
                assert!(Instant::now() < until, "no {what:?} in {v:#?}");
                thread::sleep(Duration::from_millis(5));
            }
        };
        wait("Inbox · all clear", 29);
        for (w, h) in [(44, 24), (20, 8), (140, 40), (60, 20)] {
            *held(&size) = (w, h);
            assert!(to.send(Msg::Term(Event::Resize(w, h))).is_ok());
            wait("Inbox · all clear", h.into());
        }
        let wrote = conn.and_then(|c| {
            c.execute_batch(
                "INSERT INTO decisions (id, task, seq, session_id, session_name, question, status, created_at, updated_at) \
                 VALUES ('7.1', '7', 1, 's1', 'spec', 'Go?', 'open', '2026-12-01T11:59:00+00:00', '')",
            )
        });
        assert!(wrote.is_ok());
        assert!(to.send(Msg::DbChanged).is_ok());
        wait("spec · #7 · 1 open", 20);
        let press =
            |c: char, m| Msg::Term(Event::Key(event::KeyEvent::new(event::KeyCode::Char(c), m)));
        assert!(to.send(press('c', event::KeyModifiers::NONE)).is_ok());
        assert!(
            to.send(Msg::Term(Event::Paste("1\n2\n3\n4\n5".into())))
                .is_ok()
        );
        wait("[Pasted text #1 +5 lines]", 20);
        assert!(to.send(press('c', event::KeyModifiers::CONTROL)).is_ok());
        wait("ctrl+c again to quit", 20);
        assert!(to.send(press('c', event::KeyModifiers::CONTROL)).is_ok());
        let end = panel.join();
        assert!(matches!(end, Ok(Ok(()))), "{end:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
