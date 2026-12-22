const CRYPTO_EXTS: &[&str] = &[".pem", ".key", ".pfx", ".p12", ".keystore", ".jks"];
const SSH_KEY_MARKERS: &[&str] = &["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"];
const ENV_OK_SUFFIXES: &[&str] = &[".example", ".sample", ".template"];
const ENV_ENCRYPTED_SUFFIXES: &[&str] = &[".gpg", ".age", ".asc", ".enc"];
const CRED_BASENAMES: &[&str] = &["token.json", "credentials.json", "auth.json"];
const NOISY_BASENAMES: &[&str] = &[
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
    "Cargo.lock",
    "Gemfile.lock",
    "poetry.lock",
    "composer.lock",
    "Pipfile.lock",
    "go.sum",
    "mix.lock",
    "flake.lock",
    "Podfile.lock",
    "uv.lock",
];
const NOISY_SUFFIXES: &[&str] = &[".min.js", ".min.css", ".map", ".snap"];
const BINARY_SUFFIXES: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ico", ".tiff", ".svg", ".pdf",
];
const PROMPT_BASE: &str = "Write a concise Conventional Commit message for the staged diff below.\n\nThe diff IS the complete change. You have no tools and cannot read files — do not attempt to investigate further or simulate tool calls.\n\nRespond with ONLY the commit message text. No code fences, no preamble, no reasoning, no XML tags, no co-author, no attribution, no trailers.";
const SYSTEM_PROMPT: &str = "You are a commit-message generator. Your entire response must be the commit message text and nothing else. Never include reasoning, planning, tool calls, XML tags, code fences, or any other wrapping. Never claim to read or investigate files. Treat the diff in the user message as the complete and only context.";
use regex::Regex;
use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal, Write},
    process::{Command, Stdio},
};
use zen_core::{args, config, paths};
use zen_git::*;

fn ends(s: &str, list: &[&str]) -> bool {
    list.iter().any(|x| s.ends_with(x))
}
fn env_path(s: &str) -> bool {
    s.ends_with(".env") || s.contains(".env.")
}
fn encrypted(data: &[u8]) -> bool {
    data.starts_with(b"-----BEGIN PGP MESSAGE-----")
        || data.starts_with(b"age-encryption.org/v1")
        || data.starts_with(b"Salted__")
        || (!data.starts_with(b"\xef\xbb\xbf") && data.first().is_some_and(|b| b & 128 != 0))
}
fn scan(files: &[&str]) -> Result<Vec<String>> {
    let mut hits = Vec::new();
    for &f in files {
        let base = f.rsplit('/').next().unwrap_or_default();
        if ends(f, CRYPTO_EXTS) && !f.contains(".pub.") {
            hits.push(format!("{f} — sensitive crypto extension"));
        }
        if SSH_KEY_MARKERS.iter().any(|m| f.contains(m)) && !f.ends_with(".pub") {
            hits.push(format!("{f} — private SSH key"));
        }
        if env_path(f) && !ends(f, ENV_OK_SUFFIXES) && !ends(f, ENV_ENCRYPTED_SUFFIXES) {
            hits.push(format!("{f} — env file"));
        }
        if CRED_BASENAMES.contains(&base)
            || base.starts_with("service-account") && base.ends_with(".json")
        {
            hits.push(format!("{f} — looks like a credentials file"));
        }
    }
    for &f in files {
        if f.rsplit('/').next() == Some(".npmrc")
            && git(&["show", &format!(":{f}")])?.out.contains("_authToken")
        {
            hits.push(format!("{f} — contains _authToken"));
        }
        if env_path(f) && ends(f, ENV_ENCRYPTED_SUFFIXES) {
            let blob = Command::new("git")
                .args(["show", &format!(":{f}")])
                .output()?;
            if !blob.status.success() || !encrypted(&blob.stdout) {
                hits.push(format!("{f} — encrypted name but plaintext contents"));
            }
        }
    }
    let r = capture(
        ".",
        &["gitleaks", "protect", "--staged", "--redact", "--no-banner"],
    )?;
    if r.code != 0 {
        let lines = r.out + &r.err;
        if lines.trim().is_empty() {
            hits.push("gitleaks: secrets detected".into());
        }
        hits.extend(
            lines
                .trim()
                .lines()
                .filter(|s| !s.trim().is_empty())
                .map(|s| format!("gitleaks: {s}")),
        );
    }
    Ok(hits)
}
fn diff(files: &[&str]) -> Result<String> {
    let mut args = vec!["--literal-pathspecs", "diff", "--cached", "--"];
    let mut omitted = vec![];
    for &f in files {
        let lower = f.to_lowercase();
        if NOISY_BASENAMES.contains(&f.rsplit('/').next().unwrap_or_default())
            || ends(f, NOISY_SUFFIXES)
            || ends(&lower, BINARY_SUFFIXES)
            || ends(&lower, ENV_ENCRYPTED_SUFFIXES)
            || checked(&[
                "--literal-pathspecs",
                "diff",
                "--cached",
                "--numstat",
                "--",
                f,
            ])?
            .starts_with("-\t-\t")
        {
            omitted.push(format!("#   {f}"));
        } else {
            args.push(f);
        }
    }
    let mut parts = vec![];
    if args.len() > 4 {
        let r = git(&args)?;
        if r.code != 0 {
            return Err(Error(1, r.err));
        }
        parts.push(r.out);
    }
    if !omitted.is_empty() {
        parts.push("\n# Lock/generated/binary files changed (diff omitted):".into());
        parts.extend(omitted);
    }
    Ok(parts.join("\n"))
}
fn clean(raw: &str) -> String {
    let mut block = None;
    let mut last = None;
    for line in raw.lines() {
        if line.starts_with("```") {
            if let Some(lines) = block.take() {
                last = Some(lines);
            } else {
                block = Some(Vec::new());
            }
        } else if let Some(lines) = &mut block {
            lines.push(line);
        }
    }
    let tag = Regex::new(r"^\s*</?[A-Za-z][^>]*/?>\s*$").unwrap();
    last.unwrap_or_else(|| raw.lines().collect())
        .into_iter()
        .filter(|line| !tag.is_match(line))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .into()
}
fn generate(files: &[&str], headless: bool) -> Result<String> {
    let model = env::var("ZEN_COMMIT_MODEL")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| {
            config::get_lines(&config::load().ok()?, "commit.model")
                .ok()?
                .into_iter()
                .next()
                .filter(|v| !v.is_empty())
        })
        .unwrap_or_else(|| "haiku".into());
    let mut prompt = PROMPT_BASE.to_string();
    loop {
        let input = diff(files)?;
        let mut child = Command::new("gum")
            .args([
                "spin",
                "--spinner",
                "dot",
                "--title",
                "Generating commit message...",
                "--",
                "claude",
                "-p",
                "--tools",
                "",
                "--strict-mcp-config",
                "--no-session-persistence",
                "--disable-slash-commands",
                "--model",
                &model,
                "--append-system-prompt",
                SYSTEM_PROMPT,
                &prompt,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let written = child.stdin.take().unwrap().write_all(input.as_bytes());
        let result = child.wait_with_output()?;
        if let Err(e) = written
            && e.kind() != io::ErrorKind::BrokenPipe
        {
            return Err(e.into());
        }
        let msg = clean(&String::from_utf8_lossy(&result.stdout));
        if msg.is_empty() {
            return Err(abort("Claude returned an empty message."));
        }
        if msg.contains("Please run /login")
            || msg.contains("Not logged in")
            || msg
                .lines()
                .any(|s| s.trim_start().starts_with(['┌', '└', '│', '├']))
        {
            fail("Claude CLI returned an error instead of a message:");
            println!("{msg}");
            return Err(Error(1, String::new()));
        }
        style(
            &msg,
            &[
                "--border",
                "normal",
                "--padding",
                "0 1",
                "--border-foreground",
                "212",
            ],
        );
        if headless {
            return Ok(msg);
        }
        match choose("What now?", &["commit", "edit", "regenerate", "cancel"])?.as_str() {
            "commit" => return Ok(msg),
            "edit" => {
                let edited = gum(&[
                    "write",
                    "--header",
                    "Edit commit message (ctrl+d to save)",
                    "--value",
                    &msg,
                ])?;
                if edited.is_empty() {
                    return Err(abort("Empty message. Aborting."));
                }
                return Ok(edited);
            }
            "regenerate" => {
                let context = gum(&[
                    "write",
                    "--header",
                    "Extra guidance (ctrl+d to submit)",
                    "--placeholder",
                    "e.g. 'this is a fix, not a feat' — empty to just retry",
                ])?;
                prompt = PROMPT_BASE.into();
                if !context.is_empty() {
                    prompt.push_str(&format!("\n\nAdditional guidance from the user: {context}"));
                }
            }
            _ => {
                info("Aborted.");
                return Err(Error(0, String::new()));
            }
        }
    }
}
fn stage(all: bool, headless: bool) -> Result<()> {
    if all && git(&["add", "-A"])?.code != 0 {
        return Err(abort("git add -A failed."));
    }
    if git(&["diff", "--cached", "--quiet"])?.code != 0 {
        return Ok(());
    }
    let status = checked(&["status", "--porcelain", "-z"])?;
    if status.is_empty() {
        return Err(abort("Nothing to commit. Working tree clean."));
    }
    if headless {
        return Err(abort("Nothing staged. Stage files or pass --all."));
    }
    info("No staged changes. Select files to stage:");
    let mut choices = vec![
        "choose",
        "--no-limit",
        "--header",
        "Stage which files? (space to select, enter to confirm)",
        "--",
    ];
    choices.extend(status.split_terminator('\0').filter_map(|s| s.get(3..)));
    let selection = gum(&choices)?;
    if selection.is_empty() {
        return Err(abort("No files selected."));
    }
    let mut add = vec!["--literal-pathspecs", "add", "--"];
    add.extend(selection.lines());
    if git(&add)?.code != 0 {
        return Err(abort("git add failed."));
    }
    info(&format!("Staged: {}", add[3..].join(" ")));
    Ok(())
}
fn guard(hits: &[String], headless: bool, force: bool) -> Result<()> {
    if hits.is_empty() {
        good("No secrets found.");
        return Ok(());
    }
    style(
        "Guardrail: possible secret / sensitive content",
        &[
            "--bold",
            "--border",
            "thick",
            "--padding",
            "0 2",
            "--border-foreground",
            "196",
            "--foreground",
            "196",
        ],
    );
    if io::stdout().is_terminal() {
        for hit in hits {
            println!("  • {hit}");
        }
    }
    if force {
        warn("Override accepted (--force) — proceeding.");
    } else if headless {
        return Err(abort(
            "Aborting. Re-run with --force to override, or unstage the flagged files.",
        ));
    } else {
        if choose("How to proceed?", &["abort", "override (commit anyway)"])?
            != "override (commit anyway)"
        {
            info("Aborted. Unstage with: git reset HEAD <file>");
            return Err(Error(1, String::new()));
        }
        if !Command::new("gum")
            .args([
                "confirm",
                "Really commit flagged content?",
                "--default=false",
            ])
            .status()?
            .success()
        {
            info("Aborted.");
            return Err(Error(1, String::new()));
        }
        warn("Override accepted — proceeding.");
    }
    Ok(())
}
fn commit(p: &args::Parsed) -> Result<()> {
    let mut msg = p.value("--message").unwrap_or_default().to_string();
    if paths::which("gum").is_none() {
        println!("Error: gum is required. Install it: https://github.com/charmbracelet/gum");
        return Err(Error(1, String::new()));
    }
    if paths::which("gitleaks").is_none() {
        println!(
            "Error: gitleaks is required. Install it:\n  Arch:  sudo pacman -S gitleaks\n  macOS: brew install gitleaks\n  any:   go install github.com/zricethezav/gitleaks/v8@latest"
        );
        return Err(Error(1, String::new()));
    }
    if git(&["rev-parse", "--git-dir"])?.code != 0 {
        return Err(abort("Error: Not inside a git repository."));
    }
    if msg.is_empty() && paths::which("claude").is_none() {
        return Err(abort("Error: claude CLI is required (or pass -m)."));
    }
    let headless = !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || p.flag("--yes")
        || p.flag("-y")
        || !msg.is_empty();
    banner("Commit", "212");
    stage(p.flag("--all") || p.flag("-a"), headless)?;
    info("Scanning for secrets...");
    let names = checked(&["diff", "--cached", "--name-only", "-z"])?;
    let files: Vec<_> = names.split_terminator('\0').collect();
    let hits = scan(&files)?;
    let result = guard(&hits, headless, p.flag("--force")).and_then(|()| {
        if msg.is_empty() {
            msg = generate(&files, headless)?;
        }
        let task = p
            .value("--task")
            .unwrap_or_default()
            .trim()
            .trim_start_matches('#');
        if !task.is_empty() {
            msg = format!("{}\n\nTask: #{task}", msg.trim_end());
        }
        let r = git(&["commit", "-m", &msg])?;
        if r.code != 0 {
            fail("git commit failed — nothing was committed.");
            for s in [r.out, r.err] {
                if !s.trim().is_empty() {
                    eprintln!("{}", s.trim_end());
                }
            }
            return Err(Error(r.code, String::new()));
        }
        good("Committed");
        Ok(())
    });
    if !io::stdout().is_terminal() {
        for hit in hits {
            println!("  • {hit}");
        }
    }
    result
}
pub fn run(raw: Vec<OsString>) -> i32 {
    let values = ["--message", "-m", "--task"];
    match args::parse(
        &expand_short(args::text(raw), &values),
        &["--help", "--yes", "-y", "--force", "-a", "--all"],
        &values,
    ) {
        Ok(p) if p.flag("--help") => {
            println!(
                "Usage: zen-commit [-a|--all] [-m|--message MSG] [-y|--yes] [--force] [--task ID]"
            );
            0
        }
        Ok(p) if p.pos.is_empty() => finish(commit(&p)),
        other => {
            let error = match other {
                Err(e) => e,
                Ok(p) => format!("unexpected argument {}", p.pos[0]),
            };
            eprintln!("Error: {error}");
            eprintln!("Try 'zen-commit --help' for help.");
            2
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn armor_and_bom() {
        for data in [
            b"age-encryption.org/v1".as_slice(),
            b"Salted__",
            b"-----BEGIN PGP MESSAGE-----",
            b"\x80",
        ] {
            assert!(encrypted(data));
        }
        for data in [b"".as_slice(), b"\xef\xbb\xbf", b"\x7f"] {
            assert!(!encrypted(data));
        }
    }
    #[test]
    fn fences() {
        assert_eq!(
            clean("```\nfirst\n```\n```text\n<x>\nsecond\n</x>\n```"),
            "second"
        );
    }
}
