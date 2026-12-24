//! The watcher loop ends with exit 0 on SIGTERM and SIGINT.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

fn exits_zero_on(signal: &str) {
    let empty = std::env::temp_dir().join(format!("zen-rw-sig-{}-{signal}", std::process::id()));
    std::fs::create_dir_all(&empty).expect("tmp dir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_zen"))
        .arg("resume-watch")
        .env("PATH", &empty)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    // Printed once the handler is installed; a fixed sleep loses to a slow first launch.
    let mut out = BufReader::new(child.stdout.take().expect("piped"));
    let mut first = String::new();
    out.read_line(&mut first).expect("read");
    assert!(first.contains("resume-watch started"), "{first}");
    let sent = Command::new("/bin/kill")
        .args([format!("-{signal}"), child.id().to_string()])
        .status()
        .expect("kill");
    assert!(sent.success());
    let status = child.wait().expect("wait");
    let _ = std::fs::remove_dir_all(&empty);
    assert_eq!(status.code(), Some(0), "{signal}");
}

#[test]
fn term_exits_zero() {
    exits_zero_on("TERM");
}

#[test]
fn int_exits_zero() {
    exits_zero_on("INT");
}
