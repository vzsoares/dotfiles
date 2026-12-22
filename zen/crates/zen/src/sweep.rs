//! zen-sweep: read-only report of loose ends across every repo.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use zen_core::{args, out, paths, py, vault};

const HELP: &str = "Report loose ends across every repo. Never changes anything.

usage: zen-sweep [--json]

Kinds: dirty, unpushed, no-upstream, stash, orphan-branch, orphan-worktree,
merged, hooks-path, branch-model (personal repos).
Exit codes: 0 clean, 1 findings.
";
const LONG_LIVED: [&str; 4] = ["dev", "main", "master", "prod"];

struct Finding {
    repo: String,
    kind: &'static str,
    detail: String,
}

#[derive(Default)]
struct Sweep {
    findings: Vec<Finding>,
    notes: Vec<String>,
}

struct Worktree {
    path: String,
    branch: String,
    main: bool,
}

fn git_output(cwd: &Path, args: &[&str]) -> Result<Output, String> {
    Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("git in {}: {e}", cwd.display()))
}

fn git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    git_output(cwd, args).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn expand(path: &str) -> PathBuf {
    let full = match path.strip_prefix('~') {
        Some("") => paths::home(),
        Some(rest) if rest.starts_with('/') => paths::home().join(&rest[1..]),
        _ => PathBuf::from(path),
    };
    // Drops a trailing slash and `./` segments.
    full.components().collect()
}

fn read_json(path: &Path) -> Result<Value, String> {
    fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn vault_config() -> Result<Value, String> {
    let brain = paths::home().join(".claude/second-brain.json");
    if !brain.exists() || read_json(&brain)?["vault"].as_str().is_none() {
        return Ok(Value::Null);
    }
    let Ok(dir) = vault::path() else {
        return Ok(Value::Null);
    };
    let path = dir.join("config/zen-flow.json");
    if !path.exists() {
        return Ok(Value::Null);
    }
    read_json(&path)
}

/// Git repos up to `depth` levels under `root`, by name.
fn under(root: &Path, depth: u32, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for child in children {
        let hidden = child
            .file_name()
            .is_some_and(|n| n.as_encoded_bytes().starts_with(b"."));
        if !child.is_dir() || hidden {
            continue;
        }
        if child.join(".git").exists() {
            found.push(child);
        } else if depth > 1 {
            under(&child, depth - 1, found);
        }
    }
}

fn collect_repos(config: &Value, personal: &Path) -> Result<Vec<PathBuf>, String> {
    let mut candidates = Vec::new();
    if let Some(routine) = config["repos"]["release_routine"].as_array() {
        candidates.extend(routine.iter().map(|p| expand(&py::str_of(p))));
    }
    if let Some(root) = config["repos"]["root"].as_str() {
        under(&expand(root), 2, &mut candidates);
    }
    under(personal, 1, &mut candidates);

    let mut seen = Vec::new();
    let mut repos = Vec::new();
    for path in candidates {
        if !path.join(".git").exists() {
            continue;
        }
        let common = git(
            &path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let common = common.trim();
        let key = paths::resolve(if common.is_empty() {
            &path
        } else {
            Path::new(common)
        });
        if !seen.contains(&key) {
            seen.push(key);
            repos.push(path);
        }
    }
    Ok(repos)
}

fn worktrees(repo: &Path) -> Result<Vec<Worktree>, String> {
    let mut found: Vec<Worktree> = Vec::new();
    for line in py::splitlines(&git(repo, &["worktree", "list", "--porcelain"])?) {
        if let Some(path) = line.strip_prefix("worktree ") {
            let main = found.is_empty();
            found.push(Worktree {
                path: path.into(),
                branch: String::new(),
                main,
            });
        } else if let Some(branch) = line.strip_prefix("branch ")
            && let Some(last) = found.last_mut()
        {
            last.branch = branch.strip_prefix("refs/heads/").unwrap_or(branch).into();
        }
    }
    Ok(found)
}

fn has_branch(repo: &Path, name: &str) -> Result<bool, String> {
    let full = format!("refs/heads/{name}");
    Ok(
        git_output(repo, &["rev-parse", "--verify", "--quiet", &full])?
            .status
            .success(),
    )
}

fn base_branch(repo: &Path) -> Result<Option<&'static str>, String> {
    for name in ["dev", "main", "master"] {
        if has_branch(repo, name)? {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Drift from the dev+prod model; a main/master-only repo is valid.
fn branch_model(repo: &Path) -> Result<Vec<String>, String> {
    let (dev, prod) = (has_branch(repo, "dev")?, has_branch(repo, "prod")?);
    if dev != prod {
        let which = if dev {
            "dev without prod"
        } else {
            "prod without dev"
        };
        return Ok(vec![which.into()]);
    }
    let mut problems = Vec::new();
    if !dev {
        return Ok(problems);
    }
    for name in ["main", "master"] {
        if has_branch(repo, name)? {
            problems.push(format!("leftover {name} beside dev+prod"));
        }
    }
    if git(repo, &["remote"])?
        .split_whitespace()
        .any(|r| r == "origin")
    {
        let head = git(
            repo,
            &[
                "symbolic-ref",
                "--quiet",
                "--short",
                "refs/remotes/origin/HEAD",
            ],
        )?;
        let head = head.trim();
        if head != "origin/dev" {
            let shown = if head.is_empty() { "unset" } else { head };
            problems.push(format!(
                "origin/HEAD is {shown}, not origin/dev (git remote set-head origin -a after changing it)"
            ));
        }
    }
    Ok(problems)
}

/// (kind, detail) for a repo-local core.hooksPath that shadows the global
/// prod-push gate; kind is "husky" or "hooks-path".
fn hooks_override(repo: &Path) -> Result<Option<(&'static str, String)>, String> {
    let value = git(repo, &["config", "--local", "--get", "core.hooksPath"])?;
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let bare = value.trim_end_matches('/');
    let bare = bare.strip_suffix("/_").unwrap_or(bare);
    Ok(Some(if bare.rsplit('/').next() == Some(".husky") {
        (
            "husky",
            "husky hooks: prod gate via zen-release only".into(),
        )
    } else {
        (
            "hooks-path",
            format!("{value} (skips the global prod-push hook)"),
        )
    }))
}

/// Findings for one repo. `live` None skips the session check.
fn sweep_repo(
    repo: &Path,
    live: Option<&[PathBuf]>,
    personal: bool,
    result: &mut Sweep,
) -> Result<(), String> {
    let name = repo.to_string_lossy().into_owned();
    let trees = worktrees(repo)?;
    let has_remote = !git(repo, &["remote"])?.trim().is_empty();
    let mut live_branches: Vec<&str> = Vec::new();
    let mut add = |kind: &'static str, detail: String| {
        result.findings.push(Finding {
            repo: name.clone(),
            kind,
            detail,
        });
    };

    for wt in &trees {
        let path = Path::new(&wt.path);
        if !path.exists() {
            add("orphan-worktree", format!("{} (missing on disk)", wt.path));
            continue;
        }
        let running = live.is_some_and(|dirs| dirs.contains(&paths::resolve(path)));
        if running && !wt.main {
            if !wt.branch.is_empty() {
                live_branches.push(&wt.branch);
            }
            let branch = if wt.branch.is_empty() {
                "detached"
            } else {
                &wt.branch
            };
            result
                .notes
                .push(format!("live worker: {} ({branch})", wt.path));
            continue;
        }
        let changed = py::splitlines(&git(path, &["status", "--porcelain"])?).len();
        if changed > 0 {
            add("dirty", format!("{} ({changed} changed)", wt.path));
        }
        if !wt.main && live.is_some() && !running {
            add("orphan-worktree", wt.path.clone());
        }
    }

    let refs = git(
        repo,
        &[
            "for-each-ref",
            "refs/heads",
            "--format=%(refname:short)\t%(upstream:short)\t%(upstream:track)",
        ],
    )?;
    for row in py::splitlines(&refs) {
        let mut cells = row.split('\t');
        let mut cell = || cells.next().unwrap_or("");
        let (branch, upstream, track) = (cell(), cell(), cell());
        if live_branches.contains(&branch) {
            continue;
        }
        if has_remote && upstream.is_empty() {
            add("no-upstream", branch.into());
        } else if track.contains("ahead") {
            add("unpushed", format!("{branch} {track}"));
        }
        if branch.starts_with("am/") && !trees.iter().any(|w| w.branch == branch) {
            add("orphan-branch", branch.into());
        }
    }

    if let Some(base) = base_branch(repo)? {
        let merged = git(
            repo,
            &["branch", "--merged", base, "--format=%(refname:short)"],
        )?;
        for branch in merged.split_whitespace() {
            if branch != base && !LONG_LIVED.contains(&branch) && !live_branches.contains(&branch) {
                add("merged", format!("{branch} (into {base})"));
            }
        }
    }

    match hooks_override(repo)? {
        Some(("husky", detail)) => result.notes.push(format!("{name}: {detail}")),
        Some((kind, detail)) => add(kind, detail),
        None => {}
    }

    if personal {
        for problem in branch_model(repo)? {
            add("branch-model", problem);
        }
    }

    let stashes = py::splitlines(&git(repo, &["stash", "list"])?).len();
    if stashes > 0 {
        let plural = if stashes == 1 { "y" } else { "ies" };
        add("stash", format!("{stashes} entr{plural}"));
    }
    Ok(())
}

fn live_dirs() -> Option<Vec<PathBuf>> {
    let sessions = zen_am::list_sessions()?;
    Some(
        sessions
            .iter()
            .filter(|s| zen_am::is_live(s))
            .filter_map(|s| s.get("directory").and_then(Value::as_str))
            .map(|d| paths::resolve(Path::new(d)))
            .collect(),
    )
}

fn sweep() -> Result<(Vec<PathBuf>, Sweep), String> {
    let personal = paths::home().join("code/personal");
    let repos = collect_repos(&vault_config()?, &personal)?;
    let live = live_dirs();
    let mut result = Sweep::default();
    if live.is_none() {
        result.notes.push(
            "agent-manager unavailable: live-worker and orphan-worktree checks skipped".into(),
        );
    }
    let root = paths::resolve(&personal);
    for repo in &repos {
        let own = paths::resolve(repo).starts_with(&root);
        sweep_repo(repo, live.as_deref(), own, &mut result)?;
    }
    Ok((repos, result))
}

pub fn run(raw: Vec<OsString>) -> i32 {
    let p = match args::parse(&args::text(raw), &["--json", "--help"], &[]) {
        Ok(p) if p.flag("--help") => {
            out::print(HELP);
            return 0;
        }
        Ok(p) if p.pos.is_empty() => p,
        Ok(p) => return out::fail("zen-sweep", &format!("unexpected argument {}", p.pos[0]), 2),
        Err(e) => return out::fail("zen-sweep", &e, 2),
    };
    let (repos, result) = match sweep() {
        Ok(r) => r,
        Err(e) => return out::fail("zen-sweep", &e, 1),
    };
    if p.flag("--json") {
        let report = json!({
            "clean": result.findings.is_empty(),
            "repos": repos.iter().map(|r| r.to_string_lossy().into_owned()).collect::<Vec<_>>(),
            "findings": result.findings.iter().map(|f| json!({
                "repo": f.repo,
                "kind": f.kind,
                "detail": f.detail,
            })).collect::<Vec<_>>(),
            "notes": result.notes,
        });
        out::print(&format!("{}\n", py::dumps(&report, None)));
    } else {
        for note in &result.notes {
            eprintln!("note: {note}");
        }
        for f in &result.findings {
            out::print(&format!("{}: {} {}\n", f.repo, f.kind, f.detail));
        }
    }
    i32::from(!result.findings.is_empty())
}
