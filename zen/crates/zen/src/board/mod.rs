//! zen-board: the everyday zen-flow board ops over the Notion REST API.

mod ops;
mod proposals;
mod store;

use std::ffi::OsString;

use serde_json::{Value, json};
use zen_core::args::{self, Parsed};
use zen_core::{out, py};
use zen_notion::{Client, Config, Error, Result, Task, load_token};

use ops::{NewTask, today};

const HELP: &str = "Run the everyday zen-flow board ops.

usage: zen-board <command> [args] [--json]
  check                              open tasks and today's counts
  counts                             per project: open, opened, closed
  next [--agent]                     one recommendation and why
  start <task>                       Status = In Progress
  done <task> [--note TEXT]          Status = Done, then the note
  add <title> --project P [--inbox] [--human-only] [--human-approval]
      [--priority low|medium] [--related <task>]... [--why LINE]
      [--asked WORDS] [--leftover]   agents only propose
  proposals [--all] | proposals triage|ask|apply|settle ...
  priority <task> low|medium|none
  relate <task> <task>...
  note <task> <text>
  wontdo <task> --note TEXT
  checklist <task> <item> [--check] [--mine]
  stale [--days N]
  project <task>

<task> is 570, #570, a Notion page URL or a page UUID.
Exit codes: 1 API or zen-inbox error, 2 usage or not found, 3 token/config/db.
";

fn connect() -> Result<(Client, Config)> {
    let cfg = Config::load()?;
    Ok((Client::new(load_token()?), cfg))
}

fn emit(value: &Value) {
    out::print(&format!("{}\n", py::dumps_utf8(value, None)));
}

fn say(line: &str) {
    out::print(&format!("{line}\n"));
}

fn show(task: &Task, as_json: bool) {
    if as_json {
        emit(&task.to_json());
    } else {
        say(&task.line());
    }
}

/// A command line with exactly `names` positionals.
fn parse(args: &[String], names: &[&str], flags: &[&str], values: &[&str]) -> Result<Parsed> {
    let p = args::parse(args, flags, values).map_err(Error::usage)?;
    if p.flag("--help") {
        return Ok(p);
    }
    if p.pos.len() < names.len() {
        return Err(Error::usage(format!(
            "missing argument {}",
            names[p.pos.len()]
        )));
    }
    if p.pos.len() > names.len() {
        return Err(Error::usage(format!(
            "got unexpected extra argument ({})",
            p.pos[names.len()..].join(" ")
        )));
    }
    Ok(p)
}

fn require<'a>(p: &'a Parsed, name: &str) -> Result<&'a str> {
    p.value(name)
        .ok_or_else(|| Error::usage(format!("missing option {name}")))
}

const FLAGS: &[&str] = &["--json", "--help"];

fn check(args: &[String]) -> Result<i32> {
    let p = parse(args, &[], FLAGS, &[])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let (client, cfg) = connect()?;
    let tasks = ops::open_tasks(&client, &cfg)?;
    if p.flag("--json") {
        emit(&Value::Array(tasks.iter().map(Task::to_json).collect()));
        return Ok(0);
    }
    for task in &tasks {
        say(&task.line());
    }
    if tasks.is_empty() {
        say("nothing open");
    }
    // The list above is the answer; the summary must not fail it.
    match ops::board_counts(&client, &cfg, &tasks) {
        Ok(counts) => say(&counts.block()),
        Err(e) => eprintln!("zen-board: counts: {}", e.msg),
    }
    Ok(0)
}

fn counts(args: &[String]) -> Result<i32> {
    let p = parse(args, &[], FLAGS, &[])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let (client, cfg) = connect()?;
    let tasks = ops::open_tasks(&client, &cfg)?;
    let counts = ops::board_counts(&client, &cfg, &tasks)?;
    if p.flag("--json") {
        emit(&counts.to_json());
    } else {
        say(&counts.block());
    }
    Ok(0)
}

fn next(args: &[String]) -> Result<i32> {
    let p = parse(args, &[], &["--json", "--agent", "--help"], &[])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let (client, cfg) = connect()?;
    let tasks = ops::open_tasks(&client, &cfg)?;
    let (pick, reason, rule) = ops::recommend(&tasks, &cfg.next_order, p.flag("--agent"));
    if p.flag("--json") {
        emit(&json!({
            "task": pick.map(Task::to_json),
            "reason": reason,
            "rule": (!rule.is_empty()).then_some(rule),
        }));
        return Ok(0);
    }
    match pick {
        None => say(&reason),
        Some(task) => {
            say(&task.line());
            say(&format!("  why: {reason}"));
        }
    }
    Ok(0)
}

fn start(args: &[String]) -> Result<i32> {
    let p = parse(args, &["TASK"], FLAGS, &[])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let (client, cfg) = connect()?;
    let page = ops::resolve(&client, &cfg, &p.pos[0])?;
    let props = json!({"Status": {"select": {"name": ops::IN_PROGRESS}}});
    let task = ops::set_properties(&client, &cfg, &page, props)?;
    show(&task, p.flag("--json"));
    Ok(0)
}

fn done(args: &[String]) -> Result<i32> {
    let p = parse(args, &["TASK"], FLAGS, &["--note"])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let (client, cfg) = connect()?;
    let page = ops::resolve(&client, &cfg, &p.pos[0])?;
    let task = ops::conclude(&client, &cfg, &page, ops::DONE)?;
    if let Some(note) = p.value("--note").filter(|n| !n.is_empty()) {
        ops::append_note(&client, &page, note)?;
    }
    show(&task, p.flag("--json"));
    Ok(0)
}

fn wontdo(args: &[String]) -> Result<i32> {
    let p = parse(args, &["TASK"], FLAGS, &["--note"])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let note = require(&p, "--note")?;
    if note.trim().is_empty() {
        return Err(Error::usage("--note must say why"));
    }
    let (client, cfg) = connect()?;
    let page = ops::resolve(&client, &cfg, &p.pos[0])?;
    let task = ops::conclude(&client, &cfg, &page, ops::WONT_DO)?;
    ops::append_note(&client, &page, note)?;
    show(&task, p.flag("--json"));
    Ok(0)
}

/// The agent env variables of zen-tui's guard: this stops habit, not an attacker.
fn is_agent() -> bool {
    [
        "AGENT_MANAGER_SESSION_ID",
        "AGENT_MANAGER_AGENT_PID",
        "CLAUDECODE",
    ]
    .iter()
    .any(|n| std::env::var_os(n).is_some_and(|v| !v.is_empty()))
}

fn add(args: &[String]) -> Result<i32> {
    let p = parse(
        args,
        &["TITLE"],
        &[
            "--inbox",
            "--human-only",
            "--human-approval",
            "--leftover",
            "--json",
            "--help",
        ],
        &["--project", "--priority", "--related", "--why", "--asked"],
    )?;
    if p.flag("--help") {
        return Ok(help());
    }
    let project = require(&p, "--project")?;
    let title = &p.pos[0];
    let agent = is_agent();
    let words = match p.value("--asked") {
        None => None,
        Some(asked) => {
            let words = asked.trim();
            let role = std::env::var("ZEN_ROLE").unwrap_or_default();
            if agent && !(role.is_empty() || role == "chief") {
                return Err(Error::usage(
                    "only chief or a session the user talks to may pass --asked",
                ));
            }
            if words.is_empty() {
                return Err(Error::usage("--asked needs the user's words"));
            }
            Some(words)
        }
    };
    let new = NewTask {
        title: title.clone(),
        project: project.to_string(),
        inbox: p.flag("--inbox"),
        human_only: p.flag("--human-only"),
        human_approval: p.flag("--human-approval"),
        priority: p.value("--priority").unwrap_or("").to_string(),
        related: p.values("--related"),
        paragraphs: Vec::new(),
    };
    let leftover = p.flag("--leftover");
    if leftover || (agent && words.is_none()) {
        let cfg = Config::load()?;
        let (ident, status) = proposals::propose(&cfg, &new, p.value("--why"), leftover)?;
        if p.flag("--json") {
            emit(&json!({"proposal": ident, "status": status, "id": null}));
        } else {
            say(&format!(
                "proposed p{ident} (no task created; the user picks)"
            ));
        }
        return Ok(0);
    }
    let (client, cfg) = connect()?;
    let quoted = |mut new: NewTask, words: &str| {
        new.paragraphs = vec![format!("Asked by the user: \"{words}\"")];
        new
    };
    let task = match words {
        None => ops::add_task(&client, &cfg, &new)?,
        Some(w) if agent => proposals::add_asked(&client, &cfg, &quoted(new, w), w)?,
        Some(w) => ops::add_task(&client, &cfg, &quoted(new, w))?,
    };
    if p.flag("--json") {
        emit(&task.to_json());
    } else {
        say(&task.id.map_or_else(String::new, |i| i.to_string()));
    }
    Ok(0)
}

fn priority(args: &[String]) -> Result<i32> {
    let p = parse(args, &["TASK", "VALUE"], FLAGS, &[])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let (client, cfg) = connect()?;
    let page = ops::resolve(&client, &cfg, &p.pos[0])?;
    let task = ops::set_priority(&client, &cfg, &page, &p.pos[1])?;
    show(&task, p.flag("--json"));
    Ok(0)
}

fn relate(args: &[String]) -> Result<i32> {
    let p = args::parse(args, FLAGS, &[]).map_err(Error::usage)?;
    if p.flag("--help") {
        return Ok(help());
    }
    if p.pos.len() < 2 {
        return Err(Error::usage("missing argument: <task> <task>..."));
    }
    let (client, cfg) = connect()?;
    let page = ops::resolve(&client, &cfg, &p.pos[0])?;
    let others = p.pos[1..]
        .iter()
        .map(|o| ops::resolve(&client, &cfg, o))
        .collect::<Result<Vec<_>>>()?;
    let task = ops::relate(&client, &cfg, &page, others)?;
    show(&task, p.flag("--json"));
    Ok(0)
}

fn note(args: &[String]) -> Result<i32> {
    let p = parse(args, &["TASK", "BODY"], FLAGS, &[])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let (client, cfg) = connect()?;
    let page = ops::resolve(&client, &cfg, &p.pos[0])?;
    ops::append_note(&client, &page, &p.pos[1])?;
    if p.flag("--json") {
        emit(&json!({"page_id": page, "note": p.pos[1]}));
    } else {
        say(&format!("noted {}", p.pos[0]));
    }
    Ok(0)
}

fn checklist(args: &[String]) -> Result<i32> {
    let p = parse(
        args,
        &["TASK", "ITEM"],
        &["--check", "--mine", "--json", "--help"],
        &[],
    )?;
    if p.flag("--help") {
        return Ok(help());
    }
    let item = &p.pos[1];
    if item.trim().is_empty() {
        return Err(Error::usage("item is empty"));
    }
    if p.flag("--mine") && p.flag("--check") {
        return Err(Error::usage("--mine adds an item; not with --check"));
    }
    let (client, cfg) = connect()?;
    let page = ops::resolve(&client, &cfg, &p.pos[0])?;
    let result = ops::checklist_item(
        &client,
        &cfg,
        &page,
        item,
        p.flag("--check"),
        p.flag("--mine"),
    )?;
    if p.flag("--json") {
        emit(&result.to_json());
        return Ok(0);
    }
    let num = result.id.map_or_else(|| "#?".into(), |i| format!("#{i}"));
    let oldest = result
        .oldest_days
        .map_or_else(|| "-".into(), |d| format!("{d}d"));
    say(&format!("{num}  open {}  oldest {oldest}", result.open));
    Ok(0)
}

fn project(args: &[String]) -> Result<i32> {
    let p = parse(args, &["TASK"], FLAGS, &[])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let (client, cfg) = connect()?;
    let found = ops::task_of(&client, &cfg, &p.pos[0])?;
    let mapped = cfg.projects.iter().any(|(n, _)| *n == found.project);
    let name = if mapped { found.project.as_str() } else { "" };
    let tag = cfg
        .tags
        .iter()
        .find(|(n, _)| n == name)
        .map_or(name, |(_, t)| t);
    if p.flag("--json") {
        emit(&json!({"id": found.id, "project": name, "tag": tag}));
    } else {
        say(tag);
    }
    Ok(0)
}

fn stale(args: &[String]) -> Result<i32> {
    let p = parse(args, &[], FLAGS, &["--days"])?;
    if p.flag("--help") {
        return Ok(help());
    }
    let days = match p.value("--days") {
        None => 14,
        Some(v) => v
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|d| *d >= 1)
            .ok_or_else(|| Error::usage(format!("invalid value for --days: {v}")))?,
    };
    let (client, cfg) = connect()?;
    let rows = ops::stale_tasks(&client, &cfg, days, today())?;
    if p.flag("--json") {
        let rows = rows
            .iter()
            .map(|(task, note, age)| {
                let mut row = task.to_json();
                row["last_note"] = json!((!note.is_empty()).then_some(note));
                row["age_days"] = json!(age);
                row
            })
            .collect();
        emit(&Value::Array(rows));
        return Ok(0);
    }
    for (task, note, age) in &rows {
        let seen = if note.is_empty() {
            "no note".to_string()
        } else {
            format!("note {note}")
        };
        say(&format!("{}  ({age}d, {seen})", task.line()));
    }
    if rows.is_empty() {
        say("nothing stale");
    }
    Ok(0)
}

fn help() -> i32 {
    out::print(HELP);
    0
}

fn dispatch(args: &[String]) -> Result<i32> {
    let Some((command, rest)) = args.split_first() else {
        help();
        return Ok(2);
    };
    match command.as_str() {
        "--help" => Ok(help()),
        "check" => check(rest),
        "counts" => counts(rest),
        "next" => next(rest),
        "start" => start(rest),
        "done" => done(rest),
        "add" => add(rest),
        "proposals" => proposals::run(rest),
        "priority" => priority(rest),
        "relate" => relate(rest),
        "note" => note(rest),
        "wontdo" => wontdo(rest),
        "checklist" => checklist(rest),
        "project" => project(rest),
        "stale" => stale(rest),
        other => Err(Error::usage(format!("no such command {other}"))),
    }
}

pub fn run(raw: Vec<OsString>) -> i32 {
    dispatch(&args::text(raw)).unwrap_or_else(|e| {
        eprintln!("zen-board: {}", e.msg);
        e.code
    })
}
