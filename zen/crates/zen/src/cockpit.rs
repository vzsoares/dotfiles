//! zen-cockpit: a second zen-inbox panel for an SSH session (port of
//! scripts/cockpit.sh). Never attaches to the desk cockpit pane.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::process::Command;

pub fn run(_args: Vec<OsString>) -> i32 {
    if std::env::var_os("SSH_CONNECTION").is_none_or(|v| v.is_empty()) {
        eprintln!("zen-cockpit: run it over SSH; the desk cockpit is the tmux pane");
        return 1;
    }
    let err = Command::new("zen-inbox").arg("watch").exec();
    eprintln!("zen-cockpit: zen-inbox: {err}");
    127
}
