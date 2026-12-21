//! The fold state kept across restarts, in the file the Go panel also uses.

use std::fs;
use std::io;
use std::path::Path;

use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct State {
    pub notes_folded: bool,
    /// The tasks whose threads are expanded.
    pub threads_open: Vec<String>,
}

pub(super) fn read(path: &Path) -> State {
    let v: Value = fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    State {
        notes_folded: v.get("notes_folded").and_then(Value::as_bool) == Some(true),
        threads_open: v
            .get("threads_open")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_str().map(str::to_owned))
            .collect(),
    }
}

pub(super) fn write(path: &Path, s: &State) -> io::Result<()> {
    let raw = json!({"notes_folded": s.notes_folded, "threads_open": s.threads_open});
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, raw.to_string())?;
    fs::rename(tmp, path)
}
