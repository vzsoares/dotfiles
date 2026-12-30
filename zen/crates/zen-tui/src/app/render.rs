//! Draws the panel: the header row, then the screen's frame cut to the pane.

use nanduti_vim::Mode;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use zen_am::field;
use zen_inbox::ask::force_warnings;
use zen_inbox::notes::Note;
use zen_inbox::pass::chat_message;
use zen_inbox::store::{Decision, KIND_AGENT_RUNS, KIND_MANUAL, ProdAction, age};
use zen_inbox::text::{plain, rstrip};

use super::chief::BRING_BACK;
use super::layout::{Frame, WalkRoom, fit_walk, item, menu, menu_rows, question_menu};
use super::list::{Group, Kind, Target, batch_name, lead};
use super::pass::{REVIEW_MENU, SESSION_MENU, items, replaced_line};
use super::pictures::marker;
use super::{App, Screen, Unmarked};
use crate::line::{
    BANNER, BOLD, CURSOR, FAIL, FAINT, L, MIN_WIDTH, OK, PLAIN, cells, clip, head as cut, line,
    lines, prefixed, raw, wrap, wrap_rest,
};
use crate::textbox::TextBox;
use crate::view::{self, Brief, chat_status, heading, plural};
use zen_inbox::am;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const RESTART: &str =
    "The restart resumes the same conversation and waits until the session is idle.";
const RUN: &str = "run";

/// `left`, then `right` at the end of a `w`-cell row.
fn spread(left: L, right: L, w: usize) -> L {
    let gap = w.saturating_sub(left.width() + right.width());
    let mut l = left;
    l.spans.push(Span::raw(" ".repeat(gap)));
    l.spans.extend(right.spans);
    l
}

/// What an ask's kind means for the user, "" for a plain one.
fn hint(d: &Decision) -> &'static str {
    if d.prod.is_some() {
        "Approve and the agent runs it. Nothing runs until you do."
    } else if d.kind == KIND_MANUAL {
        "Run it yourself, then pick Done and type y."
    } else if d.user_ran() {
        "You ran it; the agent skips its run."
    } else if d.kind == KIND_AGENT_RUNS {
        "The agent runs this after you answer. Don't run it yourself."
    } else {
        ""
    }
}

/// Breaks a command at spaces, keeping runs of them inside a line; a token
/// wider than the pane breaks after its last separator that fits.
fn wrap_cmd(cmd: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for tok in cmd.split(' ') {
        if let Some(l) = &mut cur {
            if cells(l) + 1 + cells(tok) <= width {
                l.push(' ');
                l.push_str(tok);
                continue;
            }
            out.extend(cur.take());
        }
        let mut t = tok;
        while cells(t) > width {
            let fits = cut(t, width);
            let sep = fits.rfind(['/', ',', '=', ':', ';', '|', '&']);
            let mut n = sep.map_or(fits.len(), |i| i + 1);
            if n == 0 {
                n = t.chars().next().map_or(t.len(), char::len_utf8);
            }
            out.push(t[..n].to_owned());
            t = &t[n..];
        }
        cur = Some(t.to_owned());
    }
    out.extend(cur);
    out
}

/// A prod ask's bound fields; the sha and a run's command get lines of their
/// own so all of them fit a narrow pane.
fn prod_lines(p: &ProdAction, width: usize, with_cmd: bool) -> Vec<String> {
    let run = p.action == RUN;
    let mut out = Vec::new();
    let mut field = |k: &str, v: &str| {
        out.extend(wrap_rest(&format!("{k:<7}{v}"), width, "", "       "));
    };
    field("action", &p.action);
    field("repo", &p.repo);
    if !run {
        field("branch", &p.branch);
        out.push("sha".into());
        out.extend(crate::md::hard_wrap(&p.sha, width.max(MIN_WIDTH)));
        return out;
    }
    out.push("command".into());
    if with_cmd {
        out.extend(wrap_cmd(&p.cmd, width.max(MIN_WIDTH)));
    }
    out
}

impl App {
    /// The whole pane, never more rows or cells than it has.
    pub(super) fn render(&self) -> Vec<L> {
        if self.w == 0 || self.h == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        if self.h >= 2 {
            out.push(self.header_line());
        }
        if self.busy.is_empty() {
            out.extend(self.layout(false).rows);
        } else {
            let text = format!("{} {}", self.spinner(), self.busy);
            out.extend(lines(wrap_rest(&text, self.w, "", "  "), CURSOR));
        }
        out.truncate(self.h);
        if self.busy.is_empty() {
            self.draw_help(&mut out);
        }
        out.truncate(self.h);
        out.into_iter()
            .map(|l| crate::line::clip_line(l, self.w))
            .collect()
    }

    fn spinner(&self) -> &'static str {
        SPINNER[self.spin % SPINNER.len()]
    }

    /// The header with the quota on its right when both fit; a limit-hit
    /// warning stays by clipping the left text.
    fn header_line(&self) -> L {
        const GAP: usize = 2;
        let (mut text, st) = self.header();
        let now = self.now();
        let need = self.quota.warn_width(now);
        if need > 0 && cells(&text) + GAP + need > self.w {
            text = clip(&text, self.w.saturating_sub(need + GAP));
        }
        let room = self.w.saturating_sub(cells(&text) + GAP);
        let q = self.quota.line(now, room);
        let left = line(text, st);
        if q.width() == 0 {
            return left;
        }
        spread(left, q, self.w)
    }

    /// What needs attention now, else the counts.
    fn header(&self) -> (String, Style) {
        let named = |s: String| clip(&format!("cockpit · {s}"), self.w);
        if !self.busy.is_empty() {
            let mut c = self.busy.chars();
            let first = c
                .next()
                .map_or(String::new(), |f| f.to_lowercase().collect());
            let text = clip(
                &format!("cockpit · » {first}{}", c.as_str()),
                self.w.saturating_sub(2),
            );
            return (format!("{text} {}", self.spinner()), CURSOR);
        }
        let failed = self.snap.undelivered.len() + self.snap.failed_notes.len();
        if failed > 0 {
            let first = self.snap.undelivered.first().map(batch_name);
            let note = self.snap.failed_notes.first().map(|n| &*n.session_name);
            let mut who = first.or(note).unwrap_or_default().to_owned();
            if failed > 1 {
                who += &format!(" +{}", failed - 1);
            }
            return (named(format!("✕ delivery failed · {who} · r retry")), FAIL);
        }
        if let Some((mut forms, st)) = self.waiting_header() {
            // The first that fits beside a limit warning; the last says what to press.
            let warn = self.quota.warn_width(self.now());
            let room = self.w.saturating_sub(if warn > 0 { warn + 2 } else { 0 });
            let at = forms.iter().position(|f| cells(f) <= room);
            let text = forms.swap_remove(at.unwrap_or(forms.len() - 1));
            return (clip(&text, self.w), st);
        }
        if let Some(c) = &self.chief {
            let text = format!("✉ chief · message {} {}", c.id, chat_status(&c.status));
            return (named(text), BOLD);
        }
        if !self.loaded {
            return (named("loading…".into()), BOLD);
        }
        let mut parts = vec!["cockpit".to_owned()];
        let prod = self.snap.open.iter().filter(|d| d.prod.is_some()).count();
        if prod > 0 {
            parts.push(format!("{prod} prod"));
        }
        if !self.snap.held.is_empty() {
            parts.push(format!("{} held", self.snap.held.len()));
        }
        if parts.len() == 1 && self.inbox_count() == (0, 0) {
            parts.push(match self.lost_words() {
                lost if lost.is_empty() => "all clear".into(),
                lost => lost,
            });
        }
        (clip(&parts.join(" · "), self.w), BOLD)
    }

    /// The first target that is down, how many more there are and how much is
    /// queued, longest form first; red once the oldest item waited long.
    fn waiting_header(&self) -> Option<(Vec<String>, Style)> {
        let rows = self.wait_rows();
        let first = rows.first()?;
        let named = |s: String| vec![format!("cockpit · {s}")];
        if rows.iter().all(|r| r.behind) {
            let text = format!("◷ {} · {} held", first.reason, first.n);
            return Some((named(text), BOLD));
        }
        let mut names: Vec<&str> = rows.iter().map(|r| &*r.name).collect();
        let mut seen = std::collections::HashSet::new();
        names.retain(|n| seen.insert(*n));
        let mut who = names[0].to_owned();
        if names.len() > 1 {
            who += &format!(" +{}", names.len() - 1);
        }
        let queued: usize = rows.iter().map(|r| r.n).sum();
        let oldest = rows.iter().map(|r| &*r.oldest).min().unwrap_or_default();
        let long = self.waited_long(oldest);
        let st = if long { FAIL } else { BANNER };
        let what = if long {
            let ago = age(oldest, self.now());
            format!("✕ {who} stopped {ago}")
        } else {
            format!("◷ {who} has stopped")
        };
        let stopped = self.chief_stopped();
        if stopped && self.chief_starting() {
            let text = format!("◷ {} is starting · {queued} queued", am::CHIEF_NAME);
            return Some((named(text), BANNER));
        }
        let Some(press) = stopped.then(|| self.how_to_bring_back()).flatten() else {
            let tail = if long { "r retry" } else { "sends when back" };
            return Some((named(format!("{what} · {queued} queued · {tail}")), st));
        };
        let forms = vec![
            format!("cockpit · {what} · {queued} queued · {press}"),
            format!("cockpit · {what} · {press}"),
            format!("{} · {press}", what.trim_start_matches(['◷', '✕', ' '])),
            format!("{who} stopped · {press}"),
            format!("stopped · {press}"),
            press,
        ];
        Some((forms, st))
    }

    /// What to press from this screen so B starts chief; None where there is
    /// no chief to start and B is not on the screen.
    fn how_to_bring_back(&self) -> Option<String> {
        if matches!(
            self.scr,
            Screen::List | Screen::Delivery | Screen::DeliveryEntry | Screen::Thread | Screen::Note
        ) {
            return Some(BRING_BACK.into());
        }
        let chief = |s: &zen_am::Session| {
            zen_am::field(s, "name") == am::CHIEF_NAME && (am::live(Some(s)) || am::down(Some(s)))
        };
        if !self.sessions.iter().flatten().any(chief) {
            return None;
        }
        // Where one esc leads to a screen with B.
        let esc = matches!(
            self.scr,
            Screen::Session | Screen::Agents | Screen::Chief | Screen::Reply | Screen::Refile
        );
        // One esc does not leave a vim box that is being typed in, or a
        // changed refile field.
        let stays = self.shown_box().and_then(TextBox::mode).is_some_and(|m| {
            let changed = self.scr == Screen::Refile && self.ti.value() != self.refile_note.task;
            m != nanduti_vim::Mode::Normal || changed
        });
        Some(match (esc, stays) {
            (true, true) => format!("leave the box, then {BRING_BACK}"),
            (true, false) => format!("esc, then {BRING_BACK}"),
            (false, _) => format!("B on the main list brings {} back", am::CHIEF_NAME),
        })
    }

    // ------------------------------------------------------------- screens --

    pub(super) fn frame(&self) -> Frame {
        match self.scr {
            Screen::List => self.view_list(),
            Screen::Agents => self.view_agents(),
            Screen::Yolo | Screen::Effort | Screen::SwitchTools | Screen::SwitchProfiles => {
                self.view_choices()
            }
            Screen::YoloConfirm => {
                let text = format!(
                    "YOLO bypasses permission prompts: the agent runs commands without asking. \
                     {RESTART} Press y to enable; any other key goes back."
                );
                Frame {
                    top: vec![raw(format!("Enable YOLO for {}?", self.target_name()))],
                    body: self.wrapped(&text),
                    ..Frame::default()
                }
            }
            Screen::Model => {
                let now = self.target_field("model");
                let head = format!(
                    "{} · model is {now}. Type a new model; empty keeps it. {RESTART}",
                    self.target_name()
                );
                let mut top = self.wrapped(&head);
                top.extend(self.toast(&self.flash.text, BANNER));
                top.extend(self.copied_lines());
                self.view_box(top)
            }
            Screen::Session => self.view_session(),
            Screen::Walk => self.view_walk(),
            Screen::Full => self.view_full(),
            Screen::Free => {
                let head = self
                    .walk_decision()
                    .map(|d| format!("{}  {}", d.id, plain(&d.question)))
                    .unwrap_or_default();
                let mut f = self.titled_box(&head);
                if self.free_gone() {
                    let how = match self.decision(&self.free_id) {
                        Some(d) if !d.replaced_by.is_empty() => replaced_line(&[self.swap(d)]),
                        _ => "closed elsewhere".into(),
                    };
                    let why = format!("{how}: this text cannot be saved; {}", self.drop_key());
                    f = self.lost_box(&head, &why);
                }
                if self.ta.is_blank() || self.leaving() || self.free_gone() {
                    f.s = Some(Screen::FreeBlank);
                }
                f
            }
            Screen::Review => self.view_review(),
            Screen::Jump => self.view_jump(),
            Screen::All => self.view_all(),
            Screen::TalkWho => {
                let head = "Talk about which? (space marks, none means all)";
                let mut f = self.view_marks(head, &self.round_open());
                f.top.splice(0..0, self.last_event());
                f
            }
            Screen::TalkPick => {
                let head = "Which did the talk settle? (space marks, none leaves all open)";
                let mut f = self.view_marks(head, &self.talk_open);
                f.top.splice(0..0, self.last_event());
                f
            }
            Screen::TalkNote => self.titled_box("note (optional)"),
            Screen::ReviewNote => {
                let title = match self.note_origin() {
                    Some(origin) => format!("{origin} · {}", self.note_prompt()),
                    None => self.note_prompt(),
                };
                self.titled_box(&title)
            }
            Screen::Note => self.view_note(),
            Screen::Reply => {
                let to = format!("reply to {}  {}", self.note.session_name, self.note.title);
                if self.note_gone() {
                    let why = "note deleted elsewhere: this reply cannot be sent";
                    self.lost_box(&to, &format!("{why}; {}", self.drop_key()))
                } else {
                    self.titled_box(&to)
                }
            }
            Screen::Chief => {
                let title = self.snap.titles.get(&self.chief_box.at);
                let title = title.map_or("", String::as_str);
                let mut head = chat_message(&self.chief_box.at, title, "", "", false);
                if !head.is_empty() {
                    head += "· ";
                }
                let mut f = self.titled_box(&format!("{head}message chief"));
                if !self.chief_box.now.is_blank() {
                    f.s = Some(Screen::ChiefKept);
                }
                f
            }
            Screen::Refile => {
                let n = &self.refile_note;
                self.titled_box(&format!("refile note  {}", n.title))
            }
            Screen::Thread => self.view_thread(),
            Screen::Delivery => self.view_delivery(),
            Screen::DeliveryEntry => self.view_entry(),
            Screen::Confirm
            | Screen::Locked
            | Screen::FreeBlank
            | Screen::ConfirmManual
            | Screen::ChiefKept
            | Screen::ConfirmKept
            | Screen::ConfirmManualKept => self.view_confirm(),
        }
    }

    fn wrapped(&self, s: &str) -> Vec<L> {
        lines(wrap_rest(s, self.w, "", ""), PLAIN)
    }

    fn toast(&self, text: &str, st: Style) -> Vec<L> {
        if text.is_empty() {
            return Vec::new();
        }
        lines(wrap_rest(&format!("» {text}"), self.w, "", "  "), st)
    }

    /// The flash; a good outcome is green.
    fn flash_lines(&self) -> Vec<L> {
        self.toast(&self.flash.text, if self.flash.ok { OK } else { BANNER })
    }

    fn copied_lines(&self) -> Vec<L> {
        self.toast(&self.copied, BANNER)
    }

    /// [`Self::banner`], then how many of the round's answers are not sent.
    fn round_banner(&self) -> Vec<L> {
        let mut out = self.banner();
        if let Some(text) = self.unsent_text() {
            out.push(line(clip(&text, self.w), BANNER));
        }
        out
    }

    /// [`Self::unsent_text`] of the session on screen, off a round.
    fn session_unsent(&self) -> Vec<L> {
        let n = self.progress(&self.sid).0;
        let row = |text: String| line(clip(&text, self.w), BANNER);
        (n > 0)
            .then(|| row(format!("{n} picked, not sent yet")))
            .into_iter()
            .collect()
    }

    fn unsent_text(&self) -> Option<String> {
        let n = self.p.as_ref().map_or(0, super::pass::Pass::answers);
        (n > 0).then(|| format!("{n} picked, not sent yet"))
    }

    /// The copy toast, else [`Self::last_event`].
    fn banner(&self) -> Vec<L> {
        if !self.copied.is_empty() {
            return self.copied_lines();
        }
        self.last_event()
    }

    /// [`Self::event`] in rows.
    fn last_event(&self) -> Vec<L> {
        match self.event() {
            e if e.is_empty() => Vec::new(),
            e => self.event_rows(&e),
        }
    }

    /// Three rows at most: an answer given elsewhere can be long, and two
    /// replaced questions with long IDs take three on a narrow pane.
    fn event_rows(&self, event: &str) -> Vec<L> {
        let text = event.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut rows = wrap_rest(&format!("» {text}"), self.w, "", "  ");
        if rows.len() > 3 {
            rows.truncate(3);
            if let Some(last) = rows.last_mut() {
                *last = clip(&format!("{last} …"), self.w);
            }
        }
        lines(rows, BANNER)
    }

    /// A text box under a one-line title and any flash.
    fn titled_box(&self, title: &str) -> Frame {
        let mut top = vec![raw(clip(title, self.w))];
        top.extend(self.toast(&self.flash.text, BANNER));
        if matches!(
            self.scr,
            Screen::Free | Screen::ReviewNote | Screen::TalkNote
        ) {
            top.extend(self.banner());
        } else {
            top.extend(self.copied_lines());
        }
        self.view_box(top)
    }

    /// How a lost text goes: esc leaves a vim box only from normal mode.
    fn drop_key(&self) -> &'static str {
        match self.shown_box().and_then(TextBox::mode) {
            None | Some(Mode::Normal) => "esc drops it",
            Some(_) => "esc twice drops it",
        }
    }

    /// A box whose text has nowhere to go, saying why on every frame.
    fn lost_box(&self, title: &str, why: &str) -> Frame {
        let mut top = vec![raw(clip(title, self.w))];
        top.extend(self.toast(why, BANNER));
        self.view_box(top)
    }

    /// The screen's text box in the rows `top` and the footer leave.
    fn view_box(&self, mut top: Vec<L>) -> Frame {
        top.extend(self.toast(self.paste_line(), BANNER));
        let b = self.shown_box().unwrap_or(&self.ti);
        let foot = self.foot_rows(self.scr);
        let room = self.rows().saturating_sub(top.len() + foot);
        // The keys keep some air when the pane has it.
        let h = room.min(self.rows().saturating_sub(4)).max(1);
        Frame {
            body: b.view(self.w, h),
            top,
            ..Frame::default()
        }
    }

    /// The cockpit: each group under its label, rows in `list_rows` order.
    fn view_list(&self) -> Frame {
        let mut body = self.flash_lines();
        let held = view::held_lines(&self.snap.held, &self.snap.open);
        let rows = self.list_rows();
        if rows.is_empty() && held.is_empty() {
            body.extend(self.empty_lines(body.len()));
            return Frame {
                body,
                help: true,
                ..Frame::default()
            };
        }
        let group = |body: &mut Vec<L>, head: L| {
            if !body.is_empty() {
                body.push(L::default());
            }
            body.push(head);
        };
        let failed = self.snap.undelivered.len() + self.snap.failed_notes.len();
        let mut cur = None;
        let mut last = None;
        for (i, r) in rows.iter().enumerate() {
            let head = match r.group {
                _ if last == Some(r.group) => None,
                Group::Inbox => None,
                Group::Failed => Some((format!("Failed delivery · {failed}"), FAIL)),
                Group::Waiting => Some(("Waiting · sent when the session is back".into(), BANNER)),
                Group::Threads => Some((format!("Threads · {}", self.threads().len()), BANNER)),
                // Folded, the header is the row itself.
                Group::NoTask if r.target == Target::Folded => {
                    body.push(L::default());
                    None
                }
                Group::NoTask => Some((self.notes_head(), BANNER)),
            };
            if let Some((text, st)) = head {
                group(&mut body, line(text, st));
            }
            last = Some(r.group);
            if i == self.cursor {
                cur = Some(body.len());
            }
            body.push(r.line(i == self.cursor, self.dark));
        }
        if !held.is_empty() {
            group(
                &mut body,
                line("Held · sent when the task's asks close", BANNER),
            );
            for h in held {
                body.extend(lines(
                    wrap_rest(&format!("  {h}"), self.w, "", "    "),
                    FAINT,
                ));
            }
        }
        Frame {
            body,
            cur,
            help: true,
            ..Frame::default()
        }
    }

    /// The nothing-waiting message, centred in the rows left above the footer.
    fn empty_lines(&self, used: usize) -> Vec<L> {
        let mut msg = vec![if self.loaded {
            line("All clear · nothing to act on", BOLD)
        } else {
            line("loading…", BOLD)
        }];
        if self.loaded && !self.snap.last_closed.is_empty() {
            let ago = age(&self.snap.last_closed, self.now());
            msg.push(line(format!("last item closed {ago} ago"), FAINT));
        }
        let taken = used + self.foot_rows(Screen::List) + msg.len();
        let mut out = vec![L::default(); self.rows().saturating_sub(taken) / 2];
        out.extend(msg.into_iter().map(|l| {
            let pad = self.w.saturating_sub(l.width()) / 2;
            prefixed(" ".repeat(pad), PLAIN, l)
        }));
        out
    }

    fn target_name(&self) -> String {
        let t = &self.agents.target;
        format!("{} ({})", field(t, "name"), field(t, "tool"))
    }

    fn target_field(&self, k: &str) -> &str {
        match field(&self.agents.target, k) {
            "" => "default",
            v => v,
        }
    }

    fn view_agents(&self) -> Frame {
        let items = self.agent_items();
        let mut body =
            self.wrapped("Choose a session to change account, provider, YOLO, model or effort.");
        body.extend(self.flash_lines());
        if items.is_empty() {
            body.push(line("No agent sessions are available.", FAINT));
        }
        self.with_menu(Screen::Agents, body, &items)
    }

    /// A body over a menu that pages when the pane is short.
    fn with_menu(&self, s: Screen, body: Vec<L>, items: &[super::layout::Item]) -> Frame {
        let room = self.rows().saturating_sub(self.foot_rows(s));
        let n = menu_rows(items.len(), body.len(), room);
        Frame {
            body,
            menu: menu(items, self.cursor, n, self.w),
            help: true,
            ..Frame::default()
        }
    }

    fn view_choices(&self) -> Frame {
        let head = match self.scr {
            Screen::Yolo => {
                let on = self.agents.target.get("yolo").and_then(|v| v.as_bool()) == Some(true);
                format!(
                    "{} · YOLO is {}. YOLO bypasses permission prompts. {RESTART}",
                    self.target_name(),
                    if on { "on" } else { "off" }
                )
            }
            Screen::Effort => format!(
                "{} · effort is {}. Choose a new level. {RESTART}",
                self.target_name(),
                self.target_field("effort")
            ),
            Screen::SwitchTools => {
                "Choose a provider. Nanduti starts a new conversation with an automatic handoff."
                    .into()
            }
            _ => "Choose a new account profile. The current provider conversation will resume."
                .into(),
        };
        let choices = self.agents.choices.iter();
        let items: Vec<_> = choices.map(|c| item(c.clone(), c.clone())).collect();
        self.with_menu(self.scr, self.wrapped(&head), &items)
    }

    fn view_session(&self) -> Frame {
        let top = [self.copied_lines(), self.session_unsent()].concat();
        let marks = self.markers.iter();
        let mut body: Vec<L> = marks.flat_map(|m| self.event_rows(m)).collect();
        let open = self.session_open();
        body.extend(view::session_lines(
            &open,
            &self.sessions,
            self.w,
            self.now(),
            &self.md,
            |d| self.tag_lines(d, self.w),
        ));
        let taken = self.foot_rows(Screen::Session) + top.len();
        let n = menu_rows(
            SESSION_MENU.len(),
            body.len(),
            self.rows().saturating_sub(taken),
        );
        Frame {
            top,
            body,
            menu: menu(&items(SESSION_MENU), self.cursor, n, self.w),
            help: true,
            ..Frame::default()
        }
    }

    fn brief(&self, d: &Decision) -> Brief {
        let one = std::slice::from_ref(d);
        let mut all = view::briefs(one, &self.sessions, self.now());
        all.pop().unwrap_or_default()
    }

    /// An ask's lead with what its kind means after it.
    fn tag_lines(&self, d: &Decision, width: usize) -> Vec<L> {
        let mut head: L = lead(self.project_of(&d.task), Kind::of(d), self.dark).into();
        let mark = marker(self.ask_pics(d).n);
        if !mark.is_empty() {
            head.spans.push(Span::raw(mark));
        }
        let hint = hint(d);
        if hint.is_empty() {
            return vec![head];
        }
        let pad = head.width() + 1;
        if pad + MIN_WIDTH > width {
            let mut out = vec![head];
            out.extend(lines(wrap_rest(hint, width, "  ", "  "), PLAIN));
            return out;
        }
        let text = wrap_rest(hint, width - pad, "", "");
        text.into_iter()
            .enumerate()
            .map(|(i, l)| {
                if i > 0 {
                    return raw(" ".repeat(pad) + &l);
                }
                let mut first = head.clone();
                first.spans.push(Span::raw(format!(" {l}")));
                first
            })
            .collect()
    }

    /// A one-row screen head led by the ask's lead.
    fn tag_head(&self, d: &Decision, text: &str) -> L {
        let mut l: L = lead(self.project_of(&d.task), Kind::of(d), self.dark).into();
        let room = self.w.saturating_sub(l.width() + 1).max(1);
        l.spans.push(Span::raw(format!(" {}", clip(text, room))));
        l
    }

    fn draft_label(&self, d: &Decision) -> &'static str {
        if self.picks.contains_key(&d.id) {
            "picked"
        } else {
            "draft"
        }
    }

    /// The line under the question: why a prod ask is locked, else its draft
    /// and why a manual ask's Done is refused here.
    fn notice(&self, d: &Decision) -> String {
        let why = &self.prod_block;
        let locked = self.locked(d);
        // A locked question takes no answer letter.
        let picks = match self.unmarked {
            _ if locked => "arrow picks",
            Some(Unmarked::Amended) => "↑↓ or a letter picks",
            _ => "arrow or a letter picks",
        };
        let mut parts = Vec::new();
        match self.unmarked {
            Some(Unmarked::Amended) => parts.push(format!("changed while open: {picks}")),
            Some(Unmarked::Arrived) => parts.push(format!("new question: {picks}")),
            Some(Unmarked::Back) => parts.push(format!("back to {}: {picks}", d.id)),
            None => {}
        }
        if locked {
            parts.push(format!(
                "prod approvals only from the cockpit terminal ({why})"
            ));
            return parts.join(" · ");
        }
        let (_, text) = self.draft_text(d);
        if !text.is_empty() {
            let mark = self.draft_label(d);
            parts.push(format!("{mark}: {text}"));
        }
        if d.kind == KIND_MANUAL && !self.is_user() {
            parts.push(format!("Done only from the cockpit terminal ({why})"));
        }
        parts.join(" · ")
    }

    fn view_walk(&self) -> Frame {
        let Some(d) = self.walk_decision() else {
            return Frame::default();
        };
        let locked = self.locked(d);
        let s = if locked { Screen::Locked } else { Screen::Walk };
        let options = question_menu(d, locked);
        let room = WalkRoom {
            width: self.w,
            height: self.rows(),
            items: options.len(),
            footer: self.foot_rows(s),
        };
        let banner = [self.tag_lines(d, self.w), self.round_banner()].concat();
        let f = fit_walk(d, &self.brief(d), &banner, &self.notice(d), &room, &self.md);
        Frame {
            s: Some(s),
            top: f.top,
            body: f.body,
            menu: {
                let at = if self.unmarked.is_some() {
                    usize::MAX
                } else {
                    self.cursor
                };
                menu(&options, at, f.menu, self.w)
            },
            cur: None,
            help: true,
            ..Frame::default()
        }
    }

    /// The context block, then the question whole, nothing cut.
    fn view_full(&self) -> Frame {
        let Some(d) = self.walk_decision() else {
            return Frame::default();
        };
        let mut body = view::context_block(&self.brief(d), self.w, &self.md);
        body.push(L::default());
        body.extend(self.tag_lines(d, self.w));
        body.extend(view::decision_lines(d, self.w, &self.md));
        Frame {
            top: self.copied_lines(),
            body,
            help: true,
            ..Frame::default()
        }
    }

    fn note_warning(&self, how: &str) -> Vec<L> {
        let from = self
            .note_origin()
            .map_or(String::new(), |o| format!(" {o}"));
        let kept = format!("typed note{from} not sent: {how}");
        lines(wrap_rest(&kept, self.w, "", "  "), BANNER)
    }

    /// Whether Send with note would deliver anything: an answer, or a skipped
    /// ask the note closes.
    fn note_has_a_use(&self) -> bool {
        let skipped = |(d, s): &(Decision, _)| Option::is_none(s) && d.note_closes();
        let entries = self.entries();
        entries.iter().any(|(_, s)| s.is_some()) || entries.iter().any(skipped)
    }

    fn view_review(&self) -> Frame {
        let entries = self.entries();
        let head = match self.unsent_text() {
            Some(text) => format!("Review: Send records. {text}"),
            None => "Review: every ask is skipped; Send has nothing to send.".into(),
        };
        let mut full = lines(wrap_rest(&head, self.w, "", "  "), PLAIN);
        if self.has_typed_note() {
            let how = if self.note_has_a_use() {
                "Send with note sends it"
            } else {
                "nothing here for it to go with"
            };
            full.extend(self.note_warning(how));
        }
        for warning in self.hold_warnings() {
            full.extend(lines(wrap_rest(&warning, self.w, "", "  "), BANNER));
        }
        if self.unmarked.is_some() {
            let say = "the round changed: arrow picks";
            full.extend(lines(wrap_rest(say, self.w, "", "  "), BANNER));
        }
        full.push(L::default());
        let mut short = full.clone();
        for (d, s) in &entries {
            full.extend(view::review_lines(d, s.as_ref(), self.w, &self.md));
            let q = clip(&plain(&d.question), self.w / 2);
            let head = if q.is_empty() {
                d.id.clone()
            } else {
                format!("{}  {q}", d.id)
            };
            let text = format!("{head} → {}", view::staged_text(d, s.as_ref()));
            short.extend(lines(wrap_rest(&text, self.w, "", "    "), PLAIN));
        }
        let mut body = self.banner();
        let taken = self.foot_rows(Screen::Review) + body.len();
        let room = self.rows().saturating_sub(taken);
        // Each question whole when a menu row fits under them, else one row each.
        let text = if full.len() < room { full } else { short };
        let n = room.saturating_sub(text.len()).clamp(1, REVIEW_MENU.len());
        body.extend(text);
        Frame {
            body,
            menu: menu(
                &items(REVIEW_MENU),
                if self.unmarked.is_some() {
                    usize::MAX
                } else {
                    self.cursor
                },
                n,
                self.w,
            ),
            help: true,
            ..Frame::default()
        }
    }

    /// What the typed y binds. A manual ask: the step again over the pinned
    /// prompt. A prod ask: the exact action.
    fn view_confirm(&self) -> Frame {
        let Some(d) = self.walk_decision() else {
            return Frame::default();
        };
        let kept = self.picks.contains_key(&d.id);
        if d.kind == KIND_MANUAL {
            let s = if kept {
                Screen::ConfirmManualKept
            } else {
                Screen::ConfirmManual
            };
            let ask = if kept {
                "Did you run it? type y · already picked"
            } else {
                "Did you run it? type y"
            };
            return Frame {
                s: Some(s),
                top: vec![self.tag_head(d, &d.id)],
                body: view::ask_lines(d, self.w, &self.md),
                menu: vec![L::default(), line(ask, BANNER)],
                ..Frame::default()
            };
        }
        let p = d.prod.clone().unwrap_or_default();
        let mut body: Vec<L> = force_warnings(d)
            .iter()
            .flat_map(|l| lines(wrap_rest(l, self.w, "", "  "), BANNER))
            .collect();
        body.extend(lines(prod_lines(&p, self.w, true), PLAIN));
        // No other extra row: a short pane would lose part of the sha.
        let ask = if kept {
            "Approve? y/N · already picked"
        } else {
            "Approve? y/N"
        };
        Frame {
            s: kept.then_some(Screen::ConfirmKept),
            top: vec![self.tag_head(d, &format!("{}  prod approval", d.id))],
            body,
            menu: vec![L::default(), raw(ask)],
            ..Frame::default()
        }
    }

    /// The walk's decisions: the open ones with their draft markers, then
    /// those closed meanwhile, dimmed.
    fn view_jump(&self) -> Frame {
        let items = self.jump_items();
        let (k, n) = self.round_progress();
        let head = format!("{} · decisions · {k}/{n} drafted", self.sname);
        let mut body = menu(&items, self.cursor, items.len(), self.w);
        let closed = self.closed_items();
        if !closed.is_empty() {
            body.push(L::default());
            body.extend(lines(closed, FAINT));
        }
        Frame {
            top: [vec![heading(clip(&head, self.w))], self.round_banner()].concat(),
            body,
            cur: Some(self.cursor),
            help: true,
            ..Frame::default()
        }
    }

    /// A [ ]/[x] menu of decisions.
    fn view_marks(&self, head: &str, ds: &[Decision]) -> Frame {
        let items: Vec<_> = ds
            .iter()
            .map(|d| {
                let mark = if self.marked.contains(&d.id) {
                    "x"
                } else {
                    " "
                };
                item(format!("[{mark}] {}  {}", d.id, plain(&d.question)), "")
            })
            .collect();
        Frame {
            top: lines(wrap(head, self.w, ""), PLAIN),
            body: menu(&items, self.cursor, items.len(), self.w),
            cur: Some(self.cursor),
            ..Frame::default()
        }
    }

    /// Every open decision of the session on one scrolling screen.
    fn view_all(&self) -> Frame {
        let open = self.session_open();
        let w = self.w.saturating_sub(2).max(MIN_WIDTH);
        let mut body = Vec::new();
        let mut cur = None;
        let mut tail = 0;
        for (i, d) in open.iter().enumerate() {
            if i > 0 {
                body.push(L::default());
            }
            let mut ls = self.tag_lines(d, w);
            let lead_rows = ls.len();
            ls.extend(view::question_lines(d, w, &self.md));
            if let Some(p) = &d.prod {
                let fields = prod_lines(p, w.saturating_sub(2), false);
                ls.extend(fields.into_iter().map(|l| raw(format!("  {l}"))));
                ls.extend(view::cmd_lines(d, w, &self.md));
            }
            ls.extend(view::body_lines(d, w, &self.md));
            ls.extend(view::context_lines(d, w, &self.md));
            ls.extend(view::option_lines(d, w, &self.md));
            let (mark, text) = self.draft_text(d);
            if !text.is_empty() {
                let k = crate::md::Key::new(d.id.clone(), d.rev, "draft");
                let first = format!("{mark} {}: ", self.draft_label(d));
                ls.extend(view::painted(&self.md, k, &text, w, &first, "  "));
            }
            if i == self.cursor {
                cur = Some(body.len());
                tail = lead_rows;
            }
            body.extend(ls.into_iter().enumerate().map(|(j, l)| {
                if i == self.cursor && j == 0 {
                    prefixed("› ", CURSOR, l)
                } else {
                    prefixed("  ", PLAIN, l)
                }
            }));
        }
        let head = format!("Review all · {} · {} open", self.sname, open.len());
        Frame {
            top: [
                vec![heading(clip(&head, self.w))],
                self.copied_lines(),
                self.last_event(),
                self.session_unsent(),
                if self.has_typed_note() {
                    self.note_warning("it is in the review's note box")
                } else {
                    Vec::new()
                },
            ]
            .concat(),
            body,
            cur,
            tail,
            help: true,
            ..Frame::default()
        }
    }

    /// The answers a note covers and the skipped asks it closes.
    fn note_prompt(&self) -> String {
        let Some(p) = &self.p else {
            return String::new();
        };
        let closes: Vec<String> = self
            .session_open()
            .into_iter()
            .filter(|d| d.note_closes() && p.staged.get(&d.id).is_some_and(|s| s.kind == "skip"))
            .map(|d| d.id)
            .collect();
        let n = p.answers();
        // A note releases every answer this session still holds.
        let held = self.snap.held.iter().filter(|d| d.session_id == self.sid);
        let held = match held.count() {
            0 => String::new(),
            h => format!("; it also sends {h} held"),
        };
        if n == 0 {
            return if closes.is_empty() {
                "note (optional); nothing here for it to go with".into()
            } else {
                format!("note closes skipped {} (optional){held}", closes.join(", "))
            };
        }
        if closes.is_empty() {
            return match n {
                1 => format!("note for 1 answer (optional){held}"),
                _ => format!("note for all {n} answers (optional){held}"),
            };
        }
        format!(
            "note for {}; closes skipped {} (optional){held}",
            plural(n, "answer"),
            closes.join(", ")
        )
    }

    fn view_note(&self) -> Frame {
        let n: &Note = &self.note;
        let (mark, st) = if n.unread() {
            ("● unread", CURSOR)
        } else {
            ("✓ read", FAINT)
        };
        let mut spans = lead(self.project_of(&n.task), Kind::Note, self.dark);
        let pics = marker(self.note_pics(n).n);
        let used = Line::from(spans.clone()).width() + cells(mark) + cells(&pics) + 2;
        let head = clip(&view::note_head(n, self.now()), self.w.saturating_sub(used));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(head + &pics, BANNER));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(mark, st));
        Frame {
            top: [
                vec![Line::from(spans)],
                self.copied_lines(),
                self.toast(&self.flash.text, BANNER),
            ]
            .concat(),
            body: view::note_lines(n, self.w, self.now(), &self.md, self.chief_stopped()),
            help: true,
            ..Frame::default()
        }
    }

    fn view_thread(&self) -> Frame {
        let th = &self.thread.data;
        let head = format!("#{} {}", self.thread.task, th.title);
        let head = rstrip(&head);
        let counts = self.thread_counts();
        let room = self.w.saturating_sub(cells(&counts) + 2);
        let first = if room >= 8 {
            spread(heading(clip(head, room)), heading(counts), self.w)
        } else {
            heading(clip(head, self.w))
        };
        let mut top = vec![first];
        top.extend(self.copied_lines());
        top.extend(self.toast(&self.flash.text, BANNER));
        if !self.thread.loaded {
            return Frame {
                top,
                body: vec![line("loading…", FAINT)],
                help: true,
                ..Frame::default()
            };
        }
        // The brief is the first thing given up when rows run short.
        let brief = view::brief_text(&th.task, &th.brief, self.w, &self.md);
        if top.len() + brief.len() + self.foot_rows(Screen::Thread) + 8 <= self.rows() {
            let dim = |l| crate::line::under(l, FAINT);
            top.extend(brief.into_iter().map(dim));
        }
        let (mut body, starts) = self.thread_body();
        if body.is_empty() {
            body.push(raw("  nothing in this thread yet"));
        }
        Frame {
            top,
            body,
            cur: starts
                .get(self.cursor)
                .copied()
                .filter(|_| self.thread.follow),
            help: true,
            ..Frame::default()
        }
    }

    /// The Delivery screens' pinned rows under a heading.
    fn delivery_top(&self, head: &str) -> Vec<L> {
        let mut top = vec![heading(clip(head, self.w))];
        if !self.dl_why.is_empty() {
            top.extend(lines(
                wrap_rest(&self.in_words(&self.dl_why), self.w, "", "  "),
                FAIL,
            ));
        }
        top.extend(self.flash_lines());
        top
    }

    /// What keeps the selected message back and the keys that move it; `why`
    /// where no field already says it.
    fn way_out_lines(&self, why: bool) -> Vec<L> {
        let Some(way) = self.way_out() else {
            return Vec::new();
        };
        let mut text = Vec::new();
        let entry = self.cursor_entry();
        if let Some(e) = entry.filter(|_| why) {
            text.extend(wrap_rest(&self.entry_why(&e), self.w, "", "  "));
        }
        text.extend(wrap_rest(&way, self.w, "", "  "));
        lines(text, BANNER)
    }

    fn view_delivery(&self) -> Frame {
        let es = self.delivery_shown();
        let mut top = self.delivery_top(&self.delivery_head());
        top.extend(self.way_out_lines(true));
        if es.is_empty() {
            let msg = if self.dl_all {
                "Nothing logged"
            } else {
                "Nothing open · false drops are logged closed; a shows them"
            };
            return Frame {
                top,
                body: vec![L::default(), line(clip(msg, self.w), FAINT)],
                help: true,
                ..Frame::default()
            };
        }
        let room = self.w.saturating_sub(2);
        let items: Vec<_> = es
            .iter()
            .map(|e| {
                let at = self.now();
                // A narrow pane puts the word and the time where they survive.
                let narrow = !e.is_open() && cells(&e.head(at)) > room;
                let line = if narrow {
                    e.short(at)
                } else {
                    e.line_saying(at, &self.entry_why(e))
                };
                item(line, "")
            })
            .collect();
        let mut body = menu(&items, self.cursor, items.len(), self.w);
        for (i, (l, e)) in body.iter_mut().zip(&es).enumerate() {
            let st = match (e.is_open(), e.kind.as_str()) {
                (false, _) => FAINT,
                _ if i == self.cursor => continue,
                (true, "lost") if e.is_lost() => FAIL,
                _ => continue,
            };
            *l = std::mem::take(l).patch_style(st);
            for s in &mut l.spans {
                s.style = st;
            }
        }
        Frame {
            top,
            body,
            cur: Some(self.cursor),
            help: true,
            ..Frame::default()
        }
    }

    fn view_entry(&self) -> Frame {
        let head = format!("Delivery entry {}", self.dl_entry);
        let entry = self.shown_entry();
        let mut top = self.delivery_top(&head);
        top.extend(self.way_out_lines(false));
        Frame {
            top,
            body: entry.map_or_else(Vec::new, |e| {
                let mut why = self.entry_why(e);
                if e.for_chief().is_some() && self.chief_stopped() {
                    why = format!("{} has stopped · {why}", zen_inbox::am::CHIEF_NAME);
                }
                super::delivery::entry_lines(e, &why, self.w, self.now())
            }),
            help: true,
            ..Frame::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_command_breaks_after_a_separator() {
        assert_eq!(wrap_cmd("a  b", 10), ["a  b"]);
        assert_eq!(
            wrap_cmd("run https://example.com/a/very/long/path now", 14),
            ["run", "https://", "example.com/a/", "very/long/path", "now"]
        );
        assert_eq!(wrap_cmd("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        for w in 1..30 {
            let cmd = "aws s3 sync ./dist s3://bucket/app --exclude '*.map,日本語'";
            let got = wrap_cmd(cmd, w);
            assert!(got.iter().all(|l| cells(l) <= w.max(2)), "{w}: {got:?}");
            let same = |s: &str| s.replace(' ', "");
            assert_eq!(same(&got.concat()), same(cmd), "{w}");
        }
    }

    #[test]
    fn a_sha_is_never_cut() {
        let p = ProdAction {
            action: "release".into(),
            repo: "dotfiles".into(),
            branch: "prod".into(),
            sha: "0123456789abcdef0123456789abcdef01234567".into(),
            ..ProdAction::default()
        };
        for w in MIN_WIDTH..60 {
            let got = prod_lines(&p, w, true);
            let at = got.iter().position(|l| l == "sha").unwrap_or(0);
            assert_eq!(got[at + 1..].concat(), p.sha, "{w}");
            assert!(got.iter().all(|l| cells(l) <= w), "{w}");
        }
    }
}
