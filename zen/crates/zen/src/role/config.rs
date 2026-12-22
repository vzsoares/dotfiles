//! `agent-manager/roles.json` and what a role resolves to.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};
use zen_core::paths;

pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const MIN_WINDOW: i64 = 100_000;
pub const SYNCED_PREFIX: &str = "anthropic-skills:";
const KEYS: [&str; 10] = [
    "saved",
    "model",
    "effort",
    "autocompact",
    "settings",
    "skills",
    "tools",
    "append",
    "isolate",
    "instructions",
];

/// A role config problem; the message names the role and the key.
pub type Result<T> = std::result::Result<T, String>;

pub fn roles_file() -> PathBuf {
    paths::repo().join("agent-manager/roles.json")
}

fn presets_file() -> PathBuf {
    paths::repo().join("agent-manager/config.json")
}

fn append_dir() -> PathBuf {
    paths::repo().join("agent-manager/roles")
}

pub fn mcp_file() -> PathBuf {
    paths::repo().join("agents/mcp.json")
}

pub fn shim_dir() -> PathBuf {
    paths::repo().join("agent-manager/shim")
}

fn skills_root() -> PathBuf {
    paths::home().join(".claude/skills")
}

pub fn global_settings() -> PathBuf {
    paths::home().join(".claude/settings.json")
}

fn global_claude() -> PathBuf {
    paths::home().join(".claude/CLAUDE.md")
}

pub struct Role {
    pub name: String,
    pub saved: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub autocompact: Option<i64>,
    pub settings: Map<String, Value>,
    pub only: Option<Vec<String>>,
    pub off: Vec<String>,
    pub deny: Vec<String>,
    pub append: Option<String>,
    pub isolate: bool,
    pub keep: Vec<String>,
}

fn names(at: &str, value: &Value) -> Result<Vec<String>> {
    let refuse = || format!("{at}: must be a list of names");
    value
        .as_array()
        .ok_or_else(refuse)?
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(refuse)
        })
        .collect()
}

fn group<'a>(at: &str, value: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>> {
    let map = value
        .as_object()
        .ok_or_else(|| format!("{at}: must be an object"))?;
    match map.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(key) => Err(format!("{at}.{key}: unknown key")),
        None => Ok(map),
    }
}

fn string(at: &str, value: &Value) -> Result<String> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("{at}: must be a non-empty string"))
}

/// `Path.resolve()`: symlinks followed, `..` applied to the resolved path,
/// missing parts kept.
pub fn resolve(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => {
                out.push(other);
                if let Ok(real) = fs::canonicalize(&out) {
                    out = real;
                }
            }
        }
    }
    out
}

pub fn parse_role(name: &str, raw: &Value) -> Result<Role> {
    let raw = raw
        .as_object()
        .ok_or_else(|| format!("{name}: must be an object"))?;
    if let Some(key) = raw.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!("{name}.{key}: unknown key"));
    }
    let saved = raw
        .get("saved")
        .ok_or_else(|| format!("{name}.saved: required"))?;
    let mut role = Role {
        name: name.into(),
        saved: string(&format!("{name}.saved"), saved)?,
        model: None,
        effort: None,
        autocompact: None,
        settings: Map::new(),
        only: None,
        off: Vec::new(),
        deny: Vec::new(),
        append: None,
        isolate: false,
        keep: Vec::new(),
    };
    if let Some(v) = raw.get("model") {
        role.model = Some(string(&format!("{name}.model"), v)?);
    }
    if let Some(v) = raw.get("effort") {
        let effort = string(&format!("{name}.effort"), v)?;
        if !EFFORTS.contains(&effort.as_str()) {
            return Err(format!(
                "{name}.effort: must be one of {}",
                EFFORTS.join(", ")
            ));
        }
        role.effort = Some(effort);
    }
    if let Some(v) = raw.get("autocompact") {
        let window = v
            .as_i64()
            .ok_or_else(|| format!("{name}.autocompact: must be a number of tokens"))?;
        if window < MIN_WINDOW {
            return Err(format!("{name}.autocompact: must be {MIN_WINDOW} or more"));
        }
        role.autocompact = Some(window);
    }
    if let Some(v) = raw.get("settings") {
        role.settings = v
            .as_object()
            .ok_or_else(|| format!("{name}.settings: must be an object"))?
            .clone();
    }
    if let Some(v) = raw.get("skills") {
        let skills = group(&format!("{name}.skills"), v, &["only", "off"])?;
        if let Some(v) = skills.get("only") {
            role.only = Some(names(&format!("{name}.skills.only"), v)?);
        }
        if let Some(v) = skills.get("off") {
            role.off = names(&format!("{name}.skills.off"), v)?;
        }
    }
    if let Some(v) = raw.get("tools") {
        let tools = group(&format!("{name}.tools"), v, &["deny"])?;
        if let Some(v) = tools.get("deny") {
            role.deny = names(&format!("{name}.tools.deny"), v)?;
            if role.deny.iter().any(|t| t.contains(',')) {
                return Err(format!("{name}.tools.deny: a tool name holds a comma"));
            }
        }
    }
    if let Some(v) = raw.get("append") {
        let append = string(&format!("{name}.append"), v)?;
        let base = resolve(&append_dir());
        if !resolve(&base.join(&append)).starts_with(&base) {
            return Err(format!(
                "{name}.append: must be a file under agent-manager/roles/"
            ));
        }
        role.append = Some(append);
    }
    if let Some(v) = raw.get("instructions") {
        let instructions = group(&format!("{name}.instructions"), v, &["keep"])?;
        let keep = instructions
            .get("keep")
            .ok_or_else(|| format!("{name}.instructions.keep: required"))?;
        role.keep = names(&format!("{name}.instructions.keep"), keep)?;
    }
    if let Some(v) = raw.get("isolate") {
        role.isolate = v
            .as_bool()
            .ok_or_else(|| format!("{name}.isolate: must be true or false"))?;
    }
    if role.isolate {
        let Some(only) = &role.only else {
            return Err(format!("{name}.isolate: requires skills.only"));
        };
        if !raw.contains_key("instructions") {
            return Err(format!("{name}.isolate: requires instructions"));
        }
        let bare: BTreeSet<&str> = only.iter().map(|s| bare_skill(s)).collect();
        if bare.len() != only.len() {
            return Err(format!(
                "{name}.skills.only: an isolated role cannot keep a skill and its anthropic-skills twin"
            ));
        }
    }
    Ok(role)
}

pub fn bare_skill(skill: &str) -> &str {
    skill.strip_prefix(SYNCED_PREFIX).unwrap_or(skill)
}

/// Universal newlines, as Python reads text.
pub fn read_text(path: &Path) -> Result<String> {
    fs::read_to_string(path)
        .map(|t| t.replace("\r\n", "\n").replace('\r', "\n"))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn parse_json(path: &Path, text: &str) -> Result<Value> {
    serde_json::from_str(text).map_err(|e| format!("{} is not valid JSON: {e}", path.display()))
}

pub fn load_raw() -> Result<Map<String, Value>> {
    let path = roles_file();
    let text = read_text(&path)?;
    match parse_json(&path, &text)? {
        Value::Object(o) => Ok(o),
        _ => Err(format!("{}: must be an object of roles", path.display())),
    }
}

pub fn load_role(name: &str) -> Result<Role> {
    let raw = load_raw()?;
    match raw.get(name) {
        Some(role) => parse_role(name, role),
        None => {
            let roles: Vec<&str> = raw.keys().map(String::as_str).collect();
            Err(format!(
                "unknown role '{name}' (roles: {})",
                roles.join(", ")
            ))
        }
    }
}

pub fn load_roles() -> Result<Vec<Role>> {
    load_raw()?
        .iter()
        .map(|(name, raw)| parse_role(name, raw))
        .collect()
}

/// Skill dirs on disk: user skills by name, synced ones as
/// `anthropic-skills:<name>`. A dir without SKILL.md is not a skill.
pub fn skill_sources() -> Vec<(String, PathBuf)> {
    let root = skills_root();
    let entries = |dir: &Path| -> Vec<(String, PathBuf)> {
        fs::read_dir(dir)
            .map(|d| {
                d.flatten()
                    .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut found: Vec<(String, PathBuf)> = entries(&root)
        .into_iter()
        .filter(|(name, path)| name != "synced" && path.join("SKILL.md").is_file())
        .collect();
    for (bucket, path) in entries(&root.join("synced")) {
        if bucket.starts_with('.') || !path.is_dir() {
            continue;
        }
        for (name, skill) in entries(&path) {
            if skill.is_dir() && !name.starts_with('.') {
                found.push((format!("{SYNCED_PREFIX}{name}"), skill));
            }
        }
    }
    found
}

pub fn disk_skills() -> BTreeSet<String> {
    skill_sources().into_iter().map(|(n, _)| n).collect()
}

fn skill_overrides(role: &Role, disk: &BTreeSet<String>) -> Map<String, Value> {
    let mut off: BTreeSet<&str> = role.off.iter().map(String::as_str).collect();
    if let Some(only) = &role.only {
        off.extend(
            disk.iter()
                .filter(|s| !only.contains(s))
                .map(String::as_str),
        );
    }
    off.into_iter()
        .map(|s| (s.to_string(), json!("off")))
        .collect()
}

/// Deep merge: objects key by key, lists joined, `top` wins a scalar.
pub fn merge(base: &Map<String, Value>, top: &Map<String, Value>) -> Map<String, Value> {
    let mut out = base.clone();
    for (key, value) in top {
        let merged = match (out.get(key), value) {
            (Some(Value::Object(a)), Value::Object(b)) => Value::Object(merge(a, b)),
            (Some(Value::Array(a)), Value::Array(b)) => {
                let mut list = a.clone();
                list.extend(b.iter().filter(|i| !a.contains(i)).cloned());
                Value::Array(list)
            }
            _ => value.clone(),
        };
        out.insert(key.clone(), merged);
    }
    out
}

/// Models whose window the global settings pin; a role's window overrides each.
pub fn window_models() -> Vec<String> {
    let data: Option<Value> = fs::read_to_string(global_settings())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    data.as_ref()
        .and_then(|d| d.get("modelSettings"))
        .and_then(Value::as_object)
        .map(|models| {
            models
                .iter()
                .filter(|(_, v)| {
                    v.as_object()
                        .is_some_and(|o| o.contains_key("autoCompactWindow"))
                })
                .map(|(k, _)| k.clone())
                .collect()
        })
        .unwrap_or_default()
}

pub fn overlay(role: &Role, disk: &BTreeSet<String>, models: &[String]) -> Map<String, Value> {
    let mut generated = Map::new();
    let overrides = skill_overrides(role, disk);
    if !overrides.is_empty() {
        generated.insert("skillOverrides".into(), overrides.into());
    }
    if let Some(window) = role.autocompact {
        generated.insert("autoCompactWindow".into(), json!(window));
        if !models.is_empty() {
            let pinned: Map<String, Value> = models
                .iter()
                .map(|m| (m.clone(), json!({"autoCompactWindow": window})))
                .collect();
            generated.insert("modelSettings".into(), pinned.into());
        }
    }
    merge(&role.settings, &generated)
}

pub fn append_file(role: &Role) -> Result<Option<PathBuf>> {
    let Some(append) = &role.append else {
        return Ok(None);
    };
    let path = append_dir().join(append);
    if !path.is_file() {
        return Err(format!(
            "{}.append: {} is not a file",
            role.name,
            path.display()
        ));
    }
    Ok(Some(path))
}

/// `str.splitlines(keepends=True)`.
fn lines_kept(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive(|c| {
        matches!(
            c,
            '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        )
    })
}

/// Top-level `# ` sections as (title, text). A `# ` line inside a fenced block
/// is a shell comment, not a title.
fn sections(text: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut fenced = false;
    for line in lines_kept(text) {
        let start = line.trim_start();
        if start.starts_with("```") || start.starts_with("~~~") {
            fenced = !fenced;
        } else if !fenced && let Some(title) = line.strip_prefix("# ") {
            found.push((title.trim().into(), String::new()));
        }
        if let Some(last) = found.last_mut() {
            last.1.push_str(line);
        }
    }
    found
}

/// The sections of the global CLAUDE.md an isolated role keeps, in file order.
pub fn kept_sections(role: &Role) -> Result<Vec<(String, String)>> {
    let path = global_claude();
    let have = sections(&read_text(&path)?);
    if let Some(missing) = role
        .keep
        .iter()
        .find(|t| !have.iter().any(|(h, _)| h == *t))
    {
        return Err(format!(
            "{}.instructions.keep: '{missing}' is no section of {}",
            role.name,
            path.display()
        ));
    }
    Ok(have
        .into_iter()
        .filter(|(t, _)| role.keep.contains(t))
        .collect())
}

/// Kept global sections, then the working directory's CLAUDE.md, then `append`.
pub fn build_instructions(role: &Role, cwd: &Path) -> Result<String> {
    let mut parts: Vec<String> = kept_sections(role)?
        .iter()
        .map(|(_, body)| format!("{}\n", body.trim_end()))
        .collect();
    let project = cwd.join("CLAUDE.md");
    if project.is_file() {
        let text = read_text(&project)?;
        parts.push(format!(
            "# Project instructions ({})\n\n{}\n",
            project.display(),
            text.trim_end()
        ));
    }
    if let Some(appended) = append_file(role)? {
        parts.push(format!("{}\n", read_text(&appended)?.trim_end()));
    }
    Ok(parts.join("\n"))
}

pub fn check_errors() -> Result<Vec<String>> {
    let path = presets_file();
    let presets: Value = fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .map_err(|e| format!("cannot read presets from {}: {e}", path.display()))?;
    let presets: Vec<&str> = presets
        .get("presets")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{}: no presets list", path.display()))?
        .iter()
        .filter_map(|p| p.get("name").and_then(Value::as_str))
        .collect();
    let disk = disk_skills();
    let mut errors = Vec::new();
    for (name, raw) in &load_raw()? {
        let role = match parse_role(name, raw) {
            Ok(r) => r,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        if !presets.contains(&role.saved.as_str()) {
            errors.push(format!("{name}.saved: no preset named '{}'", role.saved));
        }
        for skill in role.only.iter().flatten() {
            if !disk.contains(skill) {
                errors.push(format!("{name}.skills.only: '{skill}' is not on disk"));
            }
        }
        errors.extend(append_file(&role).err());
        if !role.isolate {
            continue;
        }
        errors.extend(kept_sections(&role).err());
        if !mcp_file().is_file() {
            errors.push(format!(
                "{name}.isolate: {} is not a file",
                mcp_file().display()
            ));
        }
    }
    Ok(errors)
}
