//! The Delivery screen: agent-manager's lost, held and refused messages.

use std::cmp::Reverse;

use chrono::Duration;
use zen_inbox::delivery::{self, Entry, ScanReport, Shut, clock};
use zen_inbox::store::{age, parse_stamp};

use super::list::{Group, ListRow, Target};
use super::{App, FULL_SCAN_EVERY, Msg, Screen, Snap, since};
use crate::line::{BANNER, FAIL, L, PLAIN, clip, lines, wrap_rest};
use crate::view::{Now, plural};

#[derive(Clone)]
enum Act {
    Dismiss,
    Resend,
    ToChief,
    /// To the (id, name) the screen named.
    Forward(String, String),
}

impl App {
    /// Copies agent-manager's delivery problems into the log, well inside its
    /// ~12 h row window.
    pub(super) fn scan_delivery(&mut self) {
        self.dl_scanning = true;
        let now = self.now();
        self.dl_at = Some(now);
        // A day now and then, for calls that were logged late.
        let full = since(self.dl_full_at, now) >= FULL_SCAN_EVERY;
        if full {
            self.dl_full_at = Some(now);
        }
        let back = if full {
            Duration::days(1)
        } else {
            Duration::minutes(15)
        };
        self.cmd(move |c| {
            let rep = c.inbox().and_then(|ib| delivery::scan_back(&ib, back));
            Some(Msg::Scanned(rep.map_err(|e| e.msg)))
        });
    }

    /// Keeps why state.db could not be read for the Delivery screen, rather
    /// than flashing it every minute.
    pub(super) fn on_scanned(&mut self, r: Result<ScanReport, String>) {
        self.dl_scanning = false;
        if r.is_err() {
            self.dl_full_at = None;
        }
        self.dl_why = match r {
            Err(e) => e,
            Ok(rep) if rep.unavailable.is_empty() => String::new(),
            Ok(rep) => format!("unavailable: {}", rep.unavailable),
        };
    }

    fn open_delivery(&self) -> Vec<&Entry> {
        self.snap.delivery.iter().filter(|e| e.is_open()).collect()
    }

    /// The entries the screen lists: the closed ones too after a, and always
    /// the selected one that closed by itself, in the place it had.
    pub(super) fn delivery_shown(&self) -> Vec<&Entry> {
        let held = self.dl_sel.filter(|(_, open)| *open).map(|(id, _)| id);
        let stays = |e: &Entry| e.is_open() || Some(e.id) == held;
        let mut shown: Vec<&Entry> = self
            .snap
            .delivery
            .iter()
            .filter(|e| self.dl_all || stays(e))
            .collect();
        shown.sort_by_key(|e| (!stays(e), Reverse(e.id)));
        shown
    }

    /// Keeps the cursor on the selected message after anything that may have
    /// reordered the rows; `moved` when the user chose another row.
    pub(super) fn sync_delivery(&mut self, moved: bool) {
        match self.scr {
            Screen::Delivery => {}
            Screen::DeliveryEntry | Screen::ToChiefConfirm => return,
            _ => {
                self.dl_sel = None;
                return;
            }
        }
        let find = |app: &Self, id| app.delivery_shown().iter().position(|e| e.id == id);
        if !moved
            && let Some((id, _)) = self.dl_sel
            && let Some(at) = find(self, id)
        {
            self.cursor = at;
            return;
        }
        self.clamp_cursor();
        let chosen = self
            .delivery_shown()
            .get(self.cursor)
            .map(|e| (e.id, e.is_open()));
        self.dl_sel = chosen;
        if let Some(at) = chosen.and_then(|(id, _)| find(self, id)) {
            self.cursor = at;
        }
    }

    /// How many messages wait lost, as words; "" for none.
    pub(super) fn lost_words(&self) -> String {
        match self
            .open_delivery()
            .iter()
            .filter(|e| e.kind == "lost")
            .count()
        {
            0 => String::new(),
            n => plural(n, "lost message"),
        }
    }

    /// What y does on the confirm R opens, then the message itself.
    pub(super) fn to_chief_text(&self) -> (String, String) {
        let Some((e, _)) = &self.dl_ask else {
            return Default::default();
        };
        let to = e.recipient();
        let what = if e.kind == "held" {
            format!(
                "Takes message {} from {} back from {to}, sends it to chief and tells {}. If nanduti \
                 already started typing it, nothing is sent.",
                e.source_id, e.sender, e.sender
            )
        } else {
            format!(
                "Sends chief a copy of the message from {} to {to}. If it is still queued for {to}, it \
                 is taken back first.",
                e.sender
            )
        };
        (
            format!("{what} Press y to send; any other key goes back."),
            e.body.clone(),
        )
    }

    pub(super) fn key_to_chief(&mut self, k: &str) {
        let Some((e, from)) = self.dl_ask.take() else {
            self.scr = Screen::Delivery;
            return;
        };
        self.scr = from;
        self.scroll = 0;
        if k == "y" {
            self.act(&e, Act::ToChief);
        }
    }

    /// The cockpit's row, shown while an entry is open or closed today; red when
    /// one is lost.
    pub(super) fn delivery_row(&self, room: usize) -> Option<ListRow> {
        let open = self.open_delivery();
        let closed = self.snap.dl_closed;
        if open.is_empty() && closed == 0 {
            return None;
        }
        let lost = open.iter().filter(|e| e.kind == "lost").count();
        let mut label = format!("Delivery · {} open", open.len());
        if lost > 0 {
            label += &format!(" · {lost} lost");
        }
        if open.is_empty() {
            label += &format!(" · {closed} closed today");
        }
        Some(ListRow {
            target: Target::Delivery,
            label: clip(&label, room),
            group: Group::Inbox,
            style: match (lost, open.len()) {
                (0, 0) => PLAIN,
                (0, _) => BANNER,
                _ => FAIL,
            },
            lead: None,
            indent: 0,
        })
    }

    pub(super) fn shown_entry(&self) -> Option<&Entry> {
        self.snap.delivery.iter().find(|e| e.id == self.dl_entry)
    }

    /// The entry a key acts on: the one shown, else the one under the cursor.
    pub(super) fn cursor_entry(&self) -> Option<Entry> {
        if self.scr == Screen::DeliveryEntry {
            return self.shown_entry().cloned();
        }
        self.delivery_shown().get(self.cursor).copied().cloned()
    }

    /// What is known of an entry whose recipient is closed.
    pub(super) fn shut_of(&self, e: &Entry) -> Option<&Shut> {
        self.snap.shut.get(&e.id).filter(|_| e.is_open())
    }

    /// The keys that get a closed recipient's message somewhere, naming where.
    pub(super) fn way_out(&self) -> Option<String> {
        let e = self.cursor_entry()?;
        Some(match &self.shut_of(&e)?.to {
            Some((_, name)) => format!("f forwards it to {name} · x dismisses it"),
            None => "Nobody live can take it · x dismisses it".into(),
        })
    }

    fn act(&mut self, e: &Entry, act: Act) {
        let id = e.id;
        self.busy = match &act {
            Act::Dismiss => format!("Dismissing entry {id}…"),
            Act::Resend => format!("Resending to {}…", e.recipient()),
            Act::ToChief => format!("Sending entry {id} to chief…"),
            Act::Forward(_, name) => format!("Forwarding entry {id} to {name}…"),
        };
        let w = self.watch();
        self.cmd(move |c| {
            let done = c.inbox().and_then(|ib| match act {
                Act::Dismiss => delivery::dismiss(&ib, id).map(|_| format!("dismissed entry {id}")),
                Act::Resend => delivery::resend(&ib, id, false).map(|(_, text)| text),
                Act::ToChief => delivery::resend(&ib, id, true).map(|(_, text)| text),
                Act::Forward(to, _) => delivery::forward(&ib, id, &to),
            });
            let ok = done.is_ok();
            Some(Msg::DeliveryDone {
                flash: done.unwrap_or_else(|e| e.msg),
                ok,
                snap: c.load(&w),
            })
        });
    }

    pub(super) fn on_delivery_done(&mut self, flash: String, ok: bool, snap: Snap) {
        self.busy.clear();
        self.take(snap);
        // What the user closed leaves; what a refusal closed stays to be read.
        if ok {
            self.dl_sel = None;
            if self.scr == Screen::DeliveryEntry
                && !self
                    .shown_entry()
                    .is_some_and(|e| e.is_open() || self.dl_all)
            {
                self.scr = Screen::Delivery;
            }
        }
        self.cursor = self
            .cursor
            .min(self.delivery_shown().len().saturating_sub(1));
        self.say(flash, ok);
    }

    pub(super) fn key_delivery(&mut self, k: &str) {
        match k {
            "esc" | "q" if self.scr == Screen::DeliveryEntry => {
                self.scr = Screen::Delivery;
                self.hush();
            }
            "esc" | "q" => {
                self.scr = Screen::List;
                self.hush();
                self.focus(Target::Delivery);
            }
            "enter" if self.scr == Screen::Delivery => {
                if let Some(e) = self.cursor_entry() {
                    self.dl_entry = e.id;
                    self.scr = Screen::DeliveryEntry;
                    self.hush();
                }
            }
            "a" => {
                self.dl_all = !self.dl_all;
            }
            "r" | "R" => {
                let Some(e) = self.cursor_entry() else {
                    return;
                };
                if !e.is_open() {
                    let why = e.how_closed(self.now());
                    self.say(why, false);
                    return;
                }
                if e.body.is_empty() {
                    self.say(format!("nothing to resend for entry {}", e.id), false);
                    return;
                }
                if k == "r" && self.shut_of(&e).is_some() {
                    let way = self.way_out().unwrap_or_default();
                    let why = format!(
                        "{} is closed: a resend cannot reach it · {way}",
                        e.recipient()
                    );
                    self.say(why, false);
                    return;
                }
                if k == "R" {
                    self.dl_ask = Some((e, self.scr));
                    self.scr = Screen::ToChiefConfirm;
                    self.scroll = 0;
                    self.hush();
                } else {
                    self.act(&e, Act::Resend);
                }
            }
            "f" => {
                let Some(e) = self.cursor_entry().filter(Entry::is_open) else {
                    return;
                };
                match self.shut_of(&e).map(|s| s.to.clone()) {
                    Some(Some((id, name))) => self.act(&e, Act::Forward(id, name)),
                    Some(None) => self.say("nobody live can take it; x dismisses it", false),
                    None => self.say("f forwards a message whose recipient is closed", false),
                }
            }
            "x" => {
                if let Some(e) = self.cursor_entry().filter(Entry::is_open) {
                    self.act(&e, Act::Dismiss);
                }
            }
            _ => {}
        }
    }

    pub(super) fn delivery_head(&self) -> String {
        let drops = usize::try_from(self.snap.false_week).unwrap_or(0);
        let mut head = format!(
            "Delivery · {} open · {} this week",
            self.open_delivery().len(),
            plural(drops, "false drop")
        );
        if self.dl_all {
            head += " · closed shown";
        }
        head
    }
}

/// Why a closed recipient's entry is stuck, in plain words.
pub(super) fn shut_why(e: &Entry, s: &Shut) -> String {
    let what = if s.words.is_empty() {
        "this message".into()
    } else {
        format!("your {}", s.words)
    };
    let mut why = format!("{} is closed, so {what} can't reach it", e.recipient());
    // What the last automatic try left after the scan's own reason.
    if let Some(tried) = e.reason.splitn(3, "; ").nth(2) {
        why += &format!("; {tried}");
    }
    why
}

/// One entry's fields, then its body.
pub(super) fn entry_lines(e: &Entry, shut: Option<&Shut>, width: usize, at: Now) -> Vec<L> {
    let mut out: Vec<String> = Vec::new();
    let mut field = |k: &str, v: &str| {
        out.extend(wrap_rest(
            &format!("{k:<10}{v}"),
            width,
            "",
            &" ".repeat(10),
        ));
    };
    field("kind", &e.kind_text());
    if e.is_open() {
        field("state", &e.state);
    } else {
        field("closed", &e.how_closed(at));
    }
    field("from", &e.sender);
    field("to", e.recipient());
    let sent = parse_stamp(e.when()).map_or_else(|| e.when().into(), |t| clock(t, at));
    field("sent", &format!("{sent} ({} ago)", age(e.when(), at)));
    // Only these sources' ids are message numbers.
    if ["am_inbox", "status_poll"].contains(&e.source.as_str()) {
        field("message", &e.source_id);
    }
    if let Some(s) = shut {
        field("reason", &shut_why(e, s));
    } else if e.is_open() && !e.reason.is_empty() {
        field("reason", &e.reason);
    }
    out.push(String::new());
    if e.body.is_empty() {
        out.push("(no body kept)".into());
    } else {
        out.extend(wrap_rest(&e.body, width, "", ""));
    }
    lines(out, PLAIN)
}
