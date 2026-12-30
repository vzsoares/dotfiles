//! The reads and writes only the watch panel makes: drafts, threads, note
//! replies, chats to chief and the lists behind its rows.

use std::cmp::Ordering;
use std::collections::HashMap;

use zen_flowdb::rusqlite::{self, OptionalExtension, params, params_from_iter};

use super::am;
use super::notes::{Chat, Note};
use super::pass::{
    CHAT_CLAIMABLE, NoteDelivery, QUEUED_BEHIND, chat_message, failed_notes, group_by_session,
};
use super::send::{SEND_MARGIN, undelivered_sql};
use super::store::{Decision, Inbox, Result, compare_id, err, stale_cutoff, stamp};
use super::text::blank;

/// An answer staged in the panel but not sent. An amend leaves it behind the
/// decision's rev, so the panel asks that question again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// pick, text or skip.
    pub kind: String,
    pub option: String,
    pub text: String,
    pub rev: i64,
}

/// One session's undelivered answers, never empty.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub session_id: String,
    pub decisions: Vec<Decision>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ThreadItem {
    Decision(Box<Decision>),
    Note(Note),
    Chat(Chat),
}

impl ThreadItem {
    /// Creation time, then decisions before notes before chats.
    fn key(&self) -> (&str, u8) {
        match self {
            ThreadItem::Decision(d) => (&d.created_at, 0),
            ThreadItem::Note(n) => (&n.created_at, 1),
            ThreadItem::Chat(c) => (&c.sent_at, 2),
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.key()
            .cmp(&other.key())
            .then_with(|| match (self, other) {
                (ThreadItem::Decision(a), ThreadItem::Decision(b)) => compare_id(&a.id, &b.id),
                (ThreadItem::Note(a), ThreadItem::Note(b)) => a.id.cmp(&b.id),
                (ThreadItem::Chat(a), ThreadItem::Chat(b)) => a.id.cmp(&b.id),
                _ => Ordering::Equal,
            })
    }
}

/// Everything the db holds for one task, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thread {
    pub task: String,
    pub title: String,
    pub brief: String,
    pub items: Vec<ThreadItem>,
}

pub fn batches(ds: Vec<Decision>) -> Vec<Batch> {
    group_by_session(ds)
        .into_iter()
        .map(|(session_id, decisions)| Batch {
            session_id,
            decisions,
        })
        .collect()
}

impl Inbox {
    pub fn undelivered(&self) -> Result<Vec<Batch>> {
        Ok(batches(self.select(&undelivered_sql(1), [stale_cutoff()])?))
    }

    /// Every reply waiting for a retry, oldest first.
    pub fn failed_notes(&self) -> Result<Vec<Note>> {
        let mut ns = self.sel_notes(&failed_notes(1), [stale_cutoff()])?;
        ns.reverse();
        Ok(ns)
    }

    // The waiting lists keep an item whose ended agent is being asked again, so
    // a silent retry moves no row.

    /// Every reply kept for a sender that is down, oldest first.
    pub fn waiting_notes(&self) -> Result<Vec<Note>> {
        let mut ns = self.sel_notes(
            &format!(
                "delivery = 'waiting' OR (delivery = 'sending' \
                 AND max(claimed_at, replied_at) >= ?1 AND {})",
                am::exited_sql("delivery_error")
            ),
            [stale_cutoff()],
        )?;
        ns.sort_by(|a, b| a.replied_at.cmp(&b.replied_at).then(a.id.cmp(&b.id)));
        Ok(ns)
    }

    pub fn waiting_chats(&self) -> Result<Vec<Chat>> {
        self.chats_any(
            &format!(
                "deleted_at = '' AND (status = 'waiting' OR (status = 'sending' AND {}))",
                am::exited_sql("error")
            ),
            [],
        )
    }

    /// The answers kept for a session that is down.
    pub fn waiting_answers(&self) -> Result<Vec<Batch>> {
        Ok(batches(self.select(
            &format!(
                "delivery = 'waiting' OR (delivery = 'sending' AND updated_at >= ?1 AND {})",
                am::exited_sql("delivery_error")
            ),
            [stale_cutoff()],
        )?))
    }

    /// Relaunches chief's ended agent; the words for the panel. What waits for
    /// it is sent by a later pass.
    pub fn bring_chief_back(&self) -> std::result::Result<String, String> {
        const LATER: &str = "press B again in a moment";
        let sessions = self.am.sessions();
        let Some(all) = &sessions else {
            return Err(format!(
                "chief was not started: the list of agents could not be read; {LATER}"
            ));
        };
        let live = am::live_named(&sessions, am::CHIEF_NAME);
        let stopped = || {
            let of = |s: &&zen_am::Session| {
                zen_am::field(s, "name") == am::CHIEF_NAME && am::down(Some(s))
            };
            let ids = all.iter().filter(of).map(|s| zen_am::field(s, "id"));
            ids.map(str::to_owned).collect::<Vec<_>>()
        };
        let found = if live.is_empty() { stopped() } else { live };
        let id = match found.as_slice() {
            [id] => id,
            [] => return Err("there is no chief to bring back: open one in Nanduti".into()),
            many => {
                return Err(format!(
                    "{} sessions are named chief: open the right one in Nanduti",
                    many.len()
                ));
            }
        };
        let Err(why) = self.am.revive(id) else {
            return Ok("chief is starting again; what waits for it is sent by itself".into());
        };
        let has = |s: &str| why.contains(s);
        if has("is still running") || has("was relaunched while") {
            return Ok("chief is already running; what waits for it is sent by itself".into());
        }
        Err(if why == "timed out" {
            "chief is slow to start; what waits for it is sent once it runs".into()
        } else if has("is running is not known") || has("whether it is running is not known") {
            format!("chief was not started: this computer is slow to answer; {LATER}")
        } else if has("another program") {
            "chief was not started: another program is open in its window. Close it there, then \
             press B"
                .into()
        } else if has("is archived") {
            "chief was not started: it is archived. Restore it in Nanduti first".into()
        } else if has("working directory no longer exists") {
            "chief was not started: its folder no longer exists".into()
        } else {
            let line = why.lines().next().unwrap_or_default();
            let line = line.strip_prefix("agent-manager: ").unwrap_or(line);
            if line.contains("agent-manager") {
                "chief was not started. Open chief in Nanduti to see why".into()
            } else {
                format!("chief was not started: {line}")
            }
        })
    }

    /// The chats whose status is not in `done`, oldest first.
    pub fn pending_chats(&self, done: &[&str]) -> Result<Vec<Chat>> {
        let marks = vec!["?"; done.len()].join(",");
        self.chats_any(
            &format!("deleted_at = '' AND status NOT IN ({marks})"),
            params_from_iter(done),
        )
    }

    /// Whether a delivery pass has a chat to send.
    pub fn chat_due(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM chats WHERE deleted_at = '' AND {CHAT_CLAIMABLE})"
            ),
            [stale_cutoff()],
            |r| r.get(0),
        )?)
    }

    pub fn chat(&self, id: i64) -> Result<Chat> {
        match self
            .chats_any("deleted_at = '' AND id = ?1", [id])?
            .into_iter()
            .next()
        {
            Some(c) => Ok(c),
            None => err(1, format!("no chat c{id}")),
        }
    }

    pub fn session_open(&self, sid: &str) -> Result<Vec<Decision>> {
        self.select("session_id = ?1 AND status = 'open'", [sid])
    }

    fn pairs(&self, sql: &str) -> Result<HashMap<String, String>> {
        let mut q = self.conn.prepare(sql)?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many attachments each owner (`d<ask id>`, `n<note id>`) holds.
    pub fn attachment_counts(&self) -> Result<HashMap<String, usize>> {
        let mut q = self
            .conn
            .prepare("SELECT owner, COUNT(*) FROM attachments GROUP BY owner")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (owner, n) = row?;
            out.insert(owner, usize::try_from(n).unwrap_or(0));
        }
        Ok(out)
    }

    /// Each task's project tag, leaving out tasks with none.
    pub fn projects(&self) -> Result<HashMap<String, String>> {
        self.pairs("SELECT task, project FROM task_projects WHERE project != ''")
    }

    /// The newest non-blank brief title of every task that has one.
    pub fn task_titles(&self) -> Result<HashMap<String, String>> {
        self.pairs(
            "SELECT task, title FROM decision_briefs WHERE title != '' ORDER BY updated_at, task",
        )
    }

    /// The stamp of the latest decision close or note read, "" for neither.
    pub fn last_closed(&self) -> Result<String> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(at), '') FROM (\
             SELECT MAX(answered_at) AS at FROM decisions WHERE answered_at != '' AND deleted_at = '' \
             UNION ALL SELECT MAX(read_at) FROM notes WHERE read_at != '' AND deleted_at = '')",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn thread(&self, task: &str) -> Result<Thread> {
        let mut items: Vec<ThreadItem> = self
            .select("task = ?1 AND status != 'blocked'", [task])?
            .into_iter()
            .map(|d| ThreadItem::Decision(Box::new(d)))
            .collect();
        items.extend(
            self.sel_notes("task = ?1", [task])?
                .into_iter()
                .map(ThreadItem::Note),
        );
        items.extend(
            self.chats_any("deleted_at = '' AND task = ?1", [task])?
                .into_iter()
                .map(ThreadItem::Chat),
        );
        items.sort_by(ThreadItem::compare);
        let newest = |col: &str| -> Result<String> {
            Ok(self
                .conn
                .query_row(
                    &format!(
                        "SELECT {col} FROM decision_briefs WHERE task = ?1 AND {col} != '' \
                         ORDER BY updated_at DESC LIMIT 1"
                    ),
                    [task],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or_default())
        };
        Ok(Thread {
            task: task.into(),
            title: newest("title")?,
            brief: newest("brief")?,
            items,
        })
    }

    // ------------------------------------------------------------ drafts --

    /// Every draft whose decision is still open, stale ones included.
    pub fn drafts(&self) -> Result<HashMap<String, Draft>> {
        let mut q = self.conn.prepare(
            "SELECT r.decision_id, r.kind, r.option, r.text, r.rev FROM decision_drafts r \
             JOIN decisions d ON d.id = r.decision_id WHERE d.status = 'open' AND d.deleted_at = ''",
        )?;
        let rows = q.query_map([], |r| {
            Ok((
                r.get(0)?,
                Draft {
                    kind: r.get(1)?,
                    option: r.get(2)?,
                    text: r.get(3)?,
                    rev: r.get(4)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Stores a draft for an open decision; a closed one is left without. A
    /// pick that needs the confirm is never stored, so a restart asks it again.
    pub fn save_draft(&self, id: &str, d: &Draft) -> Result<()> {
        if !["pick", "text", "skip"].contains(&d.kind.as_str()) {
            return err(2, format!("bad draft kind {:?}", d.kind));
        }
        self.immediate(|ib| {
            let dec = ib.get(id)?;
            if dec.status != "open" || (d.kind == "pick" && dec.needs_confirm(&d.option)) {
                return ib.delete_draft(id);
            }
            ib.exec(
                "INSERT INTO decision_drafts (decision_id, kind, option, text, rev, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (decision_id) DO UPDATE SET \
                 kind = excluded.kind, option = excluded.option, text = excluded.text, \
                 rev = excluded.rev, updated_at = excluded.updated_at",
                params![id, d.kind, d.option, d.text, d.rev, stamp()],
            )?;
            Ok(())
        })
    }

    pub fn delete_draft(&self, id: &str) -> Result<()> {
        self.exec("DELETE FROM decision_drafts WHERE decision_id = ?1", [id])?;
        Ok(())
    }

    /// Drops every draft of a session's decisions.
    pub fn clear_drafts(&self, sid: &str) -> Result<()> {
        self.exec(
            "DELETE FROM decision_drafts WHERE decision_id IN (SELECT id FROM decisions WHERE session_id = ?1)",
            [sid],
        )?;
        Ok(())
    }

    // ----------------------------------------------------- replies, chats --

    /// Sends `text` as the note's next reply to its sender.
    pub fn reply(&self, id: i64, text: &str) -> Result<NoteDelivery> {
        if blank(text) {
            return err(2, "a reply must not be empty");
        }
        let n = self.immediate(|ib| {
            let mut n = ib.note(id)?;
            if n.delivery == "waiting" {
                return err(
                    1,
                    format!(
                        "{} has a reply waiting for {1}; it is sent when {1} is back",
                        n.label(),
                        n.session_name
                    ),
                );
            }
            if !n.can_reply() {
                return err(
                    1,
                    format!(
                        "{} has a reply {}; retry it first (zen-inbox retry {})",
                        n.label(),
                        n.delivery,
                        n.session_id
                    ),
                );
            }
            let at = stamp();
            ib.exec(
                "UPDATE notes SET reply = ?1, replied_at = ?2, claimed_at = ?2, delivery = 'sending', \
                 message_id = '', delivery_error = '' WHERE id = ?3",
                params![text, at, id],
            )?;
            ib.exec(
                "INSERT INTO note_replies (note_id, text, replied_at) VALUES (?1, ?2, ?3)",
                params![id, text, at],
            )?;
            n.reply = text.into();
            n.replied_at.clone_from(&at);
            n.claimed_at.clone_from(&at);
            n.delivery = "sending".into();
            n.message_id.clear();
            n.delivery_error.clear();
            n.replies.push((text.into(), at));
            Ok(n)
        })?;
        self.send_reply(n)
    }

    /// Claims one failed or waiting reply again and resends it.
    pub fn retry_note(&self, id: i64) -> Result<NoteDelivery> {
        let ns = self.claim_notes(
            &format!("id = ?1 AND ({} OR delivery = 'waiting')", failed_notes(2)),
            params![id, stale_cutoff()],
        )?;
        match ns.into_iter().next() {
            Some(n) => self.send_reply(n),
            None => err(1, format!("no failed reply for n{id}")),
        }
    }

    /// The byte budget of a chat about `task`, its header left out.
    pub fn chat_budget(&self, task: &str) -> Result<usize> {
        let header = chat_message(task, &self.task_title(task)?, "", "", false).len();
        let room = self.send_limit() - SEND_MARGIN;
        Ok(usize::try_from(room).unwrap_or(0).saturating_sub(header))
    }

    /// Stores text for chief and sends it: queued with its message id,
    /// waiting when chief is down or earlier chats wait, else failed.
    pub fn send_chat(&self, task: &str, text: &str) -> Result<Chat> {
        let budget = self.chat_budget(task)?;
        if text.len() > budget {
            return err(
                2,
                format!(
                    "message is {} bytes, over the {budget} byte limit; shorten it or point chief at a file",
                    text.len()
                ),
            );
        }
        let c = self.add_chat(task, text)?;
        if c.status == "waiting" {
            return Ok(c);
        }
        self.deliver_chat(c, false)
    }

    /// Stores a chat claimed for its send, or waiting when earlier ones still
    /// wait or are being sent, so the queue keeps its order.
    fn add_chat(&self, task: &str, text: &str) -> Result<Chat> {
        self.immediate(|ib| {
            let behind: Option<i64> = ib
                .conn
                .query_row(
                    "SELECT id FROM chats WHERE deleted_at = '' AND status IN ('waiting', 'sending') \
                     ORDER BY id DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            let mut c = Chat {
                task: task.into(),
                text: text.into(),
                sent_at: stamp(),
                ..Chat::default()
            };
            match behind {
                Some(id) => {
                    c.status = "waiting".into();
                    c.error = format!("{QUEUED_BEHIND}{id}");
                }
                None => {
                    c.status = "sending".into();
                    c.claimed_at.clone_from(&c.sent_at);
                }
            }
            ib.exec(
                "INSERT INTO chats (task, text, sent_at, status, error, claimed_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![c.task, c.text, c.sent_at, c.status, c.error, c.claimed_at],
            )?;
            c.id = ib.conn.last_insert_rowid();
            Ok(c)
        })
    }
}
