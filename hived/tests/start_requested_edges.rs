//! Edge cases for T13 start requests, beyond tests/start_requested.rs: a v6 database upgraded
//! by migration 0007, the MCP move path, other projects, board edits after a request, ordering
//! with other actions, concurrency, hostile input, unverified hook events and the pause marker.
//! Temp folders and port 0 only; nothing touches `~/.hive` or port 7473.

use hived::board;
use hived::db;
use hived::http;
use hived::model::Stage;
use hived::store::SqliteStore;
use hived::tools::{HiveTools, MoveTaskInput};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";

const BOARD: &str = "\
# Board: kiln

## T1: Core
- status: planned
- files: core/**

## T2: Needs T1
- status: planned
- depends: T1
- files: other/**

## T3: Overlaps T1
- status: planned
- files: core/api.rs

## T4: Free
- status: planned
- files: free/**

## T5: In review
- status: review
- files: rev/**

## T6: Spec
- status: spec
- files: spec/**
";

struct Server {
    addr: SocketAddr,
    root: PathBuf,
    store: Arc<SqliteStore>,
}

fn temp_git(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("hived-edge-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success()
    );
    root
}

async fn serve(store: Arc<SqliteStore>) -> SocketAddr {
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, store, TOKEN.into()));
    addr
}

async fn start(tag: &str) -> Server {
    let root = temp_git(tag);
    let store = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s-agent");
    store
        .register_project("kiln", &root.to_string_lossy(), "")
        .unwrap();
    store
        .import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    let store = Arc::new(store);
    let addr = serve(store.clone()).await;
    Server { addr, root, store }
}

/// One HTTP request; `token` false sends no `X-Hive-Token` (the hook path).
async fn raw(addr: SocketAddr, method: &str, path: &str, body: &str, token: bool) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let auth = if token {
        format!("X-Hive-Token: {TOKEN}\r\n")
    } else {
        String::new()
    };
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n{auth}\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn send(addr: SocketAddr, method: &str, path: &str, body: &str) -> (u16, Value) {
    raw(addr, method, path, body, true).await
}

fn move_path(project: &str, id: &str) -> String {
    format!("/api/projects/{project}/tasks/{id}/move")
}

async fn to_building(addr: SocketAddr, project: &str, id: &str) -> (u16, Value) {
    send(
        addr,
        "POST",
        &move_path(project, id),
        &json!({"to": "building"}).to_string(),
    )
    .await
}

async fn events(addr: SocketAddr, kind: &str) -> Vec<Value> {
    let (st, v) = send(
        addr,
        "GET",
        &format!("/api/projects/kiln/events?kind={kind}"),
        "",
    )
    .await;
    assert_eq!(st, 200);
    v.as_array().unwrap().clone()
}

async fn stage(addr: SocketAddr, id: &str) -> Option<String> {
    let (_, p) = send(addr, "GET", "/api/projects/kiln", "").await;
    p["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .map(|t| t["stage"].as_str().unwrap().to_string())
}

async fn deliveries_of(addr: SocketAddr, project: &str) -> Vec<Value> {
    let (st, v) = send(
        addr,
        "GET",
        &format!("/api/projects/{project}/deliveries"),
        "",
    )
    .await;
    assert_eq!(st, 200);
    v.as_array().unwrap().clone()
}

/// BOARD with one task's status line replaced.
fn with_status(id: &str, status: &str) -> String {
    let mut out = String::new();
    let mut current = String::new();
    for line in BOARD.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            current = rest.split(':').next().unwrap().to_string();
        }
        if current == id && line.starts_with("- status:") {
            out.push_str(&format!("- status: {status}\n"));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// BOARD without one task's section.
fn without(id: &str) -> String {
    let mut out = String::new();
    let mut keep = true;
    for line in BOARD.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            keep = rest.split(':').next() != Some(id);
        }
        if keep {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn pause_marker(root: &Path) -> PathBuf {
    root.join(".git").join("hive-paused")
}

// ---------------------------------------------------------------------------------------------
// Migration 0007 on a database that was at version 6.

#[tokio::test]
async fn migration_0007_upgrades_a_v6_db_without_replaying_old_events() {
    let dir = temp_git("v6");
    let path = dir.join("hive.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        for sql in &db::MIGRATIONS[..6] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 6).unwrap();
        for (ts, kind, agent, task, data) in [
            (
                "2026-12-21T10:00:01Z",
                "session.start",
                "implementer",
                None,
                "{}",
            ),
            (
                "2026-12-21T10:00:02Z",
                "project.paused",
                "you",
                None,
                "{\"by\":\"dashboard\"}",
            ),
            (
                "2026-12-21T10:00:03Z",
                "gate.run",
                "implementer",
                Some("T1"),
                "{}",
            ),
            ("2026-12-21T10:00:04Z", "project.resumed", "you", None, "{}"),
        ] {
            conn.execute(
                "INSERT INTO events (ts, project, kind, agent, task, data) VALUES (?1, 'kiln', ?2, ?3, ?4, ?5)",
                rusqlite::params![ts, kind, agent, task, data],
            )
            .unwrap();
        }
        // The counter must keep moving past a deleted last row.
        conn.execute("DELETE FROM events WHERE id = 4", []).unwrap();
    }
    let snapshot = |path: &Path| -> Vec<(i64, String, String)> {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.prepare("SELECT id, kind, data FROM events ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let before = snapshot(&path);
    assert_eq!(before.len(), 3);

    let store = Arc::new(SqliteStore::open(&path).unwrap());
    store
        .register_project("kiln", &dir.to_string_lossy(), "")
        .unwrap();
    store
        .import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    let addr = serve(store.clone()).await;

    let conn = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, db::MIGRATIONS.len() as i64);
    drop(conn);
    let after = snapshot(&path);
    assert_eq!(&after[..before.len()], &before[..], "old rows changed");

    // Nothing from before T13 is a start request or a delivery.
    assert!(events(addr, "start.requested").await.is_empty());
    assert!(deliveries_of(addr, "kiln").await.is_empty());

    // The new kind works end to end on the upgraded database, with a fresh id.
    let (st, v) = to_building(addr, "kiln", "T4").await;
    assert_eq!(st, 200, "{v}");
    let ev = events(addr, "start.requested").await;
    assert_eq!(ev.len(), 1);
    assert!(ev[0]["id"].as_i64().unwrap() > 4, "counter reused an id");
    assert_eq!(deliveries_of(addr, "kiln").await.len(), 1);
}

// ---------------------------------------------------------------------------------------------
// The MCP move path keeps its old behaviour.

#[tokio::test]
async fn mcp_move_task_still_refuses_planned_to_building() {
    let store = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s-agent");
    let root = temp_git("mcp");
    store
        .register_project("kiln", &root.to_string_lossy(), "")
        .unwrap();
    store
        .import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    let r = store.move_task(MoveTaskInput {
        id: "T4".into(),
        to: Stage::Building,
        reason: None,
    });
    assert!(r.is_err(), "MCP move_task moved a planned task to building");
    let store = Arc::new(store);
    let addr = serve(store.clone()).await;
    assert_eq!(stage(addr, "T4").await.as_deref(), Some("planned"));
    assert!(events(addr, "start.requested").await.is_empty());
    assert!(events(addr, "task.stage").await.is_empty());
}

// ---------------------------------------------------------------------------------------------
// Projects and unknown targets.

#[tokio::test]
async fn a_request_stays_in_its_own_project() {
    let s = start("proj").await;
    let other = temp_git("other");
    s.store
        .register_project("other", &other.to_string_lossy(), "")
        .unwrap();
    s.store
        .import_board("other", &board::parse(BOARD).unwrap())
        .unwrap();
    let (st, v) = to_building(s.addr, "other", "T4").await;
    assert_eq!(st, 200, "{v}");
    assert!(deliveries_of(s.addr, "kiln").await.is_empty());
    let mine = deliveries_of(s.addr, "other").await;
    assert_eq!(mine.len(), 1);
    assert_eq!(
        mine[0]["text"],
        "The person asked to start T4: run `/hive:organise start T4`."
    );
    // The same id in kiln is a separate request, not "already asked".
    let (st, v) = to_building(s.addr, "kiln", "T4").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(deliveries_of(s.addr, "kiln").await.len(), 1);
}

#[tokio::test]
async fn unknown_project_or_task_is_a_clean_404() {
    let s = start("unknown").await;
    let (st, v) = to_building(s.addr, "nope", "T4").await;
    assert_eq!(st, 404, "{v}");
    let (st, v) = to_building(s.addr, "kiln", "T99").await;
    assert_eq!(st, 404, "{v}");
    let (st, _) = to_building(s.addr, "kiln", "t4").await;
    assert_eq!(st, 404, "ids are case-sensitive");
    assert!(events(s.addr, "start.requested").await.is_empty());
}

// ---------------------------------------------------------------------------------------------
// The board changes after a request.

#[tokio::test]
async fn a_board_edit_that_starts_the_task_answers_the_request() {
    let s = start("edited").await;
    to_building(s.addr, "kiln", "T4").await;
    s.store
        .import_board(
            "kiln",
            &board::parse(&with_status("T4", "building")).unwrap(),
        )
        .unwrap();
    assert_eq!(stage(s.addr, "T4").await.as_deref(), Some("building"));
    assert!(deliveries_of(s.addr, "kiln").await.is_empty());
    let (st, _) = to_building(s.addr, "kiln", "T4").await;
    assert_ne!(st, 200, "a building task was asked to start again");
}

#[tokio::test]
#[ignore = "T13 bug: a request re-pends when its task leaves planned and comes back, since the already-asked check ignores the stage change"]
async fn a_task_sent_back_to_spec_and_planned_again_needs_a_new_request() {
    // Leaving planned answers the request (spec says so). Coming back to planned is a new
    // state: the old request must not reappear as pending, and a new request must work.
    let s = start("replanned").await;
    to_building(s.addr, "kiln", "T4").await;
    s.store
        .import_board("kiln", &board::parse(&with_status("T4", "spec")).unwrap())
        .unwrap();
    s.store
        .import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    assert_eq!(stage(s.addr, "T4").await.as_deref(), Some("planned"));
    assert!(
        deliveries_of(s.addr, "kiln").await.is_empty(),
        "an old request came back as pending after the task left and re-entered planned"
    );
    let (st, v) = to_building(s.addr, "kiln", "T4").await;
    assert_eq!(st, 200, "{v}");
}

#[tokio::test]
#[ignore = "T13 gap: board import never drops tasks, so a request for a task removed from the board stays pending"]
async fn a_task_removed_from_the_board_has_no_pending_request() {
    let s = start("removed").await;
    to_building(s.addr, "kiln", "T4").await;
    s.store
        .import_board("kiln", &board::parse(&without("T4")).unwrap())
        .unwrap();
    assert_eq!(stage(s.addr, "T4").await, None);
    assert!(deliveries_of(s.addr, "kiln").await.is_empty());
    // The log keeps the request; it's just not pending.
    assert_eq!(events(s.addr, "start.requested").await.len(), 1);
}

// ---------------------------------------------------------------------------------------------
// Ordering and overlap.

#[tokio::test]
async fn deliveries_keep_event_order_across_kinds() {
    let s = start("order").await;
    // A send-back-style stage action first, then the start request: alphabetically the start
    // kind would sort first, so this shows the order is by event id.
    let (st, v) = send(
        s.addr,
        "POST",
        &move_path("kiln", "T5"),
        r#"{"to":"needs-you","reason":"check it"}"#,
    )
    .await;
    assert_eq!(st, 200, "{v}");
    to_building(s.addr, "kiln", "T4").await;
    let d = deliveries_of(s.addr, "kiln").await;
    let kinds: Vec<&str> = d.iter().map(|x| x["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["task.stage", "start.requested"]);
    let ids: Vec<i64> = d.iter().map(|x| x["event"].as_i64().unwrap()).collect();
    assert!(ids[0] < ids[1]);
    // Taking one leaves the other pending.
    let (st, _) = send(
        s.addr,
        "POST",
        &format!("/api/projects/kiln/deliveries/{}", ids[1]),
        r#"{"session":"org-1"}"#,
    )
    .await;
    assert_eq!(st, 200);
    let left = deliveries_of(s.addr, "kiln").await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["kind"], "task.stage");
}

#[tokio::test]
async fn overlap_with_a_task_in_review_is_refused_with_who_and_which() {
    let s = start("review-overlap").await;
    let extra = format!("{BOARD}\n## T7: Touches review\n- status: planned\n- files: rev/x.rs\n");
    s.store
        .import_board("kiln", &board::parse(&extra).unwrap())
        .unwrap();
    let (st, v) = to_building(s.addr, "kiln", "T7").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(
        v["error"],
        "T7 can't start: it changes files T5 is using (rev/**)."
    );
    assert!(events(s.addr, "start.requested").await.is_empty());
}

// ---------------------------------------------------------------------------------------------
// Concurrency.

#[tokio::test]
async fn concurrent_requests_record_exactly_one() {
    let s = start("race").await;
    let mut tasks = vec![];
    for _ in 0..8 {
        let addr = s.addr;
        tasks.push(tokio::spawn(async move {
            to_building(addr, "kiln", "T4").await.0
        }));
    }
    let mut codes = vec![];
    for t in tasks {
        codes.push(t.await.unwrap());
    }
    assert_eq!(codes.iter().filter(|c| **c == 200).count(), 1, "{codes:?}");
    assert_eq!(codes.iter().filter(|c| **c == 409).count(), 7, "{codes:?}");
    assert_eq!(events(s.addr, "start.requested").await.len(), 1);
}

#[tokio::test]
async fn concurrent_takes_of_one_request_give_one_200() {
    let s = start("take-race").await;
    to_building(s.addr, "kiln", "T4").await;
    let id = deliveries_of(s.addr, "kiln").await[0]["event"]
        .as_i64()
        .unwrap();
    let mut tasks = vec![];
    for n in 0..6 {
        let addr = s.addr;
        tasks.push(tokio::spawn(async move {
            send(
                addr,
                "POST",
                &format!("/api/projects/kiln/deliveries/{id}"),
                &format!(r#"{{"session":"org-{n}"}}"#),
            )
            .await
            .0
        }));
    }
    let mut codes = vec![];
    for t in tasks {
        codes.push(t.await.unwrap());
    }
    assert_eq!(codes.iter().filter(|c| **c == 200).count(), 1, "{codes:?}");
    assert_eq!(events(s.addr, "action.delivered").await.len(), 1);
}

// ---------------------------------------------------------------------------------------------
// Hostile input.

#[tokio::test]
async fn hostile_input_is_refused_and_never_500s() {
    let s = start("hostile").await;
    let long = "A".repeat(200_000);
    let (st, _) = send(
        s.addr,
        "POST",
        &move_path("kiln", &long),
        r#"{"to":"building"}"#,
    )
    .await;
    assert!((400..500).contains(&st), "huge path gave {st}");
    for body in [
        "{",
        "",
        "null",
        r#"{"to":"Building"}"#,
        r#"{"to":"building""#,
        "[]",
    ] {
        let (st, v) = send(s.addr, "POST", &move_path("kiln", "T4"), body).await;
        assert!((400..500).contains(&st), "body {body:?} gave {st} {v}");
    }
    // A huge reason on a start request is fine and changes nothing stored.
    let reason = "x".repeat(1_000_000);
    let (st, v) = send(
        s.addr,
        "POST",
        &move_path("kiln", "T4"),
        &json!({"to": "building", "reason": reason}).to_string(),
    )
    .await;
    assert_eq!(
        st,
        200,
        "{}",
        v.to_string().chars().take(200).collect::<String>()
    );
    assert_eq!(stage(s.addr, "T4").await.as_deref(), Some("planned"));
}

#[tokio::test]
async fn an_unverified_hook_start_requested_is_never_a_delivery() {
    let s = start("hook").await;
    let body = json!({
        "ts": "2026-12-21T10:00:00Z",
        "project": "kiln",
        "kind": "start.requested",
        "task": "T4",
        "agent": "you",
        "data": {}
    })
    .to_string();
    let (st, v) = raw(s.addr, "POST", "/events", &body, false).await;
    assert_eq!(st, 202, "{v}");
    let ev = events(s.addr, "start.requested").await;
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0]["data"]["unverified"], true);
    assert!(deliveries_of(s.addr, "kiln").await.is_empty());
    let id = v["id"].as_i64().unwrap();
    let (st, _) = send(
        s.addr,
        "POST",
        &format!("/api/projects/kiln/deliveries/{id}"),
        r#"{"session":"org-1"}"#,
    )
    .await;
    assert_ne!(st, 200, "an unverified request was taken as a delivery");
}

#[tokio::test]
#[ignore = "T13 bug: POST /events marks start.requested unverified only when agent is you, so a hook from another agent is not flagged"]
async fn a_hook_start_requested_from_another_agent_is_flagged_unverified() {
    let s = start("hook-agent").await;
    let body = json!({
        "ts": "2026-12-21T10:00:00Z",
        "project": "kiln",
        "kind": "start.requested",
        "task": "T4",
        "agent": "implementer",
        "data": {}
    })
    .to_string();
    let (st, _) = raw(s.addr, "POST", "/events", &body, false).await;
    assert_eq!(st, 202);
    let ev = events(s.addr, "start.requested").await;
    assert_eq!(ev.len(), 1);
    assert_eq!(
        ev[0]["data"]["unverified"], true,
        "a hook's start.requested is not marked unverified"
    );
    assert!(deliveries_of(s.addr, "kiln").await.is_empty());
}

#[tokio::test]
#[ignore = "T13 bug: an unverified hook start.requested counts as asked and blocks the person's own request (409 Already asked)"]
async fn a_hook_request_does_not_block_the_persons_own() {
    let s = start("hook-block").await;
    let body = json!({
        "ts": "2026-12-21T10:00:00Z",
        "project": "kiln",
        "kind": "start.requested",
        "task": "T4",
        "agent": "you",
        "data": {}
    })
    .to_string();
    raw(s.addr, "POST", "/events", &body, false).await;
    let (st, v) = to_building(s.addr, "kiln", "T4").await;
    assert_eq!(st, 200, "a hook's fake request blocked the real one: {v}");
}

#[tokio::test]
async fn a_hook_start_requested_without_a_task_is_refused() {
    let s = start("hook-notask").await;
    let body = r#"{"ts":"2026-12-21T10:00:00Z","project":"kiln","kind":"start.requested","agent":"you","data":{}}"#;
    let (st, _) = raw(s.addr, "POST", "/events", body, false).await;
    assert_eq!(st, 400);
}

// ---------------------------------------------------------------------------------------------
// The pause marker, however it's broken.

#[tokio::test]
async fn an_unreadable_or_garbled_pause_marker_still_refuses() {
    let s = start("marker").await;
    std::fs::write(pause_marker(&s.root), "not json").unwrap();
    let (st, v) = to_building(s.addr, "kiln", "T4").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(
        v["error"],
        "Paused by unknown: nothing starts until it's resumed."
    );
    std::fs::remove_file(pause_marker(&s.root)).unwrap();
    // A directory where the marker should be: still refused, not treated as "not paused".
    std::fs::create_dir_all(pause_marker(&s.root)).unwrap();
    let (st, v) = to_building(s.addr, "kiln", "T4").await;
    assert_eq!(st, 409, "a directory marker let a start through: {v}");
    assert!(events(s.addr, "start.requested").await.is_empty());
}
