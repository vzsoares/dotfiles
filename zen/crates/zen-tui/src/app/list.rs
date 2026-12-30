//! The cockpit list: failed and waiting deliveries, one thread per task, the
//! notes without a task, and the flat Inbox list.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use zen_inbox::am;
use zen_inbox::delivery::{Entry, TOO_MANY_CHIEFS};
use zen_inbox::notes::Note;
use zen_inbox::panel::Batch;
use zen_inbox::pass::QUEUED_BEHIND;
use zen_inbox::send::is_deferred;
use zen_inbox::store::{Decision, KIND_MANUAL, age, compare_id};
use zen_inbox::text::plain;

use super::layout::Key;
use super::notes::screen_line;
use super::pictures::{fit_mark, marker};
use super::{App, Msg, Screen, by_name, state};
use crate::line::{BANNER, BOLD, CURSOR, FAIL, FAINT, L, MIN_WIDTH, PLAIN, cells, clip};
use crate::view::{self, Row, ThreadHead, plural};

/// An item's type, most urgent last; every row and header leads with one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Note,
    Decision,
    Gate,
    Human,
    Approval,
}

impl Kind {
    pub(super) fn of(d: &Decision) -> Kind {
        if d.prod.is_some() {
            Kind::Approval
        } else if d.kind == KIND_MANUAL {
            Kind::Human
        } else if d.gate {
            Kind::Gate
        } else {
            Kind::Decision
        }
    }

    /// The name, and its colour on a dark and on a light terminal.
    fn look(self) -> (&'static str, u8, u8) {
        match self {
            Kind::Note => ("note", 75, 26),
            Kind::Decision => ("decision", 120, 22),
            Kind::Gate => ("gate", 213, 90),
            Kind::Human => ("human action", 220, 130),
            Kind::Approval => ("approval", 203, 124),
        }
    }
}

/// The hues a project's name hashes into, dark and light.
const PROJECTS: [(u8, u8); 8] = [
    (209, 166),
    (114, 28),
    (111, 25),
    (176, 91),
    (179, 94),
    (80, 30),
    (204, 125),
    (146, 61),
];
const PROJECT_MAX: usize = 16;

fn fnv1a(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// "{project} ● {type}", each in its own fixed colour; the type alone while
/// the project is unknown.
pub(super) fn lead(project: &str, kind: Kind, dark: bool) -> Vec<Span<'static>> {
    let st = |(d, l): (u8, u8)| {
        Style::new()
            .fg(Color::Indexed(if dark { d } else { l }))
            .add_modifier(Modifier::BOLD)
    };
    let (name, d, l) = kind.look();
    let mut out = Vec::new();
    if !project.is_empty() {
        let i = fnv1a(&project.to_lowercase()) as usize % PROJECTS.len();
        out.push(Span::styled(clip(project, PROJECT_MAX), st(PROJECTS[i])));
        out.push(Span::raw(" ● "));
    }
    out.push(Span::styled(name, st((d, l))));
    out
}

/// The cells a lead takes, with the space after it.
pub(super) fn lead_width(project: &str, kind: Kind) -> usize {
    Line::from(lead(project, kind, true)).width() + 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Inbox,
    Failed,
    Waiting,
    Threads,
    NoTask,
}

/// What a row stands for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    Inbox,
    Delivery,
    /// Failed or waiting answers of a session.
    Answers(String),
    /// A failed or waiting reply.
    Reply(i64),
    /// The chats waiting for chief.
    Chats,
    Thread(String),
    Session(String),
    Note(i64),
    /// The folded No task group.
    Folded,
}

impl Target {
    /// Whether the row is a failed or waiting delivery.
    fn retries(&self) -> bool {
        matches!(self, Target::Answers(_) | Target::Reply(_) | Target::Chats)
    }
}

#[derive(Clone, Debug)]
pub(super) struct ListRow {
    pub target: Target,
    pub label: String,
    pub group: Group,
    pub style: Style,
    /// "project ● type" before the label; None leaves the row plain.
    pub lead: Option<(String, Kind)>,
    pub indent: usize,
}

impl ListRow {
    fn plain(target: Target, group: Group, style: Style, label: &str, room: usize) -> Self {
        ListRow {
            target,
            label: clip(label, room),
            group,
            style,
            lead: None,
            indent: 0,
        }
    }

    pub(super) fn line(&self, focused: bool, dark: bool) -> L {
        let (mark, st) = if focused {
            ("› ", CURSOR)
        } else {
            ("  ", self.style)
        };
        let mark = format!("{mark}{}", " ".repeat(self.indent));
        let Some((project, kind)) = &self.lead else {
            return Line::from(Span::styled(format!("{mark}{}", self.label), st));
        };
        let mut spans = vec![Span::styled(mark, st)];
        spans.extend(lead(project, *kind, dark));
        spans.push(Span::styled(format!(" {}", self.label), st));
        Line::from(spans)
    }
}

/// One task's entry: its asking sessions (prod first) and its visible notes
/// (newest first).
#[derive(Clone, Debug, Default)]
pub(super) struct TaskThread {
    pub task: String,
    title: String,
    pub rows: Vec<Row>,
    pub notes: Vec<Note>,
    kind: Option<Kind>,
    pub open: usize,
    held: usize,
    newest: String,
}

impl TaskThread {
    pub(super) fn size(&self) -> usize {
        self.rows.len() + self.notes.len()
    }

    pub(super) fn unread(&self) -> usize {
        unread(&self.notes)
    }

    fn prod(&self) -> bool {
        self.rows.iter().any(|r| r.prod)
    }

    fn children(&self) -> Vec<Target> {
        let rows = self
            .rows
            .iter()
            .map(|r| Target::Session(r.session_id.clone()));
        rows.chain(self.notes.iter().map(|n| Target::Note(n.id)))
            .collect()
    }

    /// The thread's row: its header, or its one child when single.
    pub(super) fn target(&self) -> Target {
        let header = Target::Thread(self.task.clone());
        if self.size() == 1 {
            self.children().pop().unwrap_or(header)
        } else {
            header
        }
    }
}

pub(super) fn unread(ns: &[Note]) -> usize {
    ns.iter().filter(|n| n.unread()).count()
}

/// One target that is down and what is kept for it.
#[derive(Clone, Debug)]
pub(super) struct WaitRow {
    pub target: Target,
    pub name: String,
    label: String,
    pub reason: String,
    /// Its agent ended: `reason` says it has stopped.
    pub exited: bool,
    /// When the oldest item was written.
    pub oldest: String,
    pub n: usize,
    /// Held by an earlier chat or a retry, not by its target being down.
    pub behind: bool,
}

pub(super) fn batch_name(b: &Batch) -> &str {
    b.decisions.first().map_or("", |d| &d.session_name)
}

impl App {
    /// The threads, most urgent first: a prod ask, an open ask, unread
    /// notes, then the newest activity.
    pub(super) fn threads(&self) -> Vec<TaskThread> {
        let mut out: Vec<TaskThread> = Vec::new();
        fn get<'a>(out: &'a mut Vec<TaskThread>, task: &str) -> &'a mut TaskThread {
            let i = out.iter().position(|t| t.task == task).unwrap_or_else(|| {
                out.push(TaskThread {
                    task: task.to_owned(),
                    ..TaskThread::default()
                });
                out.len() - 1
            });
            &mut out[i]
        }
        let waiting = view::held_waiting(&self.snap.held, &self.snap.open);
        for r in view::rows(&self.snap.open, &self.sessions) {
            let t = get(&mut out, &r.first);
            let held = waiting.get(&(r.session_id.clone(), r.first.clone()));
            t.held += held.map_or(0, Vec::len);
            for d in &self.snap.open {
                if d.session_id == r.session_id && d.task == r.first {
                    t.open += 1;
                    t.kind = t.kind.max(Some(Kind::of(d)));
                }
            }
            t.newest = t.newest.clone().max(r.newest.clone());
            t.rows.push(r);
        }
        for n in self.snap.notes.iter().filter(|n| !n.task.is_empty()) {
            let t = get(&mut out, &n.task);
            t.newest = t.newest.clone().max(n.created_at.clone());
            t.notes.push(n.clone());
        }
        for t in &mut out {
            // The newest note stands in for a missing title.
            let newest = t.notes.iter().max_by_key(|n| (&n.created_at, n.id));
            t.title = match self.snap.titles.get(&t.task) {
                Some(title) => title.clone(),
                None => newest.map(|n| n.title.clone()).unwrap_or_default(),
            };
        }
        out.sort_by(|a, b| {
            let rank = |t: &TaskThread| (!t.prod(), t.open == 0, t.unread() == 0);
            rank(a)
                .cmp(&rank(b))
                .then_with(|| b.newest.cmp(&a.newest))
                .then_with(|| compare_id(&a.task, &b.task))
        });
        out
    }

    pub(super) fn loose_notes(&self) -> Vec<&Note> {
        self.snap
            .notes
            .iter()
            .filter(|n| n.task.is_empty())
            .collect()
    }

    /// The thread a row belongs to.
    fn thread_of(&self, row: &Target) -> Option<TaskThread> {
        self.threads().into_iter().find(|t| {
            matches!(row, Target::Thread(task) if *task == t.task) || t.children().contains(row)
        })
    }

    /// The thread with more than one item that the row is the header or a
    /// child of.
    fn row_thread(&self, row: &Target) -> Option<TaskThread> {
        self.thread_of(row).filter(|t| t.size() > 1)
    }

    fn note_row(
        &self,
        n: &Note,
        indent: usize,
        room: usize,
        group: Group,
        nested: bool,
    ) -> ListRow {
        let project = self.project_of(&n.task).to_owned();
        let room = room.saturating_sub(indent + lead_width(&project, Kind::Note));
        let mark = fit_mark(marker(self.note_pics(n).n), room);
        let room = room - cells(&mark);
        ListRow {
            target: Target::Note(n.id),
            label: clip(&view::note_label(n, self.now(), room, !nested), room) + &mark,
            group,
            style: if n.unread() { BOLD } else { FAINT },
            lead: Some((project, Kind::Note)),
            indent,
        }
    }

    fn ask_row(&self, r: &Row, indent: usize, room: usize) -> ListRow {
        let kind = if r.prod {
            Kind::Approval
        } else if r.manual {
            Kind::Human
        } else if r.gate {
            Kind::Gate
        } else {
            Kind::Decision
        };
        let project = self.project_of(&r.first).to_owned();
        let room = room.saturating_sub(indent + lead_width(&project, kind));
        let r = Row {
            drafted: self.progress(&r.session_id).0,
            ..r.clone()
        };
        let mark = fit_mark(marker(self.session_count(&r.session_id)), room);
        let room = room - cells(&mark);
        ListRow {
            label: clip(&view::row_label(&r, self.now(), room), room) + &mark,
            target: Target::Session(r.session_id),
            group: Group::Threads,
            style: if r.prod { FAIL } else { PLAIN },
            lead: Some((project, kind)),
            indent,
        }
    }

    /// One row per thread, a lone item flat, an expanded thread's children
    /// indented under its header.
    fn thread_rows(&self, room: usize) -> Vec<ListRow> {
        let mut out = Vec::new();
        for t in self.threads() {
            if t.size() == 1 {
                out.extend(t.rows.iter().map(|r| self.ask_row(r, 0, room)));
                let notes = t.notes.iter();
                out.extend(notes.map(|n| self.note_row(n, 0, room, Group::Threads, false)));
                continue;
            }
            let expanded = self.threads_open.contains(&t.task);
            let project = self.project_of(&t.task).to_owned();
            let kind = t.kind.unwrap_or(Kind::Note);
            let w = room.saturating_sub(lead_width(&project, kind));
            let asks = t.rows.iter().map(|r| self.session_count(&r.session_id));
            let notes = t.notes.iter().map(|n| self.note_pics(n).n);
            let mark = fit_mark(marker(asks.chain(notes).sum()), w);
            let w = w - cells(&mark);
            let head = ThreadHead {
                task: &t.task,
                title: &t.title,
                expanded,
                open: t.open,
                held: t.held,
                unread: t.unread(),
                items: t.open + t.notes.len(),
                newest: &t.newest,
            };
            out.push(ListRow {
                target: Target::Thread(t.task.clone()),
                label: clip(&view::thread_label(&head, self.now(), w), w) + &mark,
                group: Group::Threads,
                style: if t.prod() {
                    FAIL
                } else if t.open > 0 || t.unread() > 0 {
                    BOLD
                } else {
                    PLAIN
                },
                lead: Some((project, kind)),
                indent: 0,
            });
            if expanded {
                out.extend(t.rows.iter().map(|r| self.ask_row(r, 2, room)));
                let notes = t.notes.iter();
                out.extend(notes.map(|n| self.note_row(n, 2, room, Group::Threads, true)));
            }
        }
        out
    }

    /// The deliveries kept for a session that is down: answers per session,
    /// then note replies, then what is for chief as one row.
    pub(super) fn wait_rows(&self) -> Vec<WaitRow> {
        let mut out = Vec::new();
        for b in &self.snap.waiting {
            let (name, n) = (batch_name(b).to_owned(), b.decisions.len());
            let reason =
                self.in_words(&by_name(view::fail_reason(b), &b.session_id, batch_name(b)));
            let oldest = b.decisions.iter().map(|d| &d.answered_at).min();
            out.push(WaitRow {
                target: Target::Answers(b.session_id.clone()),
                label: format!("waiting {name}: {n} answer(s)"),
                behind: is_deferred(&reason),
                exited: am::is_exited_text(view::fail_reason(b)),
                oldest: oldest.cloned().unwrap_or_default(),
                name,
                reason,
                n,
            });
        }
        for n in &self.snap.waiting_notes {
            out.push(WaitRow {
                target: Target::Reply(n.id),
                name: n.session_name.clone(),
                label: format!("waiting reply to {}", n.session_name),
                reason: self.in_words(&by_name(&n.delivery_error, &n.session_id, &n.session_name)),
                oldest: n.replied_at.clone(),
                n: 1,
                behind: is_deferred(&n.delivery_error),
                exited: am::is_exited_text(&n.delivery_error),
            });
        }
        out.extend(self.chief_row());
        out
    }

    /// What waits for chief as one row. A stored reason is as old as the last
    /// try, so a chief seen stopped goes before it.
    pub(super) fn chief_row(&self) -> Option<WaitRow> {
        let kept = self.snap.delivery.iter().filter_map(Entry::for_chief);
        let mut waits: Vec<(&str, &str)> = kept.collect();
        let chats = self.snap.waiting_chats.iter();
        waits.extend(chats.map(|c| (&*c.sent_at, &*c.error)));
        let (oldest, why) = *waits.iter().min_by_key(|w| w.0)?;
        let n = waits.len();
        let stopped = !self.fetch_failed && self.chief_gone();
        let held =
            why.starts_with(QUEUED_BEHIND) || why.ends_with(TOO_MANY_CHIEFS) || is_deferred(why);
        Some(WaitRow {
            target: Target::Chats,
            name: am::CHIEF_NAME.into(),
            label: format!("waiting {}: {n} message(s)", am::CHIEF_NAME),
            reason: if stopped {
                self.in_words(&am::exited_text(am::CHIEF_NAME))
            } else {
                self.in_words(why)
            },
            exited: stopped || am::is_exited_text(why),
            oldest: oldest.to_owned(),
            n,
            behind: held && !stopped,
        })
    }

    /// The rows in order: failed deliveries, waiting ones, threads, then the
    /// notes without a task.
    pub(super) fn list_rows(&self) -> Vec<ListRow> {
        let room = self.w.max(MIN_WIDTH) - 2;
        if self.inbox_open {
            return self.inbox_rows(room);
        }
        let mut out = Vec::new();
        if self.loaded {
            let label = self.inbox_label();
            out.push(ListRow::plain(
                Target::Inbox,
                Group::Inbox,
                BOLD,
                &label,
                room,
            ));
            out.extend(self.delivery_row(room));
        }
        let mut failed = |target, label: &str| {
            out.push(ListRow::plain(target, Group::Failed, FAIL, label, room));
        };
        for b in &self.snap.undelivered {
            let label = format!(
                "retry {}: {} answer(s) · {}",
                batch_name(b),
                b.decisions.len(),
                self.in_words(&by_name(view::fail_reason(b), &b.session_id, batch_name(b)))
            );
            failed(Target::Answers(b.session_id.clone()), &label);
        }
        for n in &self.snap.failed_notes {
            let mut label = format!("retry reply to {}", n.session_name);
            if !n.delivery_error.is_empty() {
                label += &format!(
                    " · {}",
                    self.in_words(&by_name(&n.delivery_error, &n.session_id, &n.session_name))
                );
            }
            failed(Target::Reply(n.id), &label);
        }
        for w in self.wait_rows() {
            let mut label = w.label;
            if !w.reason.is_empty() {
                label += &format!(" · {}", w.reason);
            }
            label += &format!(" · {}", age(&w.oldest, self.now()));
            out.push(ListRow::plain(
                w.target,
                Group::Waiting,
                BANNER,
                &label,
                room,
            ));
        }
        out.extend(self.thread_rows(room));
        let loose = self.loose_notes();
        if self.notes_folded && !loose.is_empty() {
            let st = if loose.iter().any(|n| n.unread()) {
                BANNER
            } else {
                FAINT
            };
            let label = self.notes_head();
            out.push(ListRow::plain(
                Target::Folded,
                Group::NoTask,
                st,
                &label,
                room,
            ));
        } else {
            let rows = loose.iter();
            out.extend(rows.map(|n| self.note_row(n, 0, room, Group::NoTask, false)));
        }
        out
    }

    /// The open decisions, then the unread notes, across all threads.
    fn inbox_rows(&self, room: usize) -> Vec<ListRow> {
        let mut out = Vec::new();
        for d in &self.snap.open {
            let q = d.question.split_whitespace().collect::<Vec<_>>().join(" ");
            let label = format!("{} · #{} · {}", d.session_name, d.task, plain(&q));
            let (project, kind) = (self.project_of(&d.task).to_owned(), Kind::of(d));
            let room = room.saturating_sub(lead_width(&project, kind));
            let mark = fit_mark(marker(self.ask_pics(d).n), room);
            out.push(ListRow {
                target: Target::Session(d.session_id.clone()),
                label: clip(&label, room - cells(&mark)) + &mark,
                group: Group::Inbox,
                style: if d.prod.is_some() { FAIL } else { PLAIN },
                lead: Some((project, kind)),
                indent: 0,
            });
        }
        let notes = self.snap.notes.iter().filter(|n| n.unread());
        out.extend(notes.map(|n| self.note_row(n, 0, room, Group::Inbox, false)));
        out
    }

    /// How many decisions and unread notes wait in the Inbox.
    pub(super) fn inbox_count(&self) -> (usize, usize) {
        (self.snap.open.len(), unread(&self.snap.notes))
    }

    fn inbox_label(&self) -> String {
        match self.inbox_count() {
            (0, 0) => match self.lost_words() {
                lost if lost.is_empty() => "Inbox · all clear".into(),
                lost => format!("Inbox · {lost}"),
            },
            (d, n) => format!("Inbox · {} · {}", plural(d, "decision"), plural(n, "note")),
        }
    }

    /// The No task group's header; folded, it says all read instead of zero.
    pub(super) fn notes_head(&self) -> String {
        match self.loose_notes().iter().filter(|n| n.unread()).count() {
            0 if self.notes_folded => "No task · all read".into(),
            n => format!("No task · {n} unread"),
        }
    }

    // ------------------------------------------------------------- cursor --

    /// The row under the cursor, None off the list.
    pub(super) fn focused_row(&self) -> Option<Target> {
        if self.scr != Screen::List {
            return None;
        }
        let rows = self.list_rows();
        rows.get(self.cursor).map(|r| r.target.clone())
    }

    pub(super) fn focus(&mut self, row: Target) {
        self.refocus(&Some(row));
    }

    /// Keeps the cursor on a row after others come or go; one folded into its
    /// thread leaves the cursor on the thread.
    pub(super) fn refocus(&mut self, row: &Option<Target>) {
        let Some(row) = row else {
            return;
        };
        let rows = self.list_rows();
        let at = |t: &Target| {
            // Several Inbox rows can share a session: stay on the nearest.
            let found = rows.iter().enumerate().filter(|(_, r)| r.target == *t);
            found
                .map(|(i, _)| i)
                .min_by_key(|i| i.abs_diff(self.cursor))
        };
        let found = at(row).or_else(|| at(&self.thread_of(row)?.target()));
        if let Some(i) = found {
            self.cursor = i;
        }
    }

    /// Leaves the Inbox list once nothing is left in it.
    pub(super) fn close_empty_inbox(&mut self) {
        if self.inbox_open && self.scr == Screen::List && self.list_rows().is_empty() {
            self.inbox_open = false;
        }
    }

    pub(super) fn note_by_id(&self, id: i64) -> Option<&Note> {
        self.snap.notes.iter().find(|n| n.id == id)
    }

    fn cursor_note(&self) -> Option<Note> {
        match self.focused_row()? {
            Target::Note(id) => self.note_by_id(id).cloned(),
            _ => None,
        }
    }

    /// The task a chat from the row binds: any row in Threads.
    fn row_task(&self, row: &Option<Target>) -> String {
        row.as_ref()
            .and_then(|r| self.thread_of(r))
            .map(|t| t.task)
            .unwrap_or_default()
    }

    /// The row after `cur` in the list.
    fn next_row(&self, cur: &Target) -> Option<Target> {
        let rows = self.list_rows();
        let at = rows.iter().position(|r| r.target == *cur)?;
        rows.get(at + 1).map(|r| r.target.clone())
    }

    /// The row to open after finishing note `id`: the next of the Inbox list,
    /// or in the cockpit the next one when it still asks for something.
    pub(super) fn next_after_note(&self, id: i64) -> Option<Target> {
        let next = self.next_row(&Target::Note(id))?;
        let wanted = match &next {
            Target::Session(_) => true,
            Target::Note(n) => self.note_by_id(*n).is_some_and(Note::unread),
            _ => false,
        };
        (self.inbox_open || wanted).then_some(next)
    }

    /// Opens the note or the session a row stands for.
    pub(super) fn open_row(&mut self, row: Target) {
        self.focus(row.clone());
        match row {
            Target::Note(id) => self.open_note(id),
            Target::Session(sid) => self.enter_session(&sid),
            _ => {}
        }
    }

    // --------------------------------------------------------------- folds --

    fn save_state(&mut self) {
        let mut open: Vec<String> = self.threads_open.iter().cloned().collect();
        open.sort_by(|a, b| compare_id(a, b));
        let st = state::State {
            notes_folded: self.notes_folded,
            threads_open: open,
        };
        if let Err(e) = state::write(&self.state_file, &st) {
            self.say(format!("could not save fold state: {e}"), false);
        }
    }

    /// Collapses or expands the No task group with the cursor on it.
    fn fold_notes(&mut self, fold: bool) {
        self.notes_folded = fold;
        let first = self.loose_notes().first().map(|n| Target::Note(n.id));
        self.focus(first.filter(|_| !fold).unwrap_or(Target::Folded));
        self.save_state();
    }

    /// Expands or collapses a thread with the cursor on its header.
    fn fold_thread(&mut self, task: &str, open: bool) {
        let changed = if open {
            self.threads_open.insert(task.to_owned())
        } else {
            self.threads_open.remove(task)
        };
        self.focus(Target::Thread(task.to_owned()));
        if changed {
            self.save_state();
        }
    }

    /// Forgets expanded threads with nothing left, so the saved state does not
    /// grow forever. An empty read prunes nothing: it may be transient.
    pub(super) fn prune_threads_open(&mut self) {
        let live: Vec<String> = self
            .snap
            .open
            .iter()
            .map(|d| &d.task)
            .chain(self.snap.notes.iter().map(|n| &n.task))
            .cloned()
            .collect();
        if live.is_empty() {
            return;
        }
        let before = self.threads_open.len();
        self.threads_open.retain(|t| live.contains(t));
        if self.threads_open.len() < before {
            self.save_state();
        }
    }

    // ---------------------------------------------------------------- keys --

    /// The footer's keys for the row under the cursor, each with its rank:
    /// the highest go first when the row is too narrow.
    pub(super) fn list_keys(&self) -> Vec<(Key, u8)> {
        let rows = self.list_rows();
        let mut keys: Vec<(Key, u8)> = Vec::new();
        if rows.len() > 1 {
            keys.push((("↑↓", ""), 7));
        }
        let row = rows.get(self.cursor).map(|r| r.target.clone());
        let thread = row.as_ref().and_then(|r| self.row_thread(r));
        match &row {
            Some(Target::Thread(task)) => {
                let open = self.threads_open.contains(task);
                keys.push((("enter", if open { "fold" } else { "expand" }), 0));
                keys.push((("o", "thread"), 4));
                if thread.as_ref().is_some_and(|t| t.open > 0) {
                    keys.push((("a", "answer"), 1));
                }
                if thread.as_ref().is_some_and(|t| t.unread() > 0) {
                    keys.push((("m", "read all"), 3));
                }
            }
            Some(Target::Inbox | Target::Delivery) => keys.push((("enter", "open"), 0)),
            Some(Target::Session(_)) => {
                keys.push((("enter", "open"), 0));
                keys.push((("a", "answer"), 1));
            }
            Some(r @ (Target::Answers(_) | Target::Reply(_) | Target::Chats)) => {
                let back = *r == Target::Chats && self.chief_stopped();
                keys.push((
                    ("enter", if back { "bring chief back" } else { "retry" }),
                    0,
                ));
                match r {
                    Target::Answers(_) => keys.push((("R", "to chief"), 1)),
                    Target::Chats => keys.push((("R", "send now"), 1)),
                    _ => {}
                }
            }
            Some(Target::Folded) => keys.push((("enter", "expand"), 0)),
            Some(Target::Note(id)) => {
                keys.push((("enter", "open"), 0));
                let n = self.note_by_id(*id);
                if n.is_some_and(|n| n.task.is_empty()) {
                    keys.push((("z", "fold"), 6));
                }
                keys.push((("T", "refile"), 6));
                if let Some(n) = n {
                    keys.push((("m", if n.unread() { "read" } else { "unread" }), 3));
                    if n.can_reply() {
                        keys.push((("f", "reply"), 4));
                    }
                }
            }
            None => {}
        }
        if self.open_target().is_some_and(|t| t.item.n > 0) {
            keys.push((("o", "pictures"), 4));
        }
        if !self.inbox_open && thread.is_some() && !matches!(row, Some(Target::Thread(_))) {
            keys.push((("←", "fold"), 6));
        }
        let retries = self.snap.undelivered.len() + self.snap.failed_notes.len();
        if !row.as_ref().is_some_and(Target::retries) && retries + self.wait_rows().len() > 0 {
            keys.push((("r", "retry"), 1));
        }
        if row != Some(Target::Chats) && self.chief_stopped() {
            keys.push((("B", "bring chief back"), 1));
        }
        keys.push((("c", "chief"), 2));
        if unread(&self.snap.notes) > 0 {
            keys.push((("M", "all read"), 6));
        }
        keys.push((("S", "agents"), 4));
        keys.push((("?", "help"), 5));
        // With the help up, esc closes it.
        keys.push(match (self.inbox_open, self.show_help) {
            (true, false) => (("q/esc", "back"), 3),
            (false, false) => (("q/esc", "quit"), 3),
            (true, true) => (("q", "back"), 3),
            (false, true) => (("q", "quit"), 3),
        });
        keys
    }

    pub(super) fn key_list(&mut self, k: &str) {
        let row = self.focused_row();
        if matches!(k, "enter" | "a" | "f") {
            self.list_at = self.cursor;
        }
        if !self.inbox_open && self.key_thread_row(k, &row) {
            return;
        }
        match k {
            "q" | "esc" if self.inbox_open => {
                self.inbox_open = false;
                self.focus(Target::Inbox);
            }
            "q" | "esc" => {
                if !self.ask_quit("q") {
                    self.leave();
                }
            }
            "r" => match row {
                Some(r) if r.retries() => self.retry_row(&r),
                _ => self.retry_first(),
            },
            "c" => {
                let task = self.row_task(&row);
                self.open_chief(task, Screen::List);
            }
            "S" => {
                self.scr = Screen::Agents;
                self.cursor = 0;
                self.hush();
            }
            "B" => self.bring_chief_back(),
            "R" if row == Some(Target::Chats) => self.send_chats_now(),
            "R" => {
                let sid = match row {
                    Some(Target::Answers(sid)) => Some(sid),
                    Some(Target::Reply(id)) => self
                        .snap
                        .failed_notes
                        .iter()
                        .chain(&self.snap.waiting_notes)
                        .find(|n| n.id == id)
                        .map(|n| n.session_id.clone()),
                    _ => None,
                };
                if let Some(sid) = sid {
                    self.redirect_to_chief(sid);
                }
            }
            "T" => {
                if let Some(n) = self.cursor_note() {
                    self.open_refile(n, Screen::List);
                }
            }
            "z" => {
                let loose = self.cursor_note().is_some_and(|n| n.task.is_empty());
                if loose || row == Some(Target::Folded) {
                    self.fold_notes(!self.notes_folded);
                }
            }
            "m" => {
                if let Some(n) = self.cursor_note() {
                    self.mark(vec![n.id], n.unread());
                }
            }
            "M" if unread(&self.snap.notes) > 0 => self.mark_all_read(),
            "a" => {
                if let Some(Target::Session(sid)) = row {
                    self.answer_session(&sid, None);
                }
            }
            "f" => {
                if let Some(n) = self.cursor_note() {
                    self.open_note(n.id);
                    self.reply_from_row();
                }
            }
            "enter" => match row {
                Some(Target::Inbox) => {
                    self.inbox_open = true;
                    self.cursor = 0;
                }
                Some(Target::Delivery) => {
                    self.scr = Screen::Delivery;
                    self.cursor = 0;
                    self.hush();
                }
                Some(Target::Note(id)) => self.open_note(id),
                Some(Target::Folded) => self.fold_notes(false),
                Some(Target::Session(sid)) => self.enter_session(&sid),
                Some(Target::Chats) if self.chief_stopped() => self.bring_chief_back(),
                Some(r) if r.retries() => self.retry_row(&r),
                _ => {}
            },
            _ => {}
        }
    }

    /// The keys that act on a whole thread; false when k is not one here.
    fn key_thread_row(&mut self, k: &str, row: &Option<Target>) -> bool {
        let Some(t) = row.as_ref().and_then(|r| self.row_thread(r)) else {
            return false;
        };
        let header = matches!(row, Some(Target::Thread(_)));
        let open = self.threads_open.contains(&t.task);
        match k {
            "z" | "enter" if header => self.fold_thread(&t.task, !open),
            "right" if header => self.fold_thread(&t.task, true),
            "z" | "left" => self.fold_thread(&t.task, false),
            "o" if header => self.open_thread(&t.task),
            "a" if header => {
                if let Some(r) = t.rows.first() {
                    self.answer_session(&r.session_id, Some(t.task.clone()));
                } else {
                    self.say(format!("#{} has no open ask to answer", t.task), false);
                }
            }
            "m" if header => {
                let ids = t.notes.iter().filter(|n| n.unread()).map(|n| n.id);
                self.mark(ids.collect(), true);
            }
            _ => return false,
        }
        true
    }

    /// Starts the walk of a session's asks, only those of `task` when given.
    fn answer_session(&mut self, sid: &str, task: Option<String>) {
        self.enter_session(sid);
        if self.scr == Screen::Session {
            self.start_pass(task);
            self.reload();
        }
    }

    // --------------------------------------------------------------- retry --

    /// Runs a delivery off the UI thread and shows its line on the list.
    fn retry_with(
        &mut self,
        busy: String,
        f: impl FnOnce(&zen_inbox::store::Inbox) -> zen_inbox::store::Result<(String, bool)>
        + Send
        + 'static,
    ) {
        self.busy = busy;
        let w = self.watch();
        self.cmd(move |c| {
            let (flash, ok) = c
                .inbox()
                .and_then(|ib| f(&ib))
                .unwrap_or_else(|e| (e.msg, false));
            Some(Msg::Retried {
                flash,
                ok,
                snap: c.load(&w),
            })
        });
    }

    fn undelivered_name(&self, sid: &str) -> String {
        let all = self.snap.undelivered.iter().chain(&self.snap.waiting);
        let mut mine = all.filter(|b| b.session_id == sid);
        if let Some(b) = mine.next() {
            return batch_name(b).to_owned();
        }
        let notes = self
            .snap
            .failed_notes
            .iter()
            .chain(&self.snap.waiting_notes);
        let mut mine = notes.filter(|n| n.session_id == sid);
        mine.next().map_or(sid, |n| &n.session_name).to_owned()
    }

    fn retry_row(&mut self, row: &Target) {
        match row {
            Target::Answers(sid) => {
                let (sid, name) = (sid.clone(), self.undelivered_name(sid));
                let busy = format!("Retrying delivery to {name}…");
                self.retry_with(busy, move |ib| {
                    let Some(res) = ib.retry(&sid)? else {
                        return Ok((format!("no failed delivery for {name}"), false));
                    };
                    let line = ib.describe(Some(&res), &sid, "", &name)?;
                    Ok((screen_line(&line), res.ok))
                });
            }
            Target::Reply(id) => {
                let id = *id;
                self.retry_with("Retrying reply…".into(), move |ib| {
                    let res = ib.retry_note(id)?;
                    Ok((screen_line(&res.describe()), res.ok))
                });
            }
            Target::Chats => self.pass_now(),
            _ => {}
        }
    }

    /// The first failure, answers before note replies, else the first waiting
    /// delivery.
    fn retry_first(&mut self) {
        let failed = self.snap.undelivered.first();
        let row = failed
            .map(|b| Target::Answers(b.session_id.clone()))
            .or_else(|| Some(Target::Reply(self.snap.failed_notes.first()?.id)))
            .or_else(|| Some(self.wait_rows().first()?.target.clone()));
        if let Some(r) = row {
            self.retry_row(&r);
        }
    }

    /// Sends a session's failed or waiting answers and note replies to chief.
    fn redirect_to_chief(&mut self, sid: String) {
        let busy = format!(
            "Sending {}'s answers and replies to chief…",
            self.undelivered_name(&sid)
        );
        self.retry_with(busy, move |ib| {
            let res = ib.retry_to_chief(&sid)?;
            Ok((format!("sent {} to chief", res.ids.join(", ")), true))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::cells;

    #[test]
    fn a_project_keeps_its_colour_whatever_its_case() {
        assert_eq!(fnv1a("a"), 0xe40c_292c);
        let st = |p: &str| lead(p, Kind::Note, true)[0].style;
        assert_eq!(st("Fakeproj"), st("fakeproj"));
        assert_eq!(st("Fakeproj").fg, Some(Color::Indexed(146)));
        assert_eq!(st("Otherproj").fg, Some(Color::Indexed(204)));
        assert_eq!(lead("", Kind::Gate, true).len(), 1);
        assert!(cells(&lead(&"x".repeat(40), Kind::Note, true)[0].content) == PROJECT_MAX);
    }
}
