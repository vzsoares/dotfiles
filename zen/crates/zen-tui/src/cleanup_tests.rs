use super::*;
use std::fs::File;
use std::os::unix::fs::{PermissionsExt, symlink};

const DAY: Duration = Duration::from_secs(86_400);

/// A temporary home whose `~/.cache/zen` the test fills.
struct Home(PathBuf, SystemTime);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Home {
    fn new(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("zen-tui-clean-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(fs::create_dir_all(dir.join(".cache/zen")).is_ok());
        Home(dir, SystemTime::now())
    }

    fn zen(&self, path: &str) -> PathBuf {
        self.0.join(".cache/zen").join(path)
    }

    /// Sets when a file or folder last changed.
    fn age(&self, path: &Path, age: Duration) {
        let done = File::open(path).and_then(|f| f.set_modified(self.1 - age));
        assert!(done.is_ok(), "{path:?}: {done:?}");
    }

    /// A file of `age`, its folders as old as it.
    fn file(&self, path: &str, age: Duration) -> PathBuf {
        let p = self.zen(path);
        let parent = p.parent().map(Path::to_path_buf).unwrap_or_default();
        assert!(fs::create_dir_all(&parent).is_ok());
        assert!(fs::write(&p, "1234").is_ok());
        self.age(&p, age);
        for dir in parent.ancestors().take_while(|d| *d != self.zen("")) {
            if dir.parent() != Some(self.zen("").as_path()) {
                self.age(dir, age);
            }
        }
        p
    }

    fn planned(&self, open: &[u64]) -> Vec<String> {
        let open = open.iter().copied().collect();
        plan(&self.0, &open, self.1)
            .into_iter()
            .map(|i| i.name)
            .collect()
    }

    fn sweep(&self, open: Option<&[u64]>) {
        sweep(
            &self.0,
            || open.map(|o| o.iter().copied().collect()),
            self.1,
        );
    }

    fn log(&self) -> String {
        fs::read_to_string(self.zen("cleanup.log")).unwrap_or_default()
    }
}

#[test]
fn a_proof_folder_goes_at_fourteen_days_without_a_change() {
    let h = Home::new("age");
    h.file("proof/1/a.png", 14 * DAY);
    h.file("proof/2/a.png", 14 * DAY - Duration::from_secs(1));
    // Old pictures, one of them changed lately, deep down.
    h.file("proof/3/a.png", 90 * DAY);
    h.file("proof/3/sub/b.png", 90 * DAY);
    let touched = h.file("proof/3/sub/c.png", DAY);
    h.age(&h.zen("proof/3"), 90 * DAY);
    h.file("proof/4-9-10/a.png", 20 * DAY);
    h.file("proof/329-home-review/a.png", 20 * DAY);
    assert_eq!(
        h.planned(&[99]),
        ["proof/1", "proof/329-home-review", "proof/4-9-10"]
    );
    h.sweep(Some(&[99]));
    assert!(!h.zen("proof/1").exists() && touched.exists() && h.zen("proof/2").exists());
    let log = h.log();
    assert_eq!(log.lines().count(), 3, "{log}");
    assert!(log.contains("removed proof/1 4 B 14d\n"), "{log}");
}

#[test]
fn an_open_task_and_an_unknown_name_are_kept() {
    let h = Home::new("open");
    h.file("proof/1053/a.png", 30 * DAY);
    h.file("proof/1053-15/a.png", 30 * DAY);
    h.file("proof/chief/a.png", 30 * DAY);
    h.file("proof/20261222-shots/a.png", 30 * DAY);
    h.file("proof/note.txt", 30 * DAY);
    h.file("proof/7/a.png", 30 * DAY);
    assert_eq!(h.planned(&[1053]), ["proof/7"]);
}

#[test]
fn a_board_that_cannot_be_read_removes_nothing() {
    let h = Home::new("board");
    let proof = h.file("proof/1/a.png", 30 * DAY);
    let copies: Vec<_> = (1..=8)
        .map(|d| h.file(&format!("backups/nanduti-2026010{d}-0000.db"), 30 * DAY))
        .collect();
    h.sweep(None);
    assert!(proof.exists() && copies.iter().all(|c| c.exists()));
    assert_eq!(h.log(), "");

    let fake = |body: &str| {
        let bin = h.0.join("zen-board");
        assert!(fs::write(&bin, format!("#!/bin/sh\n{body}\n")).is_ok());
        assert!(fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).is_ok());
        open_tasks(&bin.display().to_string())
    };
    assert_eq!(
        fake(r#"[ "$1 $2" = "check --json" ] && echo '[{"id":7},{"id":9}]'"#),
        Some([7, 9].into_iter().collect())
    );
    for bad in [
        r#"echo '[{"id":7}]'; exit 1"#,
        "echo nothing open",
        "echo '[]'",
        r#"echo '{"id":7}'"#,
        r#"echo '[{"id":7},{"id":null}]'"#,
    ] {
        assert_eq!(fake(bad), None, "{bad}");
    }
    assert_eq!(open_tasks("/nonexistent/zen-board"), None);
}

#[test]
fn no_link_is_followed() {
    let h = Home::new("link");
    let outside = h.0.join("outside");
    assert!(fs::create_dir_all(&outside).is_ok());
    let precious = outside.join("nanduti-20200101-0000.db");
    assert!(fs::write(&precious, "keep").is_ok());
    h.age(&precious, 90 * DAY);
    h.age(&outside, 90 * DAY);
    // A task folder that is a link, one that holds a link, and linked copies.
    h.file("proof/1/a.png", 30 * DAY);
    assert!(symlink(&outside, h.zen("proof/2")).is_ok());
    h.file("proof/3/a.png", 30 * DAY);
    assert!(symlink(&precious, h.zen("proof/3/l")).is_ok());
    for d in 1..=5 {
        h.file(&format!("backups/nanduti-2026010{d}-0000.db"), 30 * DAY);
    }
    assert!(symlink(&precious, h.zen("backups/nanduti-20200102-0000.db")).is_ok());
    assert_eq!(h.planned(&[99]), ["proof/1"]);
    h.sweep(Some(&[99]));
    assert!(precious.exists() && h.zen("proof/2").exists() && h.zen("proof/3/a.png").exists());

    // The two folders themselves: a link in their place is left alone.
    let other = Home::new("link-root");
    assert!(fs::create_dir_all(outside.join("7")).is_ok());
    h.age(&outside.join("7"), 90 * DAY);
    assert!(symlink(&outside, other.zen("proof")).is_ok());
    assert!(symlink(&outside, other.zen("backups")).is_ok());
    assert_eq!(other.planned(&[99]), Vec::<String>::new());
}

#[test]
fn the_newest_five_copies_of_each_database_stay() {
    let h = Home::new("copies");
    let names = [
        "zen-flow-pre928-20260101-1755.db",
        "zen-flow-20260102-0000.db",
        "zen-flow-v19-20260103-0000.db",
        "zen-flow-20260104-0900.db",
        "zen-flow-20260104-1000.db",
        "zen-flow-20260105-0000.db",
        "nanduti-20260101-0000.db",
        "nanduti-state-20260101-0000.db",
        "core-local-20260101-0000.dump",
        "core-wt-697-20260101.dump",
    ];
    for n in names {
        h.file(&format!("backups/{n}"), DAY);
    }
    // Only the sixth zen-flow copy goes, with its side files.
    h.file("backups/zen-flow-pre928-20260101-1755.db-wal", DAY);
    h.file("backups/zen-flow-pre928-20260101-1755.db-shm", DAY);
    h.file("backups/zen-flow-20260105-0000.db-wal", DAY);
    assert_eq!(
        h.planned(&[99]),
        [
            "backups/zen-flow-pre928-20260101-1755.db",
            "backups/zen-flow-pre928-20260101-1755.db-wal",
            "backups/zen-flow-pre928-20260101-1755.db-shm",
        ]
    );
    for d in 2..=6 {
        h.file(&format!("backups/core-wt-697-2026010{d}.dump"), DAY);
    }
    assert!(
        h.planned(&[99])
            .contains(&"backups/core-wt-697-20260101.dump".into())
    );
}

#[test]
fn an_unknown_name_in_backups_is_kept() {
    let h = Home::new("unknown");
    for d in 1..=8 {
        for n in [
            format!("am-config-2026010{d}.json"),
            format!("notes-2026010{d}.db"),
            format!("zen-flow-2026010{d}.sql"),
            format!("zen-flow-a-b-2026010{d}.db"),
            format!("nanduti-2026010{d}.dump"),
            format!("dm-{d}/zen-flow-20260101.db"),
        ] {
            h.file(&format!("backups/{n}"), 90 * DAY);
        }
    }
    h.file("backups/zen-flow.db", 90 * DAY);
    assert_eq!(h.planned(&[99]), Vec::<String>::new());
}

#[test]
fn old_drafts_go_whoever_the_panel_is() {
    let h = Home::new("drafts");
    let old = h.zen("attach/draft/20200101-000000-1");
    let proof = h.file("proof/1/a.png", 90 * DAY);
    assert!(fs::create_dir_all(&old).is_ok());
    at_start(&h.0, false);
    assert!(!old.exists() && proof.exists());
}
