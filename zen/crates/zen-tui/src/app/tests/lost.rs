//! A push ask replaced behind a message box, and messages whose recipient is
//! closed.

use super::*;

const SWAPPED: &str = "680.1 was replaced by 680.2";

#[test]
fn a_push_ask_replaced_behind_a_message_box_is_named_once_it_closes() {
    if !pinned("lost::a_push_ask_replaced_behind_a_message_box_is_named_once_it_closes") {
        return;
    }
    // On the task it gives a thread; off any task it has its own row.
    let note = |task: &str| {
        format!(
            "INSERT INTO notes (session_id, session_name, task, title, body, created_at) \
             VALUES ('s2', 'spec-s2', '{task}', 'Built', 'Ready.', '2026-12-01T11:10:00+00:00')"
        )
    };
    let cases = [
        ("chief-list", "", "c"),
        ("chief-thread", "680", "c"),
        ("reply-list", "", "f"),
        ("reply-thread", "680", "f"),
    ];
    let mut bad = Vec::new();
    for (name, task, key) in cases {
        for send in [false, true] {
            let mut d = Drv::new(&format!("boxed-{name}-{send}"), "push", 92, 29, &user());
            d.sql(&note(task));
            if task.is_empty() {
                d.keys(&["enter"]);
                if key == "f" {
                    d.focus_on("Built");
                }
            } else {
                d.focus_on("#680");
                d.keys(&["o"]);
                if key == "f" {
                    d.keys(&["down"]);
                }
            }
            d.shows("push dotfiles");
            d.keys(&[key]);
            assert!(
                matches!(d.app.scr, Screen::Chief | Screen::Reply),
                "{name}: {}",
                d.view()
            );
            replace_push(&mut d);
            if send {
                d.keys(&["type:hello", "ctrl+d"]);
            } else {
                d.keys(&["esc"]);
                if matches!(d.app.scr, Screen::Chief | Screen::Reply) {
                    d.keys(&["esc"]);
                }
            }
            assert!(d.app.picks.is_empty(), "{name}");
            let text = d.text();
            let sent = !send || text.contains("sent") || text.contains("queued");
            if !text.contains(SWAPPED) || !sent {
                bad.push(format!("{name} send={send}\n{}", d.view()));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}

/// agent-manager's state: `w1`, started by `s1` and now archived, has one
/// message from the cockpit and one from the agent `s2` it never got.
fn state(path: &str) {
    let _ = std::fs::remove_file(path);
    let sent = store::now().timestamp() - 600;
    let made = zen_flowdb::rusqlite::Connection::open(path).and_then(|c| {
        c.execute_batch(&format!(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, name TEXT, tool TEXT, cwd TEXT DEFAULT '', \
             status TEXT DEFAULT 'idle', archived INTEGER DEFAULT 0, agent_session_id TEXT DEFAULT '', \
             retired_agent_session_id TEXT DEFAULT '', released_agent_session_id TEXT DEFAULT '', \
             spawned_by TEXT DEFAULT ''); \
             CREATE TABLE session_inbox (id INTEGER PRIMARY KEY, session_id TEXT, sender_id TEXT, \
             sender_name TEXT, body TEXT, sent_at INTEGER, delivered_at INTEGER DEFAULT 0, \
             dropped_at INTEGER DEFAULT 0); \
             INSERT INTO sessions (id, name, tool) VALUES ('s1', 'spec-s1', 'claude'), ('s2', 'spec-s2', 'claude'); \
             INSERT INTO sessions (id, name, tool, archived, spawned_by) VALUES ('w1', 'spec-1437', 'claude', 1, 's1'); \
             INSERT INTO session_inbox (id, session_id, sender_id, sender_name, body, sent_at) VALUES \
             (61, 'w1', '', 'zen-inbox', 'Use the second port.', {sent}), \
             (62, 'w1', 's2', 'spec-s2', 'Built and pushed.', {sent})"
        ))
    });
    assert!(made.is_ok(), "{made:?}");
}

#[test]
fn a_closed_recipients_message_names_who_gets_it_and_leaves_once() {
    let test = "lost::a_closed_recipients_message_names_who_gets_it_and_leaves_once";
    let path = std::env::temp_dir().join(format!("zen-tui-state-lost-{}.db", std::process::id()));
    let path = std::env::var("ZEN_AM_STATE_DB")
        .ok()
        .filter(|_| std::env::var_os("ZEN_INBOX_NOW").is_some())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    if !pinned_with(test, "UTC", &path) {
        let _ = std::fs::remove_file(&path);
        return;
    }
    state(&path);
    for (w, h) in [(92, 29), (44, 24)] {
        state(&path);
        let mut d = Drv::new(&format!("shut-{w}"), "", w, h, &user());
        d.pass(120);
        d.shows("cockpit · 1 lost message");
        d.shows("Inbox · 1 lost message");
        d.hides("all clear");
        d.focus_on("Delivery");
        d.keys(&["enter"]);
        d.shows("spec-1437 is closed");
        d.shows("f forwards it to spec-s1");
        d.shows("f forward");
        d.hides("r resend");
        d.fits("closed recipient");
        // The agent's own message went on by itself and is no line.
        d.shows("1 open");
        let auto = d.fake.w().sends.clone();
        assert_eq!(auto.len(), 1, "{auto:?}");
        assert!(auto[0].1.ends_with("Built and pushed."), "{auto:?}");
        d.keys(&["r"]);
        d.shows("a resend cannot reach it");
        assert_eq!(d.fake.w().sends.len(), 1);
        d.keys(&["enter"]);
        d.shows("your message can't reach it");
        d.shows("f forwards it to spec-s1");
        d.fits("closed recipient entry");
        d.keys(&["f", "f"]);
        let sends = d.fake.w().sends.clone();
        assert_eq!(sends.len(), 2, "{sends:?}");
        assert_eq!(sends[1].0, "s1");
        assert!(sends[1].1.ends_with("Use the second port."), "{sends:?}");
        d.shows("forwarded entry");
    }
}
