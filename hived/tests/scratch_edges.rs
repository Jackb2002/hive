//! Edge cases for "`hived --mcp` leaves a scratch project out of the live database": HIVE_DB
//! unset or naming the live file in other spellings (symlink, hard link, another case), a broken
//! HOME, and a `~/.hive` that is not a folder. Every spawned hived gets a temp HOME, a spare
//! HIVE_PORT and a cleared environment, so the real `~/.hive`, port 7473 and the kiln are never used.

mod support;

use rusqlite::Connection;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

const SCRATCH: &str = "this is a scratch project, so hive is off";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("hived-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const EVENT: &str = r#"{"ts":"2026-12-20T15:37:58Z","project":"scratchedge","kind":"session.start","session":"s1","data":{"source":"startup","model":"m"}}"#;

/// A scratch project (under the temp folder) with one event waiting in its events file.
fn make_project(root: &Path) -> PathBuf {
    let project = root.join("project");
    std::fs::create_dir_all(project.join(".hive")).unwrap();
    std::fs::write(
        project.join("hive.toml"),
        "[project]\nname = \"scratchedge\"\n",
    )
    .unwrap();
    std::fs::write(project.join(".hive/events.jsonl"), format!("{EVENT}\n")).unwrap();
    project
}

fn spare_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// What one `hived --mcp` run did: the answer to a `list_tasks` call, and its stderr.
struct Run {
    answer: String,
    err: String,
}

/// Starts `hived --mcp` in `project` with a cleared environment: HOME is `home` (or unset),
/// HIVE_DB is `hive_db` (or unset). Calls `list_tasks`, then kills hived.
fn run(project: &Path, home: Option<&Path>, hive_db: Option<&Path>) -> Run {
    run_with(project, home, hive_db, &[])
}

/// [`run`] with more variables set.
fn run_with(
    project: &Path,
    home: Option<&Path>,
    hive_db: Option<&Path>,
    vars: &[(&str, &Path)],
) -> Run {
    let mut cmd = support::hived();
    support::clear_env(&mut cmd);
    cmd.arg("--mcp")
        .current_dir(project)
        .env("HIVE_PORT", spare_port().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.envs(vars.iter().copied());
    if let Some(h) = home {
        cmd.env("HOME", h);
    }
    if let Some(d) = hive_db {
        cmd.env("HIVE_DB", d);
    }
    let mut child: Child = cmd.spawn().expect("start hived --mcp");

    // A watchdog: if hived goes quiet, kill it so the reads below end instead of hanging.
    let pid = child.id();
    let (done, finished) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if finished
            .recv_timeout(std::time::Duration::from_secs(60))
            .is_err()
        {
            support::kill(pid);
        }
    });

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut send = |msg: Value| {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    };
    let mut await_reply = |id: u64| -> Value {
        loop {
            let mut line = String::new();
            assert!(
                stdout.read_line(&mut line).unwrap() > 0,
                "hived closed stdout before answering {id}"
            );
            let m: Value = serde_json::from_str(&line).unwrap();
            if m["id"] == json!(id) {
                return m;
            }
        }
    };
    send(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "t", "version": "0"}}}),
    );
    let init = await_reply(1);
    assert!(init.get("error").is_none(), "{init}");
    send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "list_tasks", "arguments": {}}}));
    let answer = await_reply(2).to_string();
    child.kill().unwrap();
    child.wait().unwrap();
    let _ = done.send(());
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    Run { answer, err }
}

fn make_live_db(home: &Path) -> PathBuf {
    let dir = home.join(".hive");
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("hive.db");
    // An empty database file: hived opens it only if it wrongly decides to use the live db.
    Connection::open(&db).unwrap();
    db
}

fn count(db: &Path, table: &str) -> i64 {
    let conn = Connection::open(db).unwrap();
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap_or(0)
}

fn assert_skipped(run: &Run) {
    assert!(run.err.contains("is a scratch project"), "{}", run.err);
    assert!(run.answer.contains(SCRATCH), "{}", run.answer);
}

/// HIVE_DB unset, HOME a temp folder: the scratch project is skipped and no `~/.hive` appears.
#[test]
fn hive_db_unset_creates_no_live_folder() {
    let tmp = TempDir::new("edge-unset");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = make_project(&tmp.0);

    let r = run(&project, Some(&home), None);
    assert_skipped(&r);
    assert!(
        !home.join(".hive").exists(),
        "{} was created",
        home.join(".hive").display()
    );
}

/// `~/.hive` exists as a plain file: the skip path never opens a database, so hived still answers
/// with "no project" and does not fail.
#[test]
fn broken_live_folder_is_not_touched_when_skipping() {
    let tmp = TempDir::new("edge-file");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join(".hive"), b"not a folder").unwrap();
    let project = make_project(&tmp.0);

    let r = run(&project, Some(&home), None);
    assert_skipped(&r);
    assert_eq!(std::fs::read(home.join(".hive")).unwrap(), b"not a folder");
}

/// HOME unset and HIVE_DB unset: the live path cannot even be named, which counts as the live
/// database, so the scratch project is still skipped (and nothing panics).
#[test]
fn hive_db_unset_and_no_home_still_skips() {
    let tmp = TempDir::new("edge-nohome");
    let project = make_project(&tmp.0);

    let r = run(&project, None, None);
    assert_skipped(&r);
}

/// HIVE_DB is a symlink to the live database: the same file, so it is skipped.
#[test]
fn hive_db_symlink_to_the_live_db_is_skipped() {
    let tmp = TempDir::new("edge-symlink");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let live = make_live_db(&home);
    let alias = tmp.0.join("alias.db");
    if !support::symlink_file(&live, &alias) {
        return;
    }
    let project = make_project(&tmp.0);

    let r = run(&project, Some(&home), Some(&alias));
    assert_skipped(&r);
    assert_eq!(count(&live, "projects"), 0);
    assert_eq!(count(&live, "events"), 0);
}

/// HIVE_DB is a dangling symlink whose target is the live database, and `~/.hive` exists: opening
/// it would create the live file. The skip should still hold, so nothing is created.
#[test]
fn dangling_symlink_to_the_live_db_is_skipped() {
    let tmp = TempDir::new("edge-dangling");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(home.join(".hive")).unwrap();
    let live = home.join(".hive/hive.db");
    let alias = tmp.0.join("dangling.db");
    if !support::symlink_file(&live, &alias) {
        return;
    }
    let project = make_project(&tmp.0);

    let r = run(&project, Some(&home), Some(&alias));
    assert_skipped(&r);
    assert!(
        !live.exists(),
        "the live db was created through the symlink"
    );
}

/// HIVE_DB is a hard link to the live database file: the same data, under another name, so it
/// should be skipped too.
#[test]
fn hard_link_to_the_live_db_is_skipped() {
    let tmp = TempDir::new("edge-hardlink");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let live = make_live_db(&home);
    let alias = tmp.0.join("hardlink.db");
    std::fs::hard_link(&live, &alias).unwrap();
    let project = make_project(&tmp.0);

    let r = run(&project, Some(&home), Some(&alias));
    assert_skipped(&r);
    assert_eq!(count(&live, "projects"), 0);
    assert_eq!(count(&live, "events"), 0);
}

/// On a case-insensitive volume (the default on macOS), `~/.HIVE/hive.db` is the live file under
/// another spelling. Only checked when this volume really is case-insensitive.
#[test]
fn case_variant_of_the_live_folder_is_skipped() {
    let tmp = TempDir::new("edge-case");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let live = make_live_db(&home);
    if !home.join(".HIVE").is_dir() {
        eprintln!("case-sensitive volume: the case variant is a different folder, not tested");
        return;
    }
    let variant = home.join(".HIVE/hive.db");
    let project = make_project(&tmp.0);

    let r = run(&project, Some(&home), Some(&variant));
    assert_skipped(&r);
    assert_eq!(count(&live, "projects"), 0);
    assert_eq!(count(&live, "events"), 0);
}

/// An empty HIVE_DB is not the live file. A scratch project then registers in the given name,
/// which is "" (SQLite's private temp database), so `~/.hive` must still not appear.
#[test]
fn empty_hive_db_does_not_create_the_live_folder() {
    let tmp = TempDir::new("edge-empty");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = make_project(&tmp.0);

    let r = run(&project, Some(&home), Some(Path::new("")));
    assert!(!home.join(".hive").exists(), "{}", r.err);
}

// ---- Windows: other spellings of the live database ----

/// HIVE_DB through a junction to `~/.hive`: the same folder under another name, whether or not
/// the database is there yet.
#[cfg(windows)]
#[test]
fn a_junction_to_the_live_folder_is_skipped() {
    let tmp = TempDir::new("edge-junction");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(home.join(".hive")).unwrap();
    let alias = tmp.0.join("alias");
    support::link_dir(&home.join(".hive"), &alias);
    let project = make_project(&tmp.0);

    let r = run(&project, Some(&home), Some(&alias.join("hive.db")));
    let made = home.join(".hive/hive.db").exists();
    support::unlink_dir(&alias);
    assert_skipped(&r);
    assert!(!made, "the live db was created through the junction");
}

/// Windows ignores case, so another case names the live file even before `~/.hive` exists.
#[cfg(windows)]
#[test]
fn another_case_is_skipped_before_the_live_folder_exists() {
    let tmp = TempDir::new("edge-case-new");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = make_project(&tmp.0);

    let r = run(&project, Some(&home), Some(&home.join(".HIVE/Hive.DB")));
    assert_skipped(&r);
    assert!(!home.join(".hive").exists(), "the live folder was created");
}

/// Without HOME, `%USERPROFILE%` is the home folder, so its database is the live one, also
/// written with `/`.
#[cfg(windows)]
#[test]
fn userprofile_names_the_live_db_when_home_is_unset() {
    let tmp = TempDir::new("edge-profile");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = make_project(&tmp.0);
    let slashed = format!("{}/.hive/hive.db", home.display()).replace('\\', "/");

    let r = run_with(
        &project,
        None,
        Some(Path::new(&slashed)),
        &[("USERPROFILE", &home)],
    );
    assert_skipped(&r);
    assert!(!home.join(".hive").exists(), "the live folder was created");
}
