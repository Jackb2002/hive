//! T27 edge cases for `db::migrate` under contention. `migrate_race.rs` covers several `hived
//! export` processes; these use threads, each with its own connection, so SQLite's locks are real
//! and no process is started. Scratch databases live in temp folders; `~/.hive` and the port are
//! never touched.

use hived::db;
use rusqlite::types::Value;
use rusqlite::{Connection, params};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

const TS: &str = "2026-12-21T10:42:07Z";
const LAST: i64 = db::MIGRATIONS.len() as i64;

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Temp {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("hived-t27-edges-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    fn db(&self) -> PathBuf {
        self.0.join("hive.db")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Makes the database file writable again when dropped, so the temp folder can go.
struct Writable(PathBuf);

impl Drop for Writable {
    // Windows only, where readonly is the one flag; nothing here runs on Unix.
    #[allow(clippy::permissions_set_readonly_false)]
    fn drop(&mut self) {
        if let Ok(meta) = fs::metadata(&self.0) {
            let mut p = meta.permissions();
            p.set_readonly(false);
            let _ = fs::set_permissions(&self.0, p);
        }
    }
}

fn version(c: &Connection) -> i64 {
    c.pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

/// A database in WAL mode, as hived leaves one, with only the first `n` migrations run.
fn database_at(path: &Path, n: usize) -> Connection {
    let c = plain_database_at(path, n);
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    c
}

/// As `database_at`, but still in SQLite's default rollback-journal mode (not yet WAL).
fn plain_database_at(path: &Path, n: usize) -> Connection {
    let c = Connection::open(path).unwrap();
    for sql in &db::MIGRATIONS[..n] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", n as i64).unwrap();
    c
}

/// Every table and index definition, as SQLite stores it, plus the AUTOINCREMENT counters.
fn schema(c: &Connection) -> Vec<(String, String, Option<String>)> {
    c.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// Every user table's rows (sorted, so order is not compared) and the AUTOINCREMENT counters.
fn dump(c: &Connection) -> Vec<(String, Vec<String>)> {
    let names: Vec<String> = c
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table'
             AND (name NOT LIKE 'sqlite_%' OR name = 'sqlite_sequence') ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    names
        .into_iter()
        .map(|name| {
            let mut st = c.prepare(&format!("SELECT * FROM \"{name}\"")).unwrap();
            let cols = st.column_count();
            let mut rows: Vec<String> = st
                .query_map([], |r| {
                    let mut parts = Vec::new();
                    for i in 0..cols {
                        let v: Value = r.get(i)?;
                        parts.push(format!("{v:?}"));
                    }
                    Ok(parts.join("|"))
                })
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            rows.sort();
            (name, rows)
        })
        .collect()
}

type Event = (i64, String, String, String, Option<String>, String);

fn events(c: &Connection) -> Vec<Event> {
    c.prepare("SELECT id, ts, project, kind, task, data FROM events ORDER BY id")
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// Opens `path` from `n` threads released together. Each returns what `db::open` said, as text.
fn open_together(path: &Path, n: usize) -> Vec<Result<(), String>> {
    let gate = Arc::new(Barrier::new(n));
    let handles: Vec<_> = (0..n)
        .map(|_| {
            let (path, gate) = (path.to_path_buf(), gate.clone());
            thread::spawn(move || {
                gate.wait();
                db::open(&path).map(|_| ()).map_err(|e| format!("{e:#}"))
            })
        })
        .collect();
    handles
        .into_iter()
        .map(|h| h.join().expect("an opener panicked"))
        .collect()
}

/// Rows for a database at version 1..=10, seeded the same way for both sides of a comparison.
/// Only columns that exist at `at` are written.
fn seed(c: &Connection, at: usize) {
    if at == 0 {
        return;
    }
    c.execute(
        "INSERT INTO projects (name, root, updated_at) VALUES ('kiln', '/k', ?1)",
        [TS],
    )
    .unwrap();
    for i in 1..=40 {
        c.execute(
            "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at)
             VALUES ('kiln', ?1, ?2, 'building', ?3, ?3)",
            params![format!("T{i}"), format!("task {i} \"quoted\" 'x'"), TS],
        )
        .unwrap();
    }
    for i in 0..300 {
        let kind = if i % 2 == 0 {
            "task.stage"
        } else {
            "session.end"
        };
        c.execute(
            "INSERT INTO events (ts, project, kind, task, data) VALUES (?1, 'kiln', ?2, ?3, ?4)",
            params![
                TS,
                kind,
                format!("T{}", i % 40 + 1),
                format!("{{\"n\":{i}}}")
            ],
        )
        .unwrap();
    }
    c.execute("DELETE FROM events WHERE id % 7 = 0", [])
        .unwrap();
    if at >= 9 {
        c.execute("UPDATE tasks SET risk = 'high' WHERE id = 'T1'", [])
            .unwrap();
        c.execute("UPDATE tasks SET risk = 'low' WHERE id = 'T2'", [])
            .unwrap();
    }
}

/// SQL that makes migration `k` (0-based) fail: it creates or adds something the migration
/// creates or adds too, after the statements before it have run, so the rollback is partial.
fn clash_for(k: usize) -> &'static str {
    match k {
        0 => "CREATE TABLE projects (x)",
        3 => "ALTER TABLE tasks ADD COLUMN role TEXT",
        // 0008 creates `boards` first; clashing with its `events_new` fails it after that.
        7 | 8 => "CREATE TABLE events_new (x)",
        // 0010 adds four columns; the fourth clashes, after three have been added.
        9 => "ALTER TABLE tasks ADD COLUMN asks TEXT",
        11 => "CREATE TABLE record_deletions (x)",
        _ => "CREATE TABLE events_new (x)",
    }
}

#[test]
fn threads_opening_at_each_old_version_settle_on_the_fresh_schema() {
    let want = schema(&db::open_in_memory().unwrap());
    for at in 0..db::MIGRATIONS.len() {
        let t = Temp::new(&format!("each-{at}"));
        drop(database_at(&t.db(), at));
        for (i, r) in open_together(&t.db(), 6).into_iter().enumerate() {
            if let Err(e) = r {
                panic!("from version {at}, opener {i}: {e}");
            }
        }
        let c = Connection::open(t.db()).unwrap();
        assert_eq!(version(&c), LAST, "from {at}");
        assert_eq!(
            schema(&c),
            want,
            "from version {at}: schema differs from a fresh database"
        );
    }
}

/// The contended result must match a single sequential `migrate`, row for row, from every
/// starting version: the same rows (ids, counters and rebuilt tables included) and schema.
#[test]
fn a_contended_upgrade_matches_a_sequential_one_row_for_row() {
    for at in 0..db::MIGRATIONS.len() {
        let seq = Temp::new(&format!("seq-{at}"));
        let par = Temp::new(&format!("par-{at}"));
        seed(&database_at(&seq.db(), at), at);
        seed(&database_at(&par.db(), at), at);

        let mut a = Connection::open(seq.db()).unwrap();
        db::migrate(&mut a).unwrap();
        drop(a);
        for r in open_together(&par.db(), 6) {
            r.unwrap_or_else(|e| panic!("from {at}: {e}"));
        }

        let a = Connection::open(seq.db()).unwrap();
        let b = Connection::open(par.db()).unwrap();
        assert_eq!(version(&b), LAST, "from {at}");
        assert_eq!(schema(&b), schema(&a), "from {at}: schema differs");
        assert_eq!(
            dump(&b),
            dump(&a),
            "from {at}: rows differ from a sequential upgrade"
        );
    }
}

/// A large v1 database (thousands of events, some deleted) through the rebuilds of later
/// migrations while others wait: every id, the newest-event floor and the tasks survive.
#[test]
fn rows_survive_a_contended_upgrade_of_a_large_v1_database() {
    let t = Temp::new("large");
    let c = database_at(&t.db(), 1);
    c.execute(
        "INSERT INTO projects (name, root, updated_at) VALUES ('kiln', '/k', ?1)",
        [TS],
    )
    .unwrap();
    c.execute(
        "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at)
         VALUES ('kiln', 'T1', 'Core', 'building', ?1, ?1)",
        [TS],
    )
    .unwrap();
    c.execute_batch("BEGIN").unwrap();
    for i in 0..5000 {
        let kind = if i % 2 == 0 {
            "task.stage"
        } else {
            "session.end"
        };
        c.execute(
            "INSERT INTO events (ts, project, kind, task, data) VALUES (?1, 'kiln', ?2, 'T1', ?3)",
            params![TS, kind, format!("{{\"n\":{i}}}")],
        )
        .unwrap();
    }
    c.execute_batch("COMMIT").unwrap();
    c.execute("DELETE FROM events WHERE id % 7 = 0", [])
        .unwrap();
    let before = events(&c);
    let newest: i64 = before.last().unwrap().0;
    assert!(before.len() > 4000, "the fixture is too small");
    drop(c);

    for (i, r) in open_together(&t.db(), 6).into_iter().enumerate() {
        r.unwrap_or_else(|e| panic!("opener {i}: {e}"));
    }
    let c = Connection::open(t.db()).unwrap();
    assert_eq!(version(&c), LAST);
    assert_eq!(events(&c), before, "event rows changed in the upgrade");
    let floor: Vec<i64> = c
        .prepare("SELECT event FROM delivery_floor")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        floor,
        [newest],
        "the delivery floor is not the newest event from before the upgrade"
    );
    let tasks: Vec<(String, String, String)> = c
        .prepare("SELECT project, id, stage FROM tasks")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(tasks, [("kiln".into(), "T1".into(), "building".into())]);
}

/// A writer holds the lock past the busy wait (WAL database): the opener must fail with a
/// message about the lock, after waiting, and leave the database as it was.
#[test]
fn a_lock_held_past_the_busy_wait_fails_clearly_and_changes_nothing() {
    let t = Temp::new("held");
    let gate = database_at(&t.db(), 3);
    seed(&gate, 3);
    let schema_before = schema(&gate);
    let dump_before = dump(&gate);
    gate.execute_batch("BEGIN IMMEDIATE").unwrap();

    let path = t.db();
    let started = Instant::now();
    let opener = thread::spawn(move || db::open(&path).map(|_| ()).map_err(|e| format!("{e:#}")));
    let result = opener.join().expect("the opener panicked");
    let waited = started.elapsed();
    gate.execute_batch("COMMIT").unwrap();

    let err = result.expect_err("open succeeded while another connection held the write lock");
    eprintln!("lock error: {err}");
    assert!(
        waited >= Duration::from_secs(4),
        "gave up after {waited:?}, before the busy wait"
    );
    assert!(waited < Duration::from_secs(30), "waited {waited:?}");
    assert!(
        err.contains("locked") || err.contains("busy"),
        "unclear error: {err}"
    );
    assert_eq!(version(&gate), 3, "the version moved");
    assert_eq!(schema(&gate), schema_before, "the schema changed");
    assert_eq!(dump(&gate), dump_before, "rows changed");
}

/// The same, on a database not yet in WAL mode: the conversion itself is refused while the lock
/// is held, so the error must come from there and still be about the lock.
#[test]
fn a_lock_held_past_the_busy_wait_before_wal_fails_clearly_and_changes_nothing() {
    let t = Temp::new("held-plain");
    let gate = plain_database_at(&t.db(), 3);
    seed(&gate, 3);
    let schema_before = schema(&gate);
    let dump_before = dump(&gate);
    gate.execute_batch("BEGIN IMMEDIATE").unwrap();

    let path = t.db();
    let opener = thread::spawn(move || db::open(&path).map(|_| ()).map_err(|e| format!("{e:#}")));
    let result = opener.join().expect("the opener panicked");
    gate.execute_batch("COMMIT").unwrap();

    let err = result.expect_err("open succeeded while another connection held the write lock");
    eprintln!("lock error: {err}");
    assert!(
        err.contains("locked") || err.contains("busy"),
        "unclear error: {err}"
    );
    assert_eq!(version(&gate), 3, "the version moved");
    assert_eq!(schema(&gate), schema_before, "the schema changed");
    assert_eq!(dump(&gate), dump_before, "rows changed");
}

/// A migration that fails under contention: every opener gets an error naming it, and the
/// failed transaction leaves the schema and rows as they were (including the statements before
/// the failing one).
#[test]
fn a_failing_migration_under_contention_fails_every_opener_and_changes_nothing() {
    for k in 0..db::MIGRATIONS.len() {
        let t = Temp::new(&format!("fails-{k}"));
        let c = database_at(&t.db(), k);
        seed(&c, k);
        c.execute_batch(clash_for(k)).unwrap();
        let schema_before = schema(&c);
        let dump_before = dump(&c);
        drop(c);

        let results = open_together(&t.db(), 6);
        for (i, r) in results.iter().enumerate() {
            let err = match r {
                Ok(()) => panic!("from {k}, opener {i}: a failing migration was reported as done"),
                Err(e) => e,
            };
            assert!(
                err.contains(&format!("migration {}", k + 1)),
                "from {k}, opener {i}: the error does not name migration {}: {err}",
                k + 1
            );
        }
        let c = Connection::open(t.db()).unwrap();
        assert_eq!(version(&c), k as i64, "from {k}: the version moved");
        assert_eq!(
            schema(&c),
            schema_before,
            "from {k}: a partial migration stayed"
        );
        assert_eq!(dump(&c), dump_before, "from {k}: rows changed");
    }
}

/// A database from a newer build is left alone however many open it at once, including the
/// largest `user_version` SQLite stores (it is a 32-bit field).
#[test]
fn a_newer_database_is_untouched_when_opened_at_once() {
    for newer in [LAST + 1, i32::MAX as i64] {
        let t = Temp::new("newer");
        let c = database_at(&t.db(), 4);
        seed(&c, 4);
        c.pragma_update(None, "user_version", newer).unwrap();
        let schema_before = schema(&c);
        let dump_before = dump(&c);
        drop(c);

        for (i, r) in open_together(&t.db(), 6).into_iter().enumerate() {
            r.unwrap_or_else(|e| panic!("version {newer}, opener {i}: {e}"));
        }
        let c = Connection::open(t.db()).unwrap();
        assert_eq!(version(&c), newer);
        assert_eq!(
            schema(&c),
            schema_before,
            "a migration ran on a newer database"
        );
        assert_eq!(dump(&c), dump_before, "rows changed on a newer database");
    }
}

/// A read-only database file (an OS-level refusal) is an error for `db::open`, not a panic, and
/// it is not changed.
#[test]
fn a_read_only_database_is_an_error_and_stays_as_it_was() {
    let t = Temp::new("readonly");
    drop(database_at(&t.db(), 2));
    let mut p = fs::metadata(t.db()).unwrap().permissions();
    p.set_readonly(true);
    fs::set_permissions(t.db(), p).unwrap();
    let _restore = Writable(t.db());

    let before = {
        let c = Connection::open(t.db()).unwrap();
        (schema(&c), dump(&c))
    };
    let err = match db::open(&t.db()) {
        Ok(_) => panic!("a read-only database was migrated"),
        Err(e) => e,
    };
    eprintln!("read-only error: {err:#}");
    let c = Connection::open(t.db()).unwrap();
    assert_eq!(version(&c), 2, "the version moved");
    assert_eq!(
        (schema(&c), dump(&c)),
        before,
        "the read-only database changed"
    );
}

/// A negative `user_version` (only a damaged header can hold one) must be refused. The code
/// reads it as a usize, so -1 becomes a huge "newer" number and the database is opened with no
/// schema at all. Pre-existing (`done as usize` before T27), found while testing this branch.
#[test]
#[ignore = "finding (low, older than T27): a negative user_version opens as if newer, with no schema"]
fn a_negative_user_version_is_refused_not_taken_as_newer() {
    let t = Temp::new("negative");
    let c = Connection::open(t.db()).unwrap();
    c.pragma_update(None, "user_version", -1i64).unwrap();
    drop(c);
    let r = db::open(&t.db());
    let c = Connection::open(t.db()).unwrap();
    let tables: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        r.is_err(),
        "a negative version opened as if newer (tables: {tables})"
    );
}

/// A reader holding a snapshot (WAL) must not stop the upgrade, and keeps seeing its snapshot.
#[test]
fn a_reader_holding_a_snapshot_does_not_stop_the_upgrade() {
    let t = Temp::new("reader");
    let c = database_at(&t.db(), 2);
    seed(&c, 2);
    drop(c);

    let reader = Connection::open(t.db()).unwrap();
    reader
        .execute_batch("BEGIN; SELECT COUNT(*) FROM sqlite_master")
        .unwrap();
    assert_eq!(version(&reader), 2);

    let started = Instant::now();
    for (i, r) in open_together(&t.db(), 4).into_iter().enumerate() {
        r.unwrap_or_else(|e| panic!("opener {i} with a reader open: {e}"));
    }
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(version(&reader), 2, "the reader's snapshot changed");
    reader.execute_batch("COMMIT").unwrap();
    assert_eq!(version(&reader), LAST);
}

/// Not a SQLite file at all: every opener refuses it and the bytes are left alone.
#[test]
fn a_garbage_file_is_refused_by_every_opener_and_left_alone() {
    let t = Temp::new("garbage");
    let bytes: Vec<u8> = (0..8192u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    fs::write(t.db(), &bytes).unwrap();

    for (i, r) in open_together(&t.db(), 4).into_iter().enumerate() {
        assert!(
            r.is_err(),
            "opener {i} accepted a file that is not a database"
        );
    }
    assert_eq!(fs::read(t.db()).unwrap(), bytes, "the file was overwritten");
}

/// The database's folder can't be made because a file is in the way: an error from the OS, not a
/// panic.
#[test]
fn a_folder_that_is_a_file_is_an_error() {
    let t = Temp::new("parent-file");
    fs::write(t.0.join("blocker"), b"x").unwrap();
    let err = match db::open(&t.0.join("blocker").join("hive.db")) {
        Ok(_) => panic!("a database was created under a file"),
        Err(e) => e,
    };
    let msg = format!("{err:#}");
    assert!(msg.contains("creating"), "unclear error: {msg}");
    assert_eq!(fs::read(t.0.join("blocker")).unwrap(), b"x");
}

/// Sixteen openers released together on a new, empty file (the WAL conversion races too).
#[test]
fn sixteen_openers_on_a_new_empty_file_all_come_up() {
    for round in 0..5 {
        let t = Temp::new(&format!("fresh-{round}"));
        fs::File::create(t.db()).unwrap();
        for (i, r) in open_together(&t.db(), 16).into_iter().enumerate() {
            r.unwrap_or_else(|e| panic!("round {round}, opener {i}: {e}"));
        }
        let c = Connection::open(t.db()).unwrap();
        assert_eq!(version(&c), LAST, "round {round}");
        let mode: String = c
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal", "round {round}");
    }
}
