//! zen-cava: pick a cava preset and run it (port of scripts/cava.sh).

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use zen_core::out::print;
use zen_core::paths::{self, which};

const HELP: &str = "zen-cava — pick a cava preset and run it.

  zen-cava            gum-pick a preset
  zen-cava rounded    run that preset directly
  zen-cava --list     print preset names

Presets live in cava/presets/ in the dotfiles repo.

";

/// Regular files of the presets dir, sorted bytewise.
fn list(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn pick(names: &[String]) -> Result<String, i32> {
    let mut child = Command::new("gum")
        .args(["choose", "--header", "cava preset:"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| {
            eprintln!("zen-cava: gum: {e}");
            127
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(
            names
                .iter()
                .map(|n| format!("{n}\n"))
                .collect::<String>()
                .as_bytes(),
        );
    }
    let out = child.wait_with_output().map_err(|e| {
        eprintln!("zen-cava: gum: {e}");
        1
    })?;
    if !out.status.success() {
        return Err(out.status.code().unwrap_or(1));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .trim_end_matches('\n')
        .to_string())
}

pub fn run(args: Vec<OsString>) -> i32 {
    let presets = paths::repo().join("cava/presets");
    if !presets.is_dir() {
        eprintln!("zen-cava: no presets dir at {}", presets.display());
        return 1;
    }
    let first = args.first().map(|a| a.to_string_lossy().into_owned());
    let names = list(&presets);
    let listing = || names.iter().map(|n| format!("{n}\n")).collect::<String>();
    match first.as_deref() {
        Some("--list" | "-l") => {
            print(&listing());
            return 0;
        }
        Some("-h" | "--help") => {
            print(HELP);
            return 0;
        }
        _ => {}
    }
    let mut choice = first.unwrap_or_default();
    if choice.is_empty() {
        if which("gum").is_none() {
            eprintln!("zen-cava: gum not found; pass a preset name");
            eprint!("{}", listing());
            return 2;
        }
        choice = match pick(&names) {
            Ok(c) => c,
            Err(code) => return code,
        };
    }
    if choice.is_empty() {
        return 0;
    }
    let config = presets.join(&choice);
    if !config.is_file() {
        eprintln!("zen-cava: no preset '{choice}'");
        eprint!("{}", listing());
        return 1;
    }
    let err = Command::new("cava").arg("-p").arg(&config).exec();
    eprintln!("zen-cava: cava: {err}");
    127
}
