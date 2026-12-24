//! Proposed tasks: agents propose, triage, ask the user and apply the answers.

use std::process::Command;

use chrono::Duration;
use serde_json::{Value, json};
use zen_core::args;
use zen_notion::{Client, Config, Error, Result, Task, text};

use super::ops::{self, NewTask, STATUS_ORDER};
use super::store::{Proposal, Store};
use super::{connect, emit, help, parse, require, say};

const WHY_LIMIT: usize = 300;
const ASK_LIMIT: usize = 10;
const EXPIRY_DAYS: i64 = 7;
const PSEUDO_TASK: &str = "proposals";

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn one_line<'a>(value: &'a str, flag: &str) -> Result<&'a str> {
    let line = value.trim();
    if line.is_empty() || line.contains(['\n', '\r']) || line.chars().count() > WHY_LIMIT {
        return Err(Error::usage(format!(
            "{flag} takes one non-empty line of at most {WHY_LIMIT}"
        )));
    }
    Ok(line)
}

fn clip(value: String) -> String {
    if value.chars().count() <= WHY_LIMIT {
        return value;
    }
    let mut cut: String = value.chars().take(WHY_LIMIT - 1).collect();
    cut.push('…');
    cut
}

/// The digits of `570` or `#570`.
fn digits(reference: &str) -> Option<&str> {
    let r = reference.trim();
    let d = r.strip_prefix('#').unwrap_or(r);
    (!d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())).then_some(d)
}

/// Stores a proposal without touching Notion; returns (id, status).
pub fn propose(
    cfg: &Config,
    new: &NewTask,
    why: Option<&str>,
    leftover: bool,
) -> Result<(i64, String)> {
    let Some(why) = why else {
        return Err(Error::usage(
            "agents do not create tasks: pass --why \"<one line>\" to propose it, or fix, fold or drop it",
        ));
    };
    let why = one_line(why, "--why")?;
    let title = new.title.trim();
    if title.is_empty() {
        return Err(Error::usage("title is empty"));
    }
    let origin = match new.related.first() {
        Some(r) => {
            digits(r).ok_or_else(|| Error::usage("a proposal's --related takes a task number"))?
        }
        None => "",
    };
    let name = cfg.project_name(cfg.project_id(&new.project)?);
    let level = if new.priority.is_empty() {
        ""
    } else {
        ops::agent_priority(&new.priority)?
    };
    let store = Store::open()?;
    // Write lock first, so two sessions cannot both insert the same title.
    store.exec("BEGIN IMMEDIATE", ())?;
    let wanted = title.to_lowercase();
    for row in store.select(&["open", "asked"])? {
        if row.project == name && row.title.to_lowercase() == wanted {
            if row.status == "open" {
                store.update(row.id, &[("why", &clip(format!("{} · {why}", row.why)))])?;
            }
            store.exec("COMMIT", ())?;
            return Ok((row.id, row.status));
        }
    }
    store.exec(
        "INSERT INTO task_proposals (title, project, origin, why, priority, human_only, human_approval, session_id, role, leftover, status, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'open', ?)",
        (
            title,
            name,
            origin,
            why,
            level,
            new.human_only,
            new.human_approval,
            env("AGENT_MANAGER_SESSION_ID"),
            env("ZEN_ROLE"),
            leftover,
            ops::stamp(ops::now()),
        ),
    )?;
    let id = store.db.last_insert_rowid();
    store.exec("COMMIT", ())?;
    Ok((id, "open".into()))
}

/// Creates a task on the user's words and keeps a `direct` row of it.
pub fn add_asked(client: &Client, cfg: &Config, new: &NewTask, words: &str) -> Result<Task> {
    let name = cfg.project_name(cfg.project_id(&new.project)?);
    let store = Store::open()?;
    store.exec(
        "INSERT INTO task_proposals (title, project, asked, session_id, role, status, created_at) VALUES (?, ?, ?, ?, ?, 'direct', ?)",
        (
            &new.title,
            name,
            words,
            env("AGENT_MANAGER_SESSION_ID"),
            env("ZEN_ROLE"),
            ops::stamp(ops::now()),
        ),
    )?;
    let id = store.db.last_insert_rowid();
    let task = match ops::add_task(client, cfg, new) {
        Ok(task) => task,
        Err(e) => {
            store.exec("DELETE FROM task_proposals WHERE id = ?", [id])?;
            return Err(e);
        }
    };
    let number = task.id.map_or_else(String::new, |i| i.to_string());
    store.update(id, &[("task_id", &number)])?;
    Ok(task)
}

/// (waiting proposals, today's --asked tasks); Nones without a usable db.
pub fn stored_counts() -> (Option<usize>, Option<usize>) {
    let count = || -> Result<(usize, usize)> {
        let store = Store::open()?;
        let waiting = store.select(&["open", "asked", "applying"])?.len();
        let since = ops::stamp(ops::local_midnight());
        let asked = store
            .select(&["direct"])?
            .iter()
            .filter(|p| p.created_at >= since)
            .count();
        Ok((waiting, asked))
    };
    match count() {
        Ok((waiting, asked)) => (Some(waiting), Some(asked)),
        Err(e) => {
            eprintln!("zen-board: {}", e.msg);
            (None, None)
        }
    }
}

fn inbox(args: &[&str]) -> Result<(i32, String, String)> {
    let done = Command::new("zen-inbox")
        .args(args)
        .output()
        .map_err(|e| Error::api(format!("zen-inbox: {e}")))?;
    Ok((
        done.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&done.stdout).into_owned(),
        String::from_utf8_lossy(&done.stderr).into_owned(),
    ))
}

fn parse_reply(command: &str, out: &str) -> Result<Value> {
    serde_json::from_str(out).map_err(|_| Error::api(format!("zen-inbox {command}: bad JSON")))
}

/// None when zen-inbox has no such decision.
fn show_decision(id: &str) -> Result<Option<Value>> {
    let (code, out, err) = inbox(&["show", id, "--json"])?;
    if code != 0 {
        if err.contains("no decision") {
            return Ok(None);
        }
        return Err(Error::api(format!("zen-inbox show: {}", err.trim())));
    }
    parse_reply("show", &out).map(Some)
}

/// The page id of an open task, None when it is closed or gone.
fn open_page(client: &Client, cfg: &Config, number: &str) -> Result<Option<String>> {
    match ops::task_of(client, cfg, number) {
        Ok(found) => Ok(STATUS_ORDER
            .contains(&found.status.as_str())
            .then(|| found.page_id.replace('-', ""))
            .filter(|p| !p.is_empty())),
        Err(e) if e.code == 2 => Ok(None),
        Err(e) => Err(e),
    }
}

/// The open origin, else the project's oldest open leftovers task, else "".
fn fold_target(proposal: &Proposal, tasks: &[Task]) -> String {
    let number = |t: &Task| t.id.map_or_else(|| "None".into(), |i| i.to_string());
    if tasks.iter().any(|t| number(t) == proposal.origin) {
        return proposal.origin.clone();
    }
    let age = |t: &Task| zen_core::time::iso_epoch(&t.created).unwrap_or(0.0);
    tasks
        .iter()
        .filter(|t| {
            t.id.is_some()
                && t.project == proposal.project
                && t.title.to_lowercase().contains("leftovers")
        })
        .min_by(|a, b| age(a).total_cmp(&age(b)))
        .map_or_else(String::new, number)
}

struct Outcome<'a> {
    verb: &'a str,
    by: &'a str,
    note: &'a str,
    reason: &'a str,
    target: &'a str,
}

fn carry_out(
    store: &Store,
    client: &Client,
    cfg: &Config,
    proposal: &Proposal,
    outcome: &Outcome,
) -> Result<String> {
    let Outcome {
        verb,
        by,
        note,
        reason,
        target,
    } = *outcome;
    let id = proposal.id;
    let target = if target.is_empty() {
        proposal.fold_into.as_str()
    } else {
        target
    };
    if verb == "drop" {
        store.settle(id, "dropped", by, reason, "")?;
        return Ok(format!("p{id} dropped: {}", proposal.title));
    }
    if verb == "fold" {
        let Some(page) = open_page(client, cfg, target)? else {
            store.reopen(id)?;
            return Ok(format!("p{id} reopened: #{target} is closed"));
        };
        let mut item = format!("{}: {}", proposal.title, proposal.why);
        if !note.is_empty() {
            item += &format!(" ({note})");
        }
        ops::append_todo(client, &page, &item, false)?;
        store.settle(id, "folded", by, reason, target)?;
        return Ok(format!("p{id} folded into #{target}: {}", proposal.title));
    }
    let origin = if proposal.origin.is_empty() {
        String::new()
    } else {
        format!(" from #{}", proposal.origin)
    };
    let mut paragraphs = vec![format!("Proposed{origin}: {}", proposal.why)];
    if !note.is_empty() {
        paragraphs.push(format!("Note: {note}"));
    }
    let mut related = Vec::new();
    if !proposal.origin.is_empty() {
        match ops::resolve(client, cfg, &proposal.origin) {
            Ok(page) => related.push(page),
            Err(e) if e.code == 2 => {}
            Err(e) => return Err(e),
        }
    }
    let new = NewTask {
        title: proposal.title.clone(),
        project: proposal.project.clone(),
        inbox: false,
        human_only: proposal.human_only,
        human_approval: proposal.human_approval,
        priority: proposal.priority.clone(),
        related,
        paragraphs,
    };
    let task = ops::add_task(client, cfg, &new)?;
    let number = task.id.map_or_else(String::new, |i| i.to_string());
    store.settle(id, "made", by, reason, &number)?;
    Ok(format!("p{id} made #{number}: {}", proposal.title))
}

/// Runs a claimed row's outcome and returns the change line. An error puts the
/// row back as it was read.
fn perform(
    store: &Store,
    client: &Client,
    cfg: &Config,
    proposal: &Proposal,
    outcome: &Outcome,
) -> Result<String> {
    carry_out(store, client, cfg, proposal, outcome).inspect_err(|_| {
        // The first error is the one to report.
        let _ = store.update(proposal.id, &[("status", &proposal.status)]);
    })
}

fn outcome_of(choice: char) -> &'static str {
    match choice {
        'm' => "make",
        'f' => "fold",
        'd' => "drop",
        _ => "",
    }
}

/// The outcome of a pick answer, "" for any other answer.
fn picked(proposal: &Proposal, decision: &Value) -> &'static str {
    if text(&decision["answer_kind"]) != "pick" {
        return "";
    }
    let option = match text(&decision["answer_option"]) {
        "" => "?",
        o => o,
    };
    "abcd"
        .find(option)
        .and_then(|i| proposal.choices.chars().nth(i))
        .map_or("", outcome_of)
}

/// A per-proposal failure is reported and skipped; a db failure ends the run.
fn report(id: i64, e: Error) -> Result<()> {
    if e.code == 3 && e.msg.starts_with("zen-flow db ") {
        return Err(e);
    }
    eprintln!("zen-board: p{id}: {}", e.msg);
    Ok(())
}

/// Acts on answered asks; returns (change lines, whether something failed).
fn apply_answers(store: &Store, client: &Client, cfg: &Config) -> Result<(Vec<String>, bool)> {
    let mut lines = Vec::new();
    let mut failed = false;
    for proposal in store.select(&["asked", "applying"])? {
        let id = proposal.id;
        if proposal.status == "applying" {
            lines.push(format!(
                "p{id} interrupted: check the board, then settle it"
            ));
            continue;
        }
        let mut act = || -> Result<()> {
            let decision = show_decision(&proposal.decision_id)?;
            let status = decision
                .as_ref()
                .map_or("withdrawn", |d| text(&d["status"]));
            if status == "open" {
                return Ok(());
            }
            let Some(decision) = decision.as_ref().filter(|_| status != "withdrawn") else {
                store.reopen(id)?;
                lines.push(format!("p{id} back to open: its ask is gone"));
                return Ok(());
            };
            let verb = picked(&proposal, decision);
            if verb.is_empty() {
                let said = ["answer_text", "note", "answer_kind"]
                    .iter()
                    .map(|k| text(&decision[*k]))
                    .find(|v| !v.is_empty())
                    .unwrap_or("");
                lines.push(format!("p{id} unsettled: {said}"));
                return Ok(());
            }
            if store.claim(&proposal)? {
                let outcome = Outcome {
                    verb,
                    by: "user",
                    note: text(&decision["note"]),
                    reason: "",
                    target: "",
                };
                lines.push(perform(store, client, cfg, &proposal, &outcome)?);
            }
            Ok(())
        };
        if let Err(e) = act() {
            report(id, e)?;
            failed = true;
        }
    }
    Ok((lines, failed))
}

fn expire_old(store: &Store) -> Result<Vec<String>> {
    let cutoff = ops::stamp(ops::now() - Duration::days(EXPIRY_DAYS));
    let mut lines = Vec::new();
    for proposal in store.select(&["asked"])? {
        if proposal.asked_at > cutoff {
            continue;
        }
        let open =
            show_decision(&proposal.decision_id)?.is_some_and(|d| text(&d["status"]) == "open");
        if !open {
            continue;
        }
        let (code, _, err) = inbox(&["withdraw", &proposal.decision_id, "--force"])?;
        // 3: withdrawn, but the gone session could not be told.
        if code != 0 && code != 3 {
            eprintln!("zen-board: p{}: {}", proposal.id, err.trim());
            continue;
        }
        store.settle(proposal.id, "expired", "", "", "")?;
        lines.push(format!("p{} expired: {}", proposal.id, proposal.title));
    }
    Ok(lines)
}

fn file_ask(store: &Store, proposal: &Proposal, target: &str, brief: &str) -> Result<String> {
    let choices = if target.is_empty() { "md" } else { "mfd" };
    let fold = format!("Fold into #{target} as a checklist line");
    let mut args = vec![
        "ask",
        PSEUDO_TASK,
        "-q",
        &proposal.title,
        "-o",
        "Make it a task",
    ];
    if !target.is_empty() {
        args.extend(["-o", &fold]);
    }
    args.extend(["-o", "Drop it"]);
    if !target.is_empty() {
        args.extend(["--rec", "b"]);
    }
    let mut context = vec![proposal.project.clone()];
    if !proposal.origin.is_empty() {
        context.push(format!("from #{}", proposal.origin));
    }
    let role = if proposal.role.is_empty() {
        "session"
    } else {
        &proposal.role
    };
    context.push(format!("by {role}: {}", proposal.why));
    let context = context.join(" · ");
    args.extend([
        "--context",
        &context,
        "--title",
        "New task proposals",
        "--brief",
        brief,
        "--json",
    ]);
    let (code, out, err) = inbox(&args)?;
    if code != 0 {
        return Err(Error::api(format!("zen-inbox ask: {}", err.trim())));
    }
    let reply = parse_reply("ask", &out)?;
    let decision = text(&reply["id"]);
    if decision.is_empty() {
        return Err(Error::api("zen-inbox ask returned no id"));
    }
    store.update(
        proposal.id,
        &[
            ("status", "asked"),
            ("decision_id", decision),
            ("choices", choices),
            ("fold_into", target),
            ("asked_at", &ops::stamp(ops::now())),
        ],
    )?;
    Ok(decision.to_string())
}

struct Asked {
    changes: Vec<String>,
    asked: Vec<String>,
    waiting: usize,
    failed: bool,
}

fn ask_user(store: &Store, client: &Client, cfg: &Config) -> Result<Asked> {
    let (mut changes, mut failed) = apply_answers(store, client, cfg)?;
    changes.extend(expire_old(store)?);
    let open = store.select(&["open"])?;
    let leftovers: Vec<&Proposal> = open.iter().filter(|p| p.leftover).collect();
    let waiting = store.select(&["asked"])?.len();
    let queued: Vec<&Proposal> = open.iter().filter(|p| !p.leftover).collect();
    let tasks = if !leftovers.is_empty() || (!queued.is_empty() && waiting == 0) {
        ops::open_tasks(client, cfg)?
    } else {
        Vec::new()
    };
    for proposal in leftovers {
        if !store.claim(proposal)? {
            continue;
        }
        let target = fold_target(proposal, &tasks);
        let outcome = Outcome {
            verb: if target.is_empty() { "drop" } else { "fold" },
            by: "triage",
            note: "",
            reason: "merge leftover",
            target: &target,
        };
        match perform(store, client, cfg, proposal, &outcome) {
            Ok(line) => changes.push(line),
            Err(e) => {
                report(proposal.id, e)?;
                failed = true;
            }
        }
    }
    let mut asked = Vec::new();
    if waiting == 0 {
        let batch = &queued[..queued.len().min(ASK_LIMIT)];
        let brief = format!(
            "{} to pick, {} more wait",
            batch.len(),
            queued.len() - batch.len()
        );
        for proposal in batch {
            let target = fold_target(proposal, &tasks);
            match file_ask(store, proposal, &target, &brief) {
                Ok(id) => asked.push(format!("p{} asked: {id}", proposal.id)),
                Err(e) => {
                    report(proposal.id, e)?;
                    failed = true;
                    break;
                }
            }
        }
    }
    Ok(Asked {
        changes,
        asked,
        waiting,
        failed,
    })
}

fn find(store: &Store, reference: &str) -> Result<Proposal> {
    let id: i64 = reference
        .trim()
        .to_lowercase()
        .strip_prefix('p')
        .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|d| d.parse().ok())
        .ok_or_else(|| {
            Error::usage(format!(
                "{} is not a proposal id like p12",
                zen_core::py::repr_str(reference)
            ))
        })?;
    store
        .select(&[])?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| Error::usage(format!("no proposal p{id}")))
}

fn merge(store: &Store, proposal: &Proposal, into: &str, reason: &str) -> Result<String> {
    store.exec("BEGIN IMMEDIATE", ())?;
    let source = find(store, &format!("p{}", proposal.id))?;
    let other = find(store, into)?;
    if source.status != "open"
        || other.status != "open"
        || other.id == source.id
        || other.project != source.project
    {
        store.exec("ROLLBACK", ())?;
        return Err(Error::usage(
            "merge --into takes another open proposal of the same project",
        ));
    }
    store.update(
        other.id,
        &[("why", &clip(format!("{} · {}", other.why, source.title)))],
    )?;
    store.settle(source.id, "merged", "triage", reason, "")?;
    store.exec("COMMIT", ())?;
    Ok(format!(
        "p{} merged into p{}: {}",
        source.id, other.id, source.title
    ))
}

fn changed(id: i64) -> Error {
    Error::usage(format!("p{id} changed meanwhile"))
}

fn triage_proposal(
    store: &Store,
    reference: &str,
    verb: &str,
    into: &str,
    why: &str,
) -> Result<String> {
    if !["fold", "drop", "merge"].contains(&verb) {
        return Err(Error::usage("triage takes fold, drop or merge"));
    }
    let reason = one_line(why, "--why")?;
    let proposal = find(store, reference)?;
    let id = proposal.id;
    if proposal.status != "open" {
        return Err(Error::usage(format!(
            "p{id} is {}: triage takes open ones",
            proposal.status
        )));
    }
    if verb == "merge" {
        return merge(store, &proposal, into, reason);
    }
    if verb == "drop" {
        if !store.claim(&proposal)? {
            return Err(changed(id));
        }
        store.settle(id, "dropped", "triage", reason, "")?;
        return Ok(format!("p{id} dropped: {}", proposal.title));
    }
    let (client, cfg) = connect()?;
    let target = if into.is_empty() {
        fold_target(&proposal, &ops::open_tasks(&client, &cfg)?)
    } else {
        let refused = || {
            Error::usage(format!(
                "--into {} is not an open task",
                zen_core::py::repr_str(into)
            ))
        };
        let number = digits(into).ok_or_else(refused)?;
        open_page(&client, &cfg, number)?.ok_or_else(refused)?;
        number.to_string()
    };
    if target.is_empty() {
        return Err(Error::usage("no open task to fold into: pass --into"));
    }
    if !store.claim(&proposal)? {
        return Err(changed(id));
    }
    let outcome = Outcome {
        verb,
        by: "triage",
        note: "",
        reason,
        target: &target,
    };
    perform(store, &client, &cfg, &proposal, &outcome)
}

fn settle_by_hand(store: &Store, reference: &str, verb: &str) -> Result<String> {
    if !["make", "fold", "drop"].contains(&verb) {
        return Err(Error::usage("settle takes make, fold or drop"));
    }
    let proposal = find(store, reference)?;
    let mut closed_without_pick = false;
    if proposal.status == "asked" {
        let decision = show_decision(&proposal.decision_id)?.unwrap_or(Value::Null);
        closed_without_pick =
            text(&decision["status"]) == "answered" && text(&decision["answer_kind"]) != "pick";
    }
    let id = proposal.id;
    if proposal.status != "applying" && !closed_without_pick {
        return Err(Error::usage(format!(
            "p{id} is not interrupted or answered in words: not settled"
        )));
    }
    let (client, cfg) = connect()?;
    let mut target = proposal.fold_into.clone();
    if verb == "fold" && target.is_empty() {
        target = fold_target(&proposal, &ops::open_tasks(&client, &cfg)?);
        if target.is_empty() {
            return Err(Error::usage("no open task to fold into"));
        }
    }
    if !store.claim(&proposal)? {
        return Err(changed(id));
    }
    let outcome = Outcome {
        verb,
        by: "user",
        note: "",
        reason: "",
        target: &target,
    };
    perform(store, &client, &cfg, &proposal, &outcome)
}

fn list(show_all: bool, as_json: bool) -> Result<i32> {
    let statuses: &[&str] = if show_all {
        &[]
    } else {
        &["open", "asked", "applying"]
    };
    let rows = Store::open()?.select(statuses)?;
    if as_json {
        emit(&rows.iter().map(Proposal::to_json).collect());
        return Ok(0);
    }
    for row in &rows {
        say(&row.line());
    }
    if rows.is_empty() {
        say("no proposals");
    }
    Ok(0)
}

pub fn run(args: &[String]) -> Result<i32> {
    let verbs = ["triage", "ask", "apply", "settle"];
    let at = args.iter().position(|a| !a.starts_with('-'));
    let group = args::parse(
        &args[..at.unwrap_or(args.len())],
        &["--all", "--json", "--help"],
        &[],
    )
    .map_err(Error::usage)?;
    if group.flag("--help") {
        return Ok(help());
    }
    let Some(at) = at else {
        return list(group.flag("--all"), group.flag("--json"));
    };
    let (verb, rest) = (args[at].as_str(), &args[at + 1..]);
    if !verbs.contains(&verb) {
        return Err(Error::usage(format!("no such command {verb}")));
    }
    let names: &[&str] = match verb {
        "triage" => &["PROPOSAL", "VERB"],
        "settle" => &["PROPOSAL", "OUTCOME"],
        _ => &[],
    };
    let flags: &[&str] = match verb {
        "ask" | "apply" => &["--json", "--help"],
        _ => &["--help"],
    };
    let values: &[&str] = if verb == "triage" {
        &["--into", "--why"]
    } else {
        &[]
    };
    let p = parse(rest, names, flags, values)?;
    if p.flag("--help") {
        return Ok(help());
    }
    match verb {
        "triage" => {
            let why = require(&p, "--why")?;
            let store = Store::open()?;
            let into = p.value("--into").unwrap_or("");
            say(&triage_proposal(&store, &p.pos[0], &p.pos[1], into, why)?);
        }
        "settle" => {
            let store = Store::open()?;
            say(&settle_by_hand(&store, &p.pos[0], &p.pos[1])?);
        }
        "ask" => {
            let store = Store::open()?;
            let (client, cfg) = connect()?;
            let result = ask_user(&store, &client, &cfg)?;
            if p.flag("--json") {
                emit(&json!({
                    "changes": result.changes,
                    "asked": result.asked,
                    "waiting": result.waiting,
                    "failed": result.failed,
                }));
            } else {
                for line in result.changes.iter().chain(&result.asked) {
                    say(line);
                }
                if result.waiting > 0 {
                    say(&format!(
                        "{} proposals still wait for your pick",
                        result.waiting
                    ));
                } else if result.asked.is_empty() {
                    say("no proposals");
                }
            }
            return Ok(i32::from(result.failed));
        }
        _ => {
            let store = Store::open()?;
            let (client, cfg) = connect()?;
            let (lines, failed) = apply_answers(&store, &client, &cfg)?;
            if p.flag("--json") {
                emit(&json!(lines));
            } else {
                for line in &lines {
                    say(line);
                }
            }
            return Ok(i32::from(failed));
        }
    }
    Ok(0)
}
