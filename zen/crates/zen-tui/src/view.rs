//! Decisions, notes and threads as styled lines, and the labels of the list's rows.

use crate::input::short_attached;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use ratatui::text::Span;
use zen_core::py;
use zen_inbox::am::{self, Sessions};
use zen_inbox::notes::Note;
use zen_inbox::panel::{Batch, Draft, Thread, ThreadItem};
use zen_inbox::store::{
    ANSWER_NOTE, Decision, KIND_MANUAL, age, compare_id, confirm_note, sort_by_id,
};
use zen_inbox::text::{blank, plain, rstrip};

use crate::line::{
    BOLD, FAINT, L, MIN_WIDTH, PLAIN, cells, clip, cut_line, line, lines, prefixed, raw, wrap,
    wrap_rest,
};
use crate::md::{Key, Md, fence};

pub type Now = DateTime<Utc>;

const REC_MARK: &str = "  ← rec";
pub const MORE: &str = "… (View full)";
pub const LOST: &str = "lost";
const STOPPED: &str = "chief has stopped";

/// One task's context block.
#[derive(Clone, Debug, Default)]
pub struct Brief {
    pub task: String,
    pub title: String,
    pub text: String,
    pub asked_by: String,
}

impl Brief {
    pub fn head(&self) -> String {
        rstrip(&format!("#{} {}", self.task, self.title)).to_owned()
    }
}

fn asked_by(name: &str, sessions: &Sessions, sid: &str, oldest: &str, at: Now) -> String {
    let s = am::find(sessions, sid);
    let field = |k: &str| {
        s.and_then(|s| s.get(k))
            .filter(|v| py::truthy(Some(v)))
            .map(py::str_of)
    };
    let mut meta: Vec<String> = field("group").into_iter().collect();
    if let Some(dir) = field("directory")
        && let Some(n) = dir.rsplit('/').find(|p| !p.is_empty() && *p != ".")
    {
        meta.push(n.to_owned());
    }
    let who = if meta.is_empty() {
        name.to_owned()
    } else {
        format!("{name} ({})", meta.join(", "))
    };
    format!("asked by {who} · {} · {}", am::status(s), age(oldest, at))
}

/// One context block per task, in ID order.
pub fn briefs(ds: &[Decision], sessions: &Sessions, at: Now) -> Vec<Brief> {
    let mut out: Vec<Brief> = Vec::new();
    for d in by_id(ds) {
        if out.iter().any(|b| b.task == d.task) {
            continue;
        }
        let oldest = ds
            .iter()
            .filter(|x| x.task == d.task)
            .map(|x| x.created_at.as_str())
            .min()
            .unwrap_or_default();
        out.push(Brief {
            asked_by: asked_by(&d.session_name, sessions, &d.session_id, oldest, at),
            task: d.task,
            title: d.title,
            text: d.brief,
        });
    }
    out
}

fn by_id(ds: &[Decision]) -> Vec<Decision> {
    let mut out = ds.to_vec();
    sort_by_id(&mut out);
    out
}

fn tags(d: &Decision) -> String {
    let mut t = String::new();
    if d.gate {
        t += " gate";
    }
    if d.kind == KIND_MANUAL {
        t += " manual";
    }
    if d.amended {
        t += " (amended)";
    }
    t
}

/// Renders one field, or None for its plain text.
pub type Painter<'a> = &'a Md;

/// Renders `text` beside its prefix: `first` before the first line, `rest`
/// before the others. Code lines get blanks for `rest`, so a drag-select
/// copies only code.
pub fn painted(
    p: Painter,
    mut k: Key,
    text: &str,
    width: usize,
    first: &str,
    rest: &str,
) -> Vec<L> {
    let width = width.max(MIN_WIDTH);
    k.width = width.saturating_sub(cells(first).max(cells(rest))).max(1);
    let body = p.paint(k, text);
    if body.is_empty() {
        return vec![raw(rstrip(first))];
    }
    body.into_iter()
        .enumerate()
        .map(|(i, l)| {
            let lead = match (i, l.code) {
                (0, _) => first.to_owned(),
                (_, true) => " ".repeat(cells(rest)),
                _ => rest.to_owned(),
            };
            let lead = if l.line.width() == 0 {
                rstrip(&lead).to_owned()
            } else {
                lead
            };
            prefixed(lead, PLAIN, l.line)
        })
        .collect()
}

fn key(d: &Decision, field: &str) -> Key {
    Key::new(d.id.clone(), d.rev, field)
}

pub fn question_lines(d: &Decision, width: usize, p: Painter) -> Vec<L> {
    let first = format!("{}{}  ", d.id, tags(d));
    painted(p, key(d, "question"), &d.question, width, &first, "  ")
}

/// The ask's markdown body, indented under the question.
pub fn body_lines(d: &Decision, width: usize, p: Painter) -> Vec<L> {
    if blank(&d.body) {
        return Vec::new();
    }
    painted(p, key(d, "body"), &d.body, width, "  ", "  ")
}

/// A run ask's command as a code block, so it copies like one.
pub fn cmd_lines(d: &Decision, width: usize, p: Painter) -> Vec<L> {
    match &d.prod {
        Some(a) if !a.cmd.is_empty() => {
            painted(p, key(d, "cmd"), &fence(&a.cmd), width, "  ", "  ")
        }
        _ => Vec::new(),
    }
}

/// The question with a run's command and the body right under it.
pub fn ask_lines(d: &Decision, width: usize, p: Painter) -> Vec<L> {
    let mut out = question_lines(d, width, p);
    out.extend(cmd_lines(d, width, p));
    out.extend(body_lines(d, width, p));
    out
}

pub fn context_lines(d: &Decision, width: usize, p: Painter) -> Vec<L> {
    if blank(&d.context) {
        return Vec::new();
    }
    painted(p, key(d, "context"), &d.context, width, "│ ", "│ ")
}

/// The recommended option's mark ends its last line, or takes its own when
/// it does not fit there.
pub fn option_lines(d: &Decision, width: usize, p: Painter) -> Vec<L> {
    let mut out = Vec::new();
    for (letter, text) in &d.options {
        let first = format!("{letter}) ");
        let rest = " ".repeat(cells(&first));
        let k = key(d, &format!("option {letter}"));
        let mut ls = painted(p, k, text, width, &first, &rest);
        if *letter == d.rec
            && let Some(last) = ls.last_mut()
        {
            if last.width() + cells(REC_MARK) <= width.max(MIN_WIDTH) {
                last.spans.push(Span::raw(REC_MARK));
            } else {
                ls.push(raw(format!("{rest}{}", REC_MARK.trim_start())));
            }
        }
        out.extend(ls);
    }
    out
}

pub fn decision_lines(d: &Decision, width: usize, p: Painter) -> Vec<L> {
    let mut out = ask_lines(d, width, p);
    out.extend(context_lines(d, width, p));
    out.extend(option_lines(d, width, p));
    out
}

pub fn brief_text(task: &str, text: &str, width: usize, p: Painter) -> Vec<L> {
    if blank(text) {
        return Vec::new();
    }
    let k = Key::new(format!("#{task}"), 0, "brief");
    painted(p, k, text, width, "  ", "  ")
}

pub fn context_block(b: &Brief, width: usize, p: Painter) -> Vec<L> {
    let mut out = lines(wrap_rest(&b.head(), width, "", "  "), PLAIN);
    out.extend(brief_text(&b.task, &b.text, width, p));
    out.extend(lines(wrap(&b.asked_by, width, ""), PLAIN));
    out
}

/// A session's context blocks, then its questions in full.
pub fn session_lines(
    ds: &[Decision],
    ss: &Sessions,
    width: usize,
    at: Now,
    p: Painter,
    head: impl Fn(&Decision) -> Vec<L>,
) -> Vec<L> {
    let mut out: Vec<L> = briefs(ds, ss, at)
        .iter()
        .flat_map(|b| context_block(b, width, p))
        .collect();
    for d in by_id(ds) {
        out.push(L::default());
        out.extend(head(&d));
        out.extend(decision_lines(&d, width, p));
    }
    out
}

/// Keeps `rows` lines, ending the last kept one with "… (View full)".
pub fn clip_lines(mut ls: Vec<L>, rows: usize, width: usize) -> Vec<L> {
    if ls.len() <= rows {
        return ls;
    }
    ls.truncate(rows);
    if let Some(last) = ls.pop() {
        let room = width.max(MIN_WIDTH).saturating_sub(cells(MORE) + 1);
        let mut cut = cut_line(last, room, "");
        if let Some(s) = cut.spans.last_mut() {
            s.content = s.content.trim_end().to_owned().into();
        }
        cut.spans.push(Span::raw(format!(" {MORE}")));
        ls.push(cut);
    }
    ls
}

// ------------------------------------------------------------------- list --

/// One asking session in the list.
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub session_id: String,
    pub name: String,
    pub tasks: Vec<String>,
    pub title: String,
    pub count: usize,
    pub oldest: String,
    pub gate: bool,
    pub manual: bool,
    pub prod: bool,
    pub status: String,
    /// The task of the oldest open decision: the row's thread.
    pub first: String,
    pub newest: String,
    /// How many open decisions hold a current draft.
    pub drafted: usize,
}

/// One row per asking session: those with a prod ask, then the oldest open decision.
pub fn rows(open: &[Decision], sessions: &Sessions) -> Vec<Row> {
    let mut by_age = open.to_vec();
    by_age.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| compare_id(&a.id, &b.id))
    });
    let mut out: Vec<Row> = zen_inbox::pass::group_by_session(by_age)
        .into_iter()
        .filter_map(|(sid, ds)| {
            let (first, last) = (ds.first()?, ds.last()?);
            let mut tasks: Vec<String> = Vec::new();
            for d in by_id(&ds) {
                if !tasks.contains(&d.task) {
                    tasks.push(d.task);
                }
            }
            let title = if tasks.len() == 1 {
                ds.iter().map(|d| &d.title).find(|t| !t.is_empty())
            } else {
                None
            };
            Some(Row {
                name: first.session_name.clone(),
                title: title.cloned().unwrap_or_default(),
                count: ds.len(),
                oldest: first.created_at.clone(),
                gate: ds.iter().any(|d| d.gate),
                manual: ds.iter().any(|d| d.kind == KIND_MANUAL),
                prod: ds.iter().any(|d| d.prod.is_some()),
                status: am::status(am::find(sessions, &sid)),
                first: first.task.clone(),
                newest: last.created_at.clone(),
                drafted: 0,
                session_id: sid,
                tasks,
            })
        })
        .collect();
    out.sort_by_key(|r| !r.prod);
    out
}

/// A label at most `room` cells wide by cutting its title, so the age and
/// counts after it stay; one without a title is returned as it is.
fn fit(build: impl Fn(&str) -> String, title: &str, room: usize) -> String {
    let full = build(title);
    let over = cells(&full).saturating_sub(room);
    if over == 0 || title.is_empty() {
        return full;
    }
    build(&clip(title, cells(title).saturating_sub(over).max(1)))
}

pub fn row_label(r: &Row, at: Now, room: usize) -> String {
    let tasks: Vec<String> = r.tasks.iter().map(|t| format!("#{t}")).collect();
    let build = |title: &str| {
        let mut parts = vec![
            r.name.clone(),
            rstrip(&format!("{} {title}", tasks.join(", "))).to_owned(),
            format!("{} open", r.count),
        ];
        if r.drafted > 0 {
            parts.push(format!("{}/{} drafted", r.drafted, r.count));
        }
        parts.push(age(&r.oldest, at));
        parts.push(format!("[{}]", r.status));
        if r.gate {
            parts.push("gate".into());
        }
        parts.join(" · ")
    };
    fit(build, &plain(&r.title), room)
}

/// Title, sender, task and age; ↩ marks a sent reply.
pub fn note_label(n: &Note, at: Now, room: usize, with_task: bool) -> String {
    let build = |title: &str| {
        let mut parts = vec![title.to_owned(), n.session_name.clone()];
        if with_task && !n.task.is_empty() {
            parts.push(format!("#{}", n.task));
        }
        parts.push(age(&n.created_at, at));
        let mut label = parts.join(" · ");
        if !n.replies.is_empty() || !n.reply.is_empty() {
            label += " ↩";
        }
        label
    };
    fit(build, &plain(&n.title), room)
}

/// The note screen's first line: #707 · chief · 5m.
pub fn note_head(n: &Note, at: Now) -> String {
    let mut parts = Vec::new();
    if !n.task.is_empty() {
        parts.push(format!("#{}", n.task));
    }
    parts.push(n.session_name.clone());
    parts.push(age(&n.created_at, at));
    parts.join(" · ")
}

/// A note's title, body and replies in order; a latest reply kept for a
/// sender that is down says so.
/// `stopped`: chief has, with something waiting for it.
pub fn note_lines(n: &Note, width: usize, at: Now, p: Painter, stopped: bool) -> Vec<L> {
    let mut out = lines(wrap(&n.title, width, ""), PLAIN);
    if !blank(&n.body) {
        out.push(L::default());
        out.extend(painted(
            p,
            Key::new(n.label(), 0, "note"),
            &n.body,
            width,
            "",
            "",
        ));
    }
    for (i, (text, replied_at)) in n.replies.iter().enumerate() {
        let mut lead = String::from("↩ ");
        if n.replies.len() > 1 {
            lead += &format!("{} · ", i + 1);
        }
        if i + 1 == n.replies.len() && n.delivery == "waiting" {
            lead += &if stopped && n.session_name == am::CHIEF_NAME {
                format!("{STOPPED} · ")
            } else {
                format!("waiting for {} · ", n.session_name)
            };
        }
        lead += &format!("{}: ", age(replied_at, at));
        let k = Key::new(n.label(), 0, format!("reply{}", i + 1));
        out.push(L::default());
        out.extend(painted(p, k, &short_attached(text), width, &lead, "  "));
    }
    out
}

/// A thread's list header: what it holds and how fresh it is.
#[derive(Clone, Debug, Default)]
pub struct ThreadHead<'a> {
    pub task: &'a str,
    pub title: &'a str,
    pub expanded: bool,
    pub open: usize,
    pub unread: usize,
    pub items: usize,
    /// How many open asks hold this thread's answered ones back.
    pub held: usize,
    pub newest: &'a str,
}

/// ▸/▾ #task, the title, the counts and the age of the newest item; only
/// the title is cut to fit.
pub fn thread_label(h: &ThreadHead, at: Now, room: usize) -> String {
    let mut rest = Vec::new();
    if h.open > 0 {
        rest.push(format!("{} open", h.open));
    }
    if h.held > 0 {
        rest.push(format!("held: {} open", h.held));
    }
    if h.unread > 0 {
        rest.push(format!("{} unread", h.unread));
    }
    rest.push(format!("{} items", h.items));
    rest.push(age(h.newest, at));
    let mut head = format!("{} #{}", if h.expanded { "▾" } else { "▸" }, h.task);
    let tail = format!(" · {}", rest.join(" · "));
    let title = plain(&h.title.split_whitespace().collect::<Vec<_>>().join(" "));
    let left = room.saturating_sub(cells(&head) + cells(&tail) + 3);
    if !title.is_empty() && left > 1 {
        head += &format!(" · {}", clip(&title, left));
    }
    head + &tail
}

/// The open non-prod asks each (session, task) with held answers waits on.
pub fn held_waiting(
    held: &[Decision],
    open: &[Decision],
) -> HashMap<(String, String), Vec<String>> {
    let mut out = HashMap::new();
    for h in held {
        out.entry((h.session_id.clone(), h.task.clone()))
            .or_insert_with(|| {
                open.iter()
                    .filter(|d| {
                        d.session_id == h.session_id && d.task == h.task && d.prod.is_none()
                    })
                    .map(|d| d.id.clone())
                    .collect()
            });
    }
    out
}

/// One "name: ids held until ids" per session and task whose answers wait
/// for open asks of that task.
pub fn held_lines(held: &[Decision], open: &[Decision]) -> Vec<String> {
    let waiting = held_waiting(held, open);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for h in held {
        let k = (h.session_id.clone(), h.task.clone());
        let until = waiting.get(&k).filter(|w| !w.is_empty());
        let Some(until) = until.filter(|_| seen.insert(k)) else {
            continue;
        };
        let mine: Vec<&Decision> = held
            .iter()
            .filter(|d| d.session_id == h.session_id)
            .collect();
        let ids: Vec<&str> = mine
            .iter()
            .filter(|d| d.task == h.task)
            .map(|d| d.id.as_str())
            .collect();
        let name = mine.last().map_or("", |d| d.session_name.as_str());
        out.push(format!(
            "{name}: {} held until {}",
            ids.join(", "),
            until.join(", ")
        ));
    }
    out
}

/// Why a batch's delivery failed, else its delivery state.
pub fn fail_reason(b: &Batch) -> &str {
    b.decisions.first().map_or("", |d| {
        if d.delivery_error.is_empty() {
            &d.delivery
        } else {
            &d.delivery_error
        }
    })
}

/// One banner: a decision or note not seen before. `push` is its ntfy body:
/// counts only, never question or note text.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub push: String,
}

pub fn notices(open: &[Decision], notes: &[Note], seen: &HashSet<String>) -> Vec<Notice> {
    let title = |task: &str| {
        if task.is_empty() {
            return "zen-inbox".to_owned();
        }
        let title = open
            .iter()
            .rev()
            .filter(|d| d.task == task)
            .map(|d| d.title.as_str())
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        rstrip(&format!("zen-inbox · #{task} {title}")).to_owned()
    };
    let mut out = Vec::new();
    for d in open.iter().filter(|d| !seen.contains(&d.id)) {
        let n = open.iter().filter(|x| x.task == d.task).count();
        let mut push = format!("{n} open");
        if !d.task.is_empty() {
            push = format!("#{} · {push}", d.task);
        }
        if d.prod.is_some() {
            push += " · PROD";
        }
        let q = plain(&d.question);
        out.push(Notice {
            title: title(&d.task),
            body: q
                .trim()
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned(),
            push,
        });
    }
    let unread = notes.iter().filter(|n| n.unread()).count();
    for n in notes
        .iter()
        .filter(|n| n.unread() && !seen.contains(&n.label()))
    {
        out.push(Notice {
            title: title(&n.task),
            body: n.title.clone(),
            push: format!("✉ {unread} unread"),
        });
    }
    out
}

pub fn staged_text(d: &Decision, s: Option<&Draft>) -> String {
    match s {
        None => "skipped".into(),
        Some(s) if s.kind == "pick" => format!("{}: {}", s.option, d.option_text(&s.option)),
        Some(s) => format!("free text: {}", short_attached(&s.text)),
    }
}

/// The question then its staged answer, on one line when both fit.
pub fn review_lines(d: &Decision, s: Option<&Draft>, width: usize, p: Painter) -> Vec<L> {
    let mut out = question_lines(d, width, p);
    let text = staged_text(d, s);
    let mut a = painted(p, key(d, "staged"), &text, width, "", "");
    if out.len() == 1 && a.len() == 1 && out[0].width() + 3 + a[0].width() <= width.max(MIN_WIDTH) {
        out[0].spans.push(Span::raw(" → "));
        out[0].spans.append(&mut a[0].spans);
        return out;
    }
    out.extend(painted(p, key(d, "staged"), &text, width, "  → ", "    "));
    out
}

/// A decision's outcome on one line, with held when it waits to be sent.
fn decision_state(d: &Decision) -> String {
    let state = match (d.status.as_str(), d.answer_kind.as_str()) {
        ("open" | "withdrawn", _) => return d.state(),
        (_, "talk") => "talk".into(),
        (_, ANSWER_NOTE) => "note".into(),
        (_, "pick") => format!(
            "→ {}: {}{}",
            d.answer_option,
            d.option_text(&d.answer_option),
            confirm_note(d)
        ),
        _ => format!(
            "free text: {}{}",
            short_attached(&d.answer_text),
            confirm_note(d)
        ),
    };
    if d.delivery == "held" {
        format!("held · {state}")
    } else {
        state
    }
}

/// A chat's stored status as shown; a loss says how to resend.
pub fn chat_status(status: &str) -> &str {
    if status == LOST {
        "lost · r in Delivery to resend"
    } else {
        status
    }
}

/// One timeline entry: a head line naming the item, then its text.
fn thread_entry(
    it: &ThreadItem,
    width: usize,
    at: Now,
    p: Painter,
    lead: Lead,
    stopped: bool,
) -> Vec<L> {
    let head = |s: String| lines(wrap_rest(&s, width, "", "  "), FAINT);
    match it {
        ThreadItem::Note(n) => {
            let ago = age(&n.created_at, at);
            let mut out = head(format!("note · {} · {ago}", n.session_name));
            let from = out.len();
            out.extend(note_lines(n, width, at, p, stopped));
            if n.unread() {
                let title = wrap(&n.title, width, "").len();
                for l in &mut out[from..from + title] {
                    *l = std::mem::take(l).patch_style(BOLD);
                }
            }
            out
        }
        ThreadItem::Decision(d) => {
            let ago = age(&d.created_at, at);
            let h = format!("{}{} · {} · {ago}", d.id, tags(d), d.session_name);
            let mut out = led_head(lead(d), &h, width);
            out.extend(painted(p, key(d, "question"), &d.question, width, "", ""));
            out.extend(cmd_lines(d, width, p));
            out.extend(body_lines(d, width, p));
            let st = if d.status == "withdrawn" {
                FAINT
            } else {
                PLAIN
            };
            let mut state = decision_state(d);
            if stopped && d.delivery == "waiting" && d.session_name == am::CHIEF_NAME {
                state = format!("{STOPPED} · {state}");
            }
            out.extend(lines(wrap_rest(&state, width, "", "  "), st));
            if !blank(&d.note) {
                let note = format!("Note: {}", short_attached(&d.note));
                out.extend(lines(wrap_rest(&note, width, "", "  "), PLAIN));
            }
            out
        }
        ThreadItem::Chat(c) => {
            let waits = c.status == "waiting";
            let mut h = format!(
                "✉ you → chief · {} · {}",
                age(&c.sent_at, at),
                if waits && stopped {
                    STOPPED
                } else {
                    chat_status(&c.status)
                }
            );
            if waits && !stopped {
                h += " for chief";
            } else if !waits && !c.error.is_empty() {
                h += &format!(" · {}", c.error);
            }
            let mut out = head(h);
            let k = Key::new(c.label(), 0, "chat");
            out.extend(painted(p, k, &short_attached(&c.text), width, "", ""));
            out
        }
    }
}

/// The coloured spans that start a decision's head in a thread.
pub type Lead<'a> = &'a dyn Fn(&Decision) -> Vec<Span<'static>>;

/// `lead` then `text`, faint, wrapped; `text` starts a row of its own when
/// the lead leaves it too little room.
fn led_head(lead: Vec<Span<'static>>, text: &str, width: usize) -> Vec<L> {
    let mut first = L::from(lead);
    let pad = first.width() + 1;
    if pad + MIN_WIDTH > width {
        let mut out = vec![first];
        out.extend(lines(wrap_rest(text, width, "  ", "  "), FAINT));
        return out;
    }
    let mut rows = wrap_rest(text, width, &" ".repeat(pad), "  ").into_iter();
    if let Some(row) = rows.next() {
        let after = row.trim_start().to_owned();
        first.spans.push(Span::raw(" "));
        first.spans.push(Span::styled(after, FAINT));
    }
    let mut out = vec![first];
    out.extend(rows.map(|r| line(r, FAINT)));
    out
}

/// Every entry of a thread, oldest first.
pub fn thread_lines(
    th: &Thread,
    width: usize,
    at: Now,
    p: Painter,
    lead: Lead,
    stopped: bool,
) -> Vec<Vec<L>> {
    th.items
        .iter()
        .map(|it| thread_entry(it, width, at, p, lead, stopped))
        .collect()
}

/// "1 note" or "2 notes".
pub fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

pub fn heading(s: impl Into<String>) -> L {
    line(s, BOLD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::text_of;

    fn at() -> Now {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap_or_default()
    }

    fn ask(id: &str, task: &str, q: &str) -> Decision {
        Decision {
            id: id.into(),
            task: task.into(),
            question: q.into(),
            status: "open".into(),
            ..Decision::default()
        }
    }

    #[test]
    fn a_push_carries_counts_and_never_text() {
        let mut prod = ask("7.1", "7", "**Secret** thing?\nmore");
        prod.title = "Private title".into();
        prod.prod = Some(Default::default());
        let note = Note {
            id: 4,
            title: "Private note".into(),
            ..Note::default()
        };
        let got = notices(
            &[prod, ask("7.2", "7", "Other?")],
            &[note],
            &HashSet::from(["7.2".to_owned()]),
        );
        assert_eq!(
            got,
            [
                Notice {
                    title: "zen-inbox · #7 Private title".into(),
                    body: "Secret thing?".into(),
                    push: "#7 · 2 open · PROD".into(),
                },
                Notice {
                    title: "zen-inbox".into(),
                    body: "Private note".into(),
                    push: "✉ 1 unread".into(),
                },
            ]
        );
    }

    #[test]
    fn labels_cut_the_title_and_keep_the_counts() {
        let r = Row {
            name: "spec-s1".into(),
            tasks: vec!["7".into()],
            title: "a long board title that has to go".into(),
            count: 3,
            drafted: 1,
            status: "idle".into(),
            ..Row::default()
        };
        let l = row_label(&r, at(), 60);
        assert!(cells(&l) <= 60, "{l}");
        assert!(l.contains("… · 3 open · 1/3 drafted · ? · [idle]"), "{l}");
        let h = ThreadHead {
            task: "7",
            title: "a long board title that has to go",
            open: 1,
            held: 2,
            items: 4,
            ..ThreadHead::default()
        };
        let l = thread_label(&h, at(), 50);
        assert_eq!(cells(&l), 50);
        assert!(
            l.ends_with("… · 1 open · held: 2 open · 4 items · ?"),
            "{l}"
        );
    }

    #[test]
    fn clipped_context_points_at_the_full_view() {
        let ls = vec![raw("one"), raw("two and a half words"), raw("three")];
        let got: Vec<String> = clip_lines(ls.clone(), 2, 30).iter().map(text_of).collect();
        assert_eq!(got, ["one", "two and a half w … (View full)"]);
        assert_eq!(clip_lines(ls.clone(), 3, 30), ls);
        assert!(clip_lines(ls, 0, 30).is_empty());
    }
}
