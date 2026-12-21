//! T13: dropping a planned card on Building asks the organiser to start it. The move route
//! records `start.requested` instead of moving, checks the task can start, and the request is
//! a pending T17 action for the organiser until the task is claimed. Servers bind port 0 with
//! a fixed token and a temp git folder (for the pause marker): nothing touches `~/.hive`.

use hived::board;
use hived::http;
use hived::model::Level;
use hived::store::SqliteStore;
use hived::tools::{ClaimTaskInput, HiveTools};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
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

async fn start(tag: &str) -> Server {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("hived-start-{tag}-{}-{nanos}", std::process::id()));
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
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, store.clone(), TOKEN.into()));
    Server { addr, root, store }
}

async fn send(addr: SocketAddr, method: &str, path: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\
         X-Hive-Token: {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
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

async fn to_building(s: &Server, id: &str) -> (u16, Value) {
    send(
        s.addr,
        "POST",
        &format!("/api/projects/kiln/tasks/{id}/move"),
        &json!({"to": "building"}).to_string(),
    )
    .await
}

async fn events(s: &Server, kind: &str) -> Vec<Value> {
    let (st, v) = send(
        s.addr,
        "GET",
        &format!("/api/projects/kiln/events?kind={kind}"),
        "",
    )
    .await;
    assert_eq!(st, 200);
    v.as_array().unwrap().clone()
}

async fn stage(s: &Server, id: &str) -> String {
    let (_, p) = send(s.addr, "GET", "/api/projects/kiln", "").await;
    p["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .unwrap()["stage"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn deliveries(s: &Server) -> Vec<Value> {
    let (st, v) = send(s.addr, "GET", "/api/projects/kiln/deliveries", "").await;
    assert_eq!(st, 200);
    v.as_array().unwrap().clone()
}

fn claim(s: &Server, id: &str) {
    s.store
        .claim_task(ClaimTaskInput {
            id: id.into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: format!("wt/{id}"),
        })
        .unwrap();
}

#[tokio::test]
async fn a_ready_planned_task_records_start_requested_and_stays_planned() {
    let s = start("ok").await;
    let (st, v) = to_building(&s, "T4").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["requested"], true);
    assert_eq!(stage(&s, "T4").await, "planned");
    let ev = events(&s, "start.requested").await;
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0]["task"], "T4");
    assert_eq!(ev[0]["agent"], "you");
    assert!(events(&s, "task.stage").await.is_empty());
}

#[tokio::test]
async fn it_is_one_pending_action_for_the_organiser_taken_exactly_once() {
    let s = start("deliver").await;
    to_building(&s, "T4").await;
    let d = deliveries(&s).await;
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0]["kind"], "start.requested");
    assert_eq!(d[0]["to"]["organiser"], true);
    assert_eq!(
        d[0]["text"],
        "The person asked to start T4: run `/hive:organise start T4`."
    );
    let path = format!("/api/projects/kiln/deliveries/{}", d[0]["event"]);
    let (st, _) = send(s.addr, "POST", &path, r#"{"session":"org-1"}"#).await;
    assert_eq!(st, 200);
    let (st, _) = send(s.addr, "POST", &path, r#"{"session":"org-2"}"#).await;
    assert_eq!(st, 409);
    assert!(deliveries(&s).await.is_empty());
    assert_eq!(events(&s, "action.delivered").await.len(), 1);
}

#[tokio::test]
async fn asking_twice_is_refused_until_the_task_is_claimed() {
    let s = start("twice").await;
    to_building(&s, "T4").await;
    let (st, v) = to_building(&s, "T4").await;
    assert_eq!(st, 409);
    assert_eq!(v["error"], "Already asked to start T4.");
    assert_eq!(events(&s, "start.requested").await.len(), 1);
}

#[tokio::test]
async fn claiming_clears_the_request() {
    let s = start("claimed").await;
    to_building(&s, "T4").await;
    claim(&s, "T4");
    assert_eq!(stage(&s, "T4").await, "building");
    assert!(
        deliveries(&s).await.is_empty(),
        "a claimed task's request is no longer pending"
    );
    // Released again: a new request is accepted (the old one is older than the claim).
    send(s.addr, "POST", "/api/projects/kiln/tasks/T4/release", "{}").await;
    let (st, _) = to_building(&s, "T4").await;
    assert_eq!(st, 200);
    let starts: Vec<_> = deliveries(&s)
        .await
        .into_iter()
        .filter(|d| d["kind"] == "start.requested")
        .collect();
    assert_eq!(starts.len(), 1);
}

#[tokio::test]
async fn a_task_waiting_on_a_dependency_is_refused_with_who() {
    let s = start("deps").await;
    let (st, v) = to_building(&s, "T2").await;
    assert_eq!(st, 409);
    assert_eq!(v["error"], "T2 can't start: waiting for T1.");
    assert!(events(&s, "start.requested").await.is_empty());
}

#[tokio::test]
async fn overlapping_files_with_a_running_task_are_refused_with_who_and_which() {
    let s = start("overlap").await;
    claim(&s, "T1");
    let (st, v) = to_building(&s, "T3").await;
    assert_eq!(st, 409);
    assert_eq!(
        v["error"],
        "T3 can't start: it changes files T1 is using (core/**)."
    );
    assert!(events(&s, "start.requested").await.is_empty());
}

#[tokio::test]
async fn a_paused_project_refuses_with_the_pause_text() {
    let s = start("paused").await;
    std::fs::write(
        s.root.join(".git").join("hive-paused"),
        r#"{"since":"2026-12-21T10:00:00Z","by":"dashboard"}"#,
    )
    .unwrap();
    let (st, v) = to_building(&s, "T4").await;
    assert_eq!(st, 409);
    assert_eq!(
        v["error"],
        "Paused by dashboard since 2026-12-21T10:00:00Z: nothing starts until it's resumed."
    );
    assert!(events(&s, "start.requested").await.is_empty());
    std::fs::remove_file(s.root.join(".git").join("hive-paused")).unwrap();
    assert_eq!(to_building(&s, "T4").await.0, 200);
}

#[tokio::test]
async fn other_moves_are_unchanged() {
    let s = start("other").await;
    // review -> building still moves (a send-back), spec -> planned too.
    let (st, v) = to_building(&s, "T5").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["stage"], "building");
    let (st, _) = send(
        s.addr,
        "POST",
        "/api/projects/kiln/tasks/T6/move",
        r#"{"to":"planned"}"#,
    )
    .await;
    assert_eq!(st, 200);
    assert!(events(&s, "start.requested").await.is_empty());
    // A task that isn't planned and can't go there is the usual refusal.
    let (st, _) = send(
        s.addr,
        "POST",
        "/api/projects/kiln/tasks/T4/move",
        r#"{"to":"done"}"#,
    )
    .await;
    assert_eq!(st, 400);
}

/// The dashboard keeps a copy of `Stage::can_move_to` (without blocked and done as a source);
/// the page and hived must agree on which columns light up.
#[test]
fn the_dashboards_move_table_is_hiveds() {
    use hived::model::Stage;
    let js = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/dashboard.js"))
        .unwrap();
    let line = js
        .lines()
        .find(|l| l.starts_with("const CAN_MOVE = "))
        .expect("CAN_MOVE line");
    let table: Value = serde_json::from_str(
        line.trim_start_matches("const CAN_MOVE = ")
            .trim_end_matches(';'),
    )
    .unwrap();
    let stages: Vec<Stage> = [
        "backlog",
        "spec",
        "planned",
        "building",
        "verifying",
        "review",
        "needs-you",
        "done",
        "blocked",
    ]
    .iter()
    .map(|s| s.parse().unwrap())
    .collect();
    for from in &stages {
        let listed: Vec<&str> = table[from.as_str()]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap()).collect())
            .unwrap_or_default();
        let want: Vec<&str> = stages
            .iter()
            .filter(|to| **to != Stage::Blocked && from.can_move_to(**to))
            .map(|to| to.as_str())
            .collect();
        assert_eq!(listed, want, "from {from}");
    }
}

async fn requested_of(s: &Server, id: &str) -> Value {
    let (_, p) = send(s.addr, "GET", "/api/projects/kiln", "").await;
    p["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .unwrap()["start_requested"]
        .clone()
}

#[tokio::test]
async fn the_project_shows_the_open_request_even_when_busy_pushes_it_out_of_the_recent_events() {
    let s = start("window").await;
    assert!(requested_of(&s, "T4").await.is_null());
    to_building(&s, "T4").await;
    assert!(requested_of(&s, "T4").await.is_string());
    for i in 0..120 {
        let body = json!({"ts": "2026-12-21T10:00:00Z", "project": "kiln", "kind": "tool.use",
                          "task": "T4", "data": {"tool": format!("t{i}")}})
        .to_string();
        assert_eq!(send(s.addr, "POST", "/events", &body).await.0, 202);
    }
    let (_, p) = send(s.addr, "GET", "/api/projects/kiln", "").await;
    assert!(
        !p["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "start.requested"),
        "the request is still in the recent events"
    );
    assert!(requested_of(&s, "T4").await.is_string());
    claim(&s, "T4");
    assert!(requested_of(&s, "T4").await.is_null());
}

#[tokio::test]
async fn leaving_planned_answers_the_request() {
    let s = start("left").await;
    to_building(&s, "T4").await;
    let (st, _) = send(
        s.addr,
        "POST",
        "/api/projects/kiln/tasks/T4/move",
        r#"{"to":"blocked","reason":"later"}"#,
    )
    .await;
    assert_eq!(st, 200);
    assert!(requested_of(&s, "T4").await.is_null());
    assert!(
        deliveries(&s)
            .await
            .iter()
            .all(|d| d["kind"] != "start.requested")
    );
}
