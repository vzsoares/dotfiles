//! zen: one binary for the zen-* tools. Called as `zen-<tool> ...` (a link
//! named after the tool) or as `zen <tool> ...`.

mod am_prune;
mod await_;
mod bell;
mod board;
mod cava;
mod chief;
mod cockpit;
mod commit;
mod config;
mod doc;
mod env;
mod gate;
mod gum;
mod hash;
mod lock;
mod merge;
mod pgp;
mod quota;
mod release;
mod report;
mod resume_watch;
mod role;
mod rotate;
mod sweep;
mod telemetry;
mod wrapup;
mod ytdl;

use std::ffi::OsString;
use std::path::Path;

type Run = fn(Vec<OsString>) -> i32;

const TOOLS: &[(&str, Run)] = &[
    ("am-prune", am_prune::run),
    ("await", await_::run),
    ("bell", bell::run),
    ("board", board::run),
    ("cava", cava::run),
    ("chief", chief::run),
    ("cockpit", cockpit::run),
    ("commit", commit::run),
    ("config", config::run),
    ("doc", doc::run),
    ("env", env::run),
    ("gate", gate::run),
    ("hash", hash::run),
    ("inbox", inbox),
    ("lock", lock::run),
    ("merge", merge::run),
    ("pgp", pgp::run),
    ("quota", quota::run),
    ("release", release::run),
    ("report", report::run),
    ("resume-watch", resume_watch::run),
    ("role", role::run),
    ("rotate", rotate::run),
    ("sweep", sweep::run),
    ("telemetry", telemetry::run),
    ("wrapup", wrapup::run),
    ("ytdl", ytdl::run),
];

/// `zen inbox watch` runs the panel; every other subcommand is the CLI's.
fn inbox(args: Vec<OsString>) -> i32 {
    if args.first().is_none_or(|a| a != "watch") {
        return zen_inbox::run(args);
    }
    match &args[1..] {
        [] => {}
        [a] if a == "-h" || a == "--help" => {
            zen_core::out::print(
                "Live view, one row per task and asking session.\n\nUsage:\n  zen inbox watch\n",
            );
            return 0;
        }
        _ => {
            eprintln!("zen-inbox: watch takes no arguments\nTry 'zen-inbox --help' for help.");
            return 2;
        }
    }
    let db = match zen_inbox::store::db_path(&zen_core::paths::home()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("zen-inbox: {}", e.msg);
            return e.code;
        }
    };
    let client = std::sync::Arc::new(zen_inbox::client::Exec::default());
    let mut ctx = zen_tui::Ctx::new(db, client, Box::new(zen_tui::guard::cockpit));
    ctx.self_id = std::env::var("AGENT_MANAGER_SESSION_ID").unwrap_or_default();
    ctx.collect = Some(quota::refresh);
    match zen_tui::run(ctx) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("zen-inbox: {e}");
            4
        }
    }
}

fn usage() -> String {
    let names: Vec<&str> = TOOLS.iter().map(|(n, _)| *n).collect();
    format!(
        "usage: zen <tool> [args...]  (or run it as zen-<tool>)\ntools: {}\n",
        names.join(", ")
    )
}

/// The tool named by argv[0] (`zen-foo` runs `foo`) or else by the first argument.
fn dispatch(mut args: Vec<OsString>) -> i32 {
    let argv0 = if args.is_empty() {
        OsString::new()
    } else {
        args.remove(0)
    };
    let base = Path::new(&argv0)
        .file_name()
        .map(|b| b.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tool = match base.strip_prefix("zen-") {
        Some(t) => t.to_string(),
        None if args.is_empty() => {
            eprint!("{}", usage());
            return 2;
        }
        None => args.remove(0).to_string_lossy().into_owned(),
    };
    if matches!(tool.as_str(), "-h" | "--help" | "help") {
        zen_core::out::print(&usage());
        return 0;
    }
    match TOOLS.iter().find(|(n, _)| *n == tool) {
        Some((_, run)) => run(args),
        None => {
            eprint!("zen: unknown tool {tool}\n{}", usage());
            2
        }
    }
}

fn main() {
    std::process::exit(dispatch(std::env::args_os().collect()));
}
