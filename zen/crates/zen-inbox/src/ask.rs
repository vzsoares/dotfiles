//! ask, brief and amend: validation, ID assignment and the fenced-command rule.

use serde_json::{Map, Value};
use zen_flowdb::rusqlite::params;

use super::after::{BLOCKED, Told};
use super::approval::{PUSH, check_prod};
use super::attach::{self, Attachment, Source, Usage};
use super::send::answer_target;
use super::store::{
    Decision, Inbox, KIND_AGENT_RUNS, KIND_MANUAL, LETTERS, ProdAction, Result, err, stamp,
};
use super::text::{blank, repr};

pub const BODY_MAX: usize = 16 * 1024;
const MANUAL_OPTIONS: [&str; 2] = ["Done", "Later"];
const AGENT_RUNS_OPTIONS: [&str; 2] = ["Approve: an agent runs it", "Later"];
const PROD_OPTIONS: [&str; 2] = ["Approve", "Hold"];

/// The refusal for a body with a command and no word on who runs it.
pub const NEEDS_RUNNER: &str = "--body has a code block: add --manual (the user runs it) or --agent-runs (you run it after the answer); tag an example's fence with its language";

pub fn check_task(task: &str) -> Result<()> {
    let ok = !task.is_empty()
        && task
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        err(
            2,
            format!("bad task {}: letters, digits, - or _", repr(task)),
        )
    }
}

/// Keeps Python's `rec not in LETTERS[:n]` substring test.
fn check_options(options: &[String], rec: &str) -> Result<()> {
    if options.len() == 1 || options.len() > LETTERS.len() {
        return err(2, "give 0 options (free text) or 2 to 4");
    }
    if options.iter().any(|o| blank(o)) {
        return err(2, "options must not be empty");
    }
    if !rec.is_empty() && !LETTERS[..options.len()].contains(rec) {
        return err(2, format!("--rec {} is not one of the options", repr(rec)));
    }
    Ok(())
}

fn check_body(body: &str) -> Result<()> {
    if body.len() > BODY_MAX {
        return err(2, format!("--body is over {BODY_MAX} bytes"));
    }
    Ok(())
}

/// Whether `body` holds a fenced block that is a command: untagged or tagged
/// sh, bash, zsh, shell or console.
pub fn has_fence(body: &str) -> bool {
    let mut open = "";
    for line in body.split('\n') {
        let t = line.trim_start_matches([' ', '\t']);
        let mark = ["```", "~~~"]
            .into_iter()
            .rfind(|m| t.starts_with(m))
            .unwrap_or_default();
        if mark.is_empty() {
            continue;
        }
        if open.is_empty() {
            open = mark;
            let fence = &mark[..1];
            let lang = t
                .trim_start_matches(|c: char| fence.starts_with(c))
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_lowercase();
            if matches!(
                lang.as_str(),
                "" | "sh" | "bash" | "zsh" | "shell" | "console"
            ) {
                return true;
            }
        } else if mark == open {
            open = "";
        }
    }
    false
}

/// One `zen-inbox ask`.
#[derive(Default)]
pub struct AskInput {
    pub task: String,
    pub question: String,
    pub body: String,
    pub options: Vec<String>,
    pub rec: String,
    pub context: String,
    pub gate: bool,
    pub session_id: String,
    pub name: String,
    pub title: String,
    pub brief: String,
    pub prod: Option<ProdAction>,
    pub manual: bool,
    pub agent_runs: bool,
    /// Files or folders to copy in with the ask.
    pub attach: Vec<String>,
    /// The ask that has to run before this one shows, "" for none.
    pub after: String,
}

/// What filing an ask did.
pub struct Filed {
    pub ask: Decision,
    /// The open push asks `ask` took the place of, as they were.
    pub replaced: Vec<Decision>,
    /// `ask` was open already for the same commit and says all the new one
    /// would; nothing was written.
    pub existed: bool,
}

/// What a push ask says, as the asks it replaces are merged into it.
struct Merged {
    force: Vec<String>,
    context: String,
    body: String,
    /// Files of the replaced asks to copy.
    kept: Vec<Source>,
}

/// Whether `old` holds `new` as whole lines; a blank `new` adds nothing.
fn shown(old: &str, new: &str) -> bool {
    blank(new) || format!("\n{}\n", old.trim()).contains(&format!("\n{}\n", new.trim()))
}

/// How the pre-push hook starts the warning of a push that is not a fast-forward.
const FORCE: &str = "force push over";

/// The force push warnings in `context`, each once, and the text without them.
fn split_force(context: &str) -> (Vec<String>, String) {
    let is_force = |l: &&str| l.trim_start().starts_with(FORCE);
    let mut force = Vec::new();
    for l in context.lines().filter(is_force) {
        add_line(&mut force, l.trim());
    }
    if force.is_empty() {
        return (force, context.to_owned());
    }
    let rest: Vec<&str> = context.lines().filter(|l| !is_force(l)).collect();
    (force, rest.join("\n").trim_matches('\n').to_owned())
}

fn add_line(to: &mut Vec<String>, line: &str) {
    if !to.iter().any(|l| l == line) {
        to.push(line.to_owned());
    }
}

/// The force push warnings of a push ask, for the screens that must show them.
pub fn force_warnings(d: &Decision) -> Vec<String> {
    if d.prod.as_ref().is_some_and(|p| p.action == PUSH) {
        split_force(&d.context).0
    } else {
        Vec::new()
    }
}

/// Adds the body of the ask `id`, or only its name when both pass the limit.
fn carry_body(body: &mut String, id: &str, old: &str) {
    let mut both = body.clone();
    carry(&mut both, id, old, "\n\n");
    if both.len() > BODY_MAX && !blank(body) {
        *body += &format!("\n\nFrom {id}: see that ask");
    } else {
        *body = both;
    }
}

/// Adds what the ask `id` said to `text`, unless it is there already.
fn carry(text: &mut String, id: &str, old: &str, gap: &str) {
    if blank(text) {
        old.clone_into(text);
    } else if !shown(text, old) {
        *text += &format!("{gap}From {id}:{gap}{old}");
    }
}

/// `text` under the lines of `top`, blank parts left out.
fn on_top(top: &[String], text: &str) -> String {
    let parts = top.iter().map(String::as_str).chain([text]);
    parts.filter(|p| !blank(p)).collect::<Vec<_>>().join("\n")
}

/// The context of `d` with `line` first, but below its force push warnings.
pub(crate) fn under_warnings(d: &Decision, line: &str) -> String {
    let force = force_warnings(d);
    let rest = if force.is_empty() {
        d.context.clone()
    } else {
        split_force(&d.context).1
    };
    on_top(&force, &on_top(&[line.to_owned()], &rest))
}

/// The question a prod-action ask shows.
pub fn prod_question(p: &ProdAction) -> String {
    if p.action == "run" {
        format!("run in {}: {}?", p.repo, p.cmd)
    } else {
        let sha: String = p.sha.chars().take(12).collect();
        format!("{} {} {}@{sha}?", p.action, p.repo, p.branch)
    }
}

impl Inbox {
    /// Records a prod-action ask with its standard question and options. A push
    /// ask takes the place of the open ones for its repo and branch.
    pub fn ask_prod(&self, mut a: AskInput, p: ProdAction) -> Result<Filed> {
        check_prod(&p)?;
        a.question = prod_question(&p);
        a.options = PROD_OPTIONS.iter().map(|s| (*s).to_owned()).collect();
        a.rec = "a".into();
        a.gate = false;
        a.prod = Some(p);
        self.file(a)
    }

    pub fn ask(&self, a: AskInput) -> Result<Decision> {
        self.file(a).map(|f| f.ask)
    }

    fn file(&self, mut a: AskInput) -> Result<Filed> {
        check_task(&a.task)?;
        let mut kind = "";
        if a.manual && a.agent_runs {
            return err(
                2,
                "--manual and --agent-runs conflict: say who runs the command",
            );
        }
        if a.agent_runs && a.prod.is_some() {
            return err(2, "--agent-runs does not apply to a --prod ask");
        }
        if a.agent_runs {
            kind = KIND_AGENT_RUNS;
            if a.options.is_empty() {
                a.options = AGENT_RUNS_OPTIONS.iter().map(|s| (*s).to_owned()).collect();
                if a.rec.is_empty() {
                    a.rec = "a".into();
                }
            }
        }
        if a.manual {
            if !a.options.is_empty() || a.gate || a.prod.is_some() {
                return err(
                    2,
                    "--manual writes its own options (Done, Later); drop -o, --gate and --prod",
                );
            }
            kind = KIND_MANUAL;
            a.options = MANUAL_OPTIONS.iter().map(|s| (*s).to_owned()).collect();
            if a.rec.is_empty() {
                a.rec = "a".into();
            }
        }
        if blank(&a.question) {
            return err(2, "a question is required");
        }
        check_options(&a.options, &a.rec)?;
        check_body(&a.body)?;
        if blank(&a.body) {
            a.body.clear();
        }
        if kind.is_empty() && a.prod.is_none() && has_fence(&a.body) {
            return err(2, NEEDS_RUNNER);
        }
        let files = attach::check(&a.attach, Usage::default())?;
        let now = stamp();
        let gate = i64::from(a.gate);
        let mut added = Vec::new();
        let done = self.immediate(|ib| {
            let blocked = ib.must_wait(&a.after)?;
            let old = match &a.prod {
                Some(p) if !blocked => ib.open_pushes(p)?,
                _ => Vec::new(),
            };
            let (force, context) = if a.prod.as_ref().is_some_and(|p| p.action == PUSH) {
                split_force(&a.context)
            } else {
                (Vec::new(), a.context.clone())
            };
            let says = |d: &Decision| {
                let (had, rest) = split_force(&d.context);
                force.iter().all(|l| had.contains(l)) && shown(&rest, &context)
            };
            let sha = a.prod.as_ref().map(|p| p.sha.as_str());
            let same = |d: &&Decision| d.prod.as_ref().map(|o| o.sha.as_str()) == sha;
            if let [d] = old.as_slice()
                && same(&d)
                && says(d)
                && shown(&d.body, &a.body)
                && ib.holds(&d.id, &files)?
            {
                return Ok((d.id.clone(), Vec::new(), true));
            }
            let mut m = Merged {
                force,
                context,
                body: a.body.clone(),
                kept: Vec::new(),
            };
            ib.merge(old.iter().filter(same), &files, &mut m)?;
            let seq: i64 = ib.conn.query_row(
                "SELECT MAX(COALESCE((SELECT MAX(seq) FROM decisions WHERE task = ?1 AND gate = ?2), 0), \
                 COALESCE((SELECT seq FROM decision_seq WHERE task = ?1 AND gate = ?2), 0))",
                params![a.task, gate],
                |r| r.get(0),
            )?;
            let seq = seq + 1;
            let id = match (a.gate, seq) {
                (false, _) => format!("{}.{seq}", a.task),
                (true, 1) => format!("{}.g", a.task),
                (true, _) => format!("{}.g{seq}", a.task),
            };
            let context = on_top(&m.force, &ib.replace(&old, &id, &m.context)?);
            let status = if blocked { BLOCKED } else { "open" };
            ib.exec(
                "INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, body, \
                 context, rec, kind, created_at, updated_at, status, after_id) VALUES (?1, ?2, ?3, ?4, \
                 ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    id,
                    a.task,
                    seq,
                    gate,
                    a.session_id,
                    a.name,
                    a.question,
                    m.body,
                    context,
                    a.rec,
                    kind,
                    now,
                    now,
                    status,
                    a.after
                ],
            )?;
            ib.insert_options(&id, &a.options)?;
            if let Some(p) = &a.prod {
                ib.exec(
                    "INSERT INTO prod_actions (decision_id, action, repo, branch, sha, cmd) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, p.action, p.repo, p.branch, p.sha, p.cmd],
                )?;
            }
            for files in [&files, &m.kept] {
                ib.store_attachments(&format!("d{id}"), files, &mut added)?;
            }
            if !a.title.is_empty() || !a.brief.is_empty() {
                let some = |s: &String| (!s.is_empty()).then(|| s.clone());
                ib.upsert_brief(&a.session_id, &a.task, some(&a.title), some(&a.brief))?;
            }
            Ok((id, old, false))
        });
        match done {
            Ok((id, replaced, existed)) => Ok(Filed {
                ask: self.get(&id)?,
                replaced,
                existed,
            }),
            Err(e) => {
                attach::remove_copies(&added);
                Err(e)
            }
        }
    }

    /// Adds to `m` what `old`, asks for the same commit, say: a warning about
    /// it, such as a force push, still applies.
    fn merge<'a>(
        &self,
        old: impl Iterator<Item = &'a Decision>,
        files: &[Source],
        m: &mut Merged,
    ) -> Result<()> {
        for d in old {
            let (had, own) = self.own_context(d)?;
            for l in &had {
                add_line(&mut m.force, l);
            }
            carry(&mut m.context, &d.id, &own, "\n");
            carry_body(&mut m.body, &d.id, &d.body);
            let left = self.carry_files(&d.id, files, &mut m.kept)?;
            if left > 0 {
                let more = format!("From {}: {left} more attached, see that ask", d.id);
                m.context = on_top(&[std::mem::take(&mut m.context)], &more);
            }
        }
        Ok(())
    }

    /// Has the push ask `d`, now open, take the place of `old`.
    pub(crate) fn take_over(
        &self,
        d: &Decision,
        old: &[Decision],
        added: &mut Vec<Attachment>,
    ) -> Result<()> {
        if old.is_empty() {
            return Ok(());
        }
        let sha = |d: &Decision| d.prod.as_ref().map(|p| p.sha.clone());
        let (force, context) = split_force(&d.context);
        let mut m = Merged {
            force,
            context,
            body: d.body.clone(),
            kept: Vec::new(),
        };
        let same = old.iter().filter(|o| sha(o) == sha(d));
        self.merge(same, &self.sources(&d.id)?, &mut m)?;
        let context = on_top(&m.force, &self.replace(old, &d.id, &m.context)?);
        self.exec(
            "UPDATE decisions SET context = ?1, body = ?2 WHERE id = ?3",
            params![context, m.body, d.id],
        )?;
        self.store_attachments(&format!("d{}", d.id), &m.kept, added)
    }

    /// The open push asks for the repo and branch of a push; none for another action.
    pub(crate) fn open_pushes(&self, p: &ProdAction) -> Result<Vec<Decision>> {
        if p.action != PUSH {
            return Ok(Vec::new());
        }
        self.select(
            "status = 'open' AND id IN (SELECT decision_id FROM prod_actions \
             WHERE action = ?1 AND repo = ?2 AND branch = ?3)",
            params![PUSH, p.repo, p.branch],
        )
    }

    /// Whether the ask `id` already has a copy of each of `files`.
    fn holds(&self, id: &str, files: &[Source]) -> Result<bool> {
        if files.is_empty() {
            return Ok(true);
        }
        let kept = self.attachments(id)?;
        let same = |k: &Attachment, f: &Source| attach::same_bytes(k.path.as_ref(), &f.src);
        Ok(files.iter().all(|f| kept.iter().any(|k| same(k, f))))
    }

    /// The force push warnings `d` was filed with and the rest of its context,
    /// without the line `replace` put on top.
    fn own_context(&self, d: &Decision) -> Result<(Vec<String>, String)> {
        let (force, rest) = split_force(&d.context);
        let replaced = "SELECT id FROM decisions WHERE replaced_by = ?1";
        if self.strings(replaced, [&d.id])?.is_empty() {
            return Ok((force, rest));
        }
        let own = rest.split_once('\n').map_or("", |(_, own)| own);
        Ok((force, own.to_owned()))
    }

    /// Closes `old` as replaced by `id`. Returns `context` under a line naming
    /// them, and the tasks of the asks they had replaced.
    fn replace(&self, old: &[Decision], id: &str, context: &str) -> Result<String> {
        if old.is_empty() {
            return Ok(context.to_owned());
        }
        let mut tasks: Vec<String> = old.iter().map(|d| d.task.clone()).collect();
        let mut earlier = Vec::new();
        for d in old {
            self.close_replaced(&d.id, id)?;
            for t in self.strings(
                "WITH RECURSIVE was(id) AS (VALUES (?1) UNION \
                 SELECT d.id FROM decisions d JOIN was ON d.replaced_by = was.id) \
                 SELECT task FROM decisions WHERE id IN was ORDER BY created_at DESC, rowid DESC",
                [&d.id],
            )? {
                if !tasks.contains(&t) {
                    earlier.push(format!("#{t}"));
                    tasks.push(t);
                }
            }
        }
        let named: Vec<String> = old
            .iter()
            .map(|d| format!("{} (#{})", d.id, d.task))
            .collect();
        let mut line = format!("Replaces {}", named.join(", "));
        if !earlier.is_empty() {
            line += &format!("; also covers {}", earlier.join(", "));
        }
        if !blank(context) {
            line += &format!("\n{context}");
        }
        Ok(line)
    }

    /// Closes the ask `id` as replaced by `by`.
    pub(crate) fn close_replaced(&self, id: &str, by: &str) -> Result<()> {
        self.exec("DELETE FROM decision_drafts WHERE decision_id = ?1", [id])?;
        self.exec(
            "UPDATE decisions SET status = 'withdrawn', replaced_by = ?1, answered_at = ?2, \
             updated_at = ?2, rev = rev + 1 WHERE id = ?3",
            params![by, stamp(), id],
        )?;
        Ok(())
    }

    /// Tells the session behind each replaced ask, unless it filed `new`
    /// itself. The ask is filed either way: returns who could not be told.
    pub fn tell_replaced(&self, new: &Decision, old: &[Decision]) -> Vec<String> {
        let told = self.tell_swapped(new, old, false);
        told.into_iter().map(|t| t.text).collect()
    }

    /// `opened`: `new` was hidden until now, so even its own asker is told.
    pub(crate) fn tell_swapped(&self, new: &Decision, old: &[Decision], opened: bool) -> Vec<Told> {
        let others = || {
            old.iter()
                .filter(|d| opened || d.session_id != new.session_id)
        };
        if others().next().is_none() {
            return Vec::new();
        }
        let sessions = self.am.sessions();
        let mut told = Vec::new();
        for d in others() {
            let t = answer_target(&sessions, &d.session_id, &d.session_name);
            if !opened && t.id == new.session_id {
                continue;
            }
            let text = format!(
                "{} was replaced by {}; check that your commit is in it.",
                d.id, new.id
            );
            if !t.id.is_empty() && t.id == self.self_id {
                told.push(Told {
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
            // A session that is gone for good leaves nobody to resend to.
            if !t.id.is_empty() || t.down {
                let key = format!("replaced:{}", d.id);
                if let Err(e) = self.note_refusal(&key, &t.id, &d.session_name, &body, &error) {
                    error += &format!("; {}", e.msg);
                }
            }
            told.push(Told {
                text: format!(
                    "{} was not told that {} was replaced: {error}",
                    d.session_name, d.id
                ),
                failed: true,
            });
        }
        told
    }

    fn insert_options(&self, id: &str, options: &[String]) -> Result<()> {
        for (i, o) in options.iter().enumerate() {
            self.exec(
                "INSERT INTO decision_options (decision_id, letter, text) VALUES (?1, ?2, ?3)",
                params![id, &LETTERS[i..=i], o],
            )?;
        }
        Ok(())
    }

    /// Keeps the stored value for a None field, replaces it otherwise.
    fn upsert_brief(
        &self,
        sid: &str,
        task: &str,
        title: Option<String>,
        text: Option<String>,
    ) -> Result<()> {
        self.exec(
            "INSERT INTO decision_briefs (session_id, task, title, brief, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (session_id, task) DO UPDATE SET \
             title = CASE WHEN ?6 THEN excluded.title ELSE title END, \
             brief = CASE WHEN ?7 THEN excluded.brief ELSE brief END, \
             updated_at = excluded.updated_at",
            params![
                sid,
                task,
                title.clone().unwrap_or_default(),
                text.clone().unwrap_or_default(),
                stamp(),
                i64::from(title.is_some()),
                i64::from(text.is_some())
            ],
        )?;
        Ok(())
    }

    /// The stored row as strings, in column order.
    pub fn set_brief(
        &self,
        sid: &str,
        task: &str,
        title: Option<String>,
        text: Option<String>,
    ) -> Result<Value> {
        check_task(task)?;
        if title.is_none() && text.is_none() {
            return err(2, "give --title or --text");
        }
        let row: [String; 5] = self.immediate(|ib| {
            ib.upsert_brief(sid, task, title, text)?;
            Ok(ib.conn.query_row(
                "SELECT CAST(session_id AS TEXT), CAST(task AS TEXT), CAST(title AS TEXT), \
                 CAST(brief AS TEXT), CAST(updated_at AS TEXT) FROM decision_briefs \
                 WHERE session_id = ?1 AND task = ?2",
                params![sid, task],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?]),
            )?)
        })?;
        let mut m = Map::new();
        for (k, v) in ["session_id", "task", "title", "brief", "updated_at"]
            .into_iter()
            .zip(row)
        {
            m.insert(k.into(), Value::String(v));
        }
        Ok(Value::Object(m))
    }

    pub fn open_owned(&self, id: &str, caller: &str, force: bool) -> Result<Decision> {
        let d = self.live_owned(id, caller, force)?;
        if d.status != "open" {
            return err(1, format!("{id} is {}", d.state()));
        }
        Ok(d)
    }

    /// Like `open_owned`, a blocked ask included.
    pub fn live_owned(&self, id: &str, caller: &str, force: bool) -> Result<Decision> {
        let d = self.get(id)?;
        if d.status != "open" && d.status != BLOCKED {
            return err(1, format!("{id} is {}", d.state()));
        }
        if !force && caller != d.session_id {
            return err(
                1,
                format!(
                    "{id} belongs to session {}; --force overrides",
                    d.session_id
                ),
            );
        }
        Ok(d)
    }

    pub fn amend(&self, id: &str, caller: &str, force: bool, a: AmendInput) -> Result<Decision> {
        if a.question.is_none()
            && a.options.is_none()
            && a.rec.is_none()
            && a.context.is_none()
            && a.body.is_none()
            && a.attach.is_empty()
        {
            return err(2, "nothing to amend");
        }
        if a.question.as_deref().is_some_and(blank) {
            return err(2, "a question is required");
        }
        if let Some(b) = &a.body {
            check_body(b)?;
        }
        let mut added = Vec::new();
        let done = self.immediate(|ib| {
            let d = ib.live_owned(id, caller, force)?;
            if d.prod.is_some() {
                return err(
                    1,
                    format!("{id} is a prod-action ask; withdraw and re-ask"),
                );
            }
            if d.kind == KIND_MANUAL && a.options.is_some() {
                return err(
                    1,
                    format!("{id} is a manual-step ask; its options are fixed"),
                );
            }
            let texts: Vec<String> = match &a.options {
                Some(o) => o.clone(),
                None => d.options.iter().map(|(_, t)| t.clone()).collect(),
            };
            let mut rec = a.rec.clone().unwrap_or_else(|| d.rec.clone());
            if a.options.is_some()
                && a.rec.is_none()
                && !LETTERS[..texts.len().min(LETTERS.len())].contains(rec.as_str())
            {
                rec.clear();
            }
            check_options(&texts, &rec)?;
            let mut body = d.body.clone();
            if let Some(b) = &a.body {
                body = if blank(b) { String::new() } else { b.clone() };
            }
            let question = a.question.clone().unwrap_or_else(|| d.question.clone());
            let context = a.context.clone().unwrap_or_else(|| d.context.clone());
            let mut confirmed = d.confirmed_at.clone();
            if d.kind == KIND_AGENT_RUNS && body != d.body {
                confirmed.clear();
            }
            if d.kind.is_empty() && a.body.is_some() && has_fence(&body) {
                return err(2, NEEDS_RUNNER);
            }
            let owner = format!("d{id}");
            let files = attach::check(&a.attach, ib.attach_usage(&owner)?)?;
            ib.exec(
                "UPDATE decisions SET question = ?1, body = ?2, context = ?3, rec = ?4, amended = 1, \
                 confirmed_at = ?5, updated_at = ?6, rev = rev + 1 WHERE id = ?7",
                params![question, body, context, rec, confirmed, stamp(), id],
            )?;
            if a.options.is_some() {
                ib.exec(
                    "DELETE FROM decision_options WHERE decision_id = ?1",
                    [id],
                )?;
                ib.insert_options(id, &texts)?;
            }
            ib.store_attachments(&owner, &files, &mut added)
        });
        if let Err(e) = done {
            attach::remove_copies(&added);
            return Err(e);
        }
        self.get(id)
    }
}

/// Fields left None keep the stored value.
#[derive(Default)]
pub struct AmendInput {
    pub question: Option<String>,
    pub options: Option<Vec<String>>,
    pub rec: Option<String>,
    pub context: Option<String>,
    pub body: Option<String>,
    /// Adds files or folders; nothing else about the ask changes.
    pub attach: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences() {
        assert!(has_fence("text\n```\nls\n```"));
        assert!(has_fence("  ~~~ Bash extra\nls\n~~~"));
        assert!(!has_fence("```sql\nselect 1\n```"));
        assert!(has_fence("```sql\nx\n```\n```zsh\nls\n```"));
        assert!(!has_fence("```json\n~~~\n```"));
        assert!(!has_fence("no fence `ls`"));
    }

    #[test]
    fn tasks() {
        assert!(check_task("1274").is_ok() && check_task("a_b-C").is_ok());
        assert!(
            check_task("bad task").is_err_and(
                |e| e.code == 2 && e.msg == "bad task 'bad task': letters, digits, - or _"
            )
        );
        assert!(check_task("").is_err());
    }
}
