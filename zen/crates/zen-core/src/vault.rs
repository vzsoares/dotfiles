use std::fs;
use std::path::PathBuf;

use serde_json::Value;

use crate::paths;

/// The private vault from `~/.claude/second-brain.json` (`vault`, `~` expanded).
pub fn path() -> Result<PathBuf, String> {
    let brain = paths::home().join(".claude/second-brain.json");
    let text =
        fs::read_to_string(&brain).map_err(|e| format!("cannot read {}: {e}", brain.display()))?;
    let cfg: Value =
        serde_json::from_str(&text).map_err(|e| format!("cannot read {}: {e}", brain.display()))?;
    match cfg.get("vault").and_then(Value::as_str) {
        Some("~") => Ok(paths::home()),
        Some(v) if !v.is_empty() => Ok(match v.strip_prefix("~/") {
            Some(rest) => paths::home().join(rest),
            None => PathBuf::from(v),
        }),
        _ => Err(format!("no vault path in {}", brain.display())),
    }
}
