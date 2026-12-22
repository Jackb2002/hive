//! SQLite storage: opening `~/.hive/hive.db` and applying the schema.
//! Schema: migrations/0001_init.sql, then each later migration in order.
//! Contract: docs/hived-contract.md#storage.

use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::{Path, PathBuf};

/// Migrations in order; `PRAGMA user_version` records how many have run.
pub const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    // v1.1: `task.tick` events.
    include_str!("../migrations/0002_task_tick.sql"),
    // v2: `merge.approved` and `settings.changed` events.
    include_str!("../migrations/0003_app_actions.sql"),
    // v2: `tasks.role`.
    include_str!("../migrations/0004_task_role.sql"),
    // T17: `action.delivered` events and the delivery floor.
    include_str!("../migrations/0005_action_delivered.sql"),
    // T14: `project.paused` and `project.resumed` events.
    include_str!("../migrations/0006_project_paused.sql"),
    // T13: the `start.requested` event kind.
    include_str!("../migrations/0007_start_requested.sql"),
    // T24: the `boards` table and the board-editing event kinds.
    include_str!("../migrations/0008_board_in_hived.sql"),
    // T21: `tasks.risk` and the organiser's decision event kinds.
    include_str!("../migrations/0009_conveyor.sql"),
    // T37: `medium` risk (beside `risk`, so an old hived still reads the board), its reason, the
    // person's level and what always asks.
    include_str!("../migrations/0010_autonomy.sql"),
];

/// The home folder: `$HOME`, or on Windows `%USERPROFILE%` when `HOME` isn't set (it usually isn't).
pub fn home_dir() -> Option<std::ffi::OsString> {
    let home = std::env::var_os("HOME").filter(|h| !cfg!(windows) || !h.is_empty());
    if cfg!(windows) {
        home.or_else(|| std::env::var_os("USERPROFILE"))
    } else {
        home
    }
}

/// `~/.hive/hive.db`, or `$HIVE_DB` when set (tests, experiments).
pub fn default_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("HIVE_DB") {
        return Ok(p.into());
    }
    let home = home_dir().context("HOME is not set")?;
    Ok(Path::new(&home).join(".hive").join("hive.db"))
}

/// Opens (creating if needed) the database and brings the schema up to date.
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
    // WAL lets the web server read while MCP processes write; busy_timeout makes
    // concurrent writers (one hived per session) wait instead of failing.
    conn.pragma_update(None, "journal_mode", "WAL")?;
    prepare(conn)
}

/// An in-memory database with the schema, for tests.
pub fn open_in_memory() -> Result<Connection> {
    prepare(Connection::open_in_memory()?)
}

fn prepare(mut conn: Connection) -> Result<Connection> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    migrate(&mut conn)?;
    Ok(conn)
}

pub fn migrate(conn: &mut Connection) -> Result<()> {
    let done: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(done as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)
            .with_context(|| format!("migration {}", i + 1))?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::EventKind;
    use crate::model::{Level, Stage};
    use rusqlite::params;

    const TS: &str = "2026-12-21T10:42:07Z";

    fn db() -> Connection {
        let c = open_in_memory().unwrap();
        c.execute(
            "INSERT INTO projects (name, root, updated_at) VALUES ('kiln', '/k', ?1)",
            [TS],
        )
        .unwrap();
        c
    }

    #[test]
    fn migrations_are_idempotent() {
        let mut c = db();
        migrate(&mut c).unwrap();
        let v: i64 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
    }

    /// A database made by v1 (only the first migration) keeps its events and their ids, and
    /// then takes `task.tick` and new ids after the old ones.
    #[test]
    fn upgrading_keeps_events() {
        let mut c = Connection::open_in_memory().unwrap();
        c.execute_batch(MIGRATIONS[0]).unwrap();
        c.pragma_update(None, "user_version", 1).unwrap();
        for kind in ["task.stage", "session.end"] {
            c.execute(
                "INSERT INTO events (ts, project, kind, data) VALUES (?1, 'kiln', ?2, '{}')",
                params![TS, kind],
            )
            .unwrap();
        }
        c.execute("DELETE FROM events WHERE id = 2", []).unwrap();
        migrate(&mut c).unwrap();
        let kinds: Vec<(i64, String)> = c
            .prepare("SELECT id, kind FROM events ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(kinds, [(1, "task.stage".to_string())]);
        c.execute(
            "INSERT INTO events (ts, project, kind, task) VALUES (?1, 'kiln', 'task.tick', 'T1')",
            [TS],
        )
        .unwrap();
        // AUTOINCREMENT: the deleted id 2 is not reused.
        assert_eq!(c.last_insert_rowid(), 3);
    }

    #[test]
    fn stage_check_matches_enum() {
        let c = db();
        let add = |id: &str, stage: &str| {
            c.execute(
                "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at) VALUES ('kiln', ?1, 't', ?2, ?3, ?3)",
                params![id, stage, TS],
            )
        };
        for (i, s) in Stage::ALL.iter().enumerate() {
            add(&format!("T{i}"), s.as_str()).unwrap();
        }
        assert!(add("T99", "doing").is_err());
    }

    #[test]
    fn event_kind_and_level_checks_match_enums() {
        let c = db();
        let add = |kind: &str, level: Option<&str>| {
            c.execute(
                "INSERT INTO events (ts, project, kind, level) VALUES (?1, 'kiln', ?2, ?3)",
                params![TS, kind, level],
            )
        };
        for k in EventKind::ALL {
            add(k.as_str(), None).unwrap();
        }
        for l in Level::ALL {
            add("tool.use", Some(l.as_str())).unwrap();
        }
        assert!(add("task.moved", None).is_err());
        assert!(add("tool.use", Some("principal")).is_err());
    }

    #[test]
    fn only_one_open_assignment_per_task() {
        let c = db();
        c.execute(
            "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at) VALUES ('kiln', 'T1', 't', 'planned', ?1, ?1)",
            [TS],
        )
        .unwrap();
        c.execute(
            "INSERT INTO agents (project, role, level, started_at) VALUES ('kiln', 'implementer', 'senior', ?1)",
            [TS],
        )
        .unwrap();
        let claim = |branch: &str| {
            c.execute(
                "INSERT INTO assignments (project, task, agent, branch, started_at) VALUES ('kiln', 'T1', 1, ?1, ?2)",
                params![branch, TS],
            )
        };
        claim("wt/a").unwrap();
        assert!(claim("wt/b").is_err(), "second open claim must fail");
        c.execute(
            "UPDATE assignments SET ended_at = ?1, end_reason = 'released'",
            [TS],
        )
        .unwrap();
        claim("wt/b").unwrap();
    }
}
