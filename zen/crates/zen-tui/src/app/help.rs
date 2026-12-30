//! The ? help: a box of key rows over the screen, which stays as it was.

use std::time::Duration;

use super::Screen;
use super::pictures::named;
use crate::line::{BANNER, BOLD, FAINT, L, PLAIN, cells, clip, line, overlay, wrap_rest};
use ratatui::text::{Line, Span};

const TITLE: &str = " keys ";
/// The box is never narrower than this while the pane allows it.
const WIDE: usize = 60;
const TALL: usize = 10;
/// How long a box closed from under the user still takes its keys.
const UNSEEN: Duration = Duration::from_secs(1);

type Row = (&'static str, String);

/// What one screen's help says.
#[derive(Default)]
pub(super) struct Card {
    about: &'static str,
    pub(super) groups: Vec<(&'static str, Vec<Row>)>,
    pub(super) notes: Vec<&'static str>,
}

fn rows(v: &[(&'static str, &str)]) -> Vec<Row> {
    v.iter().map(|(k, d)| (*k, (*d).to_owned())).collect()
}

fn card(
    about: &'static str,
    groups: &[(&'static str, &[(&'static str, &str)])],
    notes: &[&'static str],
) -> Card {
    Card {
        about,
        groups: groups.iter().map(|(h, r)| (*h, rows(r))).collect(),
        notes: notes.to_vec(),
    }
}

const MOVE: (&str, &str) = ("↑↓ j k", "move the › mark");
const COPY: (&str, &str) = ("y", "then a number copies that code block");
const SCROLL: (&str, &str) = ("J K", "scroll");
const HALF_UP: (&str, &str) = ("pgup ^u", "half a page up");
const HALF_DOWN: (&str, &str) = ("pgdn ^d", "half a page down");
const ENDS: (&str, &str) = ("g G", "top and bottom");
const BACK: (&str, &str) = ("esc", "back");
const LEAVE: (&str, &str) = ("esc backspace", "back");
const IDLE: &str = "The restart resumes the same conversation once the session is idle.";
const BRING: (&str, &str) = (
    "B",
    "bring chief back when it has stopped and something waits for it",
);
const WITHDRAWN: &str = "A message its sender withdrew or replaced, or that was returned to its \
     sender, closes by itself and is never resent.";

/// The help of a screen; None where ? is a character or means "no".
fn base(s: Screen) -> Option<Card> {
    Some(match s {
        Screen::List => card(
            "What waits for you, most urgent first.",
            &[
                (
                    "Move and open",
                    &[
                        MOVE,
                        ENDS,
                        SCROLL,
                        (
                            "enter",
                            "open the row under the cursor; on a thread, fold or unfold it; on a \
                             failed or waiting delivery, retry it; on anything waiting for a \
                             stopped chief, bring chief back",
                        ),
                        ("z → ←", "fold a thread"),
                        ("o", "on a thread of more than one item, open its timeline"),
                        ("q esc", "back, or quit"),
                    ],
                ),
                (
                    "Answer and write",
                    &[
                        (
                            "a",
                            "answer a session's asks (on a header offering it, that thread's)",
                        ),
                        ("f", "reply to a note"),
                        ("c", "write to chief (about the thread under the cursor)"),
                        (
                            "m",
                            "mark a note read or unread (a thread: all its notes read)",
                        ),
                        ("M", "mark them all read"),
                        ("T", "move a note to another task"),
                    ],
                ),
                (
                    "Deliveries and agents",
                    &[
                        ("r", "retry a failed delivery"),
                        (
                            "R",
                            "send a failed or waiting answer or reply to chief instead; on the \
                             messages waiting for chief, send them now",
                        ),
                        (
                            "B",
                            "bring chief back when it has stopped and something waits for it; \
                             what waits is then sent",
                        ),
                        (
                            "S",
                            "every agent session, including roles without an open ask",
                        ),
                    ],
                ),
            ],
            &[
                "Failed deliveries come first, then one thread per task (prod first) holding \
                 its asks and notes, notes without a task, then held answers.",
            ],
        ),
        Screen::Thread => card(
            "Everything about this task, oldest first: notes with their replies, decisions \
             with their answers, your messages to chief.",
            &[
                (
                    "Move and open",
                    &[
                        ("tab shift+tab", "move the › mark"),
                        ("↑↓ j k", "scroll"),
                        ("J K", "scroll 3 lines"),
                        ("g G", "jump to the top and end"),
                        ("enter", "open the marked note or open ask"),
                        ("esc q", "back"),
                    ],
                ),
                (
                    "Answer and write",
                    &[
                        ("f", "reply to the marked note (else the newest)"),
                        ("m", "mark the thread's notes read"),
                        ("a", "answer its open asks"),
                        ("c", "write to chief about it"),
                        ("T", "move the marked note to another task"),
                        BRING,
                        COPY,
                    ],
                ),
            ],
            &[],
        ),
        Screen::Yolo => card(
            "Choose Cancel or the YOLO change.",
            &[(
                "",
                &[
                    MOVE,
                    ("enter", "take the marked choice; disabling needs only this"),
                    ("y", "enabling asks for this typed y"),
                    LEAVE,
                ],
            )],
            &[IDLE],
        ),
        Screen::Effort => card(
            "Choose an effort level.",
            &[("", &[MOVE, ("enter", "apply"), ("esc backspace", "cancel")])],
            &[IDLE],
        ),
        Screen::Agents => card(
            "All active and stopped agent sessions, chief and orchestrator first.",
            &[(
                "",
                &[
                    MOVE,
                    (
                        "enter a",
                        "another account profile for the same CLI; the conversation resumes",
                    ),
                    (
                        "p",
                        "another provider; a fresh conversation with an automatic handoff",
                    ),
                    ("y", "change YOLO"),
                    ("m", "change the model"),
                    ("e", "change the effort"),
                    ("x", "cancel a change waiting for idle"),
                    LEAVE,
                ],
            )],
            &[
                "After y, m or e the session restarts on the same conversation once it is idle, \
                 and a change waiting for idle shows on its row (it is lost if this panel \
                 exits).",
            ],
        ),
        Screen::SwitchTools => card(
            "Choose a different provider.",
            &[("", &[MOVE, ("enter", "switch"), LEAVE])],
            &[
                "Nanduti starts a fresh provider conversation and passes the original task and \
                 latest request as handoff context.",
            ],
        ),
        Screen::SwitchProfiles => card(
            "Choose another account profile.",
            &[("", &[MOVE, ("enter", "switch"), LEAVE])],
            &["Nanduti restarts the same CLI and resumes the current conversation."],
        ),
        Screen::Session => card(
            "One session and its open decisions.",
            &[(
                "",
                &[
                    MOVE,
                    ("enter", "take the marked choice"),
                    ("r", "Review all: every open decision on one screen"),
                    ("t", "Talk: open the agent in a popup"),
                    ("S", "change account profile"),
                    ("p", "change provider"),
                    COPY,
                    BACK,
                ],
            )],
            &["Answer walks the questions one by one."],
        ),
        Screen::Full => card(
            "The whole of one question.",
            &[("", &[("↑↓ j k", "scroll"), COPY, ("esc q v", "back")])],
            &[],
        ),
        Screen::All => card(
            "Every open decision of this session.",
            &[(
                "",
                &[
                    MOVE,
                    SCROLL,
                    ("enter", "walk from the marked one"),
                    ("t", "talk to the agent about picked ones"),
                    COPY,
                    BACK,
                ],
            )],
            &[],
        ),
        Screen::Walk => card(
            "One question of this session at a time.",
            &[
                (
                    "Answer",
                    &[
                        MOVE,
                        ("enter", "take the marked choice"),
                        ("a-d", "pick"),
                        ("f", "write free text (never an approval)"),
                        ("s", "skip"),
                        COPY,
                    ],
                ),
                (
                    "Look and move",
                    &[
                        ("t", "talk to the agent"),
                        ("v", "show everything"),
                        ("← shift+tab", "back a question"),
                        ("→", "forward"),
                        ("esc l", "list them all"),
                        ("J K", "scroll the question"),
                    ],
                ),
            ],
            &[
                "Answers are recorded only at Send and kept as drafts across restarts, a \
                 confirmed Approve or Done only while this panel runs.",
                "Approve on a prod ask asks y/N first, and Done on a manual ask asks whether \
                 you ran it.",
            ],
        ),
        Screen::Jump => card(
            "Every decision of this round.",
            &[(
                "",
                &[MOVE, ("enter", "open one on its draft"), ("esc", "go back")],
            )],
            &[
                "○ open, ● drafted, – skipped; changed: review means it was amended after you \
                 drafted it, so it is asked again before Send. Dimmed ones closed meanwhile.",
            ],
        ),
        Screen::Review => card(
            "Your staged answers, before they are sent.",
            &[(
                "",
                &[
                    MOVE,
                    (
                        "enter",
                        "take the marked choice: Send records the staged answers, Cancel keeps \
                         them, unsent",
                    ),
                    (
                        "n",
                        "Send with note: one note to every answer, delivered once",
                    ),
                    ("l", "Change one: list the questions to jump to one"),
                    ("← shift+tab", "go back to the last"),
                    ("esc", "cancel"),
                ],
            )],
            &["After Cancel an Approve or Done is kept only while the panel runs."],
        ),
        Screen::Locked => card(
            "This panel runs inside an agent session, so it cannot answer a prod ask; answer \
             it from the cockpit terminal.",
            &[(
                "",
                &[
                    MOVE,
                    ("enter", "take the marked choice"),
                    ("s", "skip"),
                    ("t", "talk to the agent"),
                    ("v", "show everything"),
                    ("← shift+tab", "back a question"),
                    ("→", "forward"),
                    ("esc l", "list them all"),
                    COPY,
                ],
            )],
            &[],
        ),
        Screen::Note => card(
            "One note from an agent.",
            &[(
                "",
                &[
                    ("enter", "mark it read and go back"),
                    ("m", "toggle read or unread; opening it does not mark it"),
                    (
                        "f",
                        "reply to the sender (as many as you like) and mark it read",
                    ),
                    ("T", "move it to another task"),
                    BRING,
                    ("↑↓ j k J K", "scroll the text"),
                    COPY,
                    ("esc q", "back"),
                ],
            )],
            &[],
        ),
        Screen::Delivery => card(
            "Messages between you and the agents that did not arrive, newest first.",
            &[(
                "",
                &[
                    MOVE,
                    ("enter", "show one in full"),
                    (
                        "r",
                        "resend it to its recipient, else to the one live session with its name",
                    ),
                    (
                        "R",
                        "send it to chief instead, at once: one still queued is taken back \
                         first, and when that fails it is sent anyway and may arrive twice",
                    ),
                    (
                        "f",
                        "forward a closed recipient's message to the receiver the screen names",
                    ),
                    ("x", "dismiss it"),
                    ("a", "show the closed ones, false drops included"),
                    (
                        "B",
                        "bring chief back when it has stopped; a message waiting for it is \
                         then sent",
                    ),
                    ("esc q", "back"),
                ],
            )],
            &[
                "lost: it never reached the agent. held: still waiting after 5 minutes. \
                 refused: turned away when it was sent. unverified: nobody can tell whether \
                 it arrived. waits for chief: sent when chief is back.",
                "An agent's message to a closed session is forwarded by itself; yours stays.",
                WITHDRAWN,
            ],
        ),
        Screen::DeliveryEntry => card(
            "One message that did not arrive.",
            &[(
                "",
                &[
                    (
                        "r",
                        "resend it to its recipient, else to the one live session with its \
                         name; a queued one is left alone",
                    ),
                    (
                        "R",
                        "send it to chief instead, at once: a message still queued is taken \
                         back first and its sender is told; when that fails it is sent anyway \
                         and may arrive twice",
                    ),
                    (
                        "f",
                        "forward a closed recipient's message to the receiver the screen names",
                    ),
                    ("x", "dismiss it"),
                    (
                        "B",
                        "bring chief back when it has stopped; a message waiting for it is \
                         then sent",
                    ),
                    ("↑↓ j k J K", "scroll"),
                    ("esc q", "back"),
                ],
            )],
            &[],
        ),
        _ => return None,
    })
}

impl super::App {
    /// The screen's help as this entry, this item and the text boxes have it.
    pub(super) fn help_card(&self, s: Screen) -> Option<Card> {
        let mut c = base(s)?;
        let delivery = matches!(s, Screen::Delivery | Screen::DeliveryEntry);
        if delivery {
            let gone: &[&str] = if self.no_dismiss(s) {
                &["r", "R", "f", "x"]
            } else if self.no_resend(s) {
                &["r", "R", "f"]
            } else {
                &[]
            };
            let stopped = self.chief_stopped();
            for (_, rows) in &mut c.groups {
                rows.retain(|(k, _)| {
                    !gone.contains(k) && (stopped || *k != "B" || gone.is_empty())
                });
            }
            if !gone.is_empty() && s == Screen::DeliveryEntry && self.no_dismiss(s) {
                c.about = "This entry is closed: nothing is left to do.";
            }
            if !gone.is_empty() && s == Screen::Delivery {
                c.notes = vec![WITHDRAWN];
            }
        }
        if self.has_pictures(s)
            && let Some(t) = self.open_target()
        {
            let text = if t.of > 1 {
                format!(
                    "open the pictures of the newest item that has some ({})",
                    named(&t.item.owner)
                )
            } else {
                "open this item's pictures in the browser".into()
            };
            if let Some((_, first)) = c.groups.first_mut() {
                match first.iter_mut().find(|(k, _)| *k == "o") {
                    Some((_, was)) => *was = format!("{text}; else {was}"),
                    None => first.push(("o", text)),
                }
            }
        }
        // Every screen scrolls and jumps once it is longer than the pane.
        let has = |k: &str| {
            let all = c.groups.iter().flat_map(|(_, r)| r);
            all.flat_map(|(k, _)| k.split(' ')).any(|x| x == k)
        };
        let more: Vec<(&str, &str)> = [SCROLL, HALF_UP, HALF_DOWN, ENDS]
            .into_iter()
            .filter(|(k, _)| !k.split(' ').all(has))
            .collect();
        let scrolls = |r: &[Row]| r.iter().any(|(k, _)| k.split(' ').any(|k| k == "J"));
        let at = c.groups.iter().position(|(_, r)| scrolls(r)).unwrap_or(0);
        if let Some((_, with)) = c.groups.get_mut(at) {
            // Beside the screen's other keys, ahead of the one that leaves it.
            let end = with
                .iter()
                .position(|(k, _)| k.starts_with("esc") || *k == "q esc");
            let end = end.unwrap_or(with.len());
            with.splice(end..end, rows(&more));
        }
        let boxes = matches!(
            s,
            Screen::List
                | Screen::Thread
                | Screen::Session
                | Screen::Walk
                | Screen::Review
                | Screen::All
                | Screen::Note
                | Screen::Agents
        );
        if boxes && self.registers.is_some() {
            c.groups.push((
                "In a text box (vim keys)",
                rows(&[
                    ("esc", "to normal mode; again to leave"),
                    ("ctrl+d", "send"),
                    ("ctrl+g", "open the text in your editor"),
                    (
                        "enter",
                        "save, in the refile and model fields, where dropping a change takes \
                         one more esc",
                    ),
                ]),
            ));
        }
        c.groups.push(("", rows(&[("? q esc", "close this help")])));
        Some(c)
    }

    /// Whether ? opens a box on the screen.
    pub(super) fn has_help(&self) -> bool {
        let f = self.frame();
        let (w, h) = self.help_size();
        w >= 8 && h >= 3 && f.help && base(f.s.unwrap_or(self.scr)).is_some()
    }

    /// Whether a key was for a box that has just gone: it must not act on the
    /// screen under it.
    pub(super) fn meant_for_help(&mut self, k: &str) -> bool {
        let Some((by, at)) = &self.help_shut else {
            return false;
        };
        let now = (self.mono)();
        let since = now.duration_since(*at);
        if by.is_empty() {
            let boxed = matches!(
                k,
                "q" | "esc" | "?" | "up" | "down" | "j" | "k" | "space" | "pgup" | "pgdown"
            );
            if since < UNSEEN {
                return boxed;
            }
        } else if by == k && since < super::REPEAT {
            // Held down: each repeat starts the wait again.
            self.help_shut = Some((k.to_owned(), now));
            return true;
        }
        self.help_shut = None;
        false
    }

    /// The box's width and height in a pane.
    fn help_size(&self) -> (usize, usize) {
        let w = (self.w * 4 / 5).max(self.w.saturating_sub(2).min(WIDE));
        let h = (self.h * 4 / 5).max(self.h.min(TALL));
        (w.min(self.w), h.min(self.h))
    }

    fn help_body(&self, width: usize) -> Vec<L> {
        let f = self.frame();
        self.help_card(f.s.unwrap_or(self.scr))
            .map_or_else(Vec::new, |c| card_lines(&c, width))
    }

    /// The most the box scrolls, and the rows it shows at once.
    fn help_room(&self) -> (usize, usize) {
        let (w, h) = self.help_size();
        let shown = h.saturating_sub(2);
        let n = self.help_body(w.saturating_sub(4)).len();
        (n.saturating_sub(shown), shown)
    }

    /// The only keys that act while the box is up.
    pub(super) fn key_help(&mut self, k: &str) {
        let (max, shown) = self.help_room();
        let at = self.help_scroll.min(max);
        let page = shown.max(1);
        self.help_scroll = match k {
            "q" | "esc" | "?" => {
                self.show_help = false;
                0
            }
            "up" | "k" => at.saturating_sub(1),
            "down" | "j" => (at + 1).min(max),
            "pgup" => at.saturating_sub(page),
            "pgdown" | "space" => (at + page).min(max),
            _ => at,
        };
    }

    pub(super) fn scroll_help(&mut self, n: isize) {
        let (max, _) = self.help_room();
        self.help_scroll = self.help_scroll.min(max).saturating_add_signed(n).min(max);
    }

    /// Draws the box over the pane's rows.
    pub(super) fn draw_help(&self, out: &mut Vec<L>) {
        let (w, h) = self.help_size();
        if !self.show_help || !self.has_help() {
            return;
        }
        let inner = w - 4;
        let body = self.help_body(inner);
        let shown = h - 2;
        let at = self.help_scroll.min(body.len().saturating_sub(shown));
        let below = body.len().saturating_sub(at + shown);
        let count = |arrow: &str, n: usize| match n {
            0 => String::new(),
            n => format!(" {arrow} {n} more "),
        };
        let hint = if body.len() > shown {
            " esc close · ↑↓ scroll "
        } else {
            " esc close "
        };
        let mut boxed = vec![edge("┌", "┐", TITLE, &count("↑", at), w)];
        let mut body = body;
        let mut rows = body.split_off(at).into_iter();
        for _ in 0..shown {
            let l = rows.next().unwrap_or_default();
            let pad = inner.saturating_sub(l.width());
            let mut spans = vec![Span::raw("│ ")];
            spans.extend(l.spans);
            spans.push(Span::raw(format!("{} │", " ".repeat(pad))));
            boxed.push(Line::from(spans));
        }
        boxed.push(edge("└", "┘", hint, &count("↓", below), w));
        let (x, y) = ((self.w - w) / 2, (self.h - h) / 2);
        if out.len() < y + h {
            out.resize(y + h, L::default());
        }
        for (row, l) in out[y..].iter_mut().zip(boxed) {
            *row = overlay(std::mem::take(row), l, x, w);
        }
    }
}

/// A border row with `left` after its corner and `right` before the other.
fn edge(a: &str, b: &str, left: &str, right: &str, w: usize) -> L {
    let room = w.saturating_sub(4);
    let left = clip(left, room);
    let right = if cells(&left) + cells(right) <= room {
        right
    } else {
        ""
    };
    let fill = "─".repeat(room - cells(&left) - cells(right));
    Line::from(vec![
        Span::raw(format!("{a}─")),
        Span::styled(left, BOLD),
        Span::raw(fill),
        Span::styled(right.to_owned(), FAINT),
        Span::raw(format!("─{b}")),
    ])
}

/// The card wrapped to `w` cells: the short line, one row per key, the notes.
fn card_lines(c: &Card, w: usize) -> Vec<L> {
    let wrapped = |s: &str, st| {
        wrap_rest(s, w, "", "")
            .into_iter()
            .map(move |l| line(l, st))
    };
    let mut out: Vec<L> = wrapped(c.about, PLAIN).collect();
    let all = c.groups.iter().flat_map(|(_, r)| r);
    // A column of keys, as wide as the widest that leaves room for the words.
    let col = all
        .map(|(k, _)| cells(k))
        .filter(|n| *n <= 13)
        .max()
        .unwrap_or_default();
    for (head, rows) in &c.groups {
        if rows.is_empty() {
            continue;
        }
        out.push(L::default());
        if !head.is_empty() {
            out.extend(wrapped(head, BANNER));
        }
        for (key, what) in rows {
            let beside = cells(key) <= col && w >= col + 2 + 18;
            let indent = if beside { col + 2 } else { 2 };
            let words = wrap_rest(what, w.saturating_sub(indent), "", "");
            let mut words = words.into_iter();
            let mut first = vec![Span::styled((*key).to_owned(), BOLD)];
            if beside {
                first.push(Span::raw(" ".repeat(indent - cells(key))));
                first.extend(words.next().map(Span::raw));
            }
            out.push(Line::from(first));
            out.extend(words.map(|l| line(format!("{}{l}", " ".repeat(indent)), PLAIN)));
        }
    }
    if !c.notes.is_empty() {
        out.push(L::default());
    }
    for n in &c.notes {
        let note = wrap_rest(&format!("• {n}"), w, "", "  ");
        out.extend(note.into_iter().map(|l| line(l, FAINT)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_help_names_the_command_line_program() {
        use Screen::*;
        for s in [
            List,
            Agents,
            Yolo,
            Effort,
            SwitchTools,
            SwitchProfiles,
            Session,
            All,
            Walk,
            Full,
            Jump,
            Review,
            Locked,
            Note,
            Thread,
            Delivery,
            DeliveryEntry,
        ] {
            let text = base(s).map(|c| card_lines(&c, 80));
            let text = text.unwrap_or_default();
            assert!(!text.is_empty(), "{s:?}");
            for l in &text {
                let l = crate::line::text_of(l);
                assert!(!l.contains("agent-manager"), "{s:?}: {l}");
            }
        }
    }
}
