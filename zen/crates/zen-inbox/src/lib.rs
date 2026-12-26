//! zen-inbox: the decision inbox's store and command line.
//! Agents ask, the user answers from the watch panel (crate zen-tui). The parity cases pin output
//! and exit codes.

pub mod after;
pub mod am;
mod approval;
mod args;
pub mod ask;
pub mod attach;
pub mod client;
pub mod delivery;
mod delivery_state;
pub mod notes;
pub mod panel;
pub mod pass;
mod print_ranges;
mod release;
pub mod schema;
pub mod send;
pub mod store;
mod summary;
pub mod text;

use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;
use zen_core::py;

use args::{Flag, Parsed, array, b, s, short};
use ask::{AmendInput, AskInput, Filed};
use notes::NoteInput;
use store::{Error, Inbox, ProdAction};

const USAGE: &str = "Decision inbox: agents ask, the user answers from a live watcher.

Exit codes: 0 ok · 1 not found or wrong state · 2 usage ·
3 answer recorded, delivery failed or waiting for a session that is down ·
4 vault or db unavailable.";

const COMMANDS: &[(&str, &str)] = &[
    ("ask", "Record a decision; print its ID."),
    (
        "brief",
        "Set or replace a task's title and brief for the asking session.",
    ),
    ("amend", "Change an open decision, keeping its ID."),
    ("withdraw", "Close an open decision unanswered."),
    (
        "list",
        "Open decisions, held answers and failed deliveries.",
    ),
    ("show", "One decision in full."),
    (
        "answer",
        "Record an answer; it is sent once the session has no open decision.",
    ),
    (
        "ran",
        "Say you ran an approved --agent-runs ask; what was filed --after it opens.",
    ),
    (
        "resolve",
        "Close a decision settled in talk; nothing is sent for it.",
    ),
    (
        "retry",
        "Resend a session's failed or waiting answers, and its note replies.",
    ),
    ("watch", "Live view, one row per asking session."),
    ("projects", "Ask the board for each task's project."),
    (
        "approval",
        "Check or consume an approved prod-action ask, or a used release's push.",
    ),
    (
        "note",
        "Leave a note for the user in the panel (chief, or a session with a grant).",
    ),
    ("note-grant", "Let one session post one note."),
    ("notes", "Notes the panel shows, newest first."),
    ("read", "Mark notes read, or unread with --unread."),
    (
        "refile",
        "Move a note into TASK's thread; - clears its task.",
    ),
    ("delivery", "Undelivered messages and their transcripts."),
    (
        "delete",
        "Hide notes, closed decisions and chats; --purge removes them.",
    ),
    ("chats", "Chats to chief the panel shows, newest first."),
    ("attach", "Copy files or folders onto an ask or note."),
    (
        "attachments",
        "List an ask's or note's attachments, in attach order.",
    ),
];

const ATTACH: Flag = array(s(
    "attach",
    "copy a file or folder in (png jpg jpeg gif webp svg mmd; 10 MiB each, 12 files, 25 MiB), repeatable",
));

const APPROVAL: &[(&str, &str)] = &[
    (
        "use",
        "Consume the approval once; exit 1 with the reason if it does not match.",
    ),
    ("check", "Validate the approval without consuming it."),
    (
        "pending",
        "Print \"<id> <approved sha>\" per used release approval not yet pushed.",
    ),
    (
        "push",
        "Record S as the one push a used release approval lets through.",
    ),
    (
        "open",
        "Print each prod ask approved in the last 12 hours and not yet run.",
    ),
];

enum Fail {
    /// An inbox error: `zen-inbox: <msg>` with its code.
    Inbox(Error),
    /// A cobra usage error: the message, a help hint, exit 2.
    Usage(String),
    /// Output already printed; exit with this code.
    Exit(i32),
}

impl From<Error> for Fail {
    fn from(e: Error) -> Self {
        Fail::Inbox(e)
    }
}

type Out = Result<(), Fail>;

fn usage_err(msg: &str) -> Fail {
    Fail::Inbox(Error {
        msg: msg.into(),
        code: 2,
    })
}

fn out(s: &str) {
    zen_core::out::print(&format!("{s}\n"));
}

pub fn run(argv: Vec<OsString>) -> i32 {
    // A lossy conversion would let two different --cmd byte strings share one approval.
    let Ok(argv) = argv
        .into_iter()
        .map(OsString::into_string)
        .collect::<Result<Vec<String>, _>>()
    else {
        eprintln!("zen-inbox: arguments must be UTF-8");
        return 2;
    };
    match dispatch(&argv) {
        Ok(()) => 0,
        Err(Fail::Exit(code)) => code,
        Err(Fail::Inbox(e)) => {
            eprintln!("zen-inbox: {}", e.msg);
            e.code
        }
        Err(Fail::Usage(msg)) => {
            eprintln!("zen-inbox: {msg}\nTry 'zen-inbox --help' for help.");
            2
        }
    }
}

fn help(path: &str, about: &str, subs: &[(&str, &str)], flags: &[Flag]) {
    let mut t = format!("{about}\n\nUsage:\n  {path}");
    if subs.is_empty() {
        t += " [flags]\n";
    } else {
        t += " [command]\n\nAvailable Commands:\n";
        for (name, short) in subs {
            t += &format!("  {name:<11} {short}\n");
        }
    }
    t += "\nFlags:\n  -h, --help   help for this command\n";
    for f in flags {
        let sh = f.short.map_or("    ".to_owned(), |c| format!("-{c}, "));
        t += &format!("  {sh}--{}   {}\n", f.long, f.help);
    }
    zen_core::out::print(&t);
}

fn dispatch(argv: &[String]) -> Out {
    let Some(first) = argv.first() else {
        help("zen-inbox", USAGE, COMMANDS, &[]);
        return Err(Fail::Exit(2));
    };
    let rest = &argv[1..];
    match first.as_str() {
        "-h" | "--help" | "help" => {
            help("zen-inbox", USAGE, COMMANDS, &[]);
            Ok(())
        }
        "ask" => cmd_ask(rest),
        "brief" => cmd_brief(rest),
        "amend" => cmd_amend(rest),
        "withdraw" => cmd_withdraw(rest),
        "answer" => cmd_answer(rest),
        "ran" => cmd_ran(rest),
        "resolve" => cmd_resolve(rest),
        "retry" => cmd_retry(rest),
        "list" => cmd_list(rest),
        "delivery" => delivery::command(rest),
        "show" => cmd_show(rest),
        "projects" => cmd_projects(rest),
        "approval" => cmd_approval(rest),
        "note" => cmd_note(rest),
        "note-grant" => cmd_note_grant(rest),
        "notes" => cmd_notes(rest),
        "read" => cmd_read(rest),
        "refile" => cmd_refile(rest),
        "delete" => cmd_delete(rest),
        "chats" => cmd_chats(rest),
        "attach" => cmd_attach(rest),
        "attachments" => cmd_attachments(rest),
        // The binary starts the panel (crate zen-tui) before it gets here.
        "watch" => Err(usage_err("watch runs only as the first argument")),
        flag if flag.starts_with('-') => match args::parse(argv, &[]) {
            Err(e) => Err(Fail::Usage(e)),
            Ok(_) => {
                help("zen-inbox", USAGE, COMMANDS, &[]);
                Ok(())
            }
        },
        other => Err(Fail::Usage(format!(
            "unknown command \"{other}\" for \"zen-inbox\""
        ))),
    }
}

enum Arity {
    None,
    Exact(usize),
    Max(usize),
    Range(usize, usize),
    Min(usize),
    Any,
}

/// Parses a leaf command's flags and checks its argument count like cobra.
/// None means help was printed.
fn parse(
    path: &str,
    about: &str,
    argv: &[String],
    flags: &[Flag],
    arity: Arity,
) -> Result<Option<Parsed>, Fail> {
    let p = args::parse(argv, flags).map_err(Fail::Usage)?;
    if p.help {
        help(&format!("zen-inbox {path}"), about, &[], flags);
        return Ok(None);
    }
    let n = p.args.len();
    let bad = match arity {
        Arity::None if n > 0 => Some(format!(
            "unknown command \"{}\" for \"zen-inbox {path}\"",
            p.args[0]
        )),
        Arity::Exact(k) if n != k => Some(format!("accepts {k} arg(s), received {n}")),
        Arity::Max(k) if n > k => Some(format!("accepts at most {k} arg(s), received {n}")),
        Arity::Range(lo, hi) if n < lo || n > hi => Some(format!(
            "accepts between {lo} and {hi} arg(s), received {n}"
        )),
        Arity::Min(k) if n < k => Some(format!("requires at least {k} arg(s), only received {n}")),
        _ => None,
    };
    match bad {
        Some(msg) => Err(Fail::Usage(msg)),
        None => Ok(Some(p)),
    }
}

fn about(name: &str) -> &'static str {
    COMMANDS
        .iter()
        .chain(APPROVAL)
        .find(|(n, _)| *n == name)
        .map_or("", |(_, a)| a)
}

fn caller() -> String {
    std::env::var("AGENT_MANAGER_SESSION_ID").unwrap_or_default()
}

fn no_session() -> Fail {
    usage_err("no session: set AGENT_MANAGER_SESSION_ID or --session")
}

fn open() -> Result<Inbox, Fail> {
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            Fail::Inbox(Error {
                msg: "no home directory: $HOME is not defined".into(),
                code: 4,
            })
        })?;
    let path = store::db_path(&home)?;
    let mut ib = Inbox::open(&path)?;
    ib.self_id = caller();
    Ok(ib)
}

/// sid's agent-manager name, or sid when it has none.
fn session_name(sid: &str) -> String {
    zen_am::list_sessions()
        .and_then(|ss| {
            ss.into_iter()
                .find(|s| s.get("id").and_then(Value::as_str) == Some(sid))
        })
        .and_then(|s| {
            let name = s.get("name");
            py::truthy(name).then(|| name.map(py::str_of).unwrap_or_default())
        })
        .unwrap_or_else(|| sid.to_owned())
}

/// Has the board asked about task in the background, unless it answered
/// within the last day. `ZEN_INBOX_NO_SPAWN` turns it off (tests).
fn resolve_later(ib: &Inbox, task: &str) {
    if task.is_empty() || std::env::var_os("ZEN_INBOX_NO_SPAWN").is_some_and(|v| !v.is_empty()) {
        return;
    }
    if ib.project_fresh(task).unwrap_or(true) {
        return;
    }
    detach(&["projects", task]);
}

/// Starts `zen-inbox <args>` in its own process group without waiting for it.
fn detach(args: &[&str]) {
    use std::os::unix::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = Command::new(exe);
    cmd.arg0("zen-inbox")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let _ = cmd.spawn();
}

/// A --body value, read from stdin when it is "-"; one byte past the limit
/// is kept so the store reports an oversized body.
fn read_body(v: String) -> Result<String, Fail> {
    if v != "-" {
        return Ok(v);
    }
    let mut raw = Vec::new();
    std::io::stdin()
        .take(ask::BODY_MAX as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|e| usage_err(&format!("--body -: {e}")))?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

fn dumps(v: &Value) {
    out(&py::dumps(v, None));
}

const ASK_FLAGS: &[Flag] = &[
    short(s("question", "the question"), 'q'),
    short(array(s("option", "up to 4, in order")), 'o'),
    s("rec", "recommended option letter"),
    s("context", "context for this question"),
    s(
        "body",
        "markdown shown under the question, or - to read stdin",
    ),
    b("gate", "gate ID <task>.g"),
    s("title", "board task title"),
    s("brief", "1-3 lines of task context"),
    s("session", "asking session id"),
    b("json", "print the decision as JSON"),
    b(
        "manual",
        "a step the user runs by hand: options Done/Later, Done needs a typed y in the panel",
    ),
    b(
        "agent-runs",
        "with a command in --body: you run it after the answer; the panel tells the user not to",
    ),
    s("prod", "prod-action ask for ACTION (e.g. release)"),
    s("repo", "with --prod: repo name"),
    s("branch", "with --prod: target branch"),
    s("sha", "with --prod: full 40-char commit sha"),
    s("cmd", "with --prod run: the exact command"),
    s("after", "hide this ask until the ask with that ID has run"),
    ATTACH,
];

/// Keeps `ask --prod` and the plain ask apart.
fn prod_flags(p: &Parsed) -> Out {
    if p.changed("prod") {
        if ["question", "option", "rec", "gate", "manual"]
            .iter()
            .any(|n| p.changed(n))
        {
            return Err(usage_err(
                "--prod writes its own question and options; drop -q, -o, --rec, --gate and --manual",
            ));
        }
        return Ok(());
    }
    if ["repo", "branch", "sha", "cmd"]
        .iter()
        .any(|n| p.changed(n))
    {
        return Err(usage_err("--repo, --branch, --sha and --cmd need --prod"));
    }
    if !p.changed("question") {
        return Err(usage_err("required flag(s) \"question\" not set"));
    }
    Ok(())
}

fn cmd_ask(argv: &[String]) -> Out {
    let Some(p) = parse("ask", about("ask"), argv, ASK_FLAGS, Arity::Exact(1))? else {
        return Ok(());
    };
    prod_flags(&p)?;
    let mut session = p.str("session");
    if session.is_empty() {
        session = caller();
    }
    if session.is_empty() {
        return Err(no_session());
    }
    let body = read_body(p.str("body"))?;
    let ib = open()?;
    let input = AskInput {
        task: p.args[0].clone(),
        question: p.str("question"),
        body,
        options: p.array("option"),
        rec: p.str("rec"),
        context: p.str("context"),
        gate: p.flag("gate"),
        name: session_name(&session),
        session_id: session,
        title: p.str("title"),
        brief: p.str("brief"),
        prod: None,
        manual: p.flag("manual"),
        agent_runs: p.flag("agent-runs"),
        attach: p.array("attach"),
        after: p.str("after"),
    };
    if p.changed("after") && input.after.is_empty() {
        return Err(usage_err("--after needs the ID of an ask"));
    }
    let filed = if p.changed("prod") {
        let prod = ProdAction {
            action: p.str("prod"),
            repo: p.str("repo"),
            branch: p.str("branch"),
            sha: p.str("sha"),
            cmd: p.str("cmd"),
            ..ProdAction::default()
        };
        approval::check_prod(&prod)?;
        let warning = if prod.action == approval::RELEASE {
            let cwd = std::env::current_dir().unwrap_or_default();
            release::check(&prod, &cwd, &ib.home)?
        } else {
            None
        };
        let filed = ib.ask_prod(input, prod)?;
        if let Some(w) = warning {
            eprintln!("zen-inbox: {w}");
        }
        filed
    } else {
        Filed {
            ask: ib.ask(input)?,
            replaced: Vec::new(),
            existed: false,
        }
    };
    let d = &filed.ask;
    if filed.existed {
        eprintln!(
            "zen-inbox: {} ({}) already asks for this commit; nothing new filed",
            d.id, d.session_name
        );
    } else {
        resolve_later(&ib, &d.task);
    }
    if p.flag("json") {
        dumps(&d.json());
    } else {
        out(&d.id);
    }
    if d.status == after::BLOCKED {
        eprintln!("zen-inbox: {}; hidden until then", d.waits(false));
    }
    for line in ib.tell_replaced(d, &filed.replaced) {
        eprintln!("zen-inbox: {line}");
    }
    tell_waiting(&ib);
    Ok(())
}

/// Tells the askers of asks this command left waiting for good.
fn tell_waiting(ib: &Inbox) {
    for t in ib.tell_waiting() {
        eprintln!("zen-inbox: {}", t.text);
    }
}

fn cmd_ran(argv: &[String]) -> Out {
    let Some(p) = parse("ran", about("ran"), argv, &[], Arity::Max(1))? else {
        return Ok(());
    };
    let Some(id) = p.args.first() else {
        return Err(usage_err(
            "ran needs the ID of the ask you ran, such as: zen-inbox ran 12.1",
        ));
    };
    let ib = open()?;
    let Some(opened) = ib.ran(id)? else {
        out(&format!("{id} was already reported as run"));
        return Ok(());
    };
    out(&format!("{id} has run"));
    for o in opened {
        out(&format!("opened {o}: {}", ib.get(&o)?.question));
    }
    tell_waiting(&ib);
    Ok(())
}

fn cmd_brief(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        s("title", "board task title"),
        s("text", "1-3 lines of context"),
        s("session", "asking session id"),
        b("json", "print the row as JSON"),
    ];
    let Some(p) = parse("brief", about("brief"), argv, FLAGS, Arity::Exact(1))? else {
        return Ok(());
    };
    let mut sid = p.str("session");
    if sid.is_empty() {
        sid = caller();
    }
    if sid.is_empty() {
        return Err(no_session());
    }
    let ib = open()?;
    let task = &p.args[0];
    let row = ib.set_brief(&sid, task, p.opt("title"), p.opt("text"))?;
    if p.flag("json") {
        dumps(&row);
    } else {
        out(&format!("brief {task} for {sid}"));
    }
    Ok(())
}

fn cmd_amend(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        short(s("question", "new question"), 'q'),
        short(array(s("option", "new options, replacing all")), 'o'),
        s("rec", "recommended option letter"),
        s("context", "new context"),
        s(
            "body",
            "new markdown body, or - to read stdin; empty clears it",
        ),
        b("force", "amend another session's"),
        ATTACH,
    ];
    let Some(p) = parse("amend", about("amend"), argv, FLAGS, Arity::Exact(1))? else {
        return Ok(());
    };
    let body = match p.opt("body") {
        Some(v) => Some(read_body(v)?),
        None => None,
    };
    let ib = open()?;
    let options = p.array("option");
    let input = AmendInput {
        question: p.opt("question"),
        options: (!options.is_empty()).then_some(options),
        rec: p.opt("rec"),
        context: p.opt("context"),
        body,
        attach: p.array("attach"),
    };
    let d = ib.amend(&p.args[0], &caller(), p.flag("force"), input)?;
    out(&format!("amended {}", d.id));
    Ok(())
}

/// Prints a close's outcome; a failed send goes to stderr and exits 3.
fn report(ib: &Inbox, res: Option<&send::Delivery>, sid: &str, task: &str) -> Out {
    let msg = ib.describe(res, sid, task, "")?;
    if res.is_some_and(|r| !r.ok) {
        eprintln!("{msg}");
        return Err(Fail::Exit(3));
    }
    out(&msg);
    Ok(())
}

fn cmd_withdraw(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[b("force", "withdraw another session's")];
    let Some(p) = parse("withdraw", about("withdraw"), argv, FLAGS, Arity::Exact(1))? else {
        return Ok(());
    };
    let ib = open()?;
    let id = &p.args[0];
    let res = ib.withdraw(id, &caller(), p.flag("force"))?;
    tell_waiting(&ib);
    let d = ib.get(id)?;
    out(&format!("withdrew {id}"));
    match res {
        None => Ok(()),
        Some(r) if !r.message.is_empty() => {
            out(&r.message);
            Ok(())
        }
        Some(r) => report(&ib, Some(&r), &d.session_id, &d.task),
    }
}

fn cmd_answer(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        s("text", "free-text answer"),
        s("note", "note sent with the answer"),
        b("json", "print the decision as JSON"),
    ];
    let Some(p) = parse("answer", about("answer"), argv, FLAGS, Arity::Range(1, 2))? else {
        return Ok(());
    };
    let ib = open()?;
    let id = &p.args[0];
    let text = p.opt("text");
    let res = ib.answer(
        id,
        p.args.get(1).map(String::as_str),
        text.as_deref(),
        &p.str("note"),
    )?;
    tell_waiting(&ib);
    let d = ib.get(id)?;
    if p.flag("json") {
        dumps(&d.json());
        if res.as_ref().is_some_and(|r| !r.ok) {
            return Err(Fail::Exit(3));
        }
        return Ok(());
    }
    report(&ib, res.as_ref(), &d.session_id, &d.task)
}

fn cmd_resolve(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[s("note", "what the talk settled")];
    let Some(p) = parse("resolve", about("resolve"), argv, FLAGS, Arity::Exact(1))? else {
        return Ok(());
    };
    let ib = open()?;
    let id = &p.args[0];
    let res = ib.resolve(id, &p.str("note"))?;
    tell_waiting(&ib);
    let d = ib.get(id)?;
    out(&format!("resolved {id}"));
    match res {
        None => Ok(()),
        Some(r) => report(&ib, Some(&r), &d.session_id, &d.task),
    }
}

fn cmd_retry(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        b(
            "to-chief",
            "send the answers of a gone session to the one live chief, with a note that they were meant for it",
        ),
        b(
            "waiting",
            "one delivery pass over everything that waits for a session that was down",
        ),
    ];
    let Some(p) = parse("retry", about("retry"), argv, FLAGS, Arity::Max(1))? else {
        return Ok(());
    };
    let waiting = p.flag("waiting");
    if waiting == (p.args.len() == 1) {
        return Err(usage_err("give a session or --waiting"));
    }
    let ib = open()?;
    if waiting {
        return pass_waiting(&ib);
    }
    let session = &p.args[0];
    if p.flag("to-chief") {
        let res = ib.retry_to_chief(session)?;
        out(&format!(
            "sent {} to chief as {}",
            res.ids.join(", "),
            res.message_id
        ));
        return Ok(());
    }
    let res = ib.retry(session)?;
    let rep = match &res {
        Some(r) => report(&ib, Some(r), &r.session_id, ""),
        None => Ok(()),
    };
    let (replies, rerr) = ib.retry_notes(session);
    let mut failed = false;
    for r in &replies {
        if r.ok {
            out(&r.describe());
        } else {
            eprintln!("{}", r.describe());
            failed = true;
        }
    }
    rerr?;
    if res.is_none() && replies.is_empty() {
        return Err(Fail::Inbox(Error {
            msg: format!("no failed delivery for session {session}"),
            code: 1,
        }));
    }
    rep?;
    if failed {
        return Err(Fail::Exit(3));
    }
    Ok(())
}

/// One delivery pass: a line per item sent or left waiting; a failed send exits 3.
fn pass_waiting(ib: &Inbox) -> Out {
    let (outcomes, res) = ib.pass();
    let mut failed = false;
    for o in &outcomes {
        if o.failed {
            eprintln!("{}", o.text);
            failed = true;
        } else {
            out(&o.text);
        }
    }
    res?;
    if failed {
        return Err(Fail::Exit(3));
    }
    if outcomes.is_empty() {
        out("nothing waiting");
    }
    Ok(())
}

fn cmd_list(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        b("all", "every decision ever asked"),
        b("json", "print decisions as JSON"),
    ];
    let Some(p) = parse("list", about("list"), argv, FLAGS, Arity::None)? else {
        return Ok(());
    };
    let all = p.flag("all");
    let ib = open()?;
    if !all && !p.flag("json") {
        return Ok(summary::render(&ib)?);
    }
    let cond = if all {
        "1"
    } else {
        "status IN ('open', 'blocked') OR delivery IN ('held', 'sending', 'failed', 'waiting')"
    };
    let ds = ib.select(cond, [])?;
    if p.flag("json") {
        dumps(&Value::Array(
            ds.iter().map(store::Decision::json).collect(),
        ));
        return Ok(());
    }
    for d in ds {
        let mut state = d.state();
        if d.delivery != "none" {
            state = format!("{state}/{}", d.delivery);
        }
        out(&[d.id.as_str(), &state, &d.session_name, &d.question].join("\t"));
    }
    Ok(())
}

fn cmd_show(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[b("json", "print the decision as JSON")];
    let Some(p) = parse("show", about("show"), argv, FLAGS, Arity::Exact(1))? else {
        return Ok(());
    };
    let ib = open()?;
    let d = ib.get(&p.args[0])?;
    if p.flag("json") {
        dumps(&d.json());
        return Ok(());
    }
    let stuck = match d.status == after::BLOCKED {
        true => ib.stuck(&d)?,
        false => None,
    };
    let state = match &stuck {
        Some(s) if s.never => "never opens".into(),
        _ => d.state(),
    };
    out(&format!(
        "{}  [{}]  {} ({})  {}",
        d.id, state, d.session_name, d.session_id, d.created_at
    ));
    out(text::rstrip(&format!("#{} {}", d.task, d.title)));
    if !d.brief.is_empty() {
        out(&d.brief);
    }
    out(&d.question);
    if !d.body.is_empty() {
        out(&d.body);
    }
    if !d.context.is_empty() {
        out(&d.context);
    }
    for (letter, t) in &d.options {
        let mark = if *letter == d.rec {
            "  ← recommended"
        } else {
            ""
        };
        out(&format!("  {letter}) {t}{mark}"));
    }
    if d.status == after::BLOCKED {
        out(&d.waits(stuck.as_ref().is_some_and(|s| s.never)));
        if let Some(s) = stuck {
            let what = if s.never { "never opens: " } else { "" };
            out(&format!("{what}{}. {}", s.why, s.advice));
        }
    }
    if d.status == "answered" {
        match d.answer_kind.as_str() {
            "talk" => out(&format!("resolved in talk {}", d.note)),
            store::ANSWER_NOTE => out(&format!("closed by note: {}", d.note)),
            _ => out(&store::answer_line(&d, None)),
        }
        out(text::rstrip(&format!(
            "delivery: {} {} {}",
            d.delivery, d.message_id, d.delivery_error
        )));
    }
    if !d.ran_at.is_empty() {
        out(&format!("ran: {}", d.ran_at));
    }
    Ok(())
}

fn cmd_projects(argv: &[String]) -> Out {
    let Some(p) = parse("projects", about("projects"), argv, &[], Arity::Any)? else {
        return Ok(());
    };
    let ib = open()?;
    let tasks = if p.args.is_empty() {
        ib.unresolved()?
    } else {
        p.args
    };
    let (resolved, failed) = ib.resolve_projects(&tasks);
    out(&format!("resolved {resolved}, failed {failed}"));
    Ok(())
}

fn cmd_approval(argv: &[String]) -> Out {
    let path = "zen-inbox approval";
    let about = about("approval");
    let Some(first) = argv.first() else {
        help(path, about, APPROVAL, &[]);
        return Err(Fail::Exit(2));
    };
    let rest = &argv[1..];
    match first.as_str() {
        "use" | "check" => approval_use(first, rest),
        "pending" => approval_pending(rest),
        "push" => approval_push(rest),
        "open" => approval_open(rest),
        "-h" | "--help" | "help" => {
            help(path, about, APPROVAL, &[]);
            Ok(())
        }
        flag if flag.starts_with('-') => match args::parse(argv, &[]) {
            Err(e) => Err(Fail::Usage(e)),
            Ok(_) => {
                help(path, about, APPROVAL, &[]);
                Err(Fail::Exit(2))
            }
        },
        other => Err(Fail::Usage(format!(
            "unknown command \"{other}\" for \"{path}\""
        ))),
    }
}

/// `cmp.Or(by, caller(), "user")`.
fn user_or(by: String) -> String {
    [by, caller()]
        .into_iter()
        .find(|v| !v.is_empty())
        .unwrap_or_else(|| "user".into())
}

fn approval_use(name: &str, argv: &[String]) -> Out {
    const USE: &[Flag] = &[
        b(
            "match",
            "use the oldest approved unused ask bound to these fields",
        ),
        s("action", "the prod action (e.g. release)"),
        s("repo", "repo name"),
        s("branch", "target branch"),
        s("sha", "full 40-char commit sha"),
        s("cmd", "with --action run: the exact command, byte for byte"),
        s(
            "by",
            "who uses it (default $AGENT_MANAGER_SESSION_ID, else user)",
        ),
    ];
    let flags = if name == "use" {
        USE
    } else {
        &USE[..USE.len() - 1]
    };
    let path = format!("approval {name}");
    let Some(p) = parse(&path, about(name), argv, flags, Arity::Max(1))? else {
        return Ok(());
    };
    let matching = p.flag("match");
    if matching == (p.args.len() == 1) {
        return Err(usage_err("give an approval ID or --match, not both"));
    }
    let want = ProdAction {
        action: p.str("action"),
        repo: p.str("repo"),
        branch: p.str("branch"),
        sha: p.str("sha"),
        cmd: p.str("cmd"),
        ..ProdAction::default()
    };
    approval::check_prod(&want)?;
    let by = if name == "use" {
        user_or(p.str("by"))
    } else {
        String::new()
    };
    let ib = open()?;
    let (id, got) = if matching {
        ib.approval_match(&want, &by)?
    } else {
        let id = p.args[0].clone();
        let got = ib.approval(&id, &want, &by)?;
        (id, got)
    };
    if name == "use" {
        tell_waiting(&ib);
        out(&format!("used {id} by {}", got.used_by));
    } else {
        out(&format!("approved {id}"));
    }
    Ok(())
}

fn approval_pending(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[s("repo", "repo name"), s("branch", "target branch")];
    let Some(p) = parse(
        "approval pending",
        about("pending"),
        argv,
        FLAGS,
        Arity::None,
    )?
    else {
        return Ok(());
    };
    let (repo, branch) = (p.str("repo"), p.str("branch"));
    approval::check_target(&ProdAction {
        action: approval::RELEASE.into(),
        repo: repo.clone(),
        branch: branch.clone(),
        ..ProdAction::default()
    })?;
    let ib = open()?;
    let found = ib.releases_pending(&repo, &branch)?;
    if found.is_empty() {
        return Err(Fail::Inbox(Error {
            msg: format!("no used release approval awaiting its push for {repo} {branch}"),
            code: 1,
        }));
    }
    for f in found {
        out(&format!("{} {}", f.id, f.sha));
    }
    Ok(())
}

fn approval_push(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        s("repo", "repo name"),
        s("branch", "target branch"),
        s("sha", "full 40-char sha being pushed"),
        s(
            "by",
            "who pushes (default $AGENT_MANAGER_SESSION_ID, else user)",
        ),
    ];
    let Some(p) = parse("approval push", about("push"), argv, FLAGS, Arity::Exact(1))? else {
        return Ok(());
    };
    let (repo, branch, sha) = (p.str("repo"), p.str("branch"), p.str("sha"));
    approval::check_prod(&ProdAction {
        action: approval::RELEASE.into(),
        repo: repo.clone(),
        branch: branch.clone(),
        sha: sha.clone(),
        ..ProdAction::default()
    })?;
    let by = user_or(p.str("by"));
    let ib = open()?;
    let id = &p.args[0];
    let got = ib.release_push(id, &repo, &branch, &sha, &by)?;
    tell_waiting(&ib);
    let short: String = got.pushed_sha.chars().take(12).collect();
    out(&format!("pushed {id} at {short} by {}", got.pushed_by));
    Ok(())
}

fn approval_open(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[b("json", "print the approvals as a JSON list")];
    let Some(p) = parse("approval open", about("open"), argv, FLAGS, Arity::None)? else {
        return Ok(());
    };
    let ib = open()?;
    let found = ib.approvals_open()?;
    if p.flag("json") {
        dumps(&Value::Array(found.iter().map(|o| o.json()).collect()));
    } else {
        for o in &found {
            out(&o.line());
        }
    }
    if found.is_empty() {
        return Err(Fail::Exit(1));
    }
    Ok(())
}

fn cmd_note(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        s("title", "one line, at most 120 characters"),
        s("body", "markdown body, or - to read stdin"),
        s("session", "sending session id"),
        ATTACH,
    ];
    let Some(p) = parse("note", about("note"), argv, FLAGS, Arity::Max(1))? else {
        return Ok(());
    };
    let me = caller();
    let session = p.str("session");
    if !me.is_empty() && !session.is_empty() && session != me {
        return Err(Fail::Inbox(Error {
            msg: "--session must be your own session id".into(),
            code: 1,
        }));
    }
    let session_id = if session.is_empty() { me } else { session };
    if session_id.is_empty() {
        return Err(no_session());
    }
    let body = read_body(p.str("body"))?;
    let ib = open()?;
    let input = NoteInput {
        task: p.args.first().cloned().unwrap_or_default(),
        title: p.str("title"),
        body,
        name: session_name(&session_id),
        session_id,
        attach: p.array("attach"),
    };
    let n = ib.add_note(&input)?;
    resolve_later(&ib, &n.task);
    out(&n.label());
    Ok(())
}

fn cmd_attach(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[b("force", "attach to another session's ask or note")];
    let Some(p) = parse("attach", about("attach"), argv, FLAGS, Arity::Min(2))? else {
        return Ok(());
    };
    let ib = open()?;
    for a in ib.attach(&p.args[0], &caller(), p.flag("force"), &p.args[1..])? {
        out(&format!(
            "attached {} ({}, {} bytes)",
            a.name, a.kind, a.bytes
        ));
    }
    Ok(())
}

fn cmd_attachments(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[b("json", "print as JSON")];
    let Some(p) = parse(
        "attachments",
        about("attachments"),
        argv,
        FLAGS,
        Arity::Exact(1),
    )?
    else {
        return Ok(());
    };
    let list = open()?.attachments(&p.args[0])?;
    if p.flag("json") {
        dumps(&Value::Array(
            list.iter().map(attach::Attachment::json).collect(),
        ));
        return Ok(());
    }
    for a in list {
        if a.missing() {
            out(&format!("missing: {}", a.name));
        } else {
            out(&format!(
                "{}  {}  {} bytes  {}",
                a.name, a.kind, a.bytes, a.path
            ));
        }
    }
    Ok(())
}

fn cmd_note_grant(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        s("task", "only a note on this task"),
        s("expires", "lifetime, like 90m or 6h (default 12h0m0s)"),
    ];
    let Some(p) = parse(
        "note-grant",
        about("note-grant"),
        argv,
        FLAGS,
        Arity::Exact(1),
    )?
    else {
        return Ok(());
    };
    let expires = p.opt("expires").unwrap_or_else(|| "12h0m0s".into());
    let ttl = notes::parse_duration(&expires).map_err(|e| usage_err(&format!("--expires: {e}")))?;
    let mut issued_by = "user".to_owned();
    let me = caller();
    if !me.is_empty() {
        issued_by = session_name(&me);
        if issued_by != notes::NOTE_SENDER {
            return Err(Fail::Inbox(Error {
                msg: "only chief or a caller with no session may issue a note grant".into(),
                code: 1,
            }));
        }
    }
    let ib = open()?;
    let id = ib.issue_grant(&p.args[0], &p.str("task"), &issued_by, ttl)?;
    out(&format!("g{id}"));
    Ok(())
}

fn cmd_notes(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        b("all", "include hidden read notes"),
        b("json", "print notes as JSON"),
    ];
    let Some(p) = parse("notes", about("notes"), argv, FLAGS, Arity::None)? else {
        return Ok(());
    };
    let ib = open()?;
    let ns = ib.notes(p.flag("all"))?;
    if p.flag("json") {
        dumps(&Value::Array(ns.iter().map(notes::Note::json).collect()));
        return Ok(());
    }
    for n in &ns {
        out(&n.line());
    }
    Ok(())
}

fn cmd_read(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        b("all", "every visible note"),
        b("unread", "mark unread instead"),
    ];
    let Some(p) = parse("read", about("read"), argv, FLAGS, Arity::Any)? else {
        return Ok(());
    };
    let all = p.flag("all");
    if all == !p.args.is_empty() {
        return Err(usage_err("give note IDs or --all"));
    }
    let ids = p
        .args
        .iter()
        .map(|a| notes::parse_note_id(a))
        .collect::<store::Result<Vec<_>>>()?;
    let ib = open()?;
    let read = !p.flag("unread");
    if all {
        ib.mark_all_notes(read)?;
    } else {
        ib.mark_notes(&ids, read)?;
    }
    Ok(())
}

fn cmd_refile(argv: &[String]) -> Out {
    let Some(p) = parse("refile", about("refile"), argv, &[], Arity::Exact(2))? else {
        return Ok(());
    };
    let id = notes::parse_note_id(&p.args[0])?;
    let ib = open()?;
    let n = ib.refile(id, &p.args[1])?;
    let to = if n.task.is_empty() {
        "no task".to_owned()
    } else {
        format!("#{}", n.task)
    };
    out(&format!("{} → {to}", n.label()));
    Ok(())
}

fn cmd_delete(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[
        s("task", "every closed decision, note and chat of this task"),
        b(
            "purge",
            "remove the rows and their children instead of hiding them",
        ),
        b("dry-run", "run the checks and print what would change"),
        b("json", "print the result as JSON"),
    ];
    let Some(p) = parse("delete", about("delete"), argv, FLAGS, Arity::Any)? else {
        return Ok(());
    };
    let ib = open()?;
    let dry_run = p.flag("dry-run");
    let res = ib.delete(&p.args, &p.str("task"), p.flag("purge"), dry_run)?;
    if p.flag("json") {
        let deleted: Vec<Value> = res
            .deleted
            .iter()
            .map(|(id, kind, mode)| serde_json::json!({"id": id, "kind": kind, "mode": mode}))
            .collect();
        let skipped: Vec<Value> = res
            .skipped
            .iter()
            .map(|(id, reason, _)| serde_json::json!({"id": id, "reason": reason}))
            .collect();
        dumps(&serde_json::json!({"dry_run": dry_run, "deleted": deleted, "skipped": skipped}));
    } else {
        for (id, _, mode) in &res.deleted {
            let verb = match (dry_run, *mode) {
                (true, m) => format!("would {m}"),
                (false, "purge") => "purged".into(),
                (false, _) => "hid".into(),
            };
            out(&format!("{verb} {id}"));
        }
        for (id, reason, msg) in &res.skipped {
            if res.refused {
                eprintln!("{msg}");
            } else {
                eprintln!("skipped {id}: {reason}");
            }
        }
    }
    if res.refused {
        return Err(Fail::Exit(1));
    }
    Ok(())
}

fn cmd_chats(argv: &[String]) -> Out {
    const FLAGS: &[Flag] = &[b("json", "print chats as JSON")];
    let Some(p) = parse("chats", about("chats"), argv, FLAGS, Arity::Max(1))? else {
        return Ok(());
    };
    let task = p.args.first().cloned().unwrap_or_default();
    let ib = open()?;
    let cs = ib.chats(&task)?;
    if p.flag("json") {
        dumps(&Value::Array(cs.iter().map(notes::Chat::json).collect()));
        return Ok(());
    }
    let at = store::now();
    for c in &cs {
        let scope = if c.task.is_empty() {
            "-".to_owned()
        } else {
            format!("#{}", c.task)
        };
        out(&format!(
            "{} · {scope} · {} · {} · {}",
            c.label(),
            store::age(&c.sent_at, at),
            c.status,
            text::first_line(&c.text, 60)
        ));
    }
    Ok(())
}
