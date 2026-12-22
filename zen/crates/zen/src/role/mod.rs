//! zen-role: per-role Claude Code config for agent-manager sessions.

mod config;
mod launch;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use zen_core::{args, out, paths, py};

use config::{Result, Role, bare_skill};

const HELP: &str = "Per-role Claude Code config from agent-manager/roles.json.

usage: zen-role list
       zen-role show <name> [--json]
       zen-role check
       zen-role build [--manager agent-manager|nanduti]
       zen-role launch <real claude> <argv...>   (run by agent-manager/shim/claude)

Exit codes: 0 ok, 1 invalid role config or the manager failed.
";
const PROFILE_PREFIX: &str = "role-";
const PLUGIN: &str = "role";

fn say(line: &str) {
    out::print(&format!("{line}\n"));
}

fn show(name: &str, as_json: bool) -> Result<()> {
    let role = config::load_role(name)?;
    let mode = if role.isolate { "isolate" } else { "overlay" };
    let profile = format!("{PROFILE_PREFIX}{}", role.name);
    let flags: Vec<String> = launch::role_flags(&role, &[], "<run>")?
        .into_iter()
        .map(|f| f.to_string_lossy().into_owned())
        .collect();
    let settings = Value::Object(config::overlay(
        &role,
        &config::disk_skills(),
        &config::window_models(),
    ));
    let kept: Vec<String> = if role.isolate {
        config::kept_sections(&role)?
            .into_iter()
            .map(|(t, _)| t)
            .collect()
    } else {
        Vec::new()
    };
    let skills: Vec<String> = role
        .only
        .iter()
        .flatten()
        .map(|s| format!("{PLUGIN}:{}", bare_skill(s)))
        .collect();
    if as_json {
        let mut resolved = json!({
            "name": role.name,
            "saved": role.saved,
            "mode": mode,
            "profile": profile,
            "flags": flags,
            "settings": settings,
        });
        if role.isolate {
            resolved["sections"] = json!(kept);
            resolved["skills"] = json!(skills);
        }
        say(&py::dumps(&resolved, Some(2)));
        return Ok(());
    }
    say(&format!("role:     {} (saved {})", role.name, role.saved));
    say(&format!("mode:     {mode}"));
    say(&format!("profile:  {profile}"));
    say(&format!("flags:    {}", flags.join(" ")));
    if role.isolate {
        say(&format!("sections: {}", kept.join("; ")));
        say(&format!("skills:   {}", skills.join(" ")));
        say("settings (over the global settings.json):");
    } else {
        say("settings:");
    }
    say(&py::dumps(&settings, Some(2)));
    Ok(())
}

fn manager_run(manager: &str, args: &[&str]) -> Result<String> {
    let label = format!("{manager} {}", args[..args.len().min(3)].join(" "));
    let done = Command::new(manager)
        .args(args)
        .output()
        .map_err(|e| format!("{label}: {e}"))?;
    if done.status.success() {
        return Ok(String::from_utf8_lossy(&done.stdout).into_owned());
    }
    let detail = String::from_utf8_lossy(&done.stderr).trim().to_string();
    let detail = if detail.is_empty() {
        format!("exit {}", done.status.code().unwrap_or(-1))
    } else {
        detail
    };
    Err(format!("{label}: {detail}"))
}

fn manager_json(manager: &str, args: &[&str]) -> Result<Value> {
    let out = manager_run(manager, args)?;
    serde_json::from_str(&out).map_err(|e| {
        format!(
            "{manager} {}: not JSON: {e}",
            args[..args.len().min(3)].join(" ")
        )
    })
}

/// The shim dir once, in front; relative entries and rm-guard dirs are dropped.
fn profile_path(shim: &str, path: &str) -> String {
    let guard = std::env::var_os("HOME").map(|h| Path::new(&h).join(".claude/rm-guard"));
    filter_path(shim, path, guard.as_deref())
}

fn filter_path(shim: &str, path: &str, guard: Option<&Path>) -> String {
    std::iter::once(shim)
        .chain(path.split(':').filter(|p| {
            p.starts_with('/')
                && p.trim_end_matches('/') != shim
                && guard.is_none_or(|g| Path::new(p).parent() != Some(g))
        }))
        .collect::<Vec<_>>()
        .join(":")
}

fn build(manager: &str) -> Result<()> {
    let roles: Vec<Role> = config::load_roles()?;
    let repo = paths::repo();
    if repo.join(".git").is_file() {
        return Err(format!(
            "build runs from the main checkout; {} is a linked worktree and its shim path would not outlive it",
            repo.display()
        ));
    }
    if paths::which(manager).is_none() {
        return Err(format!("{manager} is not on PATH"));
    }
    let shim = config::shim_dir().to_string_lossy().into_owned();
    let path = profile_path(&shim, &std::env::var("PATH").unwrap_or_default());
    let listed = manager_json(manager, &["env", "list", "--json"])?;
    let Some(listed) = listed.as_array() else {
        return Err(format!("{manager} env list --json: not a list of profiles"));
    };
    let existing: BTreeSet<&str> = listed
        .iter()
        .filter_map(|e| e.get("name").and_then(Value::as_str))
        .collect();
    for role in &roles {
        let profile = format!("{PROFILE_PREFIX}{}", role.name);
        let wanted = [("ZEN_ROLE", role.name.as_str()), ("PATH", path.as_str())];
        if existing.contains(profile.as_str()) {
            let shown = manager_json(manager, &["env", "show", &profile, "--json"])?;
            let same = shown.get("vars").is_some_and(|vars| {
                wanted
                    .iter()
                    .all(|(k, v)| vars.get(k).and_then(Value::as_str) == Some(*v))
            });
            if same {
                say(&format!("unchanged {profile}"));
                continue;
            }
        }
        let pairs: Vec<String> = wanted.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let mut set = vec!["env", "set", &profile];
        set.extend(pairs.iter().map(String::as_str));
        manager_run(manager, &set)?;
        say(&format!("set       {profile}"));
    }
    let names: BTreeSet<String> = roles
        .iter()
        .map(|r| format!("{PROFILE_PREFIX}{}", r.name))
        .collect();
    for profile in existing {
        if profile.starts_with(PROFILE_PREFIX) && !names.contains(profile) {
            say(&format!(
                "orphan    {profile}: no entry in roles.json, left as is"
            ));
        }
    }
    Ok(())
}

fn command(args: &[String]) -> Result<i32> {
    let refuse = |msg: String| -> Result<i32> {
        eprintln!("usage: zen-role {{list,show,check,build}}\nzen-role: error: {msg}");
        Ok(2)
    };
    let p = match args::parse(args, &["--json", "--help", "-h"], &["--manager"]) {
        Ok(p) => p,
        Err(e) => return refuse(e),
    };
    if p.flag("--help") || p.flag("-h") {
        out::print(HELP);
        return Ok(0);
    }
    let Some((verb, rest)) = p.pos.split_first() else {
        return refuse("a command is required".into());
    };
    let expected = usize::from(verb == "show");
    if !["list", "show", "check", "build"].contains(&verb.as_str()) {
        return refuse(format!("invalid choice: {verb}"));
    }
    if rest.len() != expected
        || (p.flag("--json") && verb != "show")
        || (p.value("--manager").is_some() && verb != "build")
    {
        return refuse(format!("wrong arguments for {verb}"));
    }
    match verb.as_str() {
        "list" => config::load_raw()?.keys().for_each(|name| say(name)),
        "show" => show(&rest[0], p.flag("--json"))?,
        "check" => {
            let errors = config::check_errors()?;
            for error in &errors {
                eprintln!("zen-role: {error}");
            }
            if !errors.is_empty() {
                return Ok(1);
            }
            say(&format!("ok: {} roles", config::load_raw()?.len()));
        }
        _ => build(p.value("--manager").unwrap_or("agent-manager"))?,
    }
    Ok(0)
}

pub fn run(raw: Vec<OsString>) -> i32 {
    let result = if raw.first().is_some_and(|a| a == "launch") {
        launch::launch(&raw[1..]).map(|()| 0)
    } else {
        command(&args::text(raw))
    };
    result.unwrap_or_else(|e| out::fail("zen-role", &e, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rm_guard_dirs_are_dropped_and_shim_leads() {
        let guard = Path::new("/h/.claude/rm-guard");
        let path = "/bin:/h/.claude/rm-guard/abc:/usr/bin:/h/.claude/rm-guard/def/:/h/.claude/rm-guard:/shim";
        assert_eq!(
            filter_path("/shim", path, Some(guard)),
            "/shim:/bin:/usr/bin:/h/.claude/rm-guard"
        );
    }
}
