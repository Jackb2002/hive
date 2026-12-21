//! Edge cases for the pause switch (T14) and the migration that adds its event kinds. The happy
//! paths are in pause_routes.rs. Temp folders only: nothing here touches ~/.hive or port 7473,
//! and the shell scripts run with HIVE_DEFAULT_PORT="" so no event is POSTed anywhere.

use hived::db;
use hived::http;
use hived::store::SqliteStore;
use serde_json::Value;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "abad1deaabad1deaabad1deaabad1deaabad1deaabad1deaabad1deaabad1dea";
const SCRIPTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts");

/// A fresh folder under the system temp dir, unique per call.
fn scratch(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "hived-pause-edge-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A git repo with a hive.toml (whose on_stop always fails) and a dirty tree.
fn project(tag: &str) -> PathBuf {
    let root = scratch(tag);
    git(&root, &["init", "-q"]);
    std::fs::write(
        root.join("hive.toml"),
        "[project]\nname = \"kiln\"\n\n[checks]\non_stop = \"touch ran-on-stop; exit 1\"\nmax_stop_retries = 3\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".hive")).unwrap();
    std::fs::write(root.join("file.txt"), "dirty\n").unwrap();
    root
}

/// Runs git in `dir` with the caller's GIT_DIR and GIT_WORK_TREE removed, so it sees only `dir`.
fn git(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.email=t@t", "-c", "user.name=t"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .unwrap();
    assert!(st.success(), "git {args:?} in {}", dir.display());
}

/// Runs a script from scripts/ for `root` with a clean environment; returns (exit code, stdout, stderr).
fn script(root: &Path, name: &str, args: &[&str], stdin: &str) -> (i32, String, String) {
    let tmp = scratch("tmp");
    let mut child = Command::new("bash")
        .arg(format!("{SCRIPTS}/{name}"))
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("TMPDIR", &tmp)
        .env("HIVE_DEFAULT_PORT", "")
        .env("CLAUDE_PROJECT_DIR", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    pipe.write_all(stdin.as_bytes()).unwrap();
    drop(pipe);
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const STOP: &str = r#"{"hook_event_name":"Stop","session_id":"s-rust"}"#;

async fn serve(projects: &[(&str, &Path)]) -> SocketAddr {
    let store = SqliteStore::open_in_memory().unwrap();
    for (name, root) in projects {
        store
            .register_project(name, &root.to_string_lossy(), "")
            .unwrap();
    }
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, Arc::new(store), TOKEN.into()));
    addr
}

async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &str,
) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let token = token.map_or(String::new(), |t| format!("X-Hive-Token: {t}\r\n"));
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n{token}\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn post(addr: SocketAddr, route: &str, body: &str) -> (u16, Value) {
    send(
        addr,
        "POST",
        &format!("/api/projects/kiln/{route}"),
        Some(TOKEN),
        body,
    )
    .await
}

async fn kind_events(addr: SocketAddr, kind: &str) -> Vec<Value> {
    let (st, v) = send(
        addr,
        "GET",
        &format!("/api/projects/kiln/events?kind={kind}"),
        None,
        "",
    )
    .await;
    assert_eq!(st, 200);
    v.as_array().unwrap().clone()
}

async fn paused(addr: SocketAddr, name: &str) -> Value {
    let (st, v) = send(addr, "GET", &format!("/api/projects/{name}"), None, "").await;
    assert_eq!(st, 200, "{v}");
    v["paused"].clone()
}

// ---- The marker as the gate and the API read it ----

#[test]
fn directory_marker_still_makes_the_gate_skip() {
    let root = project("dirgate");
    std::fs::create_dir_all(root.join(".git").join("hive-paused")).unwrap();
    let (code, _, err) = script(&root, "gate.sh", &[], STOP);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("hive gate: paused"), "{err}");
    assert!(!root.join("ran-on-stop").exists());
}

#[tokio::test]
async fn directory_marker_is_shown_as_paused_by_the_api() {
    // The gate reads this marker as paused (test above); the API should agree.
    let root = project("dirapi");
    std::fs::create_dir_all(root.join(".git").join("hive-paused")).unwrap();
    let addr = serve(&[("kiln", &root)]).await;
    let p = paused(addr, "kiln").await;
    assert!(!p.is_null(), "API says not paused, gate says paused: {p}");
}

#[tokio::test]
async fn directory_marker_can_be_resumed_over_http() {
    let root = project("dirresume");
    std::fs::create_dir_all(root.join(".git").join("hive-paused")).unwrap();
    let addr = serve(&[("kiln", &root)]).await;
    let (st, v) = post(addr, "resume", "").await;
    assert_eq!(st, 200, "resume refused: {v}");
    assert!(!root.join(".git").join("hive-paused").exists());
}

#[tokio::test]
async fn garbage_markers_read_as_paused_by_unknown() {
    let root = project("garbage");
    let addr = serve(&[("kiln", &root)]).await;
    let marker = root.join(".git").join("hive-paused");
    for body in [
        "garbage {{{",
        "",
        "{}",
        r#"{"since":5}"#,
        "[1,2,3]",
        "null",
        "\u{0}\u{1}\u{2}",
    ] {
        std::fs::write(&marker, body).unwrap();
        let p = paused(addr, "kiln").await;
        assert!(!p.is_null(), "marker {body:?} should read as paused");
        assert_eq!(p["by"], "unknown", "marker {body:?}");
        assert_eq!(p["since"], "", "marker {body:?}");
    }
}

#[tokio::test]
async fn a_five_megabyte_marker_is_read_without_trouble() {
    let root = project("bigmarker");
    std::fs::write(root.join(".git").join("hive-paused"), "x".repeat(5_000_000)).unwrap();
    let addr = serve(&[("kiln", &root)]).await;
    let p = paused(addr, "kiln").await;
    assert_eq!(p["by"], "unknown");
}

#[tokio::test]
async fn since_has_the_format_the_dashboard_trims() {
    // dashboard.js and the panel cut the seconds off `since` with a regex that expects this shape.
    let root = project("since");
    let addr = serve(&[("kiln", &root)]).await;
    post(addr, "pause", "").await;
    let since = paused(addr, "kiln").await["since"]
        .as_str()
        .unwrap()
        .to_string();
    const PATTERN: &str = "dddd-dd-ddTdd:dd:ddZ";
    let shaped = since.len() == PATTERN.len()
        && since.bytes().zip(PATTERN.bytes()).all(|(c, p)| {
            if p == b'd' {
                c.is_ascii_digit()
            } else {
                c == p
            }
        });
    assert!(shaped, "since is {since:?}");
}

#[tokio::test]
async fn pause_by_is_sanitised_and_capped() {
    let root = project("byclean");
    let addr = serve(&[("kiln", &root)]).await;
    let (st, v) = post(addr, "pause", r#"{"by":"<img src=x onerror=alert(1)>"}"#).await;
    assert_eq!(st, 200, "{v}");
    let by = v["paused"]["by"].as_str().unwrap();
    assert!(!by.contains(['<', '>', '=', '(', ')', '"']), "by is {by:?}");
    assert!(by.len() <= 40, "{by:?}");
    post(addr, "resume", "").await;

    let long = "a".repeat(500);
    let (_, v) = post(addr, "pause", &format!(r#"{{"by":"{long}"}}"#)).await;
    assert!(v["paused"]["by"].as_str().unwrap().len() <= 40);
    post(addr, "resume", "").await;

    let (_, v) = post(addr, "pause", r#"{"by":"   "}"#).await;
    assert_eq!(v["paused"]["by"], "dashboard");
}

#[tokio::test]
async fn resume_by_is_capped_like_pause_by() {
    // pause sanitises and caps `by`; resume takes it as sent. The event should carry the same limit.
    let root = project("resumeby");
    let addr = serve(&[("kiln", &root)]).await;
    post(addr, "pause", "").await;
    let long = "z".repeat(5000);
    let (st, _) = post(addr, "resume", &format!(r#"{{"by":"{long}"}}"#)).await;
    assert_eq!(st, 200);
    let ev = kind_events(addr, "project.resumed").await;
    assert_eq!(ev.len(), 1);
    let by = ev[0]["data"]["by"].as_str().unwrap_or_default();
    assert!(
        by.len() <= 40,
        "resumed event carries a {} byte 'by'",
        by.len()
    );
}

#[tokio::test]
async fn malformed_bodies_are_400_and_change_nothing() {
    let root = project("badbody");
    let addr = serve(&[("kiln", &root)]).await;
    for body in ["{not json", "null", r#"{"by":5}"#, r#"{"by":["x"]}"#] {
        let (st, _) = post(addr, "pause", body).await;
        assert_eq!(st, 400, "pause with {body}");
        let (st, _) = post(addr, "resume", body).await;
        assert_eq!(st, 400, "resume with {body}");
    }
    assert!(paused(addr, "kiln").await.is_null());
    assert!(kind_events(addr, "project.paused").await.is_empty());
}

// ---- Project roots that are odd, not git, or missing ----

#[tokio::test]
async fn pausing_a_root_with_no_git_is_a_client_error_not_a_500() {
    let root = scratch("nogitroute");
    let addr = serve(&[("kiln", &root)]).await;
    let (st, v) = post(addr, "pause", "").await;
    assert!(st < 500, "pause on a non-git root answered {st}: {v}");
    assert!(!root.join(".git").exists());
    assert!(paused(addr, "kiln").await.is_null());
}

#[tokio::test]
async fn a_root_that_is_gone_reads_as_not_paused() {
    let root = scratch("gone");
    let gone = root.join("removed");
    let addr = serve(&[("kiln", &gone)]).await;
    let (st, v) = send(addr, "GET", "/api/projects/kiln", None, "").await;
    assert_eq!(st, 200, "{v}");
    assert!(v["paused"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_worktree_root_writes_the_main_checkouts_marker() {
    let main = project("wtmain");
    git(&main, &["add", "hive.toml"]);
    git(&main, &["commit", "-q", "-m", "init"]);
    let wt = scratch("wtlinked").join("wt");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().unwrap(),
            "-b",
            "wt-edge",
        ],
    );
    let addr = serve(&[("kiln", &wt)]).await;

    let (st, v) = post(addr, "pause", r#"{"by":"panel"}"#).await;
    assert_eq!(st, 200, "{v}");
    assert!(
        main.join(".git").join("hive-paused").exists(),
        "marker not in the main git dir"
    );
    assert!(!wt.join(".git").join("hive-paused").exists());

    // The main checkout's own view shows the same pause.
    let main_addr = serve(&[("kiln", &main)]).await;
    assert_eq!(paused(main_addr, "kiln").await["by"], "panel");

    let (st, _) = post(main_addr, "resume", "").await;
    assert_eq!(st, 200);
    assert!(paused(addr, "kiln").await.is_null());
}

#[tokio::test]
async fn a_root_with_spaces_quotes_and_unicode_works_with_the_gate() {
    let root = scratch("odd").join("pause's ü $HOME dir");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    std::fs::write(
        root.join("hive.toml"),
        "[project]\nname = \"kiln\"\n\n[checks]\non_stop = \"touch ran-on-stop; exit 1\"\n",
    )
    .unwrap();
    std::fs::write(root.join("file.txt"), "dirty\n").unwrap();
    std::fs::create_dir_all(root.join(".hive")).unwrap();
    let addr = serve(&[("kiln", &root)]).await;

    let (st, v) = post(addr, "pause", "").await;
    assert_eq!(st, 200, "{v}");
    let (code, _, err) = script(&root, "gate.sh", &[], STOP);
    assert_eq!(code, 0, "{err}");
    assert!(!root.join("ran-on-stop").exists());

    let (st, _) = post(addr, "resume", "").await;
    assert_eq!(st, 200);
    let (code, _, _) = script(&root, "gate.sh", &[], STOP);
    assert_eq!(
        code, 2,
        "a resumed project's gate should block a failing on_stop"
    );
}

// ---- Shell and HTTP see each other's pause ----

#[tokio::test]
async fn a_shell_pause_is_seen_by_the_api_and_back() {
    let root = project("shellapi");
    let addr = serve(&[("kiln", &root)]).await;

    let (code, out, err) = script(&root, "pause.sh", &["pause", "test"], "");
    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with("paused since"), "{out}");
    assert_eq!(paused(addr, "kiln").await["by"], "test");
    // With HIVE_DEFAULT_PORT empty the shell writes its event to the file, not to hived.
    let file = std::fs::read_to_string(root.join(".hive").join("events.jsonl")).unwrap();
    assert_eq!(
        file.matches("\"kind\":\"project.paused\"").count(),
        1,
        "{file}"
    );

    let (st, _) = post(addr, "resume", "").await;
    assert_eq!(st, 200);
    let (code, out, _) = script(&root, "pause.sh", &["status"], "");
    assert_eq!(code, 0);
    assert_eq!(out.trim(), "not paused");
}

#[tokio::test]
async fn an_http_pause_is_seen_by_the_gate_and_the_shell_status() {
    let root = project("httpshell");
    let addr = serve(&[("kiln", &root)]).await;
    let (st, _) = post(addr, "pause", r#"{"by":"dashboard"}"#).await;
    assert_eq!(st, 200);
    let (code, out, _) = script(&root, "pause.sh", &["status"], "");
    assert_eq!(code, 0);
    assert!(
        out.starts_with("paused:") && out.contains("dashboard"),
        "{out}"
    );
    let (code, _, err) = script(&root, "gate.sh", &[], STOP);
    assert_eq!(code, 0, "{err}");
    assert!(!root.join("ran-on-stop").exists());
}

// ---- Concurrency ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eight_concurrent_pauses_send_one_event() {
    let mut bad = Vec::new();
    for round in 0..4 {
        let root = project("racepause");
        let addr = serve(&[("kiln", &root)]).await;
        let handles: Vec<_> = (0..8)
            .map(|_| tokio::spawn(async move { post(addr, "pause", "").await }))
            .collect();
        for h in handles {
            let (st, _) = h.await.unwrap();
            assert_eq!(st, 200);
        }
        let n = kind_events(addr, "project.paused").await.len();
        if n != 1 {
            bad.push((round, n));
        }
    }
    assert!(bad.is_empty(), "rounds (round, paused events): {bad:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eight_concurrent_resumes_send_one_event() {
    let root = project("raceresume");
    let addr = serve(&[("kiln", &root)]).await;
    post(addr, "pause", "").await;
    let handles: Vec<_> = (0..8)
        .map(|_| tokio::spawn(async move { post(addr, "resume", "").await }))
        .collect();
    for h in handles {
        assert_eq!(h.await.unwrap().0, 200);
    }
    assert_eq!(kind_events(addr, "project.resumed").await.len(), 1);
    assert!(paused(addr, "kiln").await.is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn alternating_pause_and_resume_keeps_events_and_marker_in_step() {
    let root = project("interleave");
    let addr = serve(&[("kiln", &root)]).await;
    let handles: Vec<_> = (0..20)
        .map(|i| {
            let route = if i % 2 == 0 { "pause" } else { "resume" };
            tokio::spawn(async move { post(addr, route, "").await })
        })
        .collect();
    for h in handles {
        h.await.unwrap();
    }
    let paused_n = kind_events(addr, "project.paused").await.len() as i64;
    let resumed_n = kind_events(addr, "project.resumed").await.len() as i64;
    let marker = root.join(".git").join("hive-paused").exists() as i64;
    assert_eq!(
        paused_n - resumed_n,
        marker,
        "events say paused={paused_n} resumed={resumed_n}, marker exists={marker}"
    );
}

#[tokio::test]
async fn a_second_pause_keeps_the_first_pausers_name() {
    let root = project("keepby");
    let addr = serve(&[("kiln", &root)]).await;
    post(addr, "pause", r#"{"by":"panel"}"#).await;
    let (_, v) = post(addr, "pause", r#"{"by":"skill"}"#).await;
    assert_eq!(v["paused"]["by"], "panel");
    assert_eq!(kind_events(addr, "project.paused").await.len(), 1);
}

// ---- Migration 0006 on a database that already has events ----

const V5_KINDS: [&str; 4] = ["gate.run", "needs-you", "task.stage", "action.delivered"];

fn names(conn: &rusqlite::Connection, ty: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = ?1 AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap();
    stmt.query_map([ty], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn migration_0006_keeps_ids_the_counter_indexes_and_delivery_floor() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    for sql in &db::MIGRATIONS[..5] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", 5i64).unwrap();
    for (i, kind) in V5_KINDS.iter().enumerate() {
        conn.execute(
            "INSERT INTO events (ts, project, kind, task, data) VALUES (?1, 'kiln', ?2, 'T1', ?3)",
            rusqlite::params![
                format!("2026-12-21T10:0{i}:00Z"),
                kind,
                format!("{{\"n\":{i}}}")
            ],
        )
        .unwrap();
    }
    // Drop the last row: the AUTOINCREMENT counter must still move past it.
    conn.execute("DELETE FROM events WHERE id = 4", []).unwrap();
    let before_rows: Vec<(i64, String, String)> = conn
        .prepare("SELECT id, kind, data FROM events ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let seq_before: i64 = conn
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'events'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let floor_before: Vec<i64> = conn
        .prepare("SELECT event FROM delivery_floor")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let idx_before = names(&conn, "index");
    let tables_before = names(&conn, "table");

    db::migrate(&mut conn).unwrap();

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, db::MIGRATIONS.len() as i64);
    let after_rows: Vec<(i64, String, String)> = conn
        .prepare("SELECT id, kind, data FROM events ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        after_rows, before_rows,
        "ids, kinds or data changed in the rebuild"
    );
    let seq_after: i64 = conn
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'events'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seq_after, seq_before, "AUTOINCREMENT counter changed");

    conn.execute(
        "INSERT INTO events (ts, project, kind, data) VALUES ('2026-12-21T11:00:00Z', 'kiln', 'project.paused', '{\"by\":\"x\"}')",
        [],
    )
    .unwrap();
    let new_id = conn.last_insert_rowid();
    assert_eq!(new_id, seq_before + 1, "the deleted id was reused");

    assert!(
        conn.execute(
            "INSERT INTO events (ts, project, kind) VALUES ('2026-12-21T11:00:00Z', 'kiln', 'project.bogus')",
            [],
        )
        .is_err(),
        "the CHECK still rejects unknown kinds"
    );
    let floor_after: Vec<i64> = conn
        .prepare("SELECT event FROM delivery_floor")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(floor_after, floor_before, "the delivery floor moved");
    assert_eq!(names(&conn, "index"), idx_before, "indexes changed");
    // 0008 (T24) adds `boards`; nothing else may change.
    let mut want = tables_before.clone();
    want.push("boards".to_string());
    want.sort();
    let mut got = names(&conn, "table");
    got.sort();
    assert_eq!(got, want, "tables changed");
    let fk: Vec<(String, i64, String)> = conn
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(fk.is_empty(), "foreign key problems: {fk:?}");
}

#[test]
fn migration_0006_is_a_no_op_when_reopened_on_a_file() {
    let dir = scratch("reopen");
    let path = dir.join("hive.db");
    {
        let conn = db::open(&path).unwrap();
        conn.execute(
            "INSERT INTO events (ts, project, kind) VALUES ('2026-12-21T10:00:00Z', 'kiln', 'project.paused')",
            [],
        )
        .unwrap();
    }
    let conn = db::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, db::MIGRATIONS.len() as i64);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn a_fresh_database_takes_the_new_kinds() {
    let conn = db::open_in_memory().unwrap();
    for kind in ["project.paused", "project.resumed"] {
        conn.execute(
            "INSERT INTO events (ts, project, kind) VALUES ('2026-12-21T10:00:00Z', 'kiln', ?1)",
            [kind],
        )
        .unwrap();
    }
}
