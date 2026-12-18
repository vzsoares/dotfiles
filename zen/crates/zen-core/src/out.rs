//! Output and exit helpers.

use std::io::{self, Write};

use serde_json::Value;

/// Writes `text` to stdout; a closed pipe is not an error.
pub fn print(text: &str) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

/// `--json` output: pretty JSON and a newline.
pub fn print_json(v: &Value) {
    print(&format!(
        "{}\n",
        serde_json::to_string_pretty(v).unwrap_or_default()
    ));
}

/// Prints `<tool>: <msg>` to stderr and returns `code`, for `return fail(...)`.
pub fn fail(tool: &str, msg: &str, code: i32) -> i32 {
    eprintln!("{tool}: {msg}");
    code
}
