//! Which branch a repo releases to, so a release ask for another one is refused.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use super::store::{ProdAction, Result, err, expand_user, vault};

/// `git -C dir args`, its trimmed output when it succeeds with some.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(args).stderr(Stdio::null());
    // A git hook exports these, which would answer for the hook's repo.
    for var in ["GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE"] {
        c.env_remove(var);
    }
    let out = c.output().ok().filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// The common git dir of `dir`'s repo when the repo is called `name`, which
/// is its main checkout's folder, as in the pre-push hook.
fn named(dir: &Path, name: &str) -> Option<PathBuf> {
    let common = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common = PathBuf::from(common);
    let main = common.parent()?.file_name()?;
    (main == name).then_some(common)
}

/// The checkouts the vault's zen-merge and zen-flow configs list.
fn listed(home: &Path) -> Vec<PathBuf> {
    let Ok(vault) = vault(home) else {
        return Vec::new();
    };
    let read = |file: &str| -> Value {
        std::fs::read(vault.join("config").join(file))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    };
    let (merge, flow) = (read("zen-merge.json"), read("zen-flow.json"));
    let merge = merge["repos"].as_object().into_iter().flatten();
    let flow = flow["repos"]["release_routine"].as_array();
    merge
        .map(|(path, _)| path.as_str())
        .chain(flow.into_iter().flatten().filter_map(Value::as_str))
        .map(|p| expand_user(p, home))
        .collect()
}

/// The saved release branch; without one, what zen-release picks: `prod`
/// beside a `dev`, else None for a repo that releases from main or master.
fn target(common: &Path) -> std::result::Result<Option<String>, String> {
    let path = common.join("zen-release.json");
    if path.exists() {
        let saved: Value = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|raw| serde_json::from_slice(&raw).map_err(|e| e.to_string()))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let branch = saved["branches"]["target"].as_str().unwrap_or_default();
        if !branch.is_empty() {
            return Ok(Some(branch.to_owned()));
        }
    }
    let has = |b: &str| {
        let name = format!("refs/heads/{b}");
        git(common, &["rev-parse", "--verify", "--quiet", &name]).is_some()
    };
    Ok((has("dev") && has("prod")).then(|| "prod".to_owned()))
}

/// Refuses a release ask whose branch is not the one `p.repo` releases to.
/// The repo is `cwd`'s when that has its name, else one the vault lists; the
/// warning to print when neither does.
pub fn check(p: &ProdAction, cwd: &Path, home: &Path) -> Result<Option<String>> {
    let found = named(cwd, &p.repo).or_else(|| {
        let mut repos = listed(home).into_iter();
        repos.find_map(|dir| named(&dir, &p.repo))
    });
    let Some(common) = found else {
        return Ok(Some(format!(
            "repo {} not found: its release branch was not checked",
            p.repo
        )));
    };
    match target(&common) {
        Err(e) => err(2, format!("release config unreadable: {e}")),
        Ok(Some(t)) if t != p.branch => {
            err(2, format!("{} releases to {t}, not {}", p.repo, p.branch))
        }
        Ok(None) if !matches!(p.branch.as_str(), "main" | "master") => err(
            2,
            format!(
                "{} has no release branch set: it releases to main or master, not {}",
                p.repo, p.branch
            ),
        ),
        Ok(_) => Ok(None),
    }
}
