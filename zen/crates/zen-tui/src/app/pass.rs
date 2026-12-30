//! One session's questions: the session screen, the walk, the review and Send.
//! Staged answers are kept as drafts and recorded only at Send.

use std::collections::{HashMap, HashSet};

use zen_inbox::am;
use zen_inbox::panel::Draft;
use zen_inbox::send::build_message;
use zen_inbox::send::{Delivery, followup_text};
use zen_inbox::store::{ANSWER_NOTE, Decision, Inbox, KIND_MANUAL, Result, compare_id};
use zen_inbox::text::plain;

use super::layout::{Item, item, question_menu};
use super::notes::screen_line;
use super::{App, Msg, ROUND_CHANGED, Screen, Snap, Then, Unmarked, since};
use crate::line::clip;
use crate::textbox::TextBox;
use crate::view::{self, Now, plural};

pub(super) const FREE_HINT: &str = "answer (empty cancels)";
pub(super) const NOTE_HINT: &str = "note (optional)";

pub(super) const SESSION_MENU: &[(&str, &str)] = &[
    ("Answer", "answer"),
    ("Review all", "all"),
    ("Talk", "talk"),
    ("Back", "back"),
];
pub(super) const REVIEW_MENU: &[(&str, &str)] = &[
    ("Send", "send"),
    ("Send with note", "note"),
    ("Change one", "change"),
    ("Cancel", "cancel"),
];

pub(super) fn items(menu: &[(&str, &str)]) -> Vec<Item> {
    menu.iter().map(|(l, v)| item(*l, *v)).collect()
}

/// One round through a session's questions, in ID order.
#[derive(Debug, Default)]
pub(super) struct Pass {
    /// Tells this walk from a later one when a command answers late.
    pub n: u64,
    /// The thread the round was opened from; None holds all of the session's.
    pub task: Option<String>,
    pub order: Vec<String>,
    pub cur: String,
    pub staged: HashMap<String, Draft>,
    /// The rev of each question as last put on screen.
    seen: HashMap<String, i64>,
    /// Whether the question on screen was there before in this walk.
    back: bool,
    pub notes: Vec<String>,
    recorded: Vec<String>,
    /// Closed while the walk ran, or since an earlier one.
    pub gone: HashSet<String>,
    result: Option<Delivery>,
    /// The last typed review note, refilled when the send is amended.
    pub note: String,
}

impl Pass {
    pub(super) fn answers(&self) -> usize {
        self.staged.values().filter(|s| s.kind != "skip").count()
    }

    /// Takes out the note that holds `was`, with `now` in its place.
    fn retell(&mut self, was: &str, now: String) -> String {
        let at = self
            .notes
            .iter()
            .position(|n| !was.is_empty() && n.contains(was));
        at.map_or(now.clone(), |i| self.notes.remove(i).replace(was, &now))
    }

    /// The flash for leaving the walk unsent.
    fn stopped(&self, how: &str, drafts: &HashMap<String, Draft>, lost: &[String]) -> String {
        let mut kept = if self.recorded.is_empty() {
            "nothing recorded".to_owned()
        } else {
            format!("{} recorded earlier", self.recorded.join(", "))
        };
        if self.staged.keys().any(|id| drafts.contains_key(id)) {
            kept += ", drafts kept";
        }
        let mut parts = vec![format!("{how}: {kept}")];
        parts.extend(
            lost.iter()
                .map(|l| format!("{l} is picked, not sent: kept only while this panel runs")),
        );
        parts.extend(self.notes.iter().cloned());
        parts.join("; ")
    }
}

/// One queued draft write.
#[derive(Debug)]
pub(super) enum DraftOp {
    Save(String, Draft),
    Delete(String),
    /// Every draft of a session.
    Clear(String),
}

/// What a send did.
#[derive(Debug)]
pub(crate) struct Sent {
    recorded: Vec<String>,
    closed: Vec<String>,
    amended: Vec<String>,
    /// (old, new) of the answered asks a newer one replaced.
    swaps: Vec<(String, String)>,
    notes: Vec<String>,
    res: Option<Delivery>,
    flash: String,
    snap: Snap,
}

/// Names every question a newer one replaced, as (old, new).
pub(super) fn replaced_line(swaps: &[(String, String)]) -> String {
    let mut said = String::new();
    for (i, (old, new)) in swaps.iter().enumerate() {
        said += &match i {
            0 => format!("{old} was replaced by {new}"),
            _ if i + 1 == swaps.len() => format!(" and {old} by {new}"),
            _ => format!(", {old} by {new}"),
        };
    }
    let whom = match swaps {
        [(old, _)] => old.as_str(),
        [_, _] => "either",
        _ => "any of them",
    };
    format!("{said}; nothing was sent for {whom}")
}

/// How a decision left the walk while it was on screen.
fn closed_marker(d: &Decision) -> String {
    format!("{} {}", d.id, closed_how(d))
}

/// Says that the answers picked for these closed questions went nowhere.
fn lost_picks(lost: &[(Decision, Draft)]) -> String {
    if let [(d, s)] = lost {
        let what = if s.kind == "pick" {
            format!("your picked {}", clip(&plain(d.option_text(&s.option)), 28))
        } else {
            "your typed answer".into()
        };
        return format!("{} closed: {what} was not sent; {}", d.id, closed_how(d));
    }
    let ids: Vec<&str> = lost.iter().map(|(d, _)| &*d.id).collect();
    let (last, first) = ids.split_last().unwrap_or((&"", &[]));
    format!(
        "{} and {last} closed: your picks were not sent",
        first.join(", ")
    )
}

fn closed_how(d: &Decision) -> String {
    match (d.status.as_str(), d.answer_kind.as_str()) {
        ("withdrawn", _) => format!("withdrawn by {}", d.session_name),
        (_, "talk") => "resolved in talk elsewhere".into(),
        (_, ANSWER_NOTE) => "closed by a note elsewhere".into(),
        (_, "pick") => format!(
            "answered elsewhere: {}: {}",
            d.answer_option,
            d.option_text(&d.answer_option)
        ),
        _ => format!("answered elsewhere: free text: {}", d.answer_text),
    }
}

/// A replaced decision and the last of those that replaced it in turn.
pub(super) fn swap(d: &Decision, get: impl Fn(&str) -> Option<Decision>) -> (String, String) {
    let mut new = d.replaced_by.clone();
    // Bounded: a damaged db could hold a loop.
    for _ in 0..1000 {
        match get(&new) {
            Some(next) if !next.replaced_by.is_empty() => new = next.replaced_by,
            _ => break,
        }
    }
    (d.id.clone(), new)
}

/// The replacements shown since the last key, told as one step from the
/// question the user was looking at.
#[derive(Debug, Default)]
pub(super) struct Glance {
    swaps: Vec<(String, String)>,
    /// Every question it told of, those in the middle of a chain too.
    olds: HashSet<String>,
    pub line: String,
    at: Option<Now>,
}

impl Glance {
    /// Seconds; longer without a key, the newer question was read as its own.
    const LASTS: i64 = 5;

    pub(super) fn holds(&self, now: Now) -> bool {
        since(self.at, now) < Self::LASTS
    }

    pub(super) fn told(&self, old: &str) -> bool {
        self.olds.contains(old)
    }

    /// The questions that took a replaced one's place.
    pub(super) fn news(&self) -> impl Iterator<Item = &String> {
        self.swaps.iter().map(|(_, new)| new)
    }
}

fn closed_state(d: &Decision) -> String {
    match (d.status.as_str(), d.answer_kind.as_str()) {
        ("withdrawn", _) => d.state(),
        (_, "talk") => "resolved in talk".into(),
        (_, ANSWER_NOTE) => "closed by note".into(),
        (_, "pick") => format!("answered: {}", d.answer_option),
        _ => "answered: text".into(),
    }
}

impl App {
    pub(super) fn swap(&self, d: &Decision) -> (String, String) {
        swap(d, |id| self.decision(id).cloned())
    }

    /// Adds replacements to those of the same glance; the line to show, and
    /// the one it takes the place of.
    pub(super) fn tell_swaps(&mut self, new: Vec<(String, String)>) -> (String, String) {
        let now = self.now();
        if !self.glance.holds(now) {
            self.glance = Glance::default();
        }
        let g = &mut self.glance;
        for (old, end) in new {
            g.swaps.retain(|(o, _)| *o != old);
            g.olds.insert(old.clone());
            let mut chained = false;
            for s in g.swaps.iter_mut().filter(|s| s.1 == old) {
                s.1.clone_from(&end);
                chained = true;
            }
            if !chained {
                g.swaps.push((old, end));
            }
        }
        g.at = Some(now);
        let was = std::mem::replace(&mut g.line, replaced_line(&g.swaps));
        (g.line.clone(), was)
    }

    /// Back to the list, forgetting the session and thread on screen.
    pub(super) fn show_list(&mut self, flash: impl Into<String>) {
        self.scr = Screen::List;
        self.p = None;
        self.cursor = 0;
        self.scroll = 0;
        self.known.clear();
        self.markers.clear();
        self.talk_open.clear();
        self.thread = super::ThreadView::default();
        self.pass_from = Screen::List;
        self.note_from = Screen::List;
        self.chief_from = Screen::List;
        self.say(flash, false);
    }

    pub(super) fn enter_session(&mut self, sid: &str) {
        self.sid = sid.to_owned();
        self.known.clear();
        self.markers.clear();
        let open = self.session_open();
        let Some(first) = open.first() else {
            self.show_list("nothing open for that session");
            return;
        };
        self.sname.clone_from(&first.session_name);
        self.known = open.iter().map(|d| (d.id.clone(), true)).collect();
        self.scr = Screen::Session;
        self.cursor = 0;
        self.scroll = 0;
        self.hush();
    }

    /// Follows the session on screen while it is read, not walked.
    pub(super) fn live_session(&mut self) {
        let open: HashSet<String> = self.session_open().into_iter().map(|d| d.id).collect();
        let mut closed: Vec<String> = self
            .known
            .iter()
            .filter(|(id, live)| **live && !open.contains(*id))
            .map(|(id, _)| id.clone())
            .collect();
        closed.sort_by(|a, b| compare_id(a, b));
        let mut swaps = Vec::new();
        for id in closed {
            match self.snap.by_id.get(&id) {
                Some(d) if !d.replaced_by.is_empty() => swaps.push(self.swap(d)),
                Some(d) => self.markers.push(closed_marker(d)),
                None => {}
            }
            self.known.insert(id, false);
        }
        if !swaps.is_empty() {
            let (line, was) = self.tell_swaps(swaps);
            if !was.is_empty() && self.copied.contains(&was) {
                self.copied = self.copied.replace(&was, &line);
            } else {
                self.markers.retain(|m| *m != was);
                self.markers.push(line);
            }
        }
        // The talk's pick keeps what it was opened with, and any typed note.
        let picking = matches!(self.scr, Screen::TalkPick | Screen::TalkNote);
        if open.is_empty() && !picking {
            let flash = if self.markers.is_empty() {
                "nothing open for that session".into()
            } else {
                self.markers.join("; ")
            };
            self.show_list(flash);
            return;
        }
        for id in open {
            self.known.entry(id).or_insert(true);
        }
    }

    /// Follows the walk: a question closed elsewhere leaves it, an amended
    /// one loses its staged answer, a new one joins its end. Screens show only
    /// the last note, so what this refresh took from the user is one last note.
    pub(super) fn live_pass(&mut self) {
        let open = self.round_open();
        let before = self.on_screen();
        let Some(mut p) = self.p.take() else {
            return;
        };
        let was = (p.staged.len(), p.order.len(), p.gone.len());
        let mut cur_gone = false;
        let mut swaps = Vec::new();
        let (mut notes, mut changes, mut lost) = (Vec::new(), Vec::new(), Vec::new());
        for id in &p.order {
            let Some(d) = self.decision(id) else {
                continue;
            };
            if d.status != "open" {
                if p.gone.insert(id.clone()) {
                    let picked = p.staged.remove(id).filter(|s| s.kind != "skip");
                    match picked {
                        _ if !d.replaced_by.is_empty() => swaps.push(self.swap(d)),
                        Some(s) => lost.push((d.clone(), s)),
                        None => notes.push(closed_marker(d)),
                    }
                    self.drafts.remove(id);
                }
                cur_gone |= *id == p.cur;
            } else if p.staged.get(id).is_some_and(|s| s.rev != d.rev) {
                p.staged.remove(id);
                // A dropped Approve or Done has its own line.
                if !self.lost.iter().any(|(of, _)| of == id) {
                    changes.push(format!("{id} changed: review your draft"));
                }
            }
        }
        for d in open {
            if !p.order.contains(&d.id) {
                if !swaps.iter().any(|(_, new)| *new == d.id) {
                    p.notes
                        .push(format!("{} asked; added to your questions", d.id));
                }
                p.order.push(d.id);
            }
        }
        let changed = was != (p.staged.len(), p.order.len(), p.gone.len());
        let cur = p.cur.clone();
        let mut last = Vec::new();
        let mut said = Vec::new();
        if !swaps.is_empty() {
            let (note, was) = self.tell_swaps(swaps);
            if !was.is_empty() && self.copied.contains(&was) {
                self.copied = self.copied.replace(&was, &note);
            } else {
                said.push(note.clone());
            }
            last.push(p.retell(&was, note));
        }
        if !lost.is_empty() {
            self.lost
                .retain(|(id, _)| !lost.iter().any(|(d, _)| d.id == *id));
            changes.insert(0, lost_picks(&lost));
        }
        if last.is_empty() && changes.is_empty() {
            p.notes.append(&mut notes);
        }
        changes.append(&mut notes);
        last.extend_from_slice(&changes);
        said.extend(changes);
        if !self.copied.is_empty() && !said.is_empty() {
            self.copied += &format!("; {}", said.join("; "));
        }
        if !last.is_empty() {
            p.notes.push(last.join("; "));
        }
        self.p = Some(p);
        self.remember();
        // Seen only where the question is drawn: elsewhere show() finds the amend.
        let drawn = matches!(
            self.scr,
            Screen::Walk | Screen::Free | Screen::Full | Screen::Confirm
        );
        if drawn && self.amended_since_shown(&cur) {
            self.unmarked = Some(Unmarked::Amended);
            self.cursor = 0;
        }
        match self.scr {
            // Typed text stays on screen: the box says it cannot be saved.
            Screen::Free if cur_gone && self.ta.value() != self.free_was && !self.ta.is_blank() => {
            }
            Screen::Walk | Screen::Free | Screen::Full | Screen::Confirm if cur_gone => {
                self.advance();
            }
            // The box keeps the keys: a letter must not land on a question.
            Screen::ReviewNote if changed => {
                self.changed_under_note = true;
                self.say(ROUND_CHANGED, false);
            }
            Screen::Review | Screen::Jump => {
                let from_walk = self.scr == Screen::Jump && self.jump_from == Screen::Walk;
                if self.entries().is_empty() || (!from_walk && self.next().is_some()) {
                    self.advance();
                }
            }
            _ => {}
        }
        self.unasked(before);
    }

    /// The open asks of the round on screen: the session's, or its thread's.
    pub(super) fn round_open(&self) -> Vec<Decision> {
        let mut open = self.session_open();
        if let Some(task) = self.p.as_ref().and_then(|p| p.task.as_ref()) {
            open.retain(|d| d.task == *task);
        }
        open
    }

    /// Resumes from the session's drafts at the first question without one.
    /// Decisions an earlier pass showed that closed since stay in the order,
    /// gone, so the list shows them dimmed.
    pub(super) fn start_pass(&mut self, task: Option<String>) {
        self.passes += 1;
        let mut p = Pass {
            n: self.passes,
            task,
            ..Pass::default()
        };
        for d in self.session_open() {
            if p.task.as_ref().is_some_and(|t| d.task != *t) {
                continue;
            }
            let kept = self.picks.get(&d.id).or_else(|| self.drafts.get(&d.id));
            if let Some(s) = kept.filter(|s| s.rev == d.rev) {
                p.staged.insert(d.id.clone(), s.clone());
            }
            p.order.push(d.id);
        }
        for id in self.visited.get(&self.sid).into_iter().flatten() {
            if p.task.as_ref().is_none_or(|t| of_task(id, t)) && !p.order.contains(id) {
                p.order.push(id.clone());
                p.gone.insert(id.clone());
            }
        }
        p.order.sort_by(|a, b| compare_id(a, b));
        self.p = Some(p);
        self.remember();
        self.advance();
    }

    /// Keeps the walk's decisions for the session's next list, less those
    /// this panel recorded itself.
    fn remember(&mut self) {
        if let Some(p) = &self.p {
            let seen = self.visited.entry(self.sid.clone()).or_default();
            match &p.task {
                Some(task) => seen.retain(|id| !of_task(id, task)),
                None => seen.clear(),
            }
            let ids = p.order.iter().filter(|id| !p.recorded.contains(id));
            seen.extend(ids.cloned());
        }
    }

    /// A decision's draft, the walk's before the stored one, and whether it
    /// was amended after it was staged.
    fn draft(&self, d: &Decision) -> Option<(&Draft, bool)> {
        if let Some(s) = self.p.as_ref().and_then(|p| p.staged.get(&d.id)) {
            return Some((s, false));
        }
        let kept = self.picks.get(&d.id).or_else(|| self.drafts.get(&d.id));
        kept.map(|s| (s, s.rev != d.rev))
    }

    /// The marker and text of a draft for the lists.
    pub(super) fn draft_text(&self, d: &Decision) -> (&'static str, String) {
        let Some((s, stale)) = self.draft(d) else {
            return ("○", String::new());
        };
        let (mark, mut text) = if s.kind == "skip" {
            ("–", "skipped".into())
        } else if stale && s.kind == "pick" && d.option_text(&s.option).is_empty() {
            ("●", format!("{}: (option removed)", s.option))
        } else {
            ("●", view::staged_text(d, Some(s)))
        };
        if stale {
            text += " · changed: review";
        }
        (mark, text)
    }

    /// How many of a session's open decisions have a current drafted answer.
    pub(super) fn progress(&self, sid: &str) -> (usize, usize) {
        self.drafted(self.snap.open.iter().filter(|d| d.session_id == sid))
    }

    /// [`Self::progress`] of the round on screen.
    pub(super) fn round_progress(&self) -> (usize, usize) {
        self.drafted(self.round_open().iter())
    }

    fn drafted<'a>(&self, open: impl Iterator<Item = &'a Decision>) -> (usize, usize) {
        open.fold((0, 0), |(k, n), d| {
            let current = self
                .draft(d)
                .is_some_and(|(s, stale)| !stale && s.kind != "skip");
            (k + usize::from(current), n + 1)
        })
    }

    fn walkable(&self, id: &str) -> bool {
        self.p.as_ref().is_some_and(|p| !p.gone.contains(id))
            && self.decision(id).is_some_and(|d| d.status == "open")
    }

    /// The first open question with nothing staged.
    fn next(&self) -> Option<String> {
        let p = self.p.as_ref()?;
        let mut left = p.order.iter().filter(|id| !p.staged.contains_key(*id));
        left.find(|id| self.walkable(id)).cloned()
    }

    /// Shows the first question without a draft, else the review.
    pub(super) fn advance(&mut self) {
        let Some(mut p) = self.p.take() else {
            return;
        };
        let mut swaps = Vec::new();
        for id in &p.order {
            let Some(d) = self.decision(id).filter(|d| d.status != "open") else {
                continue;
            };
            if p.gone.insert(id.clone()) {
                if d.replaced_by.is_empty() {
                    p.notes.push(format!("{id} already {}", d.state()));
                } else {
                    swaps.push(self.swap(d));
                }
                p.staged.remove(id);
                self.drafts.remove(id);
            }
        }
        if !swaps.is_empty() {
            let (note, was) = self.tell_swaps(swaps);
            let note = p.retell(&was, note);
            p.notes.push(note);
        }
        self.p = Some(p);
        if let Some(id) = self.next() {
            self.show(&id);
            return;
        }
        let empty = self.entries().is_empty();
        let Some(p) = &mut self.p else {
            return;
        };
        p.cur.clear();
        if empty {
            let flash = match p.notes.join("; ") {
                f if f.is_empty() => "nothing open".into(),
                f => f,
            };
            self.leave_pass(flash);
            return;
        }
        self.scr = Screen::Review;
        self.cursor = 0;
        self.scroll = 0;
        self.unmarked = None;
    }

    /// Selects nothing when a question or the review came on screen with no
    /// key asking for it: a press meant for the last screen must not land.
    pub(super) fn unasked(&mut self, (scr, cur): (Screen, String)) {
        let now = self.on_screen();
        if (now.0, &now.1) == (scr, &cur) || !matches!(now.0, Screen::Walk | Screen::Review) {
            return;
        }
        let back = now.0 == Screen::Walk && self.p.as_ref().is_some_and(|p| p.back);
        self.unmarked.get_or_insert(if back {
            Unmarked::Back
        } else {
            Unmarked::Arrived
        });
        self.cursor = 0;
    }

    pub(super) fn on_screen(&self) -> (Screen, String) {
        let cur = self.p.as_ref().map(|p| p.cur.clone());
        (self.scr, cur.unwrap_or_default())
    }

    /// Puts a question on screen with the cursor on its staged answer, else on
    /// the recommended option.
    pub(super) fn show(&mut self, id: &str) {
        if let Some(p) = &mut self.p {
            p.cur = id.to_owned();
        }
        self.scr = Screen::Walk;
        self.cursor = 0;
        self.scroll = 0;
        self.walk_scroll = 0;
        if let Some(p) = &mut self.p {
            p.back = p.seen.contains_key(id);
        }
        self.unmarked = self.amended_since_shown(id).then_some(Unmarked::Amended);
        let Some(d) = self.decision(id) else {
            return;
        };
        let want = match self.draft(d) {
            None => &d.rec,
            Some((s, _)) if s.kind == "text" => "free",
            Some((s, _)) if s.kind == "skip" => "skip",
            // A pick made before an amend may now name another option.
            Some((_, true)) => &d.rec,
            Some((s, _)) => &s.option,
        };
        let menu = question_menu(d, self.locked(d));
        let at = menu.iter().position(|it| it.value == want);
        self.cursor = if self.unmarked.is_some() {
            0
        } else {
            at.unwrap_or(0)
        };
    }

    /// Whether `id` was amended since this walk last put it on screen.
    fn amended_since_shown(&mut self, id: &str) -> bool {
        let rev = self.decision(id).map(|d| d.rev);
        let (Some(p), Some(rev)) = (&mut self.p, rev) else {
            return false;
        };
        p.seen
            .insert(id.to_owned(), rev)
            .is_some_and(|was| was != rev)
    }

    /// Shows the next or previous open question; the review counts as past
    /// the last. False when there is none.
    fn step(&mut self, forward: bool) -> bool {
        let Some(p) = &self.p else {
            return false;
        };
        let at = p.order.iter().position(|id| *id == p.cur);
        let at = at.unwrap_or(p.order.len());
        let found = if forward {
            let after = p.order.iter().skip(at + 1);
            after.clone().find(|id| self.walkable(id))
        } else {
            p.order[..at].iter().rfind(|id| self.walkable(id))
        };
        let Some(id) = found.cloned() else {
            return false;
        };
        self.show(&id);
        true
    }

    /// The walk's open questions, each with its staged answer; a skip is none.
    pub(super) fn entries(&self) -> Vec<(Decision, Option<Draft>)> {
        let Some(p) = &self.p else {
            return Vec::new();
        };
        p.order
            .iter()
            .filter(|id| self.walkable(id))
            .filter_map(|id| {
                let staged = p.staged.get(id).filter(|s| s.kind != "skip");
                Some((self.decision(id)?.clone(), staged.cloned()))
            })
            .collect()
    }

    /// One line per task whose answers Send would hold: a skipped ask that is
    /// not a prod one stays open, and its task's answers wait for it.
    pub(super) fn hold_warnings(&self) -> Vec<String> {
        let entries = self.entries();
        let mut done: Vec<&str> = Vec::new();
        let mut out = Vec::new();
        for (d, _) in &entries {
            if done.contains(&d.task.as_str()) {
                continue;
            }
            done.push(&d.task);
            let mine = |answered: bool| {
                entries.iter().filter(move |(x, s)| {
                    x.task == d.task && s.is_some() == answered && (answered || x.prod.is_none())
                })
            };
            let ids = |of: Vec<&Decision>| {
                let ids: Vec<&str> = of.iter().map(|x| x.id.as_str()).collect();
                ids.join(", ")
            };
            let held: Vec<&Decision> = mine(true).map(|(x, _)| x).collect();
            let open: Vec<&Decision> = mine(false).map(|(x, _)| x).collect();
            if held.is_empty() || open.is_empty() {
                continue;
            }
            let are = if open.len() == 1 { "is" } else { "are" };
            let mut line = format!(
                "Send holds {} until {} {are} answered; with a typed note it sends now",
                ids(held),
                ids(open.clone())
            );
            let closes: Vec<&Decision> = open.into_iter().filter(|x| x.note_closes()).collect();
            if !closes.is_empty() {
                line += &format!(" and closes {}", ids(closes));
            }
            out.push(line + ".");
        }
        out
    }

    // -------------------------------------------------------------- drafts --

    fn stage(&mut self, s: Draft) {
        let Some(p) = &mut self.p else {
            return;
        };
        let id = p.cur.clone();
        p.staged.insert(id.clone(), s.clone());
        self.advance();
        self.save_draft(id, s);
    }

    /// Mirrors a staged answer as a draft and queues its write. A confirmed
    /// pick is never written, only held in memory, so a restart asks it again.
    fn save_draft(&mut self, id: String, s: Draft) {
        let confirmed = s.kind == "pick"
            && self
                .decision(&id)
                .is_some_and(|d| d.needs_confirm(&s.option));
        if confirmed {
            self.drafts.remove(&id);
            self.picks.insert(id.clone(), s);
            self.queue_draft(DraftOp::Delete(id));
        } else {
            if let Some(old) = self.picks.remove(&id) {
                let said = self
                    .decision(&id)
                    .map_or("", |d| d.option_text(&old.option));
                self.copied = format!("{id} {said} dropped: your new answer replaces it");
            }
            self.drafts.insert(id.clone(), s.clone());
            self.queue_draft(DraftOp::Save(id, s));
        }
    }

    fn queue_draft(&mut self, op: DraftOp) {
        self.draft_gen += 1;
        self.draft_ops.push(op);
        self.write_drafts();
    }

    /// Runs the queued writes, one batch at a time so they land in order.
    pub(super) fn write_drafts(&mut self) {
        if self.saving || self.draft_ops.is_empty() {
            return;
        }
        self.saving = true;
        let ops = std::mem::take(&mut self.draft_ops);
        self.cmd(move |c| {
            let write = |ib: Inbox| -> Result<()> {
                for op in &ops {
                    match op {
                        DraftOp::Save(id, d) => ib.save_draft(id, d)?,
                        DraftOp::Delete(id) => ib.delete_draft(id)?,
                        DraftOp::Clear(sid) => ib.clear_drafts(sid)?,
                    }
                }
                Ok(())
            };
            let done = c.inbox().and_then(write).map_err(|e| e.msg);
            Some(Msg::DraftsSaved(done))
        });
    }

    pub(super) fn on_drafts_saved(&mut self, r: std::result::Result<(), String>) {
        // A read started while the write ran may have seen the db before it.
        self.saving = false;
        self.draft_gen += 1;
        if let Err(e) = r {
            self.quitting = false;
            let note = format!("draft not saved: {e}");
            match &mut self.p {
                Some(p) => p.notes.push(note),
                None => self.say(note, false),
            }
        }
        self.write_drafts();
    }

    /// Forgets the confirmed picks whose ask was amended or closed, and keeps
    /// a line on each to say.
    pub(super) fn drop_stale_picks(&mut self, before: &super::Snapshot) {
        let open = &self.snap.open;
        let mut stale: Vec<(String, Draft)> = self
            .picks
            .iter()
            .filter(|(id, s)| !open.iter().any(|d| d.id == **id && d.rev == s.rev))
            .map(|(id, s)| (id.clone(), s.clone()))
            .collect();
        stale.sort_by(|a, b| compare_id(&a.0, &b.0));
        for (id, s) in stale {
            self.picks.remove(&id);
            if self.flying.contains(&id) {
                continue;
            }
            if let Some(d) = self.decision(&id).filter(|d| !d.replaced_by.is_empty()) {
                let swap = self.swap(d);
                self.lost_swaps.push(swap);
                continue;
            }
            // A closed ask is gone from the new snapshot.
            let label = self
                .decision(&id)
                .or_else(|| before.open.iter().find(|d| d.id == id))
                .map_or("answer", |d| d.option_text(&s.option));
            let line = if self.snap.open.iter().any(|d| d.id == id) {
                format!("{id} changed: your picked {label} was dropped, confirm it again")
            } else {
                format!("{id} closed: your picked {label} was not sent")
            };
            self.lost.push((id, line));
        }
    }

    /// The line on dropped picks, less what the screen has just said itself.
    pub(super) fn take_lost(&mut self) -> String {
        let told = self.glance.holds(self.now());
        let mut swaps = std::mem::take(&mut self.lost_swaps);
        swaps.retain(|(old, _)| !told || !self.glance.told(old));
        let lost = std::mem::take(&mut self.lost).into_iter();
        let mut lost: Vec<String> = lost.map(|(_, line)| line).collect();
        if !swaps.is_empty() {
            lost.insert(0, self.tell_swaps(swaps).0);
        }
        lost.join("; ")
    }

    /// Forgets the staged and kept picks that rested on the cockpit check.
    pub(super) fn unstage_confirmed(&mut self) {
        self.picks.clear();
        let Some(mut p) = self.p.take() else {
            return;
        };
        p.staged.retain(|id, s| {
            s.kind != "pick"
                || !self
                    .decision(id)
                    .is_some_and(|d| d.needs_confirm(&s.option))
        });
        self.p = Some(p);
    }

    // ---------------------------------------------------------------- send --

    pub(super) fn send(&mut self, note: String) {
        if let Some(p) = &self.p {
            let pass = p.n;
            self.check_cockpit(self.cockpit, Then::Send { pass, note });
        }
    }

    /// Sends unless what was on screen changed while the cockpit was checked.
    pub(super) fn send_checked(&mut self, pass: u64, note: String) {
        let Some(p) = self.p.as_ref().filter(|p| p.n == pass) else {
            return;
        };
        if self.cockpit {
            if !am::live(am::find(&self.sessions, &self.sid)) {
                self.copied = format!("{} is gone; nothing sent", self.sname);
                return;
            }
            let same = |(id, s): (&String, &Draft)| {
                self.decision(id)
                    .is_some_and(|d| d.status == "open" && d.rev == s.rev)
            };
            if !p.staged.iter().all(same) {
                self.live_pass();
                return;
            }
        }
        let n = p.answers();
        let mut staged: Vec<(String, Draft)> = p
            .staged
            .iter()
            .map(|(id, s)| (id.clone(), s.clone()))
            .collect();
        staged.sort_by(|a, b| compare_id(&a.0, &b.0));
        let prior = p.result.clone();
        self.flying = staged.iter().map(|(id, _)| id.clone()).collect();
        let (sid, name, w) = (self.sid.clone(), self.sname.clone(), self.watch());
        self.busy = format!("Sending {} to {name}…", plural(n, "answer"));
        self.cmd(move |c| {
            let mut m = Sent {
                recorded: Vec::new(),
                closed: Vec::new(),
                amended: Vec::new(),
                swaps: Vec::new(),
                notes: Vec::new(),
                res: prior,
                flash: String::new(),
                snap: Err(String::new()),
            };
            let done = c
                .inbox()
                .and_then(|ib| record(&ib, &mut m, &staged, &sid, &name, &note));
            m.flash = screen_line(&done.unwrap_or_else(|e| e.msg));
            m.snap = c.load(&w);
            Some(Msg::Sent(m))
        });
    }

    pub(super) fn on_sent(&mut self, m: Sent) {
        // Before the snapshot: what this send recorded is not a lost pick.
        for id in m.recorded.iter().chain(&m.closed) {
            self.picks.remove(id);
        }
        if m.snap.is_err() {
            self.lost_swaps.extend(m.swaps);
        }
        self.take(m.snap);
        self.flying.clear();
        self.busy.clear();
        let ok = m.res.as_ref().is_some_and(|r| r.ok || r.waiting);
        let noted = self.p.as_ref().is_some_and(|p| !p.note.is_empty());
        let Some(p) = &mut self.p else {
            self.show_list(m.flash);
            self.flash.ok = ok;
            return;
        };
        let stored: HashSet<&String> = m.recorded.iter().chain(&m.closed).collect();
        let (skips, answers): (Vec<_>, Vec<_>) =
            p.staged.iter().partition(|(_, s)| s.kind == "skip");
        let mut skips: Vec<String> = skips.into_iter().map(|(id, _)| id.clone()).collect();
        skips.sort_by(|a, b| compare_id(a, b));
        let unsent: HashSet<String> = answers
            .into_iter()
            .map(|(id, _)| id.clone())
            .filter(|id| !stored.contains(id))
            .collect();
        p.staged.retain(|_, s| s.kind == "skip");
        for id in m.recorded.into_iter().chain(m.closed) {
            p.staged.remove(&id);
            self.picks.remove(&id);
            p.gone.insert(id.clone());
            p.recorded.push(id);
        }
        p.notes.extend(m.notes);
        p.result = m.res;
        if !m.amended.is_empty() {
            for id in &m.amended {
                p.staged.remove(id);
                self.picks.remove(id);
            }
            // A refused pick is still confirmed.
            for id in &p.order {
                if let Some(s) = self.picks.get(id) {
                    p.staged.insert(id.clone(), s.clone());
                }
            }
            let from = p.notes.len();
            p.notes
                .push(format!("{} amended; shown again", m.amended.join(", ")));
            let before = self.on_screen();
            self.advance();
            self.unasked(before);
            self.one_note(from);
            return;
        }
        // The note went with the answers.
        if noted && ok && unsent.is_empty() {
            self.review_note.now.reset();
        }
        for id in skips.iter().filter(|id| !p.gone.contains(*id)) {
            let d = self.snap.by_id.get(id);
            if let Some(d) = d.filter(|d| d.status != "open" && d.replaced_by.is_empty()) {
                p.notes.push(closed_marker(d));
            }
        }
        let mut flash = vec![m.flash];
        flash.append(&mut p.notes);
        // An answer the db refused stays as a draft, to be sent again.
        // A thread's round leaves the session's other drafts.
        let task = p.task.take();
        let all = unsent.is_empty() && task.is_none();
        let mut ops = Vec::new();
        if all {
            ops.push(DraftOp::Clear(self.sid.clone()));
        }
        for id in std::mem::take(&mut p.order) {
            if !unsent.contains(&id) {
                self.drafts.remove(&id);
                self.picks.remove(&id);
                if !all {
                    ops.push(DraftOp::Delete(id));
                }
            }
        }
        let (from, sid) = (self.pass_from, self.sid.clone());
        let flash = flash.join("; ");
        self.leave_pass(flash.clone());
        self.flash.ok = ok;
        let open = self
            .snap
            .open
            .iter()
            .any(|d| d.session_id == sid && task.as_ref().is_none_or(|t| d.task == *t));
        if open && task.is_none() && self.scr == Screen::List {
            // Skipped or unsent, it is still waiting: stay with the session.
            self.enter_session(&sid);
            self.copied = flash;
        } else if ok && !open {
            self.open_next_after_pass(from, &sid);
            // Opening the next item cleared the outcome's line.
            match self.scr {
                Screen::List | Screen::Thread => {}
                Screen::Note => self.say(flash, ok),
                _ => self.copied = flash,
            }
        }
        for op in ops {
            self.queue_draft(op);
        }
    }

    pub(super) fn notes_len(&self) -> usize {
        self.p.as_ref().map_or(0, |p| p.notes.len())
    }

    /// Makes the walk's notes since `from` one, the last first: a screen shows
    /// only the last note.
    pub(super) fn one_note(&mut self, from: usize) {
        if let Some(p) = &mut self.p {
            let tail = p.notes.split_off(from.min(p.notes.len()));
            if !tail.is_empty() {
                let tail: Vec<String> = tail.into_iter().rev().collect();
                p.notes.push(tail.join("; "));
            }
        }
    }

    /// Ends a walk on the thread it was started from, else on the list.
    fn leave_pass(&mut self, flash: String) {
        if self.pass_from == Screen::Thread {
            self.back_to_thread(flash);
        } else {
            self.show_list(flash);
        }
    }

    /// Once a session has nothing left open, opens the item after the finished
    /// one when it is an unread note or an open ask of another session.
    fn open_next_after_pass(&mut self, from: Screen, sid: &str) {
        if from == Screen::Thread {
            self.open_next_in_thread(sid);
            return;
        }
        if self.scr != Screen::List {
            return;
        }
        let rows = self.list_rows();
        let Some(row) = rows.get(self.list_at).map(|r| r.target.clone()) else {
            // Never on a delivery row: an enter still on its way would act there.
            use super::list::Group::{Failed, Waiting};
            let last = rows.last();
            let delivery = last.is_some_and(|r| matches!(r.group, Failed | Waiting));
            self.cursor = if delivery {
                0
            } else {
                rows.len().saturating_sub(1)
            };
            return;
        };
        let wanted = match &row {
            super::list::Target::Session(s) => s != sid,
            super::list::Target::Note(id) => self.note_by_id(*id).is_some_and(|n| n.unread()),
            _ => false,
        };
        if wanted {
            self.open_row(row);
        }
    }

    // ---------------------------------------------------------------- keys --

    pub(super) fn key_session(&mut self, k: &str) {
        let choice = match k {
            "enter" => SESSION_MENU.get(self.cursor).map_or("", |(_, v)| v),
            "r" => "all",
            "t" => "talk",
            "esc" => "back",
            "S" | "p" => {
                let want = if k == "S" {
                    Screen::SwitchProfiles
                } else {
                    Screen::SwitchTools
                };
                self.load_choices(&self.sid.clone(), want);
                return;
            }
            _ => return,
        };
        match choice {
            "answer" => {
                self.start_pass(None);
                // Decisions closed since an earlier pass are not in the snapshot yet.
                self.reload();
            }
            "all" => {
                self.scr = Screen::All;
                self.cursor = 0;
            }
            "talk" => self.start_talk(Screen::Session),
            _ => self.show_list(""),
        }
    }

    pub(super) fn key_walk(&mut self, k: &str) {
        let Some(d) = self.walk_decision().cloned() else {
            return;
        };
        let locked = self.locked(&d);
        let choice = match k {
            "enter" if self.unmarked.is_some() => return,
            "enter" => question_menu(&d, locked)
                .get(self.cursor)
                .map_or_else(String::new, |it| it.value.clone()),
            "a" | "b" | "c" | "d" => k.into(),
            "f" => "free".into(),
            "s" => "skip".into(),
            "t" => "talk".into(),
            "v" => "full".into(),
            "esc" | "l" => "back".into(),
            "left" | "shift+tab" => {
                self.step(false);
                return;
            }
            "right" => {
                if !self.step(true) && self.next().is_none() {
                    self.advance();
                }
                return;
            }
            _ => return,
        };
        match choice.as_str() {
            "" => {}
            "back" => self.open_jump(),
            // A skip never drops a confirmed pick: only n on its confirm does.
            "skip" => match self.picks.get(&d.id).filter(|s| s.rev == d.rev) {
                Some(s) => {
                    let (s, said) = (s.clone(), d.option_text(&s.option).to_owned());
                    let kept = format!(
                        "{} {said} stays picked, not sent yet; {} then n drops it",
                        d.id, s.option
                    );
                    if let Some(p) = &mut self.p {
                        p.staged.insert(d.id.clone(), s);
                    }
                    self.advance();
                    self.copied = kept;
                }
                None => self.stage(Draft {
                    kind: "skip".into(),
                    rev: d.rev,
                    ..Draft::default()
                }),
            },
            "free" if !locked => self.open_free(&d),
            "free" => {}
            "full" => self.scr = Screen::Full,
            "talk" => self.start_talk(Screen::Walk),
            letter => {
                let confirm = d.needs_confirm(letter);
                if locked || d.option_text(letter).is_empty() {
                    return;
                }
                if confirm && !self.is_user() {
                    self.copied = format!(
                        "{} is locked here: {}",
                        d.option_text(letter),
                        self.prod_block
                    );
                    return;
                }
                if confirm {
                    self.confirm = letter.into();
                    self.confirm_rev = d.rev;
                    self.confirm_id.clone_from(&d.id);
                    self.scr = Screen::Confirm;
                    return;
                }
                self.stage(pick(letter, d.rev));
            }
        }
    }

    /// Stages the pick only on y; any other key goes back, and n also drops a
    /// pick already confirmed. A manual ask's step scrolls instead.
    pub(super) fn key_confirm(&mut self, k: &str) {
        let Some(d) = self.walk_decision().cloned() else {
            self.scr = Screen::Walk;
            return;
        };
        if d.kind == KIND_MANUAL {
            if self.jump_ends(k) {
                return;
            }
            let n = self.scroll_step(k);
            if n != 0 {
                self.scroll_by(n);
                return;
            }
        }
        self.scr = Screen::Walk;
        // The walk may have moved on under the prompt.
        if d.id == self.confirm_id && matches!(k, "n" | "N") {
            self.drop_pick(&d);
        }
        if k != "y" || d.id != self.confirm_id {
            return;
        }
        let then = Then::Stage {
            pass: self.p.as_ref().map_or(0, |p| p.n),
            id: d.id.clone(),
            choice: self.confirm.clone(),
            rev: self.confirm_rev,
        };
        self.check_cockpit(self.cockpit && d.needs_confirm(&self.confirm), then);
    }

    /// Forgets the confirmed pick of the question on screen.
    fn drop_pick(&mut self, d: &Decision) {
        let Some(s) = self.picks.remove(&d.id) else {
            return;
        };
        if let Some(p) = &mut self.p {
            p.staged.remove(&d.id);
        }
        let label = d.option_text(&s.option);
        self.copied = format!("{} {label} dropped: no longer picked", d.id);
    }

    /// Stages a confirmed pick unless the question on screen changed since y.
    pub(super) fn stage_confirmed(&mut self, pass: u64, id: &str, choice: String, rev: i64) {
        let same = self.p.as_ref().is_some_and(|p| p.n == pass && p.cur == id);
        if !same || (self.cockpit && !self.session_live(id)) {
            return;
        }
        let Some(d) = self.decision(id).filter(|_| self.walkable(id)).cloned() else {
            self.live_pass();
            return;
        };
        if d.rev != rev {
            if let Some(p) = &mut self.p {
                p.notes
                    .push(format!("{id} changed: read it again before confirming"));
            }
            return;
        }
        if self.is_user() && d.needs_confirm(&choice) {
            self.stage(pick(&choice, rev));
        }
    }

    fn open_free(&mut self, d: &Decision) {
        self.ta.reset();
        self.ta.placeholder = FREE_HINT;
        self.free_id.clone_from(&d.id);
        self.free_rev = d.rev;
        let typed = self.draft(d).filter(|(s, _)| s.kind == "text");
        if let Some(text) = typed.map(|(s, _)| s.text.clone()) {
            self.ta.set(&text);
        }
        self.free_was = self.ta.value();
        self.hush();
        self.scr = Screen::Free;
    }

    /// Leaves the free-text box: send stages the text and goes on, else it is
    /// kept as a draft, and an erased one drops the draft. Esc on an unedited
    /// box saves nothing. A question that changed
    /// under the text keeps the box open until the next press.
    pub(super) fn save_free(&mut self, send: bool) {
        if self.free_gone() {
            return;
        }
        let d = self.walk_decision().map(|d| (d.id.clone(), d.rev));
        let edited = self.ta.value() != self.free_was;
        if edited && self.ta.is_blank() {
            self.drop_text_draft();
        }
        let Some((id, rev)) = d.filter(|_| !self.ta.is_blank() && (send || edited)) else {
            self.scr = Screen::Walk;
            self.hush();
            return;
        };
        if (&id, rev) != (&self.free_id, self.free_rev) {
            (self.free_id, self.free_rev) = (id, rev);
            self.say("question changed; review before saving", false);
            return;
        }
        self.hush();
        self.ta.keep();
        let s = Draft {
            kind: "text".into(),
            text: self.ta.value(),
            rev,
            ..Draft::default()
        };
        if send {
            self.stage(s);
            return;
        }
        self.scr = Screen::Walk;
        if let Some(p) = &mut self.p {
            p.staged.insert(id.clone(), s.clone());
        }
        self.save_draft(id, s);
    }

    /// Whether the question the free box was opened on closed under it.
    pub(super) fn free_gone(&self) -> bool {
        let gone = |p: &Pass| p.gone.contains(&self.free_id);
        self.scr == Screen::Free && self.p.as_ref().is_some_and(gone)
    }

    /// The text draft of the box's question; a picked option stays.
    fn drop_text_draft(&mut self) {
        let text = |d: &Decision| self.draft(d).is_some_and(|(s, _)| s.kind == "text");
        if !self.walk_decision().is_some_and(text) {
            return;
        }
        self.ta.keep();
        let id = self.free_id.clone();
        if let Some(p) = &mut self.p {
            p.staged.remove(&id);
        }
        self.drafts.remove(&id);
        self.queue_draft(DraftOp::Delete(id));
    }

    pub(super) fn key_review(&mut self, k: &str) {
        let choice = match k {
            "enter" if self.unmarked.is_some() => return,
            "enter" => REVIEW_MENU.get(self.cursor).map_or("", |(_, v)| v),
            "esc" => "cancel",
            "l" => "change",
            "n" => "note",
            "left" | "shift+tab" => {
                self.step(false);
                return;
            }
            _ => return,
        };
        match choice {
            "send" => {
                if let Some(p) = &mut self.p {
                    p.note.clear();
                }
                self.send(String::new());
            }
            "note" => {
                let root = zen_inbox::attach::root(&self.home);
                self.review_note
                    .open(&self.sid, || TextBox::new(NOTE_HINT, root));
                if self.review_note.now.is_blank() {
                    let task = self.p.as_ref().and_then(|p| p.task.clone());
                    self.note_task.insert(self.sid.clone(), task);
                }
                self.scr = Screen::ReviewNote;
            }
            "change" => self.open_jump(),
            _ => self.stop_pass("cancelled"),
        }
    }

    /// Esc on the review note keeps what was typed. The cursor rests on the
    /// note, so enter does not send without it.
    pub(super) fn leave_review_note(&mut self) {
        self.scr = Screen::Review;
        self.unmarked = None;
        let noted = !self.review_note.now.is_blank();
        let at = REVIEW_MENU.iter().position(|(_, v)| *v == "note");
        self.cursor = at.filter(|_| noted).unwrap_or(0);
        if std::mem::take(&mut self.changed_under_note) {
            self.hush();
            self.live_pass();
        }
    }

    /// Where the session's typed note came from, when not this round.
    pub(super) fn note_origin(&self) -> Option<String> {
        if !self.has_typed_note() {
            return None;
        }
        let typed = self.note_task.get(&self.sid)?;
        let here = self.p.as_ref().and_then(|p| p.task.as_ref());
        (typed.as_ref() != here).then(|| match typed {
            Some(task) => format!("from #{task}"),
            None => "from the whole session".into(),
        })
    }

    /// Whether the session holds a typed note: every one of its rounds says so.
    pub(super) fn has_typed_note(&self) -> bool {
        self.review_note.at == self.sid && !self.review_note.now.is_blank()
    }

    fn stop_pass(&mut self, how: &str) {
        let lost = self.confirmed_picks();
        let flash = self.p.as_ref().map(|p| p.stopped(how, &self.drafts, &lost));
        self.leave_pass(flash.unwrap_or_default());
    }

    /// The round's confirmed picks, named for leaving it unsent.
    fn confirmed_picks(&self) -> Vec<String> {
        let Some(p) = &self.p else {
            return Vec::new();
        };
        p.order
            .iter()
            .filter_map(|id| {
                let letter = &p.staged.get(id).filter(|s| s.kind == "pick")?.option;
                let d = self.decision(id).filter(|d| d.needs_confirm(letter))?;
                Some(format!("{id} {}", d.option_text(letter)))
            })
            .collect()
    }

    /// Every open question of the walk with its draft marker, then Back.
    pub(super) fn jump_items(&self) -> Vec<Item> {
        let order = self.p.iter().flat_map(|p| &p.order);
        let mut out: Vec<Item> = order
            .filter(|id| self.walkable(id))
            .filter_map(|id| {
                let d = self.decision(id)?;
                let (mark, answer) = self.draft_text(d);
                let q = clip(&plain(&d.question), (self.w / 3).max(10));
                let mut label = format!("{mark} {id}  {q}");
                if !answer.is_empty() {
                    label += &format!(" → {answer}");
                }
                Some(item(label, id.clone()))
            })
            .collect();
        out.push(item("Back", ""));
        out
    }

    /// The walk's decisions that closed meanwhile, with how.
    pub(super) fn closed_items(&self) -> Vec<String> {
        let order = self.p.iter().flat_map(|p| &p.order);
        order
            .filter_map(|id| self.decision(id).filter(|d| d.status != "open"))
            .map(|d| {
                let q = clip(&plain(&d.question), (self.w / 3).max(10));
                let how = if d.replaced_by.is_empty() {
                    closed_state(d)
                } else {
                    format!("replaced by {}", self.swap(d).1)
                };
                format!("  × {}  {q} · {how}", d.id)
            })
            .collect()
    }

    fn open_jump(&mut self) {
        self.jump_from = self.scr;
        self.scr = Screen::Jump;
        let cur = self.p.as_ref().map_or("", |p| &p.cur);
        let items = self.jump_items();
        let at = items.iter().position(|it| it.value == cur);
        self.cursor = at.filter(|_| !cur.is_empty()).unwrap_or(0);
    }

    pub(super) fn key_jump(&mut self, k: &str) {
        let picked = self
            .jump_items()
            .get(self.cursor)
            .map(|it| it.value.clone());
        match (k, picked) {
            ("enter", Some(id)) if !id.is_empty() => self.show(&id),
            ("esc" | "enter", _) if self.jump_from == Screen::Review => {
                self.scr = Screen::Review;
                self.cursor = 0;
            }
            ("esc" | "enter", _) => self.stop_pass("back"),
            _ => {}
        }
    }

    pub(super) fn key_all(&mut self, k: &str) {
        match k {
            "enter" => {
                if let Some(d) = self.session_open().get(self.cursor) {
                    self.start_pass(None);
                    if self.walkable(&d.id) {
                        self.show(&d.id);
                    }
                    self.reload();
                }
            }
            "t" => self.start_talk(Screen::All),
            "esc" => {
                self.scr = Screen::Session;
                self.cursor = 1;
            }
            _ => {}
        }
    }

    /// Walks a session's open asks of the open thread, at `id` when given.
    pub(super) fn walk_from_thread(&mut self, sid: &str, id: Option<&str>) {
        self.leave_thread();
        self.thread.focus_ask(sid, id);
        self.enter_session(sid);
        if self.scr != Screen::Session {
            return;
        }
        self.pass_from = Screen::Thread;
        self.start_pass(Some(self.thread.task.clone()));
        if let Some(id) = id.filter(|id| self.walkable(id)) {
            self.show(id);
        }
        self.reload();
    }
}

fn pick(letter: &str, rev: i64) -> Draft {
    Draft {
        kind: "pick".into(),
        option: letter.into(),
        rev,
        ..Draft::default()
    }
}

/// Whether ask `id` (`<task>.<n>`) belongs to `task`.
fn of_task(id: &str, task: &str) -> bool {
    id.rsplit_once('.').is_some_and(|(t, _)| t == task)
}

/// Whether an answer is too long for its message, which then ends in a pointer
/// to `zen-inbox show`.
fn cut(ib: &Inbox, ids: &[String], open: &[String]) -> bool {
    ids.iter()
        .filter_map(|id| ib.get(id).ok())
        .any(|d| build_message(&[d], open, ib.send_limit()).contains("; see zen-inbox show"))
}

/// Records the staged answers, closes the skipped asks a note may close, then
/// sends them together. Returns the outcome's line.
fn record(
    ib: &Inbox,
    m: &mut Sent,
    staged: &[(String, Draft)],
    sid: &str,
    name: &str,
    note: &str,
) -> Result<String> {
    let mut task = String::new();
    for (id, s) in staged.iter().filter(|(_, s)| s.kind != "skip") {
        let (letter, text) = if s.kind == "pick" {
            (Some(s.option.as_str()), None)
        } else {
            (None, Some(s.text.as_str()))
        };
        match ib.record(id, letter, text, note, Some(s.rev)) {
            Ok(d) => {
                m.recorded.push(id.clone());
                task = d.task;
            }
            Err(e) if e.amended(id) => m.amended.push(id.clone()),
            Err(e) => match ib.get(id) {
                Ok(d) if !d.replaced_by.is_empty() => {
                    m.swaps.push(swap(&d, |id| ib.get(id).ok()));
                }
                Ok(d) if d.status != "open" => {
                    m.notes.push(format!("{id} already {}", d.state()));
                }
                _ => m.notes.push(format!("{id}: {}", e.msg)),
            },
        }
    }
    for (id, s) in staged.iter().filter(|(_, s)| s.kind == "skip") {
        if note.is_empty() {
            break;
        }
        let Ok(d) = ib.get(id) else {
            continue;
        };
        if d.status != "open" {
            continue;
        }
        if !d.note_closes() {
            m.notes.push(format!(
                "{id} left open; it needs Approve or Done, not a note"
            ));
            continue;
        }
        match ib.close_by_note(id, note, Some(s.rev)) {
            Ok(d) => {
                m.closed.push(id.clone());
                task = d.task;
            }
            Err(e) if e.amended(id) => m.amended.push(id.clone()),
            Err(e) => m.notes.push(format!("{id}: {}", e.msg)),
        }
    }
    if !m.recorded.is_empty() || !m.closed.is_empty() {
        let res = ib.flush_session(sid, !note.is_empty())?;
        m.notes
            .extend(ib.tell_waiting().iter().map(|t| screen_line(&t.text)));
        if let Some(r) = res.as_ref().filter(|r| r.ok || r.waiting)
            && cut(ib, &[&m.recorded[..], &r.ids].concat(), &r.left_open)
        {
            m.notes
                .push("long answer, the agent reads the rest with show".into());
        }
        if let Some(flash) = note_flash(res.as_ref(), m.closed.len(), name) {
            m.res = res;
            return Ok(flash);
        }
        if res.is_some() {
            m.res = res;
        }
    }
    ib.describe(m.res.as_ref(), sid, &task, name)
}

/// The outcome of a send with a note that closed asks; None when `describe`
/// says it (a failure, a wait, answers handed back).
fn note_flash(res: Option<&Delivery>, closed: usize, name: &str) -> Option<String> {
    let res = res.filter(|r| closed > 0 && r.ok && r.message.is_empty())?;
    let answers = res.ids.len().saturating_sub(closed);
    let mut out = if answers > 0 {
        format!("sent {} + your note to {name}", plural(answers, "answer"))
    } else {
        format!("sent your note to {name}")
    };
    out += &format!("; {closed} closed by note");
    if !res.left_open.is_empty() {
        out += &format!("; {} left open", res.left_open.len());
    }
    Some(out + &followup_text(&res.followup, &res.target))
}
