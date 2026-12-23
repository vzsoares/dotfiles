//! What the claude shim runs: merge the launcher's --settings with the role
//! overlay into `~/.cache/zen/roles/run/` and exec the CLI.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use rustix::process::{Pid, test_kill_process};
use serde_json::{Map, Value, json};
use zen_core::{paths, py};

use super::PLUGIN;
use super::config::{self, Result, Role, bare_skill};

fn run_root() -> PathBuf {
    paths::home().join(".cache/zen/roles/run")
}

fn has_flag(args: &[OsString], flag: &str) -> bool {
    args.iter().any(|a| {
        a.as_encoded_bytes()
            .strip_prefix(flag.as_bytes())
            .is_some_and(|rest| rest.is_empty() || rest[0] == b'=')
    })
}

/// Flags laid in front of the launch argv. --settings stays last: it ends the
/// variadic --disallowedTools before the prompt argument.
pub fn role_flags(role: &Role, args: &[OsString], run: &str) -> Result<Vec<OsString>> {
    let mut flags: Vec<OsString> = Vec::new();
    let mut add = |flag: &str, value: &OsStr| {
        flags.push(flag.into());
        flags.push(value.into());
    };
    if let Some(model) = role.model.as_ref().filter(|_| !has_flag(args, "--model")) {
        add("--model", model.as_ref());
    }
    if let Some(effort) = role.effort.as_ref().filter(|_| !has_flag(args, "--effort")) {
        add("--effort", effort.as_ref());
    }
    if let Some(window) = role
        .autocompact
        .filter(|_| !has_flag(args, "--autocompact"))
    {
        add("--autocompact", window.to_string().as_ref());
    }
    let chosen = has_flag(args, "--chrome") || has_flag(args, "--no-chrome");
    if role.chrome == Some(false) && !chosen {
        flags.push("--no-chrome".into());
    }
    let mut add = |flag: &str, value: &OsStr| {
        flags.push(flag.into());
        flags.push(value.into());
    };
    if !role.deny.is_empty() {
        add("--disallowedTools", role.deny.join(",").as_ref());
    }
    if role.isolate {
        config::append_file(role)?;
        add("--setting-sources", "local".as_ref());
        add("--plugin-dir", format!("{run}/plugin").as_ref());
        // Without the user source the CLI drops the user-scope MCP servers.
        add("--mcp-config", config::mcp_file().as_os_str());
        add(
            "--append-system-prompt-file",
            format!("{run}/instructions.md").as_ref(),
        );
    } else if let Some(appended) = config::append_file(role)? {
        add("--append-system-prompt-file", appended.as_os_str());
    }
    add("--settings", format!("{run}/settings.json").as_ref());
    Ok(flags)
}

fn split_settings(args: &[OsString]) -> (Vec<OsString>, Vec<String>) {
    let mut rest = Vec::new();
    let mut found = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--settings" && i + 1 < args.len() {
            found.push(args[i + 1].to_string_lossy().into_owned());
            i += 2;
            continue;
        }
        match arg.to_str().and_then(|a| a.strip_prefix("--settings=")) {
            Some(value) => found.push(value.into()),
            None => rest.push(arg.clone()),
        }
        i += 1;
    }
    (rest, found)
}

/// A --settings value is a file path or an inline JSON object.
fn read_launcher(value: &str) -> Result<(Map<String, Value>, Option<PathBuf>)> {
    let inline = value.trim_start().starts_with('{');
    let text = if inline {
        value.to_string()
    } else {
        fs::read_to_string(value).map_err(|e| format!("launcher --settings {value}: {e}"))?
    };
    let data: Value = serde_json::from_str(&text)
        .map_err(|e| format!("launcher --settings is not valid JSON: {e}"))?;
    let Value::Object(data) = data else {
        return Err("launcher --settings must be a JSON object".into());
    };
    let path = (!inline).then(|| paths::resolve(Path::new(value)));
    Ok((data, path))
}

/// Temp + rename, mode 0600: settings carry the user's env.
fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.{}", std::process::id()));
    let fail = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    let _ = fs::remove_file(&tmp);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&tmp, path))
        .map_err(fail)
}

fn alive(pid: &str) -> bool {
    let Some(pid) = pid.parse::<i32>().ok().and_then(Pid::from_raw) else {
        return false;
    };
    !matches!(test_kill_process(pid), Err(e) if e == rustix::io::Errno::SRCH)
}

fn read_line(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|t| t.trim().to_string())
}

/// Drops run sets whose launcher file and CLI process are both gone.
fn prune(keep: &Path) {
    let Ok(entries) = fs::read_dir(run_root()) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep || !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let pid = read_line(&path.join("pid"))
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| name.strip_prefix("pid-").unwrap_or(&name).into());
        if !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()) && alive(&pid) {
            continue;
        }
        let gone = read_line(&path.join("launcher")).is_some_and(|l| !Path::new(&l).exists());
        if name.starts_with("pid-") || gone {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// A plugin dir holding links to the kept skills, listed as `role:<skill>`.
fn build_plugin(role: &Role, target: &Path) -> Result<()> {
    let fail = |e: std::io::Error| format!("cannot build {}: {e}", target.display());
    let _ = fs::remove_dir_all(target);
    fs::create_dir_all(target.join(".claude-plugin")).map_err(fail)?;
    fs::create_dir(target.join("skills")).map_err(fail)?;
    let manifest = json!({
        "name": PLUGIN,
        "version": "0.0.0",
        "description": format!("skills of the agent role {}", role.name),
    });
    fs::write(
        target.join(".claude-plugin/plugin.json"),
        format!("{}\n", py::dumps(&manifest, None)),
    )
    .map_err(fail)?;
    let sources = config::skill_sources();
    for skill in role.only.iter().flatten() {
        // The last source of a name wins.
        if let Some((_, source)) = sources.iter().rev().find(|(n, _)| n == skill) {
            symlink(source, target.join("skills").join(bare_skill(skill))).map_err(fail)?;
        }
    }
    Ok(())
}

fn argv(name: &str, args: &[OsString]) -> Result<Vec<OsString>> {
    let role = config::load_role(name)?;
    let (rest, found) = split_settings(args);
    let mut launcher = Map::new();
    let mut source: Option<PathBuf> = None;
    for value in &found {
        let (data, path) = read_launcher(value)?;
        launcher = config::merge(&launcher, &data);
        source = path.or(source);
    }
    let mut layered = config::overlay(&role, &config::disk_skills(), &config::window_models());
    let mut instructions = String::new();
    if role.isolate {
        let mcp = config::mcp_file();
        if !mcp.is_file() {
            return Err(format!(
                "{}.isolate: {} is not a file",
                role.name,
                mcp.display()
            ));
        }
        // An isolated role loads no settings layer, so its one file carries them.
        let path = config::global_settings();
        let text = config::read_text(&path)?;
        let base: Value = serde_json::from_str(&text)
            .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?;
        let Value::Object(base) = base else {
            return Err(format!("{}: must be a JSON object", path.display()));
        };
        layered = config::merge(&base, &layered);
        let cwd = std::env::current_dir().map_err(|e| format!("cwd: {e}"))?;
        instructions = config::build_instructions(&role, &cwd)?;
    }
    let merged = Value::Object(config::merge(&layered, &launcher));

    let run = match &source {
        Some(s) => run_root().join(s.file_name().unwrap_or_default()),
        None => run_root().join(format!("pid-{}", std::process::id())),
    };
    fs::create_dir_all(&run).map_err(|e| format!("cannot create {}: {e}", run.display()))?;
    if let Some(source) = &source {
        write_atomic(&run.join("launcher"), &format!("{}\n", source.display()))?;
    }
    // exec keeps the pid, so it names the CLI process that reads this set.
    write_atomic(&run.join("pid"), &format!("{}\n", std::process::id()))?;
    let mut out = role_flags(&role, &rest, &run.to_string_lossy())?;
    write_atomic(
        &run.join("settings.json"),
        &format!("{}\n", py::dumps(&merged, Some(2))),
    )?;
    if role.isolate {
        write_atomic(&run.join("instructions.md"), &instructions)?;
        build_plugin(&role, &run.join("plugin"))?;
    }
    prune(&run);
    out.extend(rest);
    Ok(out)
}

/// `launch <real claude> <argv...>`; returns only on failure.
pub fn launch(args: &[OsString]) -> Result<()> {
    let Some((real, rest)) = args.split_first() else {
        return Err("launch needs the real claude path".into());
    };
    let name = std::env::var("ZEN_ROLE").unwrap_or_default();
    let flags = argv(&name, rest)?;
    let error = Command::new(real).args(flags).exec();
    Err(format!("{}: {error}", real.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn flags(raw: serde_json::Value, args: &[&str]) -> Vec<OsString> {
        let role = config::parse_role("r", &raw).unwrap();
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        role_flags(&role, &args, "R").unwrap()
    }

    #[test]
    fn chrome_false_adds_no_chrome_unless_the_launch_chose() {
        let off = json!({"saved": "chief", "chrome": false});
        assert!(flags(off.clone(), &[]).contains(&"--no-chrome".into()));
        for chosen in ["--chrome", "--no-chrome"] {
            assert!(!flags(off.clone(), &[chosen]).contains(&"--no-chrome".into()));
        }
        for raw in [
            json!({"saved": "chief"}),
            json!({"saved": "chief", "chrome": true}),
        ] {
            assert!(!flags(raw, &[]).contains(&"--no-chrome".into()));
        }
    }

    #[test]
    fn chrome_refuses_a_non_boolean() {
        for value in [json!("no"), json!(0), json!(null)] {
            let raw = json!({"saved": "chief", "chrome": value});
            let error = config::parse_role("r", &raw).err();
            assert_eq!(error.as_deref(), Some("r.chrome: must be true or false"));
        }
    }
}
