//! The watcher's behaviour cases (scripts/test_resume_watch.sh), run against
//! the binary.

use std::path::Path;
use std::process::Command;

#[test]
fn the_binary_passes_the_scripts_cases() {
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/test_resume_watch.sh");
    let out = Command::new("bash")
        .arg(suite)
        .env("ZEN_BIN", env!("CARGO_BIN_EXE_zen"))
        .output()
        .expect("run the suite");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
}
