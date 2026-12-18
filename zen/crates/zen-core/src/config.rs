//! Personal settings: `zen.json` at the repo root, deep-merged with the
//! untracked `~/.config/zen/config.json` (jq `*` rules).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Deserializer, Value};

use crate::{jq, paths};

pub fn shared_file() -> PathBuf {
    paths::repo().join("zen.json")
}

pub fn machine_file() -> PathBuf {
    paths::config_home().join("zen/config.json")
}

/// The merged config; `{}` when neither file exists.
pub fn load() -> Result<Value, String> {
    let mut merged = Value::Object(serde_json::Map::new());
    for file in [shared_file(), machine_file()] {
        if file.is_file() {
            for v in read_values(&file)? {
                if !v.is_object() {
                    return Err(format!(
                        "{}: object and {} cannot be multiplied",
                        file.display(),
                        jq::type_name(&v)
                    ));
                }
                jq::merge(&mut merged, v);
            }
        }
    }
    Ok(merged)
}

/// Every JSON value in a file, as `jq -s` reads it.
fn read_values(file: &Path) -> Result<Vec<Value>, String> {
    let text = fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    Deserializer::from_str(&text)
        .into_iter::<Value>()
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// What `zen-config get <key>` prints, one entry per line; arrays give one
/// line per item, unset gives none.
pub fn get_lines(cfg: &Value, key: &str) -> Result<Vec<String>, String> {
    Ok(match jq::get_path(cfg, key)? {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().map(jq::raw).collect(),
        Some(v) => vec![jq::raw(v)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn get_lines_spreads_arrays_and_drops_null() {
        let cfg = json!({"a": ["x", {"k": 1}], "n": null, "f": false});
        assert_eq!(
            get_lines(&cfg, "a"),
            Ok(vec!["x".into(), "{\n  \"k\": 1\n}".into()])
        );
        assert_eq!(get_lines(&cfg, "n"), Ok(vec![]));
        assert_eq!(get_lines(&cfg, "f"), Ok(vec!["false".into()]));
    }
}
