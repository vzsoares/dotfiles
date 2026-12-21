//! Whether the panel runs outside every agent session, the only place a
//! prod-action ask may be answered.

use std::process::Command;

use zen_inbox::client::{Client, Cockpit};

const MARKER: &str = "AGENT_MANAGER_SESSION_ID";
/// Set in a process started by agent-manager or Claude Code.
const ENV_VARS: &[&str] = &[MARKER, "AGENT_MANAGER_AGENT_PID", "CLAUDECODE"];
const BINARIES: &[&str] = &["claude", "claude-code", "codex"];
/// Run a script whose path names the agent.
const RUNTIMES: &[&str] = &["node", "bun", "deno"];
const MAX_DEPTH: usize = 256;

/// Reads a pid's parent pid and full command line.
type Parent<'a> = &'a dyn Fn(i64) -> Result<(i64, String), String>;

/// Whether this watcher is the user's: a plain terminal, else a cockpit that
/// agent-manager verifies (`via_cockpit`); `reason` is why not.
#[derive(Debug, Default, PartialEq)]
pub struct Access {
    pub open: bool,
    pub via_cockpit: bool,
    pub reason: String,
}

pub fn access(client: &dyn Client) -> Access {
    let env = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let me = i64::from(std::os::unix::process::parent_id());
    decide(check(&env, &ps, me, None), || cockpit(client))
}

fn decide(plain: Result<(), String>, verify: impl FnOnce() -> (Cockpit, String)) -> Access {
    let Err(mut reason) = plain else {
        return Access {
            open: true,
            ..Access::default()
        };
    };
    let (verdict, why) = verify();
    if verdict == Cockpit::Verified {
        return Access {
            open: true,
            via_cockpit: true,
            reason: String::new(),
        };
    }
    if !why.is_empty() && why != reason {
        reason = format!("{reason}; {why}");
    }
    Access {
        reason,
        ..Access::default()
    }
}

/// Asks agent-manager to verify the cockpit terminal; only its session
/// marker is exempt from the checks a plain terminal passes.
pub fn cockpit(client: &dyn Client) -> (Cockpit, String) {
    let env = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let me = i64::from(std::os::unix::process::parent_id());
    if !env(MARKER) {
        return (Cockpit::Refused, "missing cockpit session ID".into());
    }
    match check(&env, &ps, me, Some(MARKER)) {
        Err(why) => (Cockpit::Refused, why),
        Ok(()) => client.verify_cockpit(),
    }
}

/// Refuses when an agent env var is set or an ancestor of `pid` is an agent;
/// an unreadable process tree refuses too.
fn check(
    is_set: &dyn Fn(&str) -> bool,
    parent: Parent,
    mut pid: i64,
    exempt: Option<&str>,
) -> Result<(), String> {
    if let Some(v) = ENV_VARS.iter().find(|v| Some(**v) != exempt && is_set(v)) {
        return Err(format!("{v} is set"));
    }
    for _ in 0..MAX_DEPTH {
        if pid <= 1 {
            return Ok(());
        }
        let (ppid, args) =
            parent(pid).map_err(|e| format!("process tree unreadable at pid {pid}: {e}"))?;
        if let Some(a) = agent_in(&args) {
            return Err(format!("inside {a} (pid {pid})"));
        }
        pid = ppid;
    }
    Err(format!("process tree deeper than {MAX_DEPTH}"))
}

/// The agent named by a command line's executable, or by any argument of a
/// runtime. shortcut: an executable path with a space is split there and
/// missed, read `ps -o comm=` too if such an install shows up.
fn agent_in(args: &str) -> Option<&'static str> {
    let mut fields = args.split_whitespace();
    let exe = fields.next()?;
    let exe = exe.strip_prefix('-').unwrap_or(exe);
    if let Some(a) = agent_path(exe) {
        return Some(a);
    }
    let base = exe.rsplit('/').next().unwrap_or(exe);
    if !RUNTIMES.contains(&base) {
        return None;
    }
    fields.find_map(agent_path)
}

/// An executable called claude or codex, the native install
/// (claude/versions/<ver>) or an npm package; a directory that merely
/// contains the name does not match.
fn agent_path(path: &str) -> Option<&'static str> {
    let segs: Vec<&str> = path.split('/').collect();
    let base = segs.last()?;
    if let Some(b) = BINARIES.iter().find(|b| *b == base) {
        return Some(b);
    }
    segs.windows(2).find_map(|w| match w {
        ["claude", "versions"] => Some("claude"),
        ["@anthropic-ai", "claude-code"] => Some("claude-code"),
        ["@openai", "codex"] => Some("codex"),
        _ => None,
    })
}

/// One process with flags macOS and Linux ps share.
fn ps(pid: i64) -> Result<(i64, String), String> {
    let out = Command::new("ps")
        .args(["-o", "ppid=,args=", "-p", &pid.to_string()])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(out.status.to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (ppid, args) = text.trim().split_once(' ').unwrap_or((text.trim(), ""));
    let ppid = ppid
        .parse()
        .map_err(|e| format!("ps output {text:?}: {e}"))?;
    Ok((ppid, args.trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(args: &'static str) -> impl Fn(i64) -> Result<(i64, String), String> {
        move |pid| match pid {
            30 => Ok((20, "-zsh".into())),
            20 => Ok((1, args.into())),
            _ => Err("gone".into()),
        }
    }

    fn verdict(args: &'static str) -> Result<(), String> {
        check(&|_| false, &tree(args), 30, None)
    }

    #[test]
    fn an_agent_ancestor_refuses() {
        for bad in [
            "claude --resume",
            "/opt/bin/codex",
            "/Users/x/.local/share/claude/versions/2.0.1",
            "node --require x /lib/node_modules/@anthropic-ai/claude-code/cli.js",
            "bun run /x/@openai/codex/bin/codex.js",
            "-claude",
        ] {
            assert!(verdict(bad).is_err(), "{bad}");
        }
        for ok in [
            "tmux",
            "vim claude",
            "/code/claude/tools/x",
            "node server.js claude.txt",
        ] {
            assert_eq!(verdict(ok), Ok(()), "{ok}");
        }
    }

    #[test]
    fn env_markers_and_unreadable_trees_refuse() {
        let marker = |k: &str| k == MARKER;
        assert_eq!(
            check(&marker, &tree("tmux"), 30, None),
            Err(format!("{MARKER} is set"))
        );
        assert_eq!(check(&marker, &tree("tmux"), 30, Some(MARKER)), Ok(()));
        let claude = |k: &str| k == "CLAUDECODE";
        assert!(check(&claude, &tree("tmux"), 30, Some(MARKER)).is_err());
        assert!(check(&|_| false, &tree("tmux"), 99, None).is_err());
        assert!(check(&|_| false, &|p| Ok((p, "sh".into())), 30, None).is_err());
    }

    #[test]
    fn only_a_verified_cockpit_opens_a_marked_terminal() {
        let no = || Err("marked".to_owned());
        let open = decide(no(), || (Cockpit::Verified, "x".into()));
        assert!(open.open && open.via_cockpit && open.reason.is_empty());
        for v in [Cockpit::Refused, Cockpit::Unknown] {
            let a = decide(no(), || (v, "why".into()));
            assert!(!a.open && !a.via_cockpit);
            assert_eq!(a.reason, "marked; why");
        }
        let plain = decide(Ok(()), || unreachable!("a plain terminal needs no check"));
        assert!(plain.open && !plain.via_cockpit);
    }
}
