//! clawd: the clawd-status status line and state hook.
//!
//!   clawd statusline            status line from the JSON on stdin
//!   clawd state <state>         record what clawd is doing (hook)
//!
//! Both exit 0 no matter what: a failing hook or a blank status line would
//! disturb the session.

mod git;
mod quota;
mod sprite;
mod state;
mod statusline;

use std::io::Read;

fn hook(state_arg: &str) {
    let mut payload = Vec::new();
    let _ = std::io::stdin().lock().read_to_end(&mut payload);
    let session = state::session_from_payload(&payload);
    state::set_state(&state::clawd_dir(), &session, state_arg);
}

fn main() {
    let mut args = std::env::args();
    args.next();
    match args.next().as_deref() {
        Some("statusline") => statusline::main(),
        Some("state") => {
            let arg = args.next().unwrap_or_else(|| "idle".into());
            let _ = std::panic::catch_unwind(|| hook(&arg));
        }
        _ => {
            eprintln!("usage: clawd statusline | clawd state <idle|working|waiting>");
            std::process::exit(2);
        }
    }
}
