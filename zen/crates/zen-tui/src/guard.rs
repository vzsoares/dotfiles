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

/// Reads a pid's parent pid, executable (`ps comm`) and full command line.
type Parent<'a> = &'a dyn Fn(i64) -> Result<Proc, String>;

struct Proc {
    ppid: i64,
    comm: String,
    args: String,
}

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
    cockpit_from(&env, &ps, me, || client.verify_cockpit())
}

fn cockpit_from(
    is_set: &dyn Fn(&str) -> bool,
    parent: Parent,
    pid: i64,
    verify: impl FnOnce() -> (Cockpit, String),
) -> (Cockpit, String) {
    if !is_set(MARKER) {
        return (Cockpit::Refused, "missing cockpit session ID".into());
    }
    match check(is_set, parent, pid, Some(MARKER)) {
        Err(why) => (Cockpit::Refused, why),
        Ok(()) => verify(),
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
        let p = parent(pid).map_err(|e| format!("process tree unreadable at pid {pid}: {e}"))?;
        if let Some(a) = agent_in(&p.comm, &p.args) {
            return Err(format!("inside {a} (pid {pid})"));
        }
        pid = p.ppid;
    }
    Err(format!("process tree deeper than {MAX_DEPTH}"))
}

/// The agent named by a process's executable (`comm`, which may contain
/// spaces) or first argument, or by any argument of a runtime.
fn agent_in(comm: &str, args: &str) -> Option<&'static str> {
    let comm = comm.trim();
    let comm = comm.strip_prefix('-').unwrap_or(comm);
    let (first, rest) = split_exe(comm, args);
    let first = first.strip_prefix('-').unwrap_or(first);
    if let Some(a) = [comm, first]
        .into_iter()
        .filter(|e| !e.is_empty())
        .find_map(agent_path)
    {
        return Some(a);
    }
    let is_runtime = |e: &str| RUNTIMES.contains(&e.rsplit('/').next().unwrap_or(e));
    if !is_runtime(comm) && !is_runtime(first) {
        return None;
    }
    rest.split_whitespace().find_map(agent_path)
}

/// Splits a command line into its executable and the arguments after it.
/// ps prints `comm` as the path (macOS) or the bare name (Linux), so a path
/// with spaces is found by `comm` itself or by `/<comm> `.
fn split_exe<'a>(comm: &str, args: &'a str) -> (&'a str, &'a str) {
    let args = args.trim();
    let fallback = || args.split_once(char::is_whitespace).unwrap_or((args, ""));
    if comm.is_empty() {
        return fallback();
    }
    let bare = args.strip_prefix('-').unwrap_or(args);
    if let Some(rest) = bare.strip_prefix(comm)
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return (&bare[..comm.len()], rest);
    }
    let needle = format!("/{comm}");
    let mut from = 0;
    while let Some(i) = args[from..].find(&needle) {
        let end = from + i + needle.len();
        if end == args.len() || args[end..].starts_with(char::is_whitespace) {
            return (&args[..end], &args[end..]);
        }
        from = end;
    }
    fallback()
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

/// Output of `ps -o <fields> -p <pid>` with flags macOS and Linux share.
fn ps_field(pid: i64, fields: &str) -> Result<String, String> {
    let out = Command::new("ps")
        .args(["-o", fields, "-p", &pid.to_string()])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(out.status.to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// comm and args come from separate calls so spaces in the executable path
/// survive.
fn ps(pid: i64) -> Result<Proc, String> {
    let head = ps_field(pid, "ppid=,comm=")?;
    let (ppid, comm) = head.split_once(' ').unwrap_or((&head, ""));
    let ppid = ppid
        .parse()
        .map_err(|e| format!("ps output {head:?}: {e}"))?;
    Ok(Proc {
        ppid,
        comm: comm.trim().to_owned(),
        args: ps_field(pid, "args=")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(ppid: i64, comm: &str, args: &str) -> Result<Proc, String> {
        Ok(Proc {
            ppid,
            comm: comm.into(),
            args: args.into(),
        })
    }

    fn tree(comm: &'static str, args: &'static str) -> impl Fn(i64) -> Result<Proc, String> {
        move |pid| match pid {
            30 => proc(20, "-zsh", "-zsh"),
            20 => proc(1, comm, args),
            _ => Err("gone".into()),
        }
    }

    /// An ancestor whose comm is the first word of its args.
    fn verdict(args: &'static str) -> Result<(), String> {
        let comm = args.split_whitespace().next().unwrap_or("");
        check(&|_| false, &tree(comm, args), 30, None)
    }

    fn verdict_comm(comm: &'static str, args: &'static str) -> Result<(), String> {
        check(&|_| false, &tree(comm, args), 30, None)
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
    fn an_executable_path_with_spaces_is_still_read() {
        for (comm, args) in [
            ("/some directory/codex", "/some directory/codex --resume"),
            ("/Users/x/My Apps/claude", "/Users/x/My Apps/claude --yolo"),
            (
                "/a b/claude/versions/2.0.1",
                "/a b/claude/versions/2.0.1 -p x",
            ),
            ("codex", "/some directory/codex --resume"),
            ("2.0.1", "/a b/claude/versions/2.0.1 -p"),
            ("-/some directory/codex", "-/some directory/codex"),
            ("/my dir/node", "/my dir/node /x/@openai/codex/bin/codex.js"),
            ("node", "/my dir/node /x/@anthropic-ai/claude-code/cli.js"),
        ] {
            assert!(verdict_comm(comm, args).is_err(), "{comm} | {args}");
        }
        for (comm, args) in [
            ("/some directory/vim", "/some directory/vim notes.txt"),
            ("/claude dir/tools/run", "/claude dir/tools/run claude.txt"),
            ("/my dir/node", "/my dir/node server.js claude.txt"),
            ("node", "/my dir/node server.js"),
            (
                "/some directory/codex-notes/x",
                "/some directory/codex-notes/x",
            ),
        ] {
            assert_eq!(verdict_comm(comm, args), Ok(()), "{comm} | {args}");
        }
    }

    #[test]
    fn env_markers_and_unreadable_trees_refuse() {
        let marker = |k: &str| k == MARKER;
        assert_eq!(
            check(&marker, &tree("tmux", "tmux"), 30, None),
            Err(format!("{MARKER} is set"))
        );
        assert_eq!(
            check(&marker, &tree("tmux", "tmux"), 30, Some(MARKER)),
            Ok(())
        );
        let claude = |k: &str| k == "CLAUDECODE";
        assert!(check(&claude, &tree("tmux", "tmux"), 30, Some(MARKER)).is_err());
        assert!(check(&|_| false, &tree("tmux", "tmux"), 99, None).is_err());
        assert!(check(&|_| false, &|p| proc(p, "sh", "sh"), 30, None).is_err());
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

    #[test]
    fn each_refusal_names_its_reason() {
        for v in ENV_VARS {
            assert_eq!(
                check(&|k| k == *v, &tree("tmux", "tmux"), 30, None),
                Err(format!("{v} is set"))
            );
        }
        for (args, agent) in [
            ("claude-code --resume", "claude-code"),
            (
                "/usr/bin/node --no-warnings /x/@anthropic-ai/claude-code/cli.js",
                "claude-code",
            ),
            (
                "node /usr/lib/node_modules/@openai/codex/bin/codex.js",
                "codex",
            ),
        ] {
            assert_eq!(
                verdict(args),
                Err(format!("inside {agent} (pid 20)")),
                "{args}"
            );
        }
        for args in [
            "/usr/bin/claude-notes-viewer",
            "vim claude.txt",
            "node /home/x/codex/server.js",
            "vim /home/x/claude/notes.md",
        ] {
            assert_eq!(verdict(args), Ok(()), "{args}");
        }
    }

    #[test]
    fn an_ssh_session_alone_does_not_refuse() {
        let ssh = |k: &str| k == "SSH_CONNECTION";
        assert_eq!(check(&ssh, &tree("tmux", "tmux"), 30, None), Ok(()));
    }

    #[test]
    fn ps_reads_this_process() {
        let me = ps(i64::from(std::process::id()));
        let parent = i64::from(std::os::unix::process::parent_id());
        assert!(me.is_ok_and(|p| p.ppid == parent && !p.comm.is_empty() && !p.args.is_empty()));
    }

    #[test]
    fn the_cockpit_exempts_only_its_session_marker() {
        let yes = || (Cockpit::Verified, String::new());
        let run = |set: &[&str], parent: Parent, verify: fn() -> (Cockpit, String)| {
            cockpit_from(&|k| set.contains(&k), parent, 30, verify)
        };
        let clean = tree("tmux", "tmux");
        let agent = tree("codex", "codex");
        let gone = |_| Err("gone".to_owned());
        let never = || unreachable!("a refused terminal asks nothing");
        assert_eq!(
            run(&[MARKER], &clean, yes),
            (Cockpit::Verified, String::new())
        );
        assert_eq!(
            run(&[MARKER], &clean, || (Cockpit::Unknown, "timeout".into())),
            (Cockpit::Unknown, "timeout".into())
        );
        assert_eq!(
            run(&[], &clean, never),
            (Cockpit::Refused, "missing cockpit session ID".into())
        );
        for extra in ["AGENT_MANAGER_AGENT_PID", "CLAUDECODE"] {
            assert_eq!(
                run(&[MARKER, extra], &clean, never),
                (Cockpit::Refused, format!("{extra} is set"))
            );
        }
        for parent in [&agent as Parent, &gone] {
            assert_eq!(run(&[MARKER], parent, never).0, Cockpit::Refused);
        }
    }
}
