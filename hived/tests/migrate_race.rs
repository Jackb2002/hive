//! T27: several hived migrating one database at once. Each migrator is a real `hived export`
//! process (it opens the database, so migrates it, then finds no such project and exits), on a scratch
//! database named by `HIVE_DB`. No port is opened and `~/.hive` is never touched.

mod support;

use hived::db;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const PROCESSES: usize = 6;

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Temp {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("hived-t27-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        Temp(dir)
    }

    fn db(&self) -> PathBuf {
        self.0.join("hive.db")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn version(c: &Connection) -> i64 {
    c.pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

/// A database in WAL mode, as hived leaves one, with only the first `n` migrations run.
fn database_at(path: &Path, n: usize) -> Connection {
    let c = Connection::open(path).unwrap();
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    for sql in &db::MIGRATIONS[..n] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", n as i64).unwrap();
    c
}

fn start(t: &Temp) -> Vec<Child> {
    (0..PROCESSES)
        .map(|_| {
            support::hived()
                .args(["export", "nothing"])
                .env("HOME", t.0.join("home"))
                .env("HIVE_DB", t.db())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect()
}

/// Waits for every process; each must have succeeded and left the database fully migrated.
fn all_come_up(t: &Temp, children: Vec<Child>, what: &str) {
    let mut failures = Vec::new();
    for child in children {
        let out = child.wait_with_output().unwrap();
        let seen = version(&Connection::open(t.db()).unwrap());
        // `export` opens the database first, then says it has no such project: that is a
        // process that came up.
        let err = String::from_utf8_lossy(&out.stderr);
        let up = err.trim() == "Error: no project nothing in this database";
        if !(up || out.status.success()) || seen != db::MIGRATIONS.len() as i64 {
            failures.push(format!("{} at version {seen}: {}", out.status, err.trim()));
        }
    }
    assert!(
        failures.is_empty(),
        "{what}: {} of {PROCESSES} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Starts the processes while this test holds the write lock, so all of them have read the old
/// version and are waiting to migrate before any of them can.
fn queued_behind_the_lock(t: &Temp, at: usize) {
    let gate = database_at(&t.db(), at);
    gate.execute_batch("BEGIN IMMEDIATE").unwrap();
    let children = start(t);
    // Long enough for every process to start, well inside the 5 s busy timeout.
    std::thread::sleep(Duration::from_millis(1500));
    gate.execute_batch("COMMIT").unwrap();
    drop(gate);
    all_come_up(t, children, &format!("from version {at}"));
}

#[test]
fn processes_queued_with_every_migration_pending_all_come_up() {
    queued_behind_the_lock(&Temp::new("all-pending"), 0);
}

#[test]
fn processes_queued_with_the_newest_migration_pending_all_come_up() {
    queued_behind_the_lock(&Temp::new("one-pending"), db::MIGRATIONS.len() - 1);
}

/// Not yet in WAL mode, and locked by a writer while the processes start: SQLite refuses the
/// conversion with "database is locked" at once, whatever the busy timeout.
#[test]
fn processes_queued_on_a_database_not_yet_in_wal_mode_all_come_up() {
    let t = Temp::new("no-wal");
    let gate = Connection::open(t.db()).unwrap();
    gate.execute_batch("BEGIN IMMEDIATE").unwrap();
    let children = start(&t);
    std::thread::sleep(Duration::from_millis(1500));
    gate.execute_batch("COMMIT").unwrap();
    drop(gate);
    all_come_up(&t, children, "before WAL");
}

/// An empty file, not yet in WAL mode: the processes also race to convert it.
#[test]
fn processes_started_at_once_on_a_new_database_all_come_up() {
    for round in 0..10 {
        let t = Temp::new("fresh");
        std::fs::File::create(t.db()).unwrap();
        all_come_up(&t, start(&t), &format!("round {round}"));
    }
}

#[test]
fn a_newer_database_is_opened_unchanged() {
    let t = Temp::new("newer");
    drop(database_at(&t.db(), 0));
    let newer = db::MIGRATIONS.len() as i64 + 1;
    Connection::open(t.db())
        .unwrap()
        .pragma_update(None, "user_version", newer)
        .unwrap();
    let c = db::open(&t.db()).unwrap();
    assert_eq!(version(&c), newer);
    let tables: i64 = c
        .query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tables, 0, "a migration ran on a newer database");
}

#[test]
fn a_failed_migration_rolls_back_wholly_and_names_itself() {
    let t = Temp::new("fails");
    let c = database_at(&t.db(), 0);
    // Migration 1 creates several tables; its last clashes with this one.
    let last: &str = db::MIGRATIONS[0]
        .split("CREATE TABLE ")
        .last()
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    c.execute_batch(&format!("CREATE TABLE {last} (x)"))
        .unwrap();
    let err = format!("{:#}", db::open(&t.db()).unwrap_err());
    assert!(err.contains("migration 1"), "{err}");
    assert_eq!(version(&c), 0);
    let tables: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1, "part of migration 1 stayed");
}

#[test]
fn opening_an_up_to_date_database_does_not_wait_for_the_write_lock() {
    let t = Temp::new("current");
    let writer = db::open(&t.db()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = Instant::now();
    db::open(&t.db()).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
}
