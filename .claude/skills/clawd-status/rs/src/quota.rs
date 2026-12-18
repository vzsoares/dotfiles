//! `~/.cache/zen/claude-quota.json` for the cockpit header: written at most
//! every 10 s, merged with the previous file.

use crate::state;
use serde_json::{Map, Value};
use std::fs;
use std::path::Path;
use std::time::Duration;

const STALE_TMP: Duration = Duration::from_secs(5 * 60);

/// A window with a null percentage keeps the previous file's whole window.
pub fn merge(new: &Map<String, Value>, old: &str) -> Map<String, Value> {
    let old = match serde_json::from_str::<Value>(old) {
        Ok(Value::Object(o)) => o,
        _ => Map::new(),
    };
    new.iter()
        .map(|(k, v)| {
            let keep_new =
                k == "updated_at" || v.get("used_percentage").is_some_and(|p| !p.is_null());
            let value = match old.get(k) {
                Some(o @ Value::Object(_)) if !keep_new => o.clone(),
                _ => v.clone(),
            };
            (k.clone(), value)
        })
        .collect()
}

/// SIGKILL leaves temp files behind; drop the ones no live writer owns.
fn sweep(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        if !name.to_string_lossy().starts_with("claude-quota.json.") {
            continue;
        }
        let stale = e
            .metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_TMP);
        if stale {
            let _ = fs::remove_file(e.path());
        }
    }
}

pub fn write(file: &Path, new: &Map<String, Value>) {
    let Some(dir) = file.parent() else {
        return;
    };
    let _ = fs::create_dir_all(dir);
    sweep(dir);
    let old = fs::read_to_string(file).unwrap_or_default();
    let merged = merge(new, old.trim_end_matches('\n'));
    let Ok(mut text) = serde_json::to_string(&merged) else {
        return;
    };
    text.push('\n');
    let _ = state::atomic_write(file, text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn null_window_keeps_old_whole() {
        let new = obj(json!({
            "five_hour": {"used_percentage": null, "resets_at": null},
            "seven_day": {"used_percentage": 5, "resets_at": 9},
            "updated_at": 100
        }));
        let old = r#"{"five_hour":{"used_percentage":7,"resets_at":1},"seven_day":{"used_percentage":63,"resets_at":2}}"#;
        let m = merge(&new, old);
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"five_hour":{"used_percentage":7,"resets_at":1},"seven_day":{"used_percentage":5,"resets_at":9},"updated_at":100}"#
        );
    }

    #[test]
    fn corrupt_or_non_object_old_is_ignored() {
        let new = obj(json!({"five_hour": {"used_percentage": null}, "updated_at": 1}));
        for old in ["not json", "[1]", ""] {
            assert_eq!(merge(&new, old), new);
        }
    }
}
