//! zen: one binary for the zen-* tools. Called as `zen-<tool> ...` (a link
//! named after the tool) or as `zen <tool> ...`.

mod await_;
mod bell;
mod config;
mod hash;
mod inbox;
mod quota;
mod report;
mod resume_watch;
mod rotate;
mod telemetry;

use std::ffi::OsString;
use std::path::Path;

type Run = fn(Vec<OsString>) -> i32;

const TOOLS: &[(&str, Run)] = &[
    ("await", await_::run),
    ("bell", bell::run),
    ("config", config::run),
    ("hash", hash::run),
    ("inbox", inbox::run),
    ("quota", quota::run),
    ("report", report::run),
    ("resume-watch", resume_watch::run),
    ("rotate", rotate::run),
    ("telemetry", telemetry::run),
];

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
