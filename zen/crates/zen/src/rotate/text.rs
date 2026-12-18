//! Pure pieces of zen-rotate: the handoff note layout, the messages sent to
//! the agent, and parsers for the screen, the note and a turn's last line.

use std::collections::HashMap;
use std::path::Path;

use chrono::DateTime;
use zen_core::py;

pub const READY: &str = "HANDOFF_READY";
pub const DEFER: &str = "HANDOFF_DEFER";
pub const NOTE_MAX: usize = 30_000;
pub const NOTE_ASK: usize = 12_000;
pub const MAX_REQUESTS: i64 = 3;

pub const SECTIONS: [(&str, &str); 8] = [
    (
        "State",
        "every task in flight: id, title, stage, owner session id, repo and branch, next step",
    ),
    (
        "Waiters and timers",
        "each background run you stopped, with the exact command to re-run it; each session cron, with its time and what it does (zen-report one-shots survive the restart: do not list or re-arm them)",
    ),
    (
        "Open asks and approvals",
        "inbox ask ids still open, held answers, gates, approved prod actions not yet run (id, action, repo, sha or command)",
    ),
    (
        "Standing rules",
        "what the user said this session that still applies, with its end date when it has one (slots, model defaults, paused projects)",
    ),
    (
        "Mistakes not to repeat",
        "each correction you received this session and the right behaviour",
    ),
    (
        "Owed",
        "replies, notes and reports still owed, and questions asked of the user in chat with what each answer triggers",
    ),
    (
        "Files",
        "state files you keep (queue file, state.md, prompt dirs)",
    ),
    (
        "First actions",
        "a numbered list for the fresh conversation, starting with re-arming the waiters and re-creating the session crons",
    ),
];

fn role_extra(key: &str) -> &'static str {
    match key {
        "chief" => {
            "As chief: do not copy the board (the fresh conversation re-reads it with `zen-board check`); list pending `go #<id>` entries and the state of the watchers (cockpit, resume-watch)."
        }
        "orchestrator" => {
            "As the orchestrator: list the queue in order with tiers, every live worker (session id, task, repo, worktree, phase, last event), and the pending merges and pending pushes per repo."
        }
        _ => "",
    }
}

pub fn request_text(key: &str, note: &Path) -> String {
    let headings = SECTIONS
        .iter()
        .map(|(title, holds)| format!("`## {title}`: {holds}"))
        .collect::<Vec<_>>()
        .join("\n");
    let intro = "[zen-rotate] Restart request. This conversation is about to be cleared to drop its context; a fresh one starts from a handoff note that you write now, on your own.";
    let where_ = format!(
        "Write the note to {} (the directory exists). Keep it under {NOTE_ASK} characters (hard limit {NOTE_MAX}). No secrets: name tokens, keys and passwords by where they live, never copy them. Use exactly these headings, in this order; \"none\" is a valid body, an empty section is not:",
        note.display()
    );
    let before = "Before you answer:\n1. Stop every background run you started (TaskStop) and delete every session timer (CronDelete, a self-paced wakeup). List each under \"Waiters and timers\".\n2. Do nothing else: no board writes, no messages, no new work.";
    let defer = format!(
        "Defer instead when a background run that is not a waiter is still running, a multi-step action is half done (a merge, a release, an approved prod action), or the user is mid-conversation with you. Then change nothing (stop no run, delete no timer, write no note) and end your turn with the single line {DEFER} <reason>"
    );
    let ready = format!("End your turn with the single line {READY}");
    [
        intro.to_string(),
        where_,
        headings,
        role_extra(key).to_string(),
        before.to_string(),
        ready,
        defer,
    ]
    .into_iter()
    .filter(|p| !p.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n")
}

pub fn rerequest_text(note: &str, gap: &str, number: i64) -> String {
    format!(
        "[zen-rotate] Not restarted yet (request {number} of {MAX_REQUESTS}): {gap}. Fix that, bring the note at {note} up to date, and end your turn with the single line {READY} (or {DEFER} <reason>)."
    )
}

pub fn resume_text(note: &str, preset: &str) -> String {
    let first = if preset.is_empty() {
        "Read the".to_string()
    } else {
        format!("Read your role instructions at {preset} first, then the")
    };
    format!(
        "[zen-rotate] You were restarted in place to drop context; your session id is unchanged. {first} handoff note at {note} and do its First actions in order. Then handle any message that arrived in this conversation before this one."
    )
}

pub fn cancel_text(reason: &str, note: &str) -> String {
    let rearm = if !note.is_empty() && Path::new(note).is_file() {
        format!("Re-arm the waiters and timers listed in {note} and carry on.")
    } else {
        "Re-arm any waiter or timer you stopped for it and carry on.".to_string()
    };
    format!("[zen-rotate] No restart this time ({reason}). {rearm}")
}

pub fn iso(epoch: f64) -> String {
    DateTime::from_timestamp(epoch.floor() as i64, 0)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%S+00:00").to_string())
        .unwrap_or_default()
}

pub fn fmt_span(seconds: f64) -> String {
    let minutes = (seconds / 60.0).floor() as i64;
    if minutes >= 60 {
        format!("{}h{:02}m", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

fn is_rule(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && line.chars().all(|c| c == '─')
}

/// "empty", "text" or "none" for the input box: a ❯ line between two ─ rules.
/// A dialog or any other screen has no such box and is "none".
pub fn prompt_state(screen: &str) -> &'static str {
    let screen = screen.replace('\u{a0}', " ");
    let lines = py::splitlines(&screen);
    for i in (0..lines.len()).rev() {
        if !lines[i].starts_with('❯') {
            continue;
        }
        let mut above = i.checked_sub(1);
        while let Some(a) = above {
            if !lines[a].trim().is_empty() {
                break;
            }
            above = a.checked_sub(1);
        }
        let mut below = i + 1;
        while below < lines.len() && lines[below].trim().is_empty() {
            below += 1;
        }
        let (Some(above), true) = (above, below < lines.len()) else {
            continue;
        };
        if is_rule(lines[above]) && is_rule(lines[below]) {
            return if lines[i]['❯'.len_utf8()..].trim().is_empty() {
                "empty"
            } else {
                "text"
            };
        }
    }
    "none"
}

/// `^(#{1,2})\s+(.*?)\s*$`: the hash count and the heading text.
fn heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    if !(1..=2).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    let body = rest.trim_start();
    (body.len() < rest.len()).then(|| (hashes, body.trim_end()))
}

pub fn note_sections(text: &str) -> HashMap<String, String> {
    let mut sections: HashMap<String, String> = HashMap::new();
    let mut current: Option<String> = None;
    let mut fenced = false;
    for line in py::splitlines(text) {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
        }
        if let Some((hashes, name)) = if fenced { None } else { heading(line) } {
            current = (hashes == 2).then(|| name.to_string());
            if let Some(c) = &current {
                sections.entry(c.clone()).or_default();
            }
            continue;
        }
        if let Some(c) = &current {
            let body = sections.entry(c.clone()).or_default();
            body.push_str(line);
            body.push('\n');
        }
    }
    sections
}

/// `(READY | DEFER | "", defer reason)` from a turn's last non-empty line.
pub fn marker_of(text: &str) -> (&'static str, String) {
    let last = py::splitlines(text)
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.trim().trim_matches(['`', '*']))
        .next_back()
        .map(str::trim);
    match last {
        Some(l) if l == READY => (READY, String::new()),
        Some(l) if l == DEFER || l.starts_with(&format!("{DEFER} ")) => {
            let reason = l[DEFER.len()..].trim();
            (
                DEFER,
                if reason.is_empty() {
                    "no reason given".into()
                } else {
                    reason.into()
                },
            )
        }
        _ => ("", String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(prompt: &str) -> String {
        format!("out\n────\n{prompt}\n────\n  hint\n")
    }

    #[test]
    fn prompt_box() {
        assert_eq!(prompt_state(&screen("❯ ")), "empty");
        assert_eq!(prompt_state(&screen("❯ hello")), "text");
        assert_eq!(prompt_state("a dialog\n1. yes\n"), "none");
        assert_eq!(prompt_state("❯ x\n────\n"), "none");
        assert_eq!(prompt_state("────\n\n❯\n\n────"), "empty");
    }

    #[test]
    fn sections_skip_fences_and_deep_headings() {
        let text =
            "# Title\n## State\nbody\n```\n## Not\n```\n### sub\n## Owed\n\n## State\nmore\n";
        let s = note_sections(text);
        assert_eq!(s["State"], "body\n```\n## Not\n```\n### sub\nmore\n");
        assert_eq!(s["Owed"], "\n");
        assert!(!s.contains_key("Not"));
    }

    #[test]
    fn markers() {
        assert_eq!(marker_of("done\n`HANDOFF_READY`\n\n").0, READY);
        assert_eq!(
            marker_of("**HANDOFF_DEFER**"),
            (DEFER, "no reason given".into())
        );
        assert_eq!(
            marker_of("x\nHANDOFF_DEFER merging now"),
            (DEFER, "merging now".into())
        );
        assert_eq!(marker_of("HANDOFF_READYX").0, "");
        assert_eq!(marker_of("").0, "");
    }

    #[test]
    fn spans() {
        assert_eq!(fmt_span(59.0), "0m");
        assert_eq!(fmt_span(3600.0 + 5.0 * 60.0), "1h05m");
        assert_eq!(iso(1_797_588_000.9), "2026-12-18T10:00:00+00:00");
    }
}
