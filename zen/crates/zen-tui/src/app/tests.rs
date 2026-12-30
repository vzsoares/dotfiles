use std::path::Path;
use std::process::Command;

use crossterm::event::KeyEvent;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier};
use serde_json::{Value, json};
use zen_am::field;
use zen_inbox::client::{SwitchOptions, ToolOption};
use zen_inbox::store::Decision;

use super::*;
use crate::line::text_of;

mod after;
mod closing;
mod editor;
mod faults;
mod gaps;
mod help;
mod late;
mod leads;
mod lost;
mod pictures;
mod ported;
mod round;
mod stopped;
mod unsent;
mod vim;

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata");
const NOW: &str = "2026-12-01T12:00:00Z";

mod paste;

/// Runs `test` again in a child whose clock is pinned to [`NOW`]; true in
/// that child, which then does the work.
fn pinned(test: &str) -> bool {
    pinned_in(test, "UTC")
}

/// [`pinned`] under another time zone.
fn pinned_in(test: &str, zone: &str) -> bool {
    pinned_with(test, zone, "/nonexistent/state.db")
}

/// [`pinned`] reading agent-manager's state from `state`, which the child makes.
fn pinned_with(test: &str, zone: &str, state: &str) -> bool {
    if std::env::var_os("ZEN_INBOX_NOW").is_some() {
        return true;
    }
    let out = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .args([&format!("app::tests::{test}"), "--exact", "--nocapture"])
            .env("ZEN_INBOX_NOW", NOW)
            .env("ZEN_FLOW_DB", "/nonexistent/zen-flow.db")
            .env("TZ", zone)
            .env("ZEN_AM_STATE_DB", state)
            .env_remove("SSH_CONNECTION")
            .output()
    });
    assert!(out.is_ok(), "{out:?}");
    if let Ok(out) = out {
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    false
}

/// The outside world: what was sent and what it answers.
#[derive(Default)]
pub(crate) struct World {
    sessions: Vec<zen_am::Session>,
    options: SwitchOptions,
    sends: Vec<(String, String)>,
    chiefs: Vec<String>,
    notices: Vec<(String, String)>,
    pushes: Vec<String>,
    popups: usize,
    no_popup: bool,
    popup_fails: bool,
    send_error: String,
    chief_down: bool,
    /// `chief` fails with this while chief is up.
    chief_refuses: String,
    /// `agent-manager sessions` fails.
    unreadable: bool,
    chief_status: String,
    limit: usize,
    /// SQL another panel runs on this db while the limit is asked for.
    meanwhile: Option<(PathBuf, String)>,
    busy: usize,
    /// `take_back` fails with this.
    keeps_queued: Option<zen_inbox::am::Kept>,
    taken_back: Vec<i64>,
    revives: Vec<String>,
    /// `revive` fails with this.
    revive_error: String,
    /// `configure` fails with this, or with `keeps` reports success unapplied.
    refuses: String,
    keeps: bool,
    /// None verifies.
    verdict: Option<(Cockpit, String)>,
    verified: usize,
}

#[derive(Default)]
pub(crate) struct Fake(Mutex<World>);

impl Fake {
    fn w(&self) -> std::sync::MutexGuard<'_, World> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Client for Fake {
    fn sessions(&self) -> Sessions {
        let w = self.w();
        (!w.unreadable).then(|| w.sessions.clone())
    }
    fn send(&self, sid: &str, message: &str) -> (bool, String, String) {
        let mut w = self.w();
        w.sends.push((sid.into(), message.into()));
        let e = w.send_error.clone();
        (e.is_empty(), "42".into(), e)
    }
    fn chief(&self, message: &str) -> (String, String, bool) {
        let mut w = self.w();
        if w.chief_down {
            return (String::new(), "no live session named chief".into(), true);
        }
        if !w.chief_refuses.is_empty() {
            return (String::new(), w.chief_refuses.clone(), false);
        }
        w.chiefs.push(message.into());
        ("42".into(), String::new(), false)
    }
    fn chief_status(&self, _: &str) -> (String, String) {
        (self.w().chief_status.clone(), String::new())
    }
    fn message_status(&self, _: &str) -> (String, String) {
        Default::default()
    }
    fn take_back(&self, mid: i64) -> std::result::Result<(), zen_inbox::am::Kept> {
        let mut w = self.w();
        if let Some(k) = &w.keeps_queued {
            return Err(k.clone());
        }
        w.taken_back.push(mid);
        Ok(())
    }
    fn revive(&self, sid: &str) -> std::result::Result<(), String> {
        let mut w = self.w();
        w.revives.push(sid.into());
        if w.revive_error.is_empty() {
            w.chief_refuses.clear();
            w.send_error.clear();
            return Ok(());
        }
        Err(w.revive_error.clone())
    }
    fn followup(&self, _: &str) -> String {
        String::new()
    }
    fn send_limit(&self) -> usize {
        let mut w = self.w();
        if let Some((db, sql)) = w.meanwhile.take() {
            let ran =
                zen_flowdb::rusqlite::Connection::open(db).and_then(|c| c.execute_batch(&sql));
            assert!(ran.is_ok(), "{ran:?}");
        }
        w.limit
    }
    fn can_popup(&self, _: &str) -> std::result::Result<(), String> {
        if self.w().no_popup {
            return Err("no terminal client attached".into());
        }
        Ok(())
    }
    fn popup(&self, _: &str) -> std::result::Result<(), String> {
        self.w().popups += 1;
        if self.w().popup_fails {
            return Err("popup exited 1".into());
        }
        Ok(())
    }
    fn notify(&self, title: &str, body: &str) {
        self.w().notices.push((title.into(), body.into()));
    }
    fn push(&self, body: &str) {
        self.w().pushes.push(body.into());
    }
    fn options(&self) -> std::result::Result<SwitchOptions, String> {
        Ok(self.w().options.clone())
    }
    fn switch(&self, _: &str, _: &str, _: &str) -> std::result::Result<(), String> {
        Ok(())
    }
    fn configure(&self, id: &str, conv: &str, s: &Setting) -> std::result::Result<String, String> {
        let mut w = self.w();
        if w.busy > 0 {
            w.busy -= 1;
            return Err("agent-manager: session x is busy: working; try again".into());
        }
        if !w.refuses.is_empty() {
            return Err(w.refuses.clone());
        }
        if w.keeps {
            return Ok(conv.into());
        }
        let v = match s.kind {
            "yolo" => json!(s.value == "true"),
            _ => json!(s.value),
        };
        let row = w.sessions.iter_mut().find(|r| field(r, "id") == id);
        row.map(|r| r.insert(s.kind.into(), v));
        Ok(conv.into())
    }
    fn verify_cockpit(&self) -> (Cockpit, String) {
        let mut w = self.w();
        w.verified += 1;
        w.verdict
            .clone()
            .unwrap_or((Cockpit::Verified, String::new()))
    }
}

/// A panel over a temp db whose commands run at once, in order.
struct Drv {
    app: App,
    ctx: Ctx,
    fake: Arc<Fake>,
    dir: PathBuf,
    /// Seconds the panel's clock is ahead of the pinned one.
    ahead: Arc<Mutex<i64>>,
    /// Milliseconds on the Enter clock.
    tapped: Arc<Mutex<u64>>,
    copied: Arc<Mutex<Vec<String>>>,
}

impl Drop for Drv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn read(name: &str) -> String {
    let raw = std::fs::read_to_string(Path::new(DATA).join(name));
    assert!(raw.is_ok(), "{name}: {raw:?}");
    raw.unwrap_or_default()
}

impl Drv {
    fn new(name: &str, seed: &str, w: usize, h: usize, access: &Access) -> Drv {
        // Unpinned, the delivery scan would read the live state.db.
        let state = std::env::var("ZEN_AM_STATE_DB").unwrap_or_default();
        assert!(
            state == "/nonexistent/state.db"
                || state.starts_with(&*std::env::temp_dir().to_string_lossy()),
            "call pinned() first"
        );
        let dir = std::env::temp_dir().join(format!("zen-tui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let db = dir.join("zen-flow.db");
        let mut sql = zen_flowdb::INBOX_SCHEMA.to_owned();
        if !seed.is_empty() {
            sql += &read(&format!("{seed}.sql"));
        }
        let made = zen_flowdb::rusqlite::Connection::open(&db).and_then(|c| c.execute_batch(&sql));
        assert!(made.is_ok(), "{made:?}");

        let world: Value = serde_json::from_str(&read("sessions.json")).unwrap_or_default();
        let strings = |v: &Value| -> Vec<String> {
            let items = v.as_array().into_iter().flatten();
            items
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        };
        let tools = world["tools"].as_array().into_iter().flatten();
        let fake = Arc::new(Fake(Mutex::new(World {
            sessions: zen_am::parse_sessions(&world["sessions"].to_string()).unwrap_or_default(),
            options: SwitchOptions {
                tools: tools
                    .map(|t| ToolOption {
                        name: t["name"].as_str().unwrap_or_default().into(),
                        effort: strings(&t["effort"]),
                        model: t["model"] == json!(true),
                        yolo: t["yolo"] == json!(true),
                    })
                    .collect(),
                profiles: strings(&world["profiles"]),
            },
            chief_status: "delivered".into(),
            limit: 8000,
            ..World::default()
        })));
        let client: Arc<dyn Client> = fake.clone();
        let mut ctx = Ctx::new(db, client, Box::new(|c| c.verify_cockpit()));
        ctx.quota = (dir.join("quota.json"), dir.join("claude-quota.json"));
        ctx.cache = dir.join("cache");
        ctx.home = dir.join("home");
        // No test reads the real clipboard.
        ctx.clip = Box::new(|_, _| Ok(crate::clipboard::Data::default()));
        let mut app = App::new(&ctx, access, dir.join("state.json"));
        let ahead: Arc<Mutex<i64>> = Arc::default();
        let copied: Arc<Mutex<Vec<String>>> = Arc::default();
        let (clock, clip) = (Arc::clone(&ahead), Arc::clone(&copied));
        app.now = Box::new(move || {
            let s = clock.lock().map_or(0, |s| *s);
            store::now() + chrono::Duration::seconds(s)
        });
        let tapped: Arc<Mutex<u64>> = Arc::default();
        let (from, ms) = (std::time::Instant::now(), Arc::clone(&tapped));
        app.mono = Box::new(move || {
            let ms = ms.lock().map_or(0, |ms| *ms);
            from + std::time::Duration::from_millis(ms)
        });
        app.copy = Box::new(move |s| {
            if let Ok(mut v) = clip.lock() {
                v.push(s.into());
            }
        });
        app.start(w, h);
        let mut d = Drv {
            app,
            ctx,
            fake,
            dir,
            ahead,
            tapped,
            copied,
        };
        d.settle();
        d
    }

    fn open(name: &str, seed: &str) -> Drv {
        Drv::new(name, seed, 92, 29, &user())
    }

    /// Runs the queued commands, and those their answers queue.
    fn settle(&mut self) {
        while !self.app.out.is_empty() {
            let cmd = self.app.out.remove(0);
            if let Some(m) = cmd(&self.ctx) {
                self.app.update(m);
            }
        }
    }

    fn send(&mut self, m: Msg) {
        self.app.update(m);
        self.settle();
    }

    fn event(&mut self, e: Event) {
        self.send(Msg::Term(e));
    }

    fn key(&mut self, k: &str) {
        if let Some(text) = k.strip_prefix("type:") {
            for c in text.chars() {
                self.event(Event::Key(KeyEvent::from(KeyCode::Char(c))));
            }
            return;
        }
        // A key press of its own, long after the one before.
        if matches!(k, "enter" | "a" | "b" | "c" | "d" | "f" | "s" | "t") {
            self.wait(1000);
        }
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        self.event(Event::Key(match k {
            "enter" => KeyCode::Enter.into(),
            "esc" => KeyCode::Esc.into(),
            "up" => KeyCode::Up.into(),
            "down" => KeyCode::Down.into(),
            "left" => KeyCode::Left.into(),
            "right" => KeyCode::Right.into(),
            "tab" => KeyCode::Tab.into(),
            "shift+tab" => KeyCode::BackTab.into(),
            "space" => KeyCode::Char(' ').into(),
            "pgdown" => KeyCode::PageDown.into(),
            "pgup" => KeyCode::PageUp.into(),
            "backspace" => KeyCode::Backspace.into(),
            "delete" => KeyCode::Delete.into(),
            k if k.starts_with("ctrl+") => ctrl(k.chars().last().unwrap_or(' ')),
            k => KeyCode::Char(k.chars().next().unwrap_or(' ')).into(),
        }));
    }

    fn wait(&mut self, ms: u64) {
        if let Ok(mut at) = self.tapped.lock() {
            *at += ms;
        }
    }

    /// Enter `ms` after the key before it, as a repeating held key does.
    fn enter_after(&mut self, ms: u64) {
        self.wait(ms);
        self.event(Event::Key(KeyCode::Enter.into()));
    }

    /// The same for a letter.
    fn letter_after(&mut self, ms: u64, c: char) {
        self.wait(ms);
        self.event(Event::Key(KeyCode::Char(c).into()));
    }

    fn keys(&mut self, ks: &[&str]) {
        for k in ks {
            self.key(k);
        }
    }

    fn resize(&mut self, w: usize, h: usize) {
        let n = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
        self.event(Event::Resize(n(w), n(h)));
    }

    /// Moves the panel's clock and lets due work run.
    fn pass(&mut self, secs: i64) {
        if let Ok(mut s) = self.ahead.lock() {
            *s += secs;
        }
        self.send(Msg::Wake);
    }

    /// Puts the list cursor on the first row whose label holds `text`.
    fn focus_on(&mut self, text: &str) {
        let rows = self.app.list_rows();
        let at = rows.iter().position(|r| r.label.contains(text));
        assert!(at.is_some(), "no row {text}:\n{}", self.view());
        self.app.cursor = at.unwrap_or(0);
    }

    fn view(&self) -> String {
        let rows = self.app.view();
        let rows: Vec<String> = rows
            .iter()
            .map(|l| text_of(l).trim_end().to_owned())
            .collect();
        rows.join("\n")
    }

    /// The view as one line, for text that may wrap.
    fn text(&self) -> String {
        let v = self.view();
        v.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn shows(&self, text: &str) {
        assert!(
            self.text().contains(text),
            "{text:?} not in\n{}",
            self.view()
        );
    }

    fn hides(&self, text: &str) {
        assert!(
            !self.text().contains(text),
            "{text:?} is in\n{}",
            self.view()
        );
    }

    fn db<T>(&self, f: impl FnOnce(&Inbox) -> Result<T>) -> T {
        let r = self.ctx.inbox().and_then(|ib| f(&ib));
        assert!(r.is_ok(), "{:?}", r.as_ref().err());
        match r {
            Ok(v) => v,
            Err(e) => panic!("{}", e.msg),
        }
    }

    fn sql(&mut self, sql: &str) {
        self.db(|ib| ib.exec(sql, []).map(drop));
        self.send(Msg::DbChanged);
    }

    /// [`Self::sql`] for several statements, seen in one refresh.
    fn sql_all(&mut self, sql: &str) {
        self.db(|ib| Ok(ib.conn.execute_batch(sql)?));
        self.send(Msg::DbChanged);
    }

    fn ask(&self, id: &str) -> Decision {
        self.db(|ib| ib.get(id))
    }

    /// The frame as the terminal gets it.
    fn cells(&self) -> Buffer {
        let n = |n: usize| u16::try_from(n).unwrap_or(1).max(1);
        let made = Terminal::new(TestBackend::new(n(self.app.w), n(self.app.h)));
        let Ok(mut t) = made;
        let Ok(()) = crate::watch::draw(&mut t, &self.app.view(), true);
        t.backend().buffer().clone()
    }

    fn fits(&self, what: &str) {
        let (rows, w, h) = (self.app.view(), self.app.w, self.app.h);
        assert!(rows.len() <= h, "{what}: {} rows at {w}x{h}", rows.len());
        for l in &rows {
            assert!(l.width() <= w, "{what} at {w}x{h}: {:?}", text_of(l));
        }
    }
}

fn user() -> Access {
    Access {
        open: true,
        ..Access::default()
    }
}

fn cockpit() -> Access {
    Access {
        via_cockpit: true,
        ..user()
    }
}

// ------------------------------------------------------------------ parity --

/// Parses rows of SGR-styled text into the cells a terminal shows.
fn parse(ansi: &str, w: u16, h: u16) -> Buffer {
    let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, w, h));
    for (y, row) in (0..h).zip(ansi.split('\n')) {
        let mut l = L::default();
        let mut st = ratatui::style::Style::new();
        for (i, part) in row.split("\x1b[").enumerate() {
            let text = match part.split_once('m').filter(|_| i > 0) {
                None => part,
                Some((codes, text)) => {
                    let n: Vec<u8> = codes.split(';').map(|c| c.parse().unwrap_or(0)).collect();
                    st = sgr(st, &n);
                    text
                }
            };
            l.spans
                .push(ratatui::text::Span::styled(text.to_owned(), st));
        }
        buf.set_line(0, y, &l, w);
    }
    buf
}

fn sgr(mut st: ratatui::style::Style, codes: &[u8]) -> ratatui::style::Style {
    let mut i = 0;
    while let Some(c) = codes.get(i) {
        st = match c {
            0 => ratatui::style::Style::new(),
            1 => st.add_modifier(Modifier::BOLD),
            2 => st.add_modifier(Modifier::DIM),
            3 => st.add_modifier(Modifier::ITALIC),
            4 => st.add_modifier(Modifier::UNDERLINED),
            7 => st.add_modifier(Modifier::REVERSED),
            9 => st.add_modifier(Modifier::CROSSED_OUT),
            30..=37 => st.fg(Color::Indexed(c - 30)),
            90..=97 => st.fg(Color::Indexed(c - 82)),
            40..=47 => st.bg(Color::Indexed(c - 40)),
            100..=107 => st.bg(Color::Indexed(c - 92)),
            38 => {
                i += 2;
                st.fg(Color::Indexed(codes.get(i).copied().unwrap_or(0)))
            }
            c => panic!("unknown SGR {c}"),
        };
        i += 1;
    }
    st
}

/// What a cell shows: a blank one has no colour of its own to differ in.
fn look(c: &Cell) -> (String, Color, Color, Modifier) {
    let blank = c.symbol() == " " && !c.modifier.contains(Modifier::REVERSED);
    let mut m = c.modifier;
    let mut fg = c.fg;
    if blank {
        (m, fg) = (Modifier::empty(), Color::Reset);
    }
    (c.symbol().to_owned(), fg, c.bg, m)
}

fn rows_of(b: &Buffer) -> Vec<String> {
    let w = usize::from(b.area.width).max(1);
    let rows = b.content.chunks(w);
    rows.map(|r| {
        let s: String = r.iter().map(Cell::symbol).collect();
        s.trim_end().to_owned()
    })
    .collect()
}

/// A buffer as `parse` reads it.
fn ansi(b: &Buffer) -> String {
    let w = usize::from(b.area.width).max(1);
    let row = |r: &[Cell]| {
        let (mut out, mut last) = (String::new(), None);
        for c in r {
            let st = (c.fg, c.bg, c.modifier);
            if last != Some(st) {
                let mut codes = vec!["0".to_owned()];
                let mods = [
                    (Modifier::BOLD, "1"),
                    (Modifier::DIM, "2"),
                    (Modifier::ITALIC, "3"),
                    (Modifier::UNDERLINED, "4"),
                    (Modifier::REVERSED, "7"),
                    (Modifier::CROSSED_OUT, "9"),
                ];
                let on = mods.iter().filter(|(m, _)| c.modifier.contains(*m));
                codes.extend(on.map(|(_, code)| (*code).to_owned()));
                if let Color::Indexed(n) = c.fg {
                    codes.push(format!("38;5;{n}"));
                }
                if let Color::Indexed(n) = c.bg {
                    codes.push((u16::from(n) + if n < 8 { 40 } else { 92 }).to_string());
                }
                out += &format!("\x1b[{}m", codes.join(";"));
                last = Some(st);
            }
            out += c.symbol();
        }
        out + "\x1b[0m"
    };
    b.content.chunks(w).map(row).collect::<Vec<_>>().join("\n")
}

/// Every recorded frame, text and colours, from the same db, sessions, clock
/// and keys. `ZEN_FRAMES_WRITE=1` rewrites them after an intended change.
#[test]
fn frames_match_the_recorded_screens() {
    if !pinned("frames_match_the_recorded_screens") {
        return;
    }
    let cases: Value = serde_json::from_str(&read("scenarios.json")).unwrap_or_default();
    let only = std::env::var("ZEN_FRAME").unwrap_or_default();
    let rewrite = std::env::var_os("ZEN_FRAMES_WRITE").is_some();
    let (mut seen, mut bad) = (0, Vec::new());
    for c in cases.as_array().into_iter().flatten() {
        let s = |k: &str| c[k].as_str().unwrap_or_default();
        for size in c["sizes"].as_array().into_iter().flatten() {
            let n = |i: usize| size[i].as_u64().and_then(|n| u16::try_from(n).ok());
            let (w, h) = (n(0).unwrap_or(0), n(1).unwrap_or(0));
            let name = format!("{}-{w}x{h}", s("name"));
            if !name.contains(&only) {
                continue;
            }
            let access = Access {
                open: c["user"] == json!(true),
                via_cockpit: false,
                reason: "CLAUDECODE is set".into(),
            };
            let mut d = Drv::new(&name, s("seed"), w.into(), h.into(), &access);
            let file = Path::new(DATA).join(format!("frames/{name}.ansi"));
            let golden = std::fs::read_to_string(&file).unwrap_or_default();
            let mut kept = String::new();
            let mut frames = golden.split("=== ");
            assert!(rewrite || frames.next() == Some(""), "{name}: no golden");
            let mut check = |d: &Drv, step: &str| {
                let got = d.cells();
                seen += 1;
                if rewrite {
                    kept += &format!("=== {step}\n{}\n", ansi(&got));
                    return;
                }
                let want = frames.next().and_then(|f| f.split_once('\n'));
                assert_eq!(want.map(|f| f.0), Some(step), "{name}: the golden is stale");
                let want = parse(want.map_or("", |f| f.1), w, h);
                let differs = (0..want.content.len())
                    .find(|&i| look(&want.content[i]) != look(&got.content[i]));
                if let Some(i) = differs {
                    let (x, y) = (i % usize::from(w), i / usize::from(w));
                    bad.push(format!(
                        "{name} after {step}, at {x},{y}: want {:?}, got {:?}\n--- want\n{}\n--- got\n{}",
                        look(&want.content[i]),
                        look(&got.content[i]),
                        rows_of(&want).join("\n"),
                        rows_of(&got).join("\n")
                    ));
                }
            };
            check(&d, "start");
            let start = s("start");
            if !start.is_empty() {
                let label = match start {
                    "loose" => "Swept".into(),
                    task => format!("#{task} "),
                };
                d.focus_on(&label);
                if !matches!(start, "843" | "loose") {
                    d.key("enter");
                }
                check(&d, &format!("open {start}"));
            }
            for k in c["keys"].as_array().into_iter().flatten() {
                let k = k.as_str().unwrap_or_default();
                d.key(k);
                check(&d, k);
            }
            if rewrite {
                let made = std::fs::write(&file, kept);
                assert!(made.is_ok(), "{made:?}");
            }
        }
    }
    assert!(seen > 0, "no frame compared");
    let shown = bad.iter().take(3).cloned().collect::<Vec<_>>().join("\n\n");
    assert!(
        bad.is_empty(),
        "{} of {seen} frames differ\n{shown}",
        bad.len()
    );
}

// --------------------------------------------------------- resize reflow --

const SIZES: &[(usize, usize)] = &[
    (1, 1),
    (2, 2),
    (5, 3),
    (12, 6),
    (20, 10),
    (33, 8),
    (44, 24),
    (60, 20),
    (92, 29),
    (137, 45),
    (240, 70),
    (300, 4),
    (8, 90),
];

/// A way to each screen, from a fresh panel.
type Way = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
);
const SCREENS: &[Way] = &[
    ("list", "rich", "", &[]),
    ("inbox", "rich", "", &["enter"]),
    ("empty", "", "", &[]),
    ("down", "down", "", &[]),
    ("session", "rich", "#570 ", &["enter"]),
    ("walk", "rich", "#570 ", &["enter", "enter"]),
    ("full", "rich", "#570 ", &["enter", "enter", "v"]),
    (
        "free",
        "rich",
        "#570 ",
        &["enter", "enter", "f", "type:a longer answer that wraps"],
    ),
    ("jump", "rich", "#570 ", &["enter", "enter", "b", "esc"]),
    (
        "review",
        "rich",
        "#570 ",
        &["enter", "enter", "b", "a", "s"],
    ),
    (
        "review-note",
        "rich",
        "#570 ",
        &["enter", "enter", "b", "a", "s", "n"],
    ),
    ("all", "rich", "#570 ", &["enter", "r"]),
    ("talk-who", "rich", "#570 ", &["enter", "t"]),
    ("talk-pick", "rich", "#570 ", &["enter", "t", "enter"]),
    ("confirm-sha", "rich", "#680 ", &["enter", "enter", "a"]),
    ("confirm-manual", "rich", "#929 ", &["enter", "enter", "a"]),
    ("code", "rich", "#926 ", &["enter", "enter"]),
    ("thread", "rich", "#843 ", &["o"]),
    ("note", "rich", "Swept", &["enter"]),
    ("reply", "rich", "Swept", &["f"]),
    ("refile", "rich", "Swept", &["T"]),
    ("chief", "rich", "#843 ", &["c", "type:hello there chief"]),
    ("delivery", "rich", "Delivery", &["enter", "a"]),
    ("entry", "rich", "Delivery", &["enter", "enter"]),
    ("agents", "rich", "", &["S"]),
    ("effort", "rich", "", &["S", "e"]),
    ("yolo-confirm", "rich", "", &["S", "y", "down", "enter"]),
    ("model", "rich", "", &["S", "m"]),
];

fn at((name, seed, row, keys): &Way, (w, h): (usize, usize)) -> Drv {
    let mut d = Drv::new(&format!("{name}-{w}x{h}"), seed, 92, 29, &user());
    if !row.is_empty() {
        d.focus_on(row);
    }
    d.keys(keys);
    d.resize(w, h);
    d
}

/// At every size each screen stays inside the pane, and the terminal shows
/// the same rows a cleared one would: nothing is left over from another size.
#[test]
fn every_screen_reflows_at_every_size() {
    if !pinned("every_screen_reflows_at_every_size") {
        return;
    }
    for way in SCREENS {
        let mut d = at(way, (92, 29));
        let made = Terminal::new(TestBackend::new(92, 29));
        let Ok(mut term) = made;
        // Down and up through the sizes, then back to the first.
        let trip = SIZES.iter().chain(SIZES.iter().rev()).chain([&(92, 29)]);
        for &(w, h) in trip {
            d.resize(w, h);
            d.fits(way.0);
            let n = |n: usize| u16::try_from(n).unwrap_or(1);
            term.backend_mut().resize(n(w), n(h));
            assert!(term.autoresize().is_ok());
            let Ok(()) = crate::watch::draw(&mut term, &d.app.view(), true);
            let shown = term.backend().buffer();
            assert_eq!(*shown, d.cells(), "{} at {w}x{h}", way.0);
        }
    }
}

/// A resized screen is the one a panel started at that size shows.
#[test]
fn a_resize_lands_on_the_same_screen_as_a_fresh_start() {
    if !pinned("a_resize_lands_on_the_same_screen_as_a_fresh_start") {
        return;
    }
    for way in SCREENS {
        for &(w, h) in &[(44, 24), (60, 20), (137, 45)] {
            let name = format!("fresh-{}", way.0);
            let mut fresh = Drv::new(&name, way.1, w, h, &user());
            if !way.2.is_empty() {
                // Narrow rows cut the label, so find it wide.
                fresh.resize(300, h);
                fresh.focus_on(way.2);
                fresh.resize(w, h);
            }
            fresh.keys(way.3);
            let resized = at(way, (w, h));
            assert_eq!(resized.view(), fresh.view(), "{} at {w}x{h}", way.0);
        }
    }
}

/// What a screen is for survives a narrow pane whole: the question, its
/// options, the sha being approved, a note's text and what is being typed.
#[test]
fn narrow_panes_wrap_text_and_lose_none() {
    if !pinned("narrow_panes_wrap_text_and_lose_none") {
        return;
    }
    let squash = |s: &str| -> String { s.chars().filter(|c| c.is_alphanumeric()).collect() };
    let cases: &[(Way, &str)] = &[
        (
            SCREENS[6],
            "a file per task, written next to the db and removed when the task closes",
        ),
        (SCREENS[14], "0123456789abcdef0123456789abcdef01234567"),
        (SCREENS[7], "a longer answer that wraps"),
        (SCREENS[21], "hello there chief"),
    ];
    for (way, want) in cases {
        for w in [14, 18, 25, 31, 40, 57, 80] {
            let d = at(way, (w, 200));
            let got = squash(&d.view().replace("┃", ""));
            assert!(
                got.contains(&squash(want)),
                "{} at {w}:\n{}",
                way.0,
                d.view()
            );
        }
    }
}

/// The cursor's row, the footer and the header hold their places as the pane
/// shrinks, and scrolled text keeps its place through a rewrap.
#[test]
fn a_resize_keeps_the_place() {
    if !pinned("a_resize_keeps_the_place") {
        return;
    }
    let mut d = Drv::open("place-list", "rich");
    d.key("G");
    for &(w, h) in SIZES.iter().filter(|s| s.0 >= 12 && s.1 >= 6) {
        d.resize(w, h);
        let v = d.view();
        let rows: Vec<&str> = v.lines().collect();
        assert!(rows[0].starts_with("cockpit"), "{w}x{h}\n{v}");
        assert!(rows.iter().any(|r| r.starts_with("› ")), "{w}x{h}\n{v}");
        assert_eq!(rows.len(), h, "the footer sits on the last row\n{v}");
    }

    let body: Vec<String> = (0..60)
        .map(|i| format!("para{i} {}", "words that wrap in a narrow pane ".repeat(4)))
        .collect();
    let mut d = Drv::open("place-note", "rich");
    d.sql(&format!(
        "UPDATE notes SET body = '{}' WHERE id = 3",
        body.join("\n\n")
    ));
    d.focus_on("Swept");
    d.key("enter");
    d.keys(&["pgdown"; 6]);
    let first = |d: &Drv| -> i64 {
        let v = d.text();
        let at = v.split("para").nth(1).unwrap_or_default();
        let n: String = at.chars().take_while(char::is_ascii_digit).collect();
        n.parse().unwrap_or(-100)
    };
    let was = first(&d);
    assert!(was > 5, "{}", d.view());
    for &(w, h) in &[(44, 24), (150, 40), (60, 20), (92, 29)] {
        d.resize(w, h);
        assert!(
            (first(&d) - was).abs() <= 3,
            "{w}x{h}: para {}, was {was}",
            first(&d)
        );
    }
}

// ---------------------------------------------------------- pastes, images --

/// The path between `lead` and `end` in a pointer the input wrote.
fn pointed(text: &str, lead: &str, end: &str) -> PathBuf {
    let path = text.split(lead).nth(1).and_then(|s| s.split(end).next());
    assert!(path.is_some(), "no {lead} in {text}");
    PathBuf::from(path.unwrap_or_default())
}

#[test]
fn text_over_the_cap_goes_as_a_file() {
    if !pinned("text_over_the_cap_goes_as_a_file") {
        return;
    }
    let mut d = Drv::open("cap", "rich");
    let long = "über the cap ✓\n".repeat(900);
    assert!(long.len() > 8000);
    d.focus_on("#843 ");
    d.key("c");
    d.event(Event::Paste(long.clone()));
    d.key("ctrl+d");
    let sent = d.fake.w().chiefs[0].clone();
    assert!(sent.starts_with("[#843 Phone cockpit setup] [Long message: "));
    assert!(sent.len() <= 8000);
    let path = pointed(&sent, "[Long message: ", " (");
    assert_eq!(std::fs::read_to_string(path).ok(), Some(long.clone()));

    // A reply too: it is never cut at the cap.
    d.focus_on("Swept");
    d.key("f");
    d.event(Event::Paste(long.clone()));
    d.key("ctrl+d");
    let (to, reply) = d.fake.w().sends[0].clone();
    assert_eq!(to, "c1");
    assert!(
        reply.starts_with("[zen-inbox] Reply to your note n3"),
        "{reply}"
    );
    let path = pointed(&reply, "[Long message: ", " (");
    assert_eq!(std::fs::read_to_string(path).ok(), Some(long));
}

#[test]
fn a_chip_in_an_answer_is_stored_whole() {
    if !pinned("a_chip_in_an_answer_is_stored_whole") {
        return;
    }
    let mut d = Drv::open("answer-chip", "rich");
    let big = "one\ntwo\nthree\nfour\nfive".to_owned();
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "f"]);
    d.event(Event::Paste(big.clone()));
    d.key("esc");
    assert_eq!(d.db(Inbox::drafts)["570.1"].text, big);
    d.keys(&["f", "ctrl+d", "s", "s", "enter"]);
    assert_eq!(d.ask("570.1").answer_text, big);
}

// ----------------------------------------------------------- walk and send --

#[test]
fn send_records_the_answers_and_delivers_them_once() {
    if !pinned("send_records_the_answers_and_delivers_them_once") {
        return;
    }
    let mut d = Drv::open("send", "rich");
    d.sql("DELETE FROM decisions WHERE id = '570.g'");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "b", "c"]);
    assert!(d.fake.w().sends.is_empty() && d.ask("570.1").status == "open");
    d.key("enter");
    let sends = d.fake.w().sends.clone();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].0, "s1");
    assert!(sends[0].1.contains("570.1 ") && sends[0].1.contains("→ c: none"));
    d.shows("» sent 570.1, 570.2 to spec-s1");
    assert_eq!(d.ask("570.2").delivery, "sent");
    assert!(d.db(Inbox::drafts).is_empty());
    d.pass(5);
    d.shows("» sent");
    d.pass(1);
    d.hides("» sent");
}

#[test]
fn an_amended_question_is_asked_again_and_never_sent_stale() {
    if !pinned("an_amended_question_is_asked_again_and_never_sent_stale") {
        return;
    }
    let mut d = Drv::open("amend", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter", "b", "a", "s"]);
    d.shows("Review: Send records");
    // Amended with no poll in between: the store's rev check is the backstop.
    d.db(|ib| {
        ib.exec(
            "UPDATE decisions SET question = 'Really?', rev = 2 WHERE id = '570.1'",
            [],
        )
    });
    d.key("enter");
    d.shows("570.1 amended; shown again");
    d.shows("Really?");
    assert_eq!(d.ask("570.1").status, "open");
    // And with one: the draft goes stale on screen.
    d.key("b");
    d.sql("UPDATE decisions SET question = 'Surely?', rev = 3 WHERE id = '570.1'");
    d.shows("570.1 changed: review your draft");
}

#[test]
fn questions_closed_or_asked_elsewhere_move_the_walk() {
    if !pinned("questions_closed_or_asked_elsewhere_move_the_walk") {
        return;
    }
    let mut d = Drv::open("live", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter"]);
    d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '570.1'");
    d.shows("570.1 withdrawn by spec-s1");
    d.shows("570.2 Which cache?");
    d.sql(
        "INSERT INTO decisions (id, task, seq, session_id, session_name, question, status, created_at, updated_at) \
         VALUES ('570.3', '570', 3, 's1', 'spec-s1', 'New?', 'open', '2026-12-01T11:59:00+00:00', '')",
    );
    d.shows("570.3 asked; added to your questions");
    d.key("esc");
    d.shows("× 570.1");
}

#[test]
fn a_long_answer_given_elsewhere_takes_three_rows() {
    if !pinned("a_long_answer_given_elsewhere_takes_three_rows") {
        return;
    }
    let mut d = Drv::new("long-elsewhere", "rich", 44, 24, &user());
    d.focus_on("#570 ");
    d.keys(&["enter", "enter"]);
    let answer = "one more word ".repeat(60);
    d.sql(&format!(
        "UPDATE decisions SET status = 'answered', answer_kind = 'text', \
         answer_text = '{answer}' WHERE id = '570.1'"
    ));
    d.shows("570.1 answered elsewhere: free text: one");
    d.shows("570.2 Which cache?");
    let view = d.view();
    let rows = view.lines().filter(|l| l.contains("more word"));
    assert!(rows.count() <= 3, "{view}");
    assert!(view.contains('…'), "{view}");
}

#[test]
fn drafts_survive_a_restart_but_a_confirmed_pick_does_not() {
    if !pinned("drafts_survive_a_restart_but_a_confirmed_pick_does_not") {
        return;
    }
    let mut d = Drv::open("drafts", "rich");
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a", "y", "b"]);
    d.shows("680.1 release dotfiles prod@0123456789ab? → a: Approve");
    let kept = d.db(Inbox::drafts);
    assert!(!kept.contains_key("680.1"), "{kept:?}");
    assert_eq!(kept["680.2"].option, "b");
    let again = App::new(&d.ctx, &user(), d.dir.join("state.json"));
    d.app = again;
    d.app.start(92, 29);
    d.settle();
    d.focus_on("#680 ");
    d.keys(&["enter", "enter"]);
    d.shows("680.1 release");
    d.hides("Review: Send");
}

// ------------------------------------------------------------- prod access --

/// To the review of an approved release, staged through its typed y.
fn approve(d: &mut Drv) {
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a", "y", "b"]);
    d.shows("Review: Send");
}

#[test]
fn a_panel_that_is_not_the_users_answers_no_prod_ask() {
    if !pinned("a_panel_that_is_not_the_users_answers_no_prod_ask") {
        return;
    }
    let access = Access {
        reason: "CLAUDECODE is set".into(),
        ..Access::default()
    };
    let mut d = Drv::new("locked", "rich", 92, 29, &access);
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a", "y", "f", "type:no", "ctrl+d"]);
    d.shows(
        "prod approvals only from the cockpit terminal (this panel runs inside an agent session)",
    );
    assert!(d.db(Inbox::drafts).is_empty());
    // The store refuses too, whatever the panel does.
    let r = d
        .ctx
        .inbox()
        .and_then(|ib| ib.record("680.1", Some("a"), None, "", None).map(drop));
    assert!(r.is_err_and(|e| e.msg.contains("prod-action ask")));
    // A manual ask's Done needs the user as well.
    d.keys(&["esc", "esc"]);
    d.focus_on("#929 ");
    d.keys(&["enter", "enter", "a"]);
    d.hides("Did you run it?");
}

#[test]
fn a_cockpit_is_verified_again_before_an_approve_and_a_send() {
    if !pinned("a_cockpit_is_verified_again_before_an_approve_and_a_send") {
        return;
    }
    let mut d = Drv::new("verified", "rich", 92, 29, &cockpit());
    approve(&mut d);
    assert_eq!(d.fake.w().verified, 1);
    d.key("enter");
    assert_eq!(d.fake.w().verified, 2);
    assert_eq!(d.ask("680.1").answer_option, "a");
}

#[test]
fn a_refused_check_locks_prod_and_drops_the_staged_approve() {
    if !pinned("a_refused_check_locks_prod_and_drops_the_staged_approve") {
        return;
    }
    let mut d = Drv::new("refused", "rich", 92, 29, &cockpit());
    approve(&mut d);
    d.fake.w().verdict = Some((Cockpit::Refused, "not the cockpit".into()));
    d.key("enter");
    assert_eq!(d.ask("680.1").status, "open");
    assert!(!d.app.is_user());
    d.shows("cockpit no longer verified: not the cockpit");
    d.keys(&["l", "enter"]);
    d.shows("prod approvals only from the cockpit terminal (not the cockpit)");
}

#[test]
fn a_failed_check_sends_nothing_and_keeps_the_picks() {
    if !pinned("a_failed_check_sends_nothing_and_keeps_the_picks") {
        return;
    }
    let mut d = Drv::new("unknown", "rich", 92, 29, &cockpit());
    approve(&mut d);
    d.fake.w().verdict = Some((Cockpit::Unknown, "timed out".into()));
    d.key("enter");
    assert_eq!(d.ask("680.1").status, "open");
    assert!(d.app.is_user());
    d.shows("cockpit check failed: timed out; try again");
    d.fake.w().verdict = None;
    d.key("enter");
    assert_eq!(d.ask("680.1").answer_option, "a");
}

#[test]
fn an_ask_amended_while_the_cockpit_is_checked_is_not_approved() {
    if !pinned("an_ask_amended_while_the_cockpit_is_checked_is_not_approved") {
        return;
    }
    let mut d = Drv::new("mid-check", "rich", 92, 29, &cockpit());
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a"]);
    d.app
        .update(Msg::Term(Event::Key(KeyCode::Char('y').into())));
    d.shows("Verifying cockpit");
    // The check is out; the ask changes before it answers.
    let check: Vec<Cmd> = std::mem::take(&mut d.app.out);
    d.db(|ib| ib.exec("UPDATE decisions SET rev = 9 WHERE id = '680.1'", []));
    d.send(Msg::DbChanged);
    d.app.out.extend(check);
    d.settle();
    d.shows("680.1 changed: read it again before confirming");
    d.key("esc");
    d.shows("○ 680.1");
}

#[test]
fn a_push_ask_replaced_while_it_is_confirmed_is_not_approved() {
    if !pinned("a_push_ask_replaced_while_it_is_confirmed_is_not_approved") {
        return;
    }
    let replace = "UPDATE decisions SET status = 'withdrawn', replaced_by = '681.1', rev = rev + 1 \
                   WHERE id = '680.1'";
    // Replaced while the cockpit check is out.
    let mut d = Drv::new("replaced-confirm", "rich", 92, 29, &cockpit());
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a"]);
    d.app
        .update(Msg::Term(Event::Key(KeyCode::Char('y').into())));
    let check: Vec<Cmd> = std::mem::take(&mut d.app.out);
    d.db(|ib| ib.exec(replace, []));
    d.send(Msg::DbChanged);
    d.app.out.extend(check);
    d.settle();
    d.shows("680.1 was replaced by 681.1; nothing was sent for 680.1");
    assert!(d.db(Inbox::drafts).is_empty());
    assert_eq!(d.ask("680.1").answer_option, "");

    // Approved in the panel, replaced before the send, no db event seen yet.
    let mut d = Drv::new("replaced-send", "rich", 92, 29, &cockpit());
    approve(&mut d);
    d.db(|ib| ib.exec(replace, []));
    d.key("enter");
    d.shows("680.1 was replaced by 681.1; nothing was sent for 680.1");
    let a = d.ask("680.1");
    assert_eq!(
        (a.status.as_str(), a.answer_option.as_str()),
        ("withdrawn", "")
    );
    let sends = d.fake.w().sends.clone();
    assert!(sends.iter().all(|(_, m)| !m.contains("680.1")), "{sends:?}");
}

#[test]
fn a_force_push_says_so_on_the_question_and_the_confirm() {
    if !pinned("a_force_push_says_so_on_the_question_and_the_confirm") {
        return;
    }
    let force = "force push over 0123456789ab";
    let long: String = (0..13).map(|i| format!("\nLine {i} of it.")).collect();
    let context = format!("{force}\nforce push over fedcba987654\nReplaces 570.1 (#570){long}");
    for (w, h) in [(92, 29), (44, 24)] {
        let mut d = Drv::new("force-shown", "push", w, h, &user());
        d.sql(&format!(
            "UPDATE decisions SET context = '{context}' WHERE id = '680.1'"
        ));
        d.focus_on("#680 ");
        d.keys(&["enter", "enter"]);
        d.shows("Approve");
        d.shows(force);
        d.shows("force push over fedcba987654");
        d.key("a");
        d.shows("Approve? y/N");
        d.shows(force);
        d.shows("force push over fedcba987654");
        d.shows("0123456789abcdef0123456789abcdef01234567");
        // Only the warning: the rest of the context stays on the question.
        d.hides("Replaces 570.1");
    }
}

/// What a second push ask for the same branch does to 680.1.
const REPLACE: &str = "UPDATE decisions SET status = 'withdrawn', replaced_by = '680.2', rev = rev + 1 \
     WHERE id = '680.1'; \
     INSERT INTO decisions (id, task, seq, session_id, session_name, question, context, rec, status, created_at, updated_at) \
     VALUES ('680.2', '680', 2, 's2', 'spec-s2', 'push dotfiles master@222222222222?', 'Replaces 680.1 (#680)', 'a', 'open', \
     '2026-12-01T11:30:00+00:00', ''); \
     INSERT INTO decision_options (decision_id, letter, text) VALUES ('680.2', 'a', 'Approve'), ('680.2', 'b', 'Hold'); \
     INSERT INTO prod_actions (decision_id, action, repo, branch, sha, cmd) \
     VALUES ('680.2', 'push', 'dotfiles', 'master', '2222222222222222222222222222222222222222', '')";
const REPLACED: &str = "680.1 was replaced by 680.2; nothing was sent for 680.1";

fn replace_push(d: &mut Drv) {
    d.sql_all(REPLACE);
}

#[test]
fn a_push_ask_replaced_while_it_is_answered_says_so() {
    if !pinned("a_push_ask_replaced_while_it_is_answered_says_so") {
        return;
    }
    for (w, h) in [(92, 29), (44, 24)] {
        let mut d = Drv::new("replaced-answer", "push", w, h, &user());
        d.focus_on("#680 ");
        d.keys(&["enter", "enter"]);
        d.shows("680.1 push");
        replace_push(&mut d);
        d.shows("680.2 push");
        d.shows(REPLACED);
        d.hides("asked; added");
        assert!(d.fake.w().sends.is_empty());
    }
}

#[test]
fn a_push_ask_replaced_on_the_review_says_so() {
    if !pinned("a_push_ask_replaced_on_the_review_says_so") {
        return;
    }
    let mut d = Drv::open("replaced-review", "push");
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a", "y"]);
    d.shows("Review: Send");
    replace_push(&mut d);
    d.hides("Review: Send");
    d.shows("680.2 push");
    d.shows(REPLACED);
    d.hides("asked; added");
    assert!(d.fake.w().sends.is_empty());
}

#[test]
fn a_push_ask_replaced_in_the_talk_picker_says_so() {
    if !pinned("a_push_ask_replaced_in_the_talk_picker_says_so") {
        return;
    }
    // From the question, then from the session screen.
    for (name, keys) in [
        ("replaced-talk-q", &["enter", "enter", "t"][..]),
        ("replaced-talk-s", &["enter", "t"][..]),
    ] {
        let mut d = Drv::open(name, "push");
        d.focus_on("#680 ");
        d.keys(keys);
        d.shows("] 680.1 push");
        d.hides("»");
        replace_push(&mut d);
        d.shows("Talk about which?");
        d.shows("] 680.2 push");
        d.shows(REPLACED);
        assert!(d.fake.w().sends.is_empty());
    }
}

#[test]
fn a_push_ask_replaced_on_review_all_says_so() {
    if !pinned("a_push_ask_replaced_on_review_all_says_so") {
        return;
    }
    let mut d = Drv::open("replaced-all", "push");
    d.focus_on("#680 ");
    d.keys(&["enter", "r"]);
    d.shows("680.1 push");
    replace_push(&mut d);
    d.shows("Review all");
    d.shows("680.2 push");
    d.shows(REPLACED);
}

/// Every screen that shows a question, by the keys from its list row, and
/// what is on it before the question is replaced.
const ON_SCREEN: &[(&str, &[&str], &str)] = &[
    ("session", &["enter"], "680.1 push"),
    ("review-all", &["enter", "r"], "Review all"),
    ("question", &["enter", "enter"], "680.1 push"),
    ("copied", &["enter", "enter", "y"], "680.1 push"),
    ("full", &["enter", "enter", "v"], "680.1"),
    ("free-empty", &["enter", "enter", "f"], "680.1 push"),
    ("free-typed", &["enter", "enter", "f", "type:wait"], "wait"),
    ("confirm", &["enter", "enter", "a"], "Approve? y/N"),
    ("walk-list", &["enter", "enter", "esc"], "680.1 push"),
    ("review", &["enter", "enter", "a", "y"], "Review: Send"),
    ("review-list", &["enter", "enter", "a", "y", "l"], "680.1"),
    (
        "review-note",
        &["enter", "enter", "a", "y", "n", "type:go on"],
        "go on",
    ),
    ("talk-session", &["enter", "t"], "Talk about which?"),
    ("talk-all", &["enter", "r", "t"], "Talk about which?"),
    (
        "talk-question",
        &["enter", "enter", "t"],
        "Talk about which?",
    ),
    (
        "settle",
        &["enter", "t", "enter"],
        "Which did the talk settle?",
    ),
    (
        "settle-question",
        &["enter", "enter", "t", "enter"],
        "Which did the talk settle?",
    ),
    (
        "settle-note",
        &["enter", "t", "enter", "space", "enter", "type:done"],
        "done",
    ),
];

/// Runs each step as one refresh on every screen that shows 680.1; the screens
/// that do not end with `line`.
fn unsaid(tag: &str, (w, h): (usize, usize), steps: &[&str], line: &str) -> Vec<String> {
    // A second item gives the task a thread to open.
    let note = "INSERT INTO notes (session_id, session_name, task, title, body, created_at) \
                VALUES ('s2', 'spec-s2', '680', 'Built', 'Ready.', '2026-12-01T11:10:00+00:00')";
    let mut bad = Vec::new();
    let mut run = |name: &str, at: &str, keys: &[&str], before: &str| {
        let mut d = Drv::new(&format!("on-{name}-{w}-{tag}"), "push", w, h, &user());
        if name == "thread" {
            d.sql(note);
        }
        if !at.is_empty() {
            d.focus_on(at);
        }
        d.keys(keys);
        d.shows(before);
        for sql in steps {
            d.sql_all(sql);
        }
        d.fits(name);
        let text = d.text();
        if !text.contains(line) || text.matches("was replaced by").count() != 1 {
            bad.push(format!("{name} {w}x{h} {tag}\n{}", d.view()));
        }
        let sends = d.fake.w().sends.clone();
        assert!(sends.iter().all(|(_, m)| !m.contains("Approve")), "{name}");
    };
    run("inbox", "", &["enter"], "push dotfiles");
    run("thread", "#680", &["o"], "680.1 ");
    for (name, keys, before) in ON_SCREEN {
        run(name, "#680 ", keys, before);
    }
    bad
}

/// [`unsaid`] for each (tag, steps, line), wide and narrow, all at once.
fn all_say(cases: &[(&str, &[&str], &str)]) {
    let bad: Vec<String> = std::thread::scope(|s| {
        let runs: Vec<_> = cases
            .iter()
            .flat_map(|c| [(c, (92, 29)), (c, (44, 24))])
            .map(|((tag, steps, line), size)| s.spawn(move || unsaid(tag, size, steps, line)))
            .collect();
        runs.into_iter()
            .flat_map(|r| r.join().unwrap_or_else(|_| vec!["a run panicked".into()]))
            .collect()
    });
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}

#[test]
fn every_screen_says_that_its_push_ask_was_replaced() {
    if !pinned("every_screen_says_that_its_push_ask_was_replaced") {
        return;
    }
    // The new ask may also come from another session, under its own task.
    let elsewhere = REPLACE
        .replace("680.2", "570.2")
        .replace("'680', 2, 's2', 'spec-s2'", "'570', 2, 's1', 'spec-s1'");
    assert!(elsewhere.contains("'570', 2, 's1'"));
    all_say(&[
        ("same", &[REPLACE], REPLACED),
        ("other", &[&elsewhere], &REPLACED.replace("680.2", "570.2")),
    ]);
}

#[test]
fn every_screen_names_the_last_of_a_chain_of_push_asks() {
    if !pinned("every_screen_names_the_last_of_a_chain_of_push_asks") {
        return;
    }
    let third = push_sql("680.3", "dotfiles", "680.2");
    let fourth = push_sql("680.4", "dotfiles", "680.3");
    let once = format!("{REPLACE}; {third} {fourth}");
    let line = REPLACED.replace("680.2", "680.4");
    all_say(&[
        ("once", &[&once], &line),
        ("apart", &[REPLACE, &third, &fourth], &line),
    ]);
}

#[test]
fn a_push_ask_read_before_it_was_replaced_is_named_itself() {
    if !pinned("a_push_ask_read_before_it_was_replaced_is_named_itself") {
        return;
    }
    let third = push_sql("680.3", "dotfiles", "680.2");
    let own = "680.2 was replaced by 680.3; nothing was sent for 680.2";
    for how in ["key", "time"] {
        let mut d = Drv::open(&format!("chain-{how}"), "push");
        d.focus_on("#680 ");
        d.keys(&["enter", "enter"]);
        replace_push(&mut d);
        d.shows(REPLACED);
        if how == "key" {
            d.keys(&["v", "esc"]);
        } else {
            let now = (d.app.now)();
            d.app.now = Box::new(move || now + chrono::TimeDelta::seconds(5));
        }
        d.sql_all(&third);
        d.shows(own);
    }
}

/// An open push ask of session s2 for `repo`, and the end of the one it
/// replaces when there is one.
fn push_sql(id: &str, repo: &str, old: &str) -> String {
    let (task, seq) = id.split_once('.').unwrap_or((id, "1"));
    format!(
        "UPDATE decisions SET status = 'withdrawn', replaced_by = '{id}', rev = rev + 1 WHERE id = '{old}'; \
         INSERT INTO decisions (id, task, seq, session_id, session_name, question, rec, status, created_at, updated_at) \
         VALUES ('{id}', '{task}', {seq}, 's2', 'spec-s2', 'push {repo} master@222222222222?', 'a', 'open', \
         '2026-12-01T11:30:00+00:00', ''); \
         INSERT INTO decision_options (decision_id, letter, text) VALUES ('{id}', 'a', 'Approve'), ('{id}', 'b', 'Hold'); \
         INSERT INTO prod_actions (decision_id, action, repo, branch, sha, cmd) \
         VALUES ('{id}', 'push', '{repo}', 'master', '2222222222222222222222222222222222222222', '');"
    )
}

#[test]
fn two_push_asks_replaced_at_once_are_both_named() {
    if !pinned("two_push_asks_replaced_at_once_are_both_named") {
        return;
    }
    let screens: &[(&str, &[&str])] = &[
        ("two-review", &["enter", "enter", "s", "s"]),
        ("two-question", &["enter", "enter"]),
        ("two-session", &["enter"]),
        ("two-all", &["enter", "r"]),
        ("two-talk", &["enter", "t"]),
    ];
    // Real task numbers are long: they must fit a narrow pane too.
    for (w, h) in [(92, 29), (44, 24)] {
        for (name, keys) in screens {
            let mut d = Drv::new(&format!("{name}-{w}"), "", w, h, &user());
            d.sql_all(&(push_sql("1680.11", "demo", "") + &push_sql("1680.12", "site", "")));
            d.focus_on("#1680");
            d.keys(keys);
            d.sql_all(
                &(push_sql("1680.13", "demo", "1680.11") + &push_sql("1680.14", "site", "1680.12")),
            );
            d.shows(
                "» 1680.11 was replaced by 1680.13 and 1680.12 by 1680.14; \
                 nothing was sent for either",
            );
            d.fits(name);
        }
    }
}

#[test]
fn the_note_box_keeps_the_keys_and_names_the_replacement() {
    if !pinned("the_note_box_keeps_the_keys_and_names_the_replacement") {
        return;
    }
    for (w, h) in [(92, 29), (44, 24)] {
        let mut d = Drv::new(&format!("note-replaced-{w}"), "push", w, h, &user());
        d.focus_on("#680 ");
        d.keys(&["enter", "enter", "a", "y", "n", "type:go on"]);
        replace_push(&mut d);
        d.keys(&["type: ship a b"]);
        d.shows("go on ship a b");
        d.shows("the round changed: esc to see it; the note is kept");
        d.shows(REPLACED);
        d.hides("was not sent");
        d.fits("note box");
        d.key("ctrl+d");
        assert_eq!(d.app.scr, Screen::ReviewNote, "{}", d.view());
        d.key("esc");
        d.shows("680.2 push");
        d.shows(REPLACED);
        d.shows("arrow or a letter picks");
        assert!(d.fake.w().sends.is_empty());
        assert_eq!(d.ask("680.2").status, "open");
    }
}

#[test]
fn a_kept_approve_replaced_off_its_round_names_the_replacement() {
    if !pinned("a_kept_approve_replaced_off_its_round_names_the_replacement") {
        return;
    }
    let mut d = Drv::open("kept-replaced", "push");
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a", "y"]);
    while d.app.scr != Screen::List {
        d.key("esc");
    }
    assert!(d.app.picks.contains_key("680.1") && !d.app.inbox_open);
    replace_push(&mut d);
    d.shows(REPLACED);
    d.hides("680.1 closed");
    d.hides("Approve is picked");
    assert!(d.app.picks.is_empty(), "{}", d.view());
}

#[test]
fn a_push_ask_replaced_during_its_talk_says_so() {
    if !pinned("a_push_ask_replaced_during_its_talk_says_so") {
        return;
    }
    let mut d = Drv::open("replaced-popup", "push");
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "t"]);
    // The popup is up: its command is out while the db changes.
    d.app.update(Msg::Term(Event::Key(KeyCode::Enter.into())));
    let talk: Vec<Cmd> = std::mem::take(&mut d.app.out);
    replace_push(&mut d);
    d.app.out.extend(talk);
    d.settle();
    d.shows("Which did the talk settle?");
    d.shows("] 680.2 push");
    d.shows(REPLACED);
    d.key("esc");
    d.shows("680.2 push");
    d.hides("680.1 push");
}

#[test]
fn you_ran_it_is_recorded_only_for_the_text_that_was_copied() {
    if !pinned("you_ran_it_is_recorded_only_for_the_text_that_was_copied") {
        return;
    }
    let mut d = Drv::open("ran", "rich");
    d.focus_on("#926");
    d.keys(&["enter", "enter", "y", "2"]);
    assert_eq!(
        *d.copied.lock().unwrap_or_else(|e| e.into_inner()),
        ["just deploy"]
    );
    d.shows("Did you run it? type y");
    d.sql("UPDATE decisions SET rev = 5 WHERE id = '926.1'");
    d.key("y");
    assert_eq!(d.ask("926.1").confirmed_at, "");
    d.shows("926.1 changed: read it again");
    d.keys(&["y", "1", "y"]);
    d.shows("recorded: you ran it");
    assert_ne!(d.ask("926.1").confirmed_at, "");
}

#[test]
fn a_cockpit_is_verified_before_a_run_is_recorded() {
    if !pinned("a_cockpit_is_verified_before_a_run_is_recorded") {
        return;
    }
    for verdict in [None, Some(Cockpit::Refused), Some(Cockpit::Unknown)] {
        let mut d = Drv::new("cockpit-ran", "rich", 92, 29, &cockpit());
        d.focus_on("#926");
        d.keys(&["enter", "enter", "y", "1"]);
        d.fake.w().verdict = verdict.map(|v| (v, "why".into()));
        d.key("y");
        assert_eq!(d.fake.w().verified, 1);
        assert_eq!(d.ask("926.1").confirmed_at.is_empty(), verdict.is_some());
        assert_eq!(d.app.is_user(), verdict != Some(Cockpit::Refused));
    }
}

#[test]
fn what_changes_while_the_cockpit_is_checked_is_neither_approved_nor_recorded() {
    if !pinned("what_changes_while_the_cockpit_is_checked_is_neither_approved_nor_recorded") {
        return;
    }
    for (at, keys, change) in [
        (
            "#680 ",
            &["enter", "enter", "a"][..],
            "UPDATE decisions SET status = 'withdrawn', rev = 9 WHERE id = '680.1'",
        ),
        (
            "#926",
            &["enter", "enter", "y", "1"][..],
            "UPDATE decisions SET rev = 9 WHERE id = '926.1'",
        ),
    ] {
        let mut d = Drv::new("changed-mid-check", "rich", 92, 29, &cockpit());
        d.focus_on(at);
        d.keys(keys);
        d.app
            .update(Msg::Term(Event::Key(KeyCode::Char('y').into())));
        let check: Vec<Cmd> = std::mem::take(&mut d.app.out);
        d.db(|ib| ib.exec(change, []));
        d.send(Msg::DbChanged);
        d.app.out.extend(check);
        d.settle();
        assert_eq!(d.fake.w().verified, 1, "{at}");
        assert!(d.db(Inbox::drafts).is_empty(), "{at}");
        assert_eq!(d.ask("926.1").confirmed_at, "");
        assert_eq!(d.ask("680.1").answer_option, "");
    }
}

#[test]
fn a_note_never_closes_a_prod_or_manual_ask() {
    if !pinned("a_note_never_closes_a_prod_or_manual_ask") {
        return;
    }
    let d = Drv::open("close-by-note", "rich");
    for id in ["680.1", "929.1"] {
        let r = d
            .ctx
            .inbox()
            .and_then(|ib| ib.close_by_note(id, "n", None).map(drop));
        assert!(r.is_err(), "{id}");
        assert_eq!(d.ask(id).status, "open", "{id}");
    }
}

// ------------------------------------------------------------------ events --

#[test]
fn a_new_ask_rings_once_and_old_ones_never() {
    if !pinned("a_new_ask_rings_once_and_old_ones_never") {
        return;
    }
    let mut d = Drv::open("ring", "rich");
    assert!(d.fake.w().notices.is_empty());
    d.sql(
        "INSERT INTO decisions (id, task, seq, session_id, session_name, question, status, created_at, updated_at) \
         VALUES ('570.4', '570', 4, 's1', 'spec-s1', 'Another?', 'open', '2026-12-01T11:59:00+00:00', '')",
    );
    d.pass(40);
    let w = d.fake.w();
    let banner = (
        "zen-inbox · #570 Zen board".to_owned(),
        "Another?".to_owned(),
    );
    assert_eq!(w.notices, [banner]);
    assert_eq!(w.pushes, ["#570 · 4 open"]);
}

#[test]
fn an_idle_panel_sleeps_between_its_deadlines() {
    if !pinned("an_idle_panel_sleeps_between_its_deadlines") {
        return;
    }
    let mut d = Drv::open("idle", "");
    d.send(Msg::Events(true));
    assert_eq!(d.app.next_wake(), Duration::from_secs(30));
    // A wake with nothing due starts nothing.
    d.app.update(Msg::Wake);
    assert!(d.app.out.is_empty());
    d.pass(30);
    assert_eq!(d.app.next_wake(), Duration::from_secs(30));
}

#[test]
fn a_status_event_moves_a_row_without_a_read() {
    if !pinned("a_status_event_moves_a_row_without_a_read") {
        return;
    }
    let mut d = Drv::open("status", "rich");
    d.shows("[working]");
    d.app.update(Msg::Status("s1".into(), "finished".into()));
    assert!(d.app.out.is_empty());
    d.shows("[finished]");
}

#[test]
fn reads_never_pile_up() {
    if !pinned("reads_never_pile_up") {
        return;
    }
    let mut d = Drv::open("pile", "rich");
    for _ in 0..5 {
        d.app.update(Msg::DbChanged);
    }
    assert_eq!(d.app.out.len(), 1);
    d.settle();
    assert!(!d.app.loading && !d.app.again);
}

#[test]
fn a_failed_read_keeps_the_screen_and_says_why() {
    if !pinned("a_failed_read_keeps_the_screen_and_says_why") {
        return;
    }
    let mut d = Drv::open("db-gone", "rich");
    let before = d.app.list_rows().len();
    d.app.update(Msg::Loaded {
        snap: Err("db error: disk I/O error".into()),
        draft_gen: 0,
    });
    assert_eq!(d.app.list_rows().len(), before);
    d.shows("» db error: disk I/O error");
}

#[test]
fn a_failed_first_read_is_tried_again() {
    if !pinned("a_failed_first_read_is_tried_again") {
        return;
    }
    let mut d = Drv::open("first-read", "rich");
    let mut app = App::new(&d.ctx, &user(), d.dir.join("state.json"));
    std::mem::swap(&mut app.now, &mut d.app.now);
    d.app = app;
    d.app.start(92, 29);
    d.app.out.clear();
    d.send(Msg::Loaded {
        snap: Err("db error: database is locked".into()),
        draft_gen: 0,
    });
    d.shows("loading…");
    d.shows("database is locked");
    d.pass(29);
    assert_eq!(d.app.next_wake(), Duration::from_secs(1));
    d.pass(1);
    d.shows("Inbox · 7 decisions");
}

/// Agent text cannot reach the terminal as escapes.
#[test]
fn control_characters_never_reach_the_terminal() {
    if !pinned("control_characters_never_reach_the_terminal") {
        return;
    }
    let mut d = Drv::open("escapes", "rich");
    d.sql(
        "UPDATE notes SET title = 'x' || char(27) || ']52;c;cHduZWQ=' || char(7), \
         body = 'a' || char(27) || '[2Jb' || char(155) || '31m' WHERE id = 3",
    );
    let clean = |d: &Drv| {
        let b = d.cells();
        let all: String = b.content.iter().map(Cell::symbol).collect();
        assert!(!all.contains(char::is_control), "{all:?}");
    };
    clean(&d);
    d.focus_on("52;c;");
    d.key("enter");
    clean(&d);
}

// ------------------------------------------------------ deliveries, chief --

#[test]
fn a_chat_waits_for_chief_and_goes_out_when_chief_is_back() {
    if !pinned("a_chat_waits_for_chief_and_goes_out_when_chief_is_back") {
        return;
    }
    let mut d = Drv::open("chief-down", "rich");
    d.fake.w().chief_down = true;
    for s in d
        .fake
        .w()
        .sessions
        .iter_mut()
        .filter(|s| field(s, "id") == "c1")
    {
        s.insert("running".into(), json!(false));
    }
    d.send(Msg::SessionsChanged);
    d.keys(&["c", "type:hello", "ctrl+d"]);
    d.shows("message kept: chief has stopped. B brings chief back, and then it is sent");
    d.pass(15);
    assert!(d.fake.w().chiefs.is_empty());
    {
        let mut w = d.fake.w();
        w.chief_down = false;
        for s in &mut w.sessions {
            s.insert("running".into(), json!(true));
        }
    }
    // The session coming back is enough; no timer has to pass.
    d.send(Msg::SessionsChanged);
    assert_eq!(d.fake.w().chiefs, ["hello"]);
    d.shows("sent to chief: 1 message");
    // Its status is followed to the end, then nothing is due.
    d.pass(15);
    assert_eq!(d.db(|ib| ib.chats(""))[0].status, "delivered");
    assert!(!d.app.snap.pass_due);
}

#[test]
fn a_failed_delivery_is_retried_from_its_row() {
    if !pinned("a_failed_delivery_is_retried_from_its_row") {
        return;
    }
    let mut d = Drv::open("retry", "down");
    d.shows("✕ delivery failed · spec-old +1 · r retry");
    d.focus_on("retry reply to");
    d.key("enter");
    d.shows("reply waiting: no live session named report-s8");
    d.focus_on("retry spec-old");
    d.key("R");
    d.shows("sent 12.1 to chief");
    let w = d.fake.w();
    assert!(
        w.sends
            .iter()
            .any(|(to, m)| to == "c1" && m.contains("meant for spec-old"))
    );
}

#[test]
fn a_target_down_for_long_rings_once() {
    if !pinned("a_target_down_for_long_rings_once") {
        return;
    }
    let mut d = Drv::open("nag", "down");
    d.sql("UPDATE decisions SET delivery = 'sent' WHERE delivery = 'failed'");
    d.sql("UPDATE notes SET delivery = 'sent'");
    assert!(d.fake.w().notices.is_empty());
    d.pass(9 * 60);
    d.pass(60);
    d.pass(60);
    let titles: Vec<String> = d.fake.w().notices.iter().map(|n| n.0.clone()).collect();
    assert_eq!(titles, ["zen-inbox · spec-s9 still down"]);
}

// ---------------------------------------------------------- agent settings --

#[test]
fn a_setting_waits_for_idle_and_backs_off_while_nanduti_refuses() {
    if !pinned("a_setting_waits_for_idle_and_backs_off_while_nanduti_refuses") {
        return;
    }
    let mut d = Drv::open("effort", "rich");
    let effort = |d: &Drv| -> String {
        let s: Sessions = Some(d.fake.w().sessions.clone());
        zen_inbox::am::find(&s, "s1").map_or(String::new(), |s| field(s, "effort").into())
    };
    d.keys(&["S", "down", "e", "enter"]);
    d.shows("effort low · waits for idle");
    assert_eq!(effort(&d), "high");
    d.fake.w().busy = 2;
    for s in d
        .fake
        .w()
        .sessions
        .iter_mut()
        .filter(|s| field(s, "id") == "s1")
    {
        s.insert("status".into(), json!("idle"));
    }
    d.send(Msg::Status("s1".into(), "idle".into()));
    assert_eq!(d.fake.w().busy, 1);
    assert!(d.app.next_wake() <= Duration::from_secs(5));
    d.pass(4);
    assert_eq!(d.fake.w().busy, 1);
    d.pass(1);
    assert_eq!(d.fake.w().busy, 0);
    d.pass(9);
    assert_eq!(effort(&d), "high");
    d.pass(1);
    assert_eq!(effort(&d), "low");
    d.shows("spec-s1: effort set to low");
}

#[test]
fn yolo_needs_the_verified_cockpit_each_time() {
    if !pinned("yolo_needs_the_verified_cockpit_each_time") {
        return;
    }
    let access = Access {
        reason: "CLAUDECODE is set".into(),
        ..Access::default()
    };
    let mut d = Drv::new("yolo", "rich", 92, 29, &access);
    d.fake.w().verdict = Some((Cockpit::Refused, "not the cockpit".into()));
    d.keys(&["S", "y"]);
    d.shows("cockpit no longer verified: not the cockpit");
    d.hides("Enable YOLO");
    d.fake.w().verdict = None;
    d.keys(&["y", "down", "enter"]);
    d.shows("Enable YOLO for chief (claude)?");
    let before = d.fake.w().verified;
    d.key("y");
    // Asked for at the y, and again when it applies.
    assert_eq!(d.fake.w().verified, before + 2);
    d.shows("YOLO enabled for chief");
}

// --------------------------------------------------------------- lifecycle --

#[test]
fn quitting_waits_for_the_draft_writes() {
    if !pinned("quitting_waits_for_the_draft_writes") {
        return;
    }
    let mut d = Drv::open("quit", "rich");
    d.focus_on("#570 ");
    d.keys(&["enter", "enter"]);
    d.wait(1000);
    d.app
        .update(Msg::Term(Event::Key(KeyCode::Char('b').into())));
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    d.app.update(Msg::Term(Event::Key(ctrl_c)));
    assert!(!d.app.quit);
    d.settle();
    assert!(d.app.quit);
    assert_eq!(d.db(Inbox::drafts)["570.1"].option, "b");
}

#[test]
fn folds_are_kept_across_restarts() {
    if !pinned("folds_are_kept_across_restarts") {
        return;
    }
    let mut d = Drv::open("folds", "rich");
    d.focus_on("Swept");
    d.key("z");
    d.focus_on("#843 ");
    d.key("enter");
    d.shows("▾ #843");
    let again = App::new(&d.ctx, &user(), d.dir.join("state.json"));
    assert!(again.notes_folded && again.threads_open.contains("843"));
}

// ------------------------------------------------ failures at a bad moment --

#[test]
fn an_answer_the_db_refused_stays_as_a_draft() {
    if !pinned("an_answer_the_db_refused_stays_as_a_draft") {
        return;
    }
    let mut d = Drv::open("refused-answer", "rich");
    d.sql(
        "CREATE TRIGGER no BEFORE UPDATE ON decisions WHEN NEW.id = '570.2' AND NEW.status = 'answered' \
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    );
    d.focus_on("#570 ");
    d.keys(&[
        "enter",
        "enter",
        "b",
        "f",
        "type:maybe redis",
        "ctrl+d",
        "s",
        "enter",
    ]);
    assert_eq!(d.ask("570.1").status, "answered");
    assert_eq!(d.ask("570.2").status, "open");
    d.shows("570.2: ");
    let kept = d.db(Inbox::drafts);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept["570.2"].text, "maybe redis");
    // The next walk rests on the gate, with the kept answer behind it.
    d.sql("DROP TRIGGER no");
    assert_eq!(d.app.scr, Screen::Session, "{}", d.view());
    d.keys(&["enter", "s"]);
    d.shows("570.2 Which cache? → free text: maybe redis");
}

#[test]
fn a_failed_session_read_ends_no_session() {
    if !pinned("a_failed_session_read_ends_no_session") {
        return;
    }
    let mut d = Drv::open("sessions-down", "rich");
    d.send(Msg::Events(true));
    // Waits for the working session to rest.
    d.keys(&["S", "down", "e", "enter"]);
    d.shows("waits for idle");
    d.fake.w().unreadable = true;
    d.send(Msg::SessionsChanged);
    d.hides("is not running");
    // Asked again soon, although the event stream is up.
    assert!(d.app.next_wake() <= Duration::from_secs(30));
    d.fake.w().unreadable = false;
    d.pass(30);
    d.send(Msg::Status("s1".into(), "idle".into()));
    d.shows("spec-s1: effort set to low");
}

#[test]
fn the_delivery_cursor_stays_on_its_entry() {
    if !pinned("the_delivery_cursor_stays_on_its_entry") {
        return;
    }
    let mut d = Drv::open("dl-cursor", "rich");
    d.keys(&["down", "enter", "down"]);
    d.shows("› lost · chief → spec-s1");
    d.sql(
        "INSERT INTO delivery_log (id, kind, source, source_id, sender, recipient_id, recipient_name, body, reason, \
         sent_at, first_seen, last_seen, state, resolution, closed_at) \
         VALUES (9, 'lost', 'am_inbox', '99', 'chief', 's2', 'spec-s2', 'Another.', 'dropped', \
         '2026-12-01T11:50:00+00:00', '2026-12-01T11:50:00+00:00', '2026-12-01T11:50:00+00:00', 'open', '', '')",
    );
    d.shows("chief → spec-s2");
    d.shows("› lost · chief → spec-s1");
    d.key("r");
    let sends = d.fake.w().sends.clone();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].0, "s1");
}

#[test]
fn leaving_waits_for_a_send_unless_asked_twice() {
    if !pinned("leaving_waits_for_a_send_unless_asked_twice") {
        return;
    }
    let ctrl_c = || {
        Msg::Term(Event::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )))
    };
    for twice in [false, true] {
        let mut d = Drv::open("leave", "rich");
        d.keys(&["c", "type:hello"]);
        let send = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        d.app.update(Msg::Term(Event::Key(send)));
        d.app.update(ctrl_c());
        assert!(!d.app.quit, "the message is on its way");
        d.shows("Finishing a send");
        if twice {
            d.app.update(ctrl_c());
        } else {
            d.settle();
            assert_eq!(d.fake.w().chiefs, ["hello"]);
            assert_eq!(d.db(|ib| ib.chats(""))[0].message_id, "42");
        }
        assert!(d.app.quit);
    }
}

#[test]
fn a_confirm_never_lands_on_the_next_ask() {
    if !pinned("a_confirm_never_lands_on_the_next_ask") {
        return;
    }
    let mut d = Drv::open("confirm-moved", "rich");
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a"]);
    d.shows("Approve? y/N");
    // Both asks are at rev 1, so the rev alone cannot tell them apart.
    d.sql("UPDATE decisions SET status = 'withdrawn' WHERE id = '680.1'");
    d.key("y");
    let staged = d.app.p.as_ref().map(|p| p.staged.len());
    assert_eq!(staged, Some(0));
    d.hides("Review: Send");
}

#[test]
fn a_chat_chief_has_is_not_offered_again() {
    if !pinned("a_chat_chief_has_is_not_offered_again") {
        return;
    }
    let mut d = Drv::open("chat-unrecorded", "rich");
    d.sql(
        "CREATE TRIGGER no BEFORE UPDATE ON chats WHEN NEW.status = 'queued' \
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    );
    d.keys(&["c", "type:hello", "ctrl+d"]);
    assert_eq!(d.fake.w().chiefs, ["hello"]);
    d.key("c");
    d.hides("┃ hello");
}

/// A refused send_session from hours ago is found by the first scan, one that
/// has just happened by the next, and one logged late within the hour.
#[test]
fn scans_look_back_a_day_first_then_a_few_minutes() {
    if !pinned("scans_look_back_a_day_first_then_a_few_minutes") {
        return;
    }
    let mut d = Drv::open("scan-back", "");
    let refused = |d: &mut Drv, id: i64, ts: &str| {
        d.sql(&format!(
            "INSERT INTO tool_calls (id, am_session, ts, tool, mcp_server, ok, error) \
             VALUES ({id}, 's1', '{ts}', 'mcp__agent-manager__send_session', 'agent-manager', 0, 'too long')"
        ));
    };
    d.sql(
        "CREATE TABLE tool_calls (id INTEGER PRIMARY KEY, am_session TEXT, ts TEXT, tool TEXT, \
         mcp_server TEXT, ok INTEGER, error TEXT)",
    );
    refused(&mut d, 1, "2026-12-01T03:00:00.000Z");
    let found = |d: &Drv| d.db(|ib| zen_inbox::delivery::list(ib, true)).len();
    d.app.dl_full_at = None;
    d.pass(60);
    assert_eq!(found(&d), 1);
    refused(&mut d, 2, "2026-12-01T11:59:00.000Z");
    refused(&mut d, 3, "2026-12-01T04:00:00.000Z");
    d.pass(60);
    assert_eq!(found(&d), 2);
    d.pass(3600);
    assert_eq!(found(&d), 3);
}

#[test]
fn a_check_refused_at_confirm_locks_and_one_that_failed_can_be_retried() {
    if !pinned("a_check_refused_at_confirm_locks_and_one_that_failed_can_be_retried") {
        return;
    }
    for verdict in [Cockpit::Refused, Cockpit::Unknown] {
        let mut d = Drv::new("confirm-check", "rich", 92, 29, &cockpit());
        d.focus_on("#680 ");
        d.keys(&["enter", "enter", "a"]);
        d.fake.w().verdict = Some((verdict, "why".into()));
        d.key("y");
        assert!(d.db(Inbox::drafts).is_empty());
        assert_eq!(d.app.is_user(), verdict == Cockpit::Unknown);
        // The store follows the panel: a refusal closes it to later writes.
        let refused = d
            .ctx
            .inbox()
            .and_then(|ib| ib.record("680.1", Some("a"), None, "", None).map(drop));
        assert_eq!(refused.is_err(), verdict == Cockpit::Refused);
    }
}

#[test]
fn a_session_gone_while_the_cockpit_is_checked_approves_nothing() {
    if !pinned("a_session_gone_while_the_cockpit_is_checked_approves_nothing") {
        return;
    }
    let mut d = Drv::new("gone-mid-check", "rich", 92, 29, &cockpit());
    d.focus_on("#680 ");
    d.keys(&["enter", "enter", "a"]);
    d.app
        .update(Msg::Term(Event::Key(KeyCode::Char('y').into())));
    let check: Vec<Cmd> = std::mem::take(&mut d.app.out);
    d.fake.w().sessions.clear();
    d.send(Msg::SessionsChanged);
    d.app.out.extend(check);
    d.settle();
    assert!(d.db(Inbox::drafts).is_empty());
    assert_eq!(d.ask("680.1").status, "open");
}

#[test]
fn every_prod_action_is_locked_outside_the_cockpit() {
    if !pinned("every_prod_action_is_locked_outside_the_cockpit") {
        return;
    }
    let locked = Access {
        reason: "CLAUDECODE is set".into(),
        ..Access::default()
    };
    for action in ["run", "push", "tag", "release", "deploy"] {
        let mut d = Drv::new("locked-kinds", "rich", 92, 29, &locked);
        d.sql(&format!(
            "UPDATE prod_actions SET action = '{action}' WHERE decision_id = '680.1'"
        ));
        d.focus_on("#680 ");
        d.keys(&["enter", "enter", "a"]);
        d.shows("prod approvals only");
        assert!(d.db(Inbox::drafts).is_empty(), "{action}");
        assert_eq!(d.ask("680.1").status, "open", "{action}");
    }
}
