//! zen-config: personal settings for the zen-* tools and zsh (port of scripts/config.sh).

use std::ffi::OsString;
use std::fs;
use std::os::unix::process::CommandExt;
use std::process::Command;

use serde_json::Value;
use zen_core::config;
use zen_core::jq;
use zen_core::out::{fail, print};

const TOOL: &str = "zen-config";
/// jq's exit code for a runtime error, which the shell version passed through.
const JQ_ERROR: i32 = 5;

pub fn run(args: Vec<OsString>) -> i32 {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    match args.first().map(String::as_str) {
        Some("get") => {
            if args.len() != 2 {
                eprintln!("usage: zen-config get <key>");
                return 2;
            }
            with_config(|cfg| {
                let lines = config::get_lines(cfg, &args[1])?;
                print(&lines.iter().map(|l| format!("{l}\n")).collect::<String>());
                Ok(())
            })
        }
        Some("show") => with_config(|cfg| {
            print(&format!("{}\n", jq::pretty(cfg)));
            Ok(())
        }),
        Some("env") => with_config(env),
        Some("edit") => edit(args.get(1).map(String::as_str) == Some("--local")),
        None | Some("" | "-h" | "--help") => {
            print(include_str!("config_help.txt"));
            0
        }
        Some(other) => fail(TOOL, &format!("unknown command {other}"), 2),
    }
}

fn with_config(f: impl FnOnce(&Value) -> Result<(), String>) -> i32 {
    match config::load().and_then(|cfg| f(&cfg)) {
        Ok(()) => 0,
        Err(e) => fail(TOOL, &e, JQ_ERROR),
    }
}

/// zsh assignments for the shell-side keys; .zshrc evals them.
fn env(cfg: &Value) -> Result<(), String> {
    if let Some(v) = jq::get_path(cfg, "bell.threshold")? {
        print(&format!(
            ": ${{ZEN_BELL_THRESHOLD:={}}}\n",
            jq::sh(&Value::String(jq::tostring(v)))?
        ));
    }
    if let Some(v) = jq::get_path(cfg, "bell.ignore")? {
        let words = jq::iter(v)?
            .into_iter()
            .map(jq::sh)
            .collect::<Result<Vec<_>, _>>()?;
        print(&format!(
            "(( ${{#ZEN_BELL_IGNORE}} )) || ZEN_BELL_IGNORE=({})\n",
            words.join(" ")
        ));
    }
    if let Some(v) = jq::get_path(cfg, "git.fetchIntervalMinutes")? {
        print(&format!(
            ": ${{ZEN_FETCH_INTERVAL:={}}}\n",
            jq::sh(&Value::String(jq::tostring(v)))?
        ));
    }
    Ok(())
}

fn edit(local: bool) -> i32 {
    let file = if local {
        let file = config::machine_file();
        if let Some(dir) = file.parent()
            && let Err(e) = fs::create_dir_all(dir)
        {
            return fail(TOOL, &format!("{}: {e}", dir.display()), 1);
        }
        if !file.is_file()
            && let Err(e) = fs::write(&file, "{}\n")
        {
            return fail(TOOL, &format!("{}: {e}", file.display()), 1);
        }
        file
    } else {
        config::shared_file()
    };
    let editor = std::env::var_os("EDITOR")
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "nvim".into());
    let err = Command::new(&editor).arg(&file).exec();
    fail(TOOL, &format!("{}: {err}", editor.to_string_lossy()), 127)
}
