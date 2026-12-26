//! `ask --after`: an ask stays blocked, which every reader of open asks skips,
//! until the ask it waits for (its step) has run.

use zen_flowdb::rusqlite::params;

use super::approval::{HOURS, PUSH, approval_ended, has_run, past_hours};
use super::ask::under_warnings;
use super::attach;
use super::send::{Outgoing, answer_target};
use super::store::{
    ANSWER_NOTE, Decision, Inbox, KIND_AGENT_RUNS, KIND_MANUAL, Result, err, stamp,
};
use super::text::{clip, plain};

pub const BLOCKED: &str = "blocked";
const NAME_WIDTH: usize = 70;

/// Where a step stands for the asks that wait for it.
#[derive(Debug, PartialEq)]
pub enum Step {
    Ran,
    Waits,
    /// Approved long ago, and its asker has not reported the run.
    Unreported {
        id: String,
        /// Who can report it.
        asker: String,
        why: String,
    },
    Never {
        why: String,
        /// The ask that took the step's place, "" for none.
        instead: String,
    },
}

/// Why a blocked ask does not open, and what its asker can do.
pub struct Stuck {
    /// What `after_told` holds once the asker has heard this.
    mark: String,
    pub never: bool,
    pub why: String,
    pub advice: String,
}

/// What came of telling an asker; `failed` when it does not know yet.
#[derive(Debug)]
pub struct Told {
    pub text: String,
    pub failed: bool,
}

fn never(why: String) -> Step {
    Step::Never {
        why,
        instead: String::new(),
    }
}

/// An ask as a sentence names it: never the id alone.
fn named(d: &Decision) -> String {
    format!("{} \"{}\"", d.id, title(&d.question))
}

/// A question as one short line.
fn title(question: &str) -> String {
    let words: Vec<&str> = question.split_whitespace().collect();
    clip(&plain(&words.join(" ")), NAME_WIDTH)
}

/// How an answered ask was answered, for a sentence that names it.
fn said(d: &Decision) -> String {
    match d.answer_kind.as_str() {
        "pick" => format!("answered \"{}\"", d.option_text(&d.answer_option)),
        "talk" => "settled in talk".into(),
        ANSWER_NOTE => "closed by a note".into(),
        _ => "answered in words".into(),
    }
}

/// Whether the user approved an --agent-runs ask.
pub(crate) fn agent_may_run(d: &Decision) -> bool {
    d.answer_kind == "pick" && approves(d.option_text(&d.answer_option))
}

fn approves(option: &str) -> bool {
    option.trim_start().to_lowercase().starts_with("approve")
}

/// Where an answered step stands.
fn answered(d: &Decision) -> Step {
    let refused = || never(format!("{} was {}", named(d), said(d)));
    if let Some(p) = &d.prod {
        return if d.answer_kind != "pick" || d.option_text(&d.answer_option) != "Approve" {
            refused()
        } else if has_run(p) {
            Step::Ran
        } else {
            match approval_ended(d, p) {
                why if why.is_empty() => Step::Waits,
                why => never(format!("{} did not run: {why}", named(d))),
            }
        };
    }
    match d.kind.as_str() {
        KIND_MANUAL if d.answer_kind == "pick" && d.manual_done(&d.answer_option) => Step::Ran,
        KIND_MANUAL => refused(),
        KIND_AGENT_RUNS if !d.ran_at.is_empty() || d.user_ran() => Step::Ran,
        KIND_AGENT_RUNS if agent_may_run(d) && past_hours(&d.answered_at) => Step::Unreported {
            id: d.id.clone(),
            asker: d.session_name.clone(),
            why: format!(
                "{} was approved {HOURS} h ago and nobody reported that it ran",
                named(d)
            ),
        },
        KIND_AGENT_RUNS if agent_may_run(d) => Step::Waits,
        KIND_AGENT_RUNS => refused(),
        _ => Step::Ran,
    }
}

/// What the user reads on an ask that a prod step opened: an approval is used
/// before its action ends, well or not.
fn unchecked(step: &Decision) -> String {
    format!(
        "After {} \"{}\": approval used, result not checked",
        step.id,
        title(&step.question).trim_end_matches('?')
    )
}

impl Inbox {
    /// Where the ask `id` stands as a step.
    pub fn step(&self, id: &str) -> Result<Step> {
        self.step_from(id, &mut Vec::new())
    }

    fn step_from(&self, id: &str, seen: &mut Vec<String>) -> Result<Step> {
        let Some(d) = self.select_any("id = ?1", [id])?.into_iter().next() else {
            return Ok(never(format!("{id} is gone")));
        };
        if seen.contains(&d.id) {
            return Ok(never(format!("{} waits for itself", named(&d))));
        }
        seen.push(d.id.clone());
        if !d.replaced_by.is_empty() {
            let new = self.last_replacement(&d)?;
            return Ok(Step::Never {
                why: format!("{} was replaced by {}", named(&d), named(&new)),
                instead: new.id,
            });
        }
        Ok(match d.status.as_str() {
            "withdrawn" => never(format!("{} was withdrawn", named(&d))),
            "answered" => answered(&d),
            BLOCKED => match self.step_from(&d.after_id, seen)? {
                Step::Never { why, .. } => never(format!("{why}, so {} never opens", named(&d))),
                late @ Step::Unreported { .. } => late,
                _ => Step::Waits,
            },
            _ if d.kind == KIND_AGENT_RUNS && !d.options.iter().any(|(_, t)| approves(t)) => never(
                format!("{} has no option that starts with Approve", named(&d)),
            ),
            _ => Step::Waits,
        })
    }

    fn last_replacement(&self, d: &Decision) -> Result<Decision> {
        let mut last = d.clone();
        let mut seen = Vec::new();
        while !last.replaced_by.is_empty() && !seen.contains(&last.id) {
            let next = self.select_any("id = ?1", [&last.replaced_by])?;
            seen.push(last.id.clone());
            let Some(next) = next.into_iter().next() else {
                break;
            };
            last = next;
        }
        Ok(last)
    }

    /// Whether an ask filed `--after id` starts blocked. Refuses an unknown
    /// step and one that can never run.
    pub(crate) fn must_wait(&self, id: &str) -> Result<bool> {
        if id.is_empty() {
            return Ok(false);
        }
        self.get(id)?;
        match self.step(id)? {
            Step::Ran => Ok(false),
            Step::Waits | Step::Unreported { .. } => Ok(true),
            Step::Never { why, instead } if instead.is_empty() => {
                err(1, format!("--after {id} would never open: {why}"))
            }
            Step::Never { why, instead } => err(1, format!("{why}; use --after {instead}")),
        }
    }

    /// Opens every blocked ask whose step has run, inside the caller's
    /// transaction: the one that made the step run.
    pub(crate) fn open_ready(&self) -> Result<Vec<String>> {
        let mut opened = Vec::new();
        for d in self.blocked()? {
            if self.step(&d.after_id)? == Step::Ran {
                self.open_blocked(&d)?;
                opened.push(d.id);
            }
        }
        Ok(opened)
    }

    /// The asks that wait for a step, in ID order.
    pub fn blocked(&self) -> Result<Vec<Decision>> {
        self.select("status = ?1", [BLOCKED])
    }

    /// `created_at` moves too: ages and the thread's order are what the user saw.
    fn open_blocked(&self, d: &Decision) -> Result<()> {
        self.exec(
            "UPDATE decisions SET status = 'open', created_at = ?1, updated_at = ?1, \
             rev = rev + 1 WHERE id = ?2",
            params![stamp(), d.id],
        )?;
        self.forget_hidden(&d.id)?;
        let mut d = d.clone();
        let step = self.select_any("id = ?1", [&d.after_id])?;
        if let Some(step) = step.first().filter(|s| s.prod.is_some()) {
            d.context = under_warnings(&d, &unchecked(step));
            self.exec(
                "UPDATE decisions SET context = ?1 WHERE id = ?2",
                [&d.context, &d.id],
            )?;
        }
        let d = &d;
        let Some(p) = d.prod.as_ref().filter(|p| p.action == PUSH) else {
            return Ok(());
        };
        let mut open = self.open_pushes(p)?;
        open.retain(|o| o.id != d.id);
        // A push ask filed while this one was hidden is for a newer commit.
        for o in &open {
            let same = o.prod.as_ref().is_some_and(|o| o.sha == p.sha);
            if !same && self.filed_after(&o.id, &d.id)? {
                self.close_replaced(&d.id, &o.id)?;
                return self.queue_replaced(&o.id, d);
            }
        }
        let mut added = Vec::new();
        let done = self.take_over(d, &open, &mut added);
        if done.is_err() {
            attach::remove_copies(&added);
        }
        done?;
        open.iter().try_for_each(|o| self.queue_replaced(&d.id, o))
    }

    fn queue_replaced(&self, new: &str, old: &Decision) -> Result<()> {
        let new = self.get(new)?;
        self.replaced.borrow_mut().push((new, old.clone()));
        Ok(())
    }

    fn filed_after(&self, a: &str, b: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT (SELECT rowid FROM decisions WHERE id = ?1) > \
             (SELECT rowid FROM decisions WHERE id = ?2)",
            [a, b],
            |r| r.get(0),
        )?)
    }

    /// Records that the asker ran an approved --agent-runs step. Returns the
    /// asks that opened and still are, None when it already counted as run.
    pub fn ran(&self, id: &str) -> Result<Option<Vec<String>>> {
        let d = self.get(id)?;
        if d.prod.is_some() {
            return err(
                1,
                format!(
                    "{id} is a prod ask: ran does not apply to it. Its run is recorded by itself \
                     when its approval is used"
                ),
            );
        }
        if d.kind != KIND_AGENT_RUNS {
            return err(1, format!("{id} is not an --agent-runs ask"));
        }
        if !self.is_asker(&d) {
            return err(
                1,
                format!(
                    "{id} belongs to {} ({}); only its asker reports the run",
                    d.session_name, d.session_id
                ),
            );
        }
        self.immediate(|ib| {
            let d = ib.get(id)?;
            if d.status == "open" {
                return err(
                    1,
                    format!(
                        "{id} is not answered yet. End your turn: the answer arrives as a \
                         message. If it approves, run the step, then call zen-inbox ran {id}"
                    ),
                );
            }
            if d.status == BLOCKED {
                return err(1, ib.nothing_to_run(&d)?);
            }
            if d.status != "answered" {
                return err(1, format!("{id} is {}", d.state()));
            }
            if !d.ran_at.is_empty() || d.user_ran() {
                return Ok(None);
            }
            if !agent_may_run(&d) {
                return err(1, format!("{id} was {}, not approved", said(&d)));
            }
            ib.exec(
                "UPDATE decisions SET ran_at = ?1, updated_at = ?1, rev = rev + 1 WHERE id = ?2",
                params![stamp(), id],
            )?;
            let mut opened = ib.open_ready()?;
            // A push ask may have closed again, replaced by a newer one.
            let open = ib.select("status = 'open'", [])?;
            opened.retain(|id| open.iter().any(|d| d.id == *id));
            Ok(Some(opened))
        })
    }

    /// What `ran` says of an ask that is still hidden.
    fn nothing_to_run(&self, d: &Decision) -> Result<String> {
        let stuck = self.stuck(d)?;
        if let Some(s) = stuck.as_ref().filter(|s| s.never) {
            return Ok(format!(
                "{} has nothing to run: it never opens, because {}. {}",
                d.id, s.why, s.advice
            ));
        }
        let mut text = format!(
            "{0} has nothing to run yet: it is hidden until {1} \"{2}\" has run, and only \
             then is it asked. End your turn: the answer arrives as a message. If it approves, \
             run the step, then call zen-inbox ran {0}",
            d.id,
            d.after_id,
            title(&d.after_question)
        );
        if let Some(s) = stuck {
            text += &format!(". Now: {}. {}", s.why, s.advice);
        }
        Ok(text)
    }

    /// Whether this process is the asking session, or the one its answers
    /// reach now that the asker is gone.
    fn is_asker(&self, d: &Decision) -> bool {
        if self.self_id.is_empty() || self.self_id == d.session_id {
            return !self.self_id.is_empty();
        }
        let sessions = self.am.sessions();
        sessions.is_some()
            && answer_target(&sessions, &d.session_id, &d.session_name).id == self.self_id
    }

    // ------------------------------------------------------------ telling --

    /// Why the blocked ask `d` stays shut; None while it may still open.
    pub fn stuck(&self, d: &Decision) -> Result<Option<Stuck>> {
        Ok(match self.step(&d.after_id)? {
            Step::Ran | Step::Waits => None,
            Step::Unreported { id, asker, why } => Some(Stuck {
                mark: format!("unreported {id}"),
                never: false,
                advice: format!(
                    "If it ran, {asker} calls zen-inbox ran {id}. If it has not run yet, leave \
                     it: ran still opens {0}. If nobody can run it, withdraw {0} and file it \
                     again without --after",
                    d.id
                ),
                why,
            }),
            Step::Never { why, instead } => {
                let again = if instead.is_empty() {
                    String::new()
                } else {
                    format!(" with --after {instead}")
                };
                Some(Stuck {
                    mark: "never".into(),
                    never: true,
                    advice: format!(
                        "Withdraw {0}; if it is still needed, file it again{again}",
                        d.id
                    ),
                    why,
                })
            }
        })
    }

    /// Whether a blocked ask can open, or its asker has yet to hear why not.
    pub fn blocked_due(&self) -> Result<bool> {
        for d in self.blocked()? {
            if self.step(&d.after_id)? == Step::Ran
                || self.stuck(&d)?.is_some_and(|s| s.mark != d.after_told)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `id` is still blocked for the reason its asker was last told.
    fn stuck_as(&self, id: &str, mark: &str) -> Result<bool> {
        let d = self.get(id)?;
        Ok(d.status == BLOCKED
            && d.after_told == mark
            && self.stuck(&d)?.is_some_and(|s| s.mark == mark))
    }

    /// Tells the asker of each blocked ask that stays shut, once per reason, and
    /// of each push ask an opened one replaced. Runs after the commit. Returns
    /// lines for this process: its own asks, and who could not be told.
    pub fn tell_waiting(&self) -> Vec<Told> {
        let mut lines = Vec::new();
        for (new, old) in self.replaced.take() {
            lines.extend(self.tell_swapped(&new, &[old], true));
        }
        if let Err(e) = self.tell_stuck(&mut lines) {
            lines.push(Told {
                text: e.msg,
                failed: true,
            });
        }
        lines
    }

    fn tell_stuck(&self, lines: &mut Vec<Told>) -> Result<()> {
        let mut due = Vec::new();
        for d in self.blocked()? {
            if let Some(s) = self.stuck(&d)?.filter(|s| s.mark != d.after_told) {
                due.push((d, s));
            }
        }
        if due.is_empty() {
            return Ok(());
        }
        let sessions = self.am.sessions();
        for (d, s) in due {
            let text = format!("{} stays hidden: {}. {}.", named(&d), s.why, s.advice);
            let own = !self.self_id.is_empty();
            let t = answer_target(&sessions, &d.session_id, &d.session_name);
            let own = own && (d.session_id == self.self_id || t.id == self.self_id);
            // A session that is down hears it from a pass once it is back.
            if !own && t.id.is_empty() && t.down {
                continue;
            }
            let claimed = self.immediate(|ib| {
                // The step may have run since it was read.
                if ib.stuck(&d)?.is_none_or(|now| now.mark != s.mark) {
                    return Ok(0);
                }
                ib.forget_hidden(&d.id)?;
                ib.exec(
                    "UPDATE decisions SET after_told = ?1 \
                     WHERE id = ?2 AND status = 'blocked' AND after_told = ?3",
                    params![s.mark, d.id, d.after_told],
                )
            })?;
            if claimed == 0 {
                continue;
            }
            if own {
                lines.push(Told {
                    text,
                    failed: false,
                });
                continue;
            }
            let body = format!("[zen-inbox] {text}");
            let mut error = t.reason;
            if !t.id.is_empty() {
                let (ok, _, e) = self.am.send(&t.id, &body);
                if ok {
                    continue;
                }
                error = e;
            }
            let key = format!("after:{}:{}", d.id, s.mark);
            let msg = Outgoing {
                name: &d.session_name,
                body: &body,
                key: String::new(),
            };
            let holds = self.immediate(|ib| {
                // The ask may have opened or closed during the send.
                let holds = ib.stuck_as(&d.id, &s.mark)?;
                if holds {
                    ib.log_refusal(&key, &t.id, &msg, &error)?;
                }
                Ok(holds)
            })?;
            if !holds {
                continue;
            }
            lines.push(Told {
                text: format!("{} was not told ({error}): {text}", d.session_name),
                failed: true,
            });
        }
        Ok(())
    }

    /// One line per blocked ask, for `list`.
    pub fn waits_lines(&self) -> Result<Vec<String>> {
        self.blocked()?
            .iter()
            .map(|d| {
                let stuck = self.stuck(d)?;
                let mut line = d.waits(stuck.as_ref().is_some_and(|s| s.never));
                if let Some(s) = stuck {
                    let what = if s.never { "it never opens: " } else { "" };
                    line += &format!("; {what}{}. {}", s.why, s.advice);
                }
                Ok(line)
            })
            .collect()
    }

    /// The blocked asks that wait for the ask `id`.
    pub(crate) fn waited_for(&self, id: &str) -> Result<Vec<String>> {
        self.strings(
            "SELECT id FROM decisions WHERE status = 'blocked' AND after_id = ?1 ORDER BY rowid",
            [id],
        )
    }
}

impl Decision {
    /// What a blocked ask waits for, or `never` gets, with both titles.
    pub fn waits(&self, never: bool) -> String {
        let (tie, then) = if never {
            ("was to come after", "was to follow")
        } else {
            ("waits for", "comes after")
        };
        format!(
            "{} {tie} {}: \"{}\" {then} \"{}\"",
            self.id,
            self.after_id,
            title(&self.question),
            title(&self.after_question)
        )
    }
}
