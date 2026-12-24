use std::path::PathBuf;

use zen_flowdb::rusqlite::{Connection, types::Value};

use super::*;

/// `sqlite3 .schema` of a v21 database.
const GO_SCHEMA: &str = include_str!("../testdata/go_schema_v21.sql");

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("zen-schema-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(std::fs::create_dir_all(&d).is_ok());
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn schema(conn: &Connection) -> String {
    let sql = || -> rusqlite::Result<String> {
        let mut q =
            conn.prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY rowid")?;
        let rows = q.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| r.map(|s| s + ";\n")).collect()
    };
    sql().unwrap_or_default()
}

/// Every table's rows, over the columns named.
fn rows(conn: &Connection, tables: &[(String, Vec<String>)]) -> Vec<Vec<Vec<Value>>> {
    let read = |t: &str, cols: &[String]| -> rusqlite::Result<Vec<Vec<Value>>> {
        let mut q = conn.prepare(&format!(
            "SELECT \"{}\" FROM {t} ORDER BY 1, 2",
            cols.join("\", \"")
        ))?;
        let found = q.query_map([], |r| (0..cols.len()).map(|i| r.get(i)).collect())?;
        found.collect()
    };
    tables
        .iter()
        .map(|(t, c)| read(t, c).unwrap_or_default())
        .collect()
}

fn layout(conn: &Connection) -> Vec<(String, Vec<String>)> {
    let read = || -> rusqlite::Result<Vec<(String, Vec<String>)>> {
        let mut q = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name != 'sqlite_sequence'",
        )?;
        let names = q
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        names
            .into_iter()
            .map(|t| {
                let mut c = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
                let cols = c
                    .query_map([&t], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok((t, cols))
            })
            .collect()
    };
    read().unwrap_or_default()
}

#[test]
fn a_fresh_database_has_the_recorded_schema() {
    let d = Dir::new("fresh");
    let conn = open(&d.0.join("new/zen-flow.db"));
    assert!(conn.is_ok(), "{conn:?}");
    let Ok(conn) = conn else { return };
    assert_eq!(schema(&conn), GO_SCHEMA);
    assert_eq!(version(&conn), Ok(VERSION));
}

#[test]
fn the_test_seed_is_the_same_schema() {
    let conn = Connection::open_in_memory();
    assert!(conn.is_ok());
    let Ok(conn) = conn else { return };
    assert!(conn.execute_batch(zen_flowdb::INBOX_SCHEMA).is_ok());
    assert_eq!(schema(&conn), GO_SCHEMA);
    assert_eq!(version(&conn), Ok(VERSION));
}

#[test]
fn old_databases_move_to_the_current_version_with_their_rows() {
    for (name, sql) in [
        ("v1", include_str!("../testdata/xver/v1.sql")),
        ("v2", include_str!("../testdata/xver/v2.sql")),
        ("v4", include_str!("../testdata/xver/v4.sql")),
        ("v9", include_str!("../testdata/xver/v9.sql")),
        ("v12", include_str!("../testdata/xver/v12.sql")),
        ("v14", include_str!("../testdata/xver/v14.sql")),
    ] {
        let d = Dir::new(name);
        let path = d.0.join("zen-flow.db");
        // The dumps were written without foreign keys enforced.
        let old = Connection::open(&path).and_then(|c| {
            c.execute_batch("PRAGMA foreign_keys = OFF")?;
            c.execute_batch(sql).map(|()| c)
        });
        assert!(old.is_ok(), "{name}: {old:?}");
        let Ok(old) = old else { return };
        let tables = layout(&old);
        let before = rows(&old, &tables);
        assert!(before.iter().any(|t| !t.is_empty()), "{name}");
        drop(old);
        let conn = open(&path);
        assert!(conn.is_ok(), "{name}: {conn:?}");
        let Ok(conn) = conn else { return };
        assert_eq!(version(&conn), Ok(VERSION), "{name}");
        assert_eq!(rows(&conn, &tables), before, "{name}");
        let new: Vec<_> = layout(&conn).into_iter().map(|(t, _)| t).collect();
        assert!(new.iter().any(|t| t == "attachments"), "{name}");
    }
}

#[test]
fn a_recent_database_migrates_once() {
    for from in [19, 20] {
        migrates_once(from);
    }
}

fn migrates_once(from: usize) {
    let d = Dir::new(&format!("from{from}"));
    let path = d.0.join("zen-flow.db");
    let old = Connection::open(&path).and_then(|c| {
        c.execute_batch(&INBOX_MIGRATIONS[..from].concat())?;
        c.pragma_update(None, "user_version", from)?;
        c.execute_batch(
            "\
             INSERT INTO decisions (id, task, seq, session_id, session_name, question, status, created_at, updated_at)
               VALUES ('7.1', '7', 1, 's1', 'spec-s1', 'push r main?', 'withdrawn', 't', 't');
             INSERT INTO prod_actions (decision_id, action, repo, branch, sha)
               VALUES ('7.1', 'push', 'r', 'main', 'f');",
        )?;
        let tables = layout(&c);
        Ok((rows(&c, &tables), tables))
    });
    assert!(old.is_ok(), "{old:?}");
    let Ok((before, tables)) = old else { return };
    let mut cookies = Vec::new();
    for _ in 0..2 {
        let conn = open(&path);
        assert!(conn.is_ok(), "{conn:?}");
        let Ok(conn) = conn else { return };
        assert_eq!(version(&conn), Ok(21));
        assert_eq!(schema(&conn), GO_SCHEMA);
        assert_eq!(rows(&conn, &tables), before);
        let new = "SELECT replaced_by || after_id || after_told || ran_at FROM decisions";
        let new = conn.query_row(new, [], |r| r.get::<_, String>(0));
        assert_eq!(new.as_deref(), Ok(""));
        cookies.push(conn.query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0)));
        assert_eq!(conn.total_changes(), 0);
    }
    // SQLite counts every schema change here; the second open made none.
    assert_eq!(cookies[0], cookies[1]);
}

#[test]
fn telemetry_tables_stay_beside_the_new_ones() {
    let d = Dir::new("telemetry");
    let path = d.0.join("zen-flow.db");
    let seeded = Connection::open(&path).and_then(|c| {
        c.execute_batch(zen_flowdb::TELEMETRY_SCHEMA)?;
        c.execute_batch("INSERT INTO telemetry_meta (key, value) VALUES ('k', 'v')")
    });
    assert!(seeded.is_ok());
    let conn = open(&path);
    assert!(conn.is_ok(), "{conn:?}");
    let Ok(conn) = conn else { return };
    assert_eq!(version(&conn), Ok(VERSION));
    assert_eq!(
        zen_flowdb::missing(&conn, zen_flowdb::TELEMETRY_TABLES),
        Ok(vec![])
    );
    let kept = conn.query_row(
        "SELECT value FROM telemetry_meta WHERE key = 'k'",
        [],
        |r| r.get::<_, String>(0),
    );
    assert_eq!(kept.as_deref(), Ok("v"));
}

#[test]
fn first_runs_at_once_all_open() {
    for round in 0..10 {
        let d = Dir::new(&format!("race{round}"));
        let path = d.0.join("new/zen-flow.db");
        let failed: Vec<String> = std::thread::scope(|s| {
            let runs: Vec<_> = (0..6).map(|_| s.spawn(|| open(&path).err())).collect();
            runs.into_iter()
                .filter_map(|r| r.join().unwrap_or_else(|_| Some("panic".into())))
                .collect()
        });
        assert_eq!(failed, Vec::<String>::new());
    }
}

#[test]
fn a_newer_database_is_left_as_it_is() {
    let d = Dir::new("newer");
    let path = d.0.join("zen-flow.db");
    let seeded = Connection::open(&path)
        .and_then(|c| c.execute_batch("CREATE TABLE later (x); PRAGMA user_version = 99"));
    assert!(seeded.is_ok());
    let conn = open(&path);
    assert!(conn.is_ok(), "{conn:?}");
    let Ok(conn) = conn else { return };
    assert_eq!(version(&conn), Ok(99));
    assert_eq!(schema(&conn), "CREATE TABLE later (x);\n");
}
