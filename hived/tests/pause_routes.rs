//! The pause switch over HTTP (T14): `POST /api/projects/{p}/pause` and `/resume` write and
//! remove the `hive-paused` marker in the project's git common dir, send one event each, and
//! the project read shows `paused`. Temp folders only; nothing touches `~/.hive` or port 7473.

use hived::http;
use hived::store::SqliteStore;
use serde_json::Value;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "abad1deaabad1deaabad1deaabad1deaabad1deaabad1deaabad1deaabad1dea";

struct Server {
    addr: SocketAddr,
    root: PathBuf,
}

impl Server {
    fn marker(&self) -> PathBuf {
        self.root.join(".git").join("hive-paused")
    }
}

async fn start(tag: &str) -> Server {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("hived-pause-{tag}-{}-{nanos}", std::process::id()));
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
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .register_project("kiln", &root.to_string_lossy(), "")
        .unwrap();
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, Arc::new(store), TOKEN.into()));
    Server { addr, root }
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

async fn kinds(addr: SocketAddr, kind: &str) -> Vec<Value> {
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

#[tokio::test]
async fn pause_writes_the_marker_sends_one_event_and_shows_in_the_project() {
    let s = start("pause").await;
    let (st, v) = send(s.addr, "GET", "/api/projects/kiln", None, "").await;
    assert_eq!(st, 200);
    assert!(v.get("paused").is_none() || v["paused"].is_null());

    let (st, v) = send(
        s.addr,
        "POST",
        "/api/projects/kiln/pause",
        Some(TOKEN),
        r#"{"by":"panel"}"#,
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["paused"]["by"], "panel");
    let line = std::fs::read_to_string(s.marker()).unwrap();
    let on_disk: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(on_disk["by"], "panel");
    assert!(on_disk["since"].as_str().unwrap().ends_with('Z'));

    // Idempotent: the second call keeps the marker and sends no second event.
    let (st, again) = send(s.addr, "POST", "/api/projects/kiln/pause", Some(TOKEN), "").await;
    assert_eq!(st, 200);
    assert_eq!(again["paused"], v["paused"]);
    assert_eq!(kinds(s.addr, "project.paused").await.len(), 1);

    let (_, p) = send(s.addr, "GET", "/api/projects/kiln", None, "").await;
    assert_eq!(p["paused"]["by"], "panel");
    assert_eq!(p["paused"]["since"], on_disk["since"]);
}

#[tokio::test]
async fn a_marker_made_outside_hived_shows_too() {
    let s = start("outside").await;
    std::fs::write(
        s.marker(),
        "{\"since\":\"2026-12-21T10:00:00Z\",\"by\":\"skill\"}\n",
    )
    .unwrap();
    let (_, p) = send(s.addr, "GET", "/api/projects/kiln", None, "").await;
    assert_eq!(p["paused"]["by"], "skill");
    assert_eq!(p["paused"]["since"], "2026-12-21T10:00:00Z");
}

#[tokio::test]
async fn resume_removes_the_marker_and_is_idempotent() {
    let s = start("resume").await;
    send(s.addr, "POST", "/api/projects/kiln/pause", Some(TOKEN), "").await;
    assert!(s.marker().exists());

    let (st, v) = send(s.addr, "POST", "/api/projects/kiln/resume", Some(TOKEN), "").await;
    assert_eq!(st, 200, "{v}");
    assert!(!s.marker().exists());
    let (st, _) = send(s.addr, "POST", "/api/projects/kiln/resume", Some(TOKEN), "").await;
    assert_eq!(st, 200);
    assert_eq!(kinds(s.addr, "project.resumed").await.len(), 1);

    let (_, p) = send(s.addr, "GET", "/api/projects/kiln", None, "").await;
    assert!(p["paused"].is_null());
}

#[tokio::test]
async fn unknown_project_is_404_and_no_token_is_401() {
    let s = start("guards").await;
    let (st, _) = send(s.addr, "POST", "/api/projects/nope/pause", Some(TOKEN), "").await;
    assert_eq!(st, 404);
    let (st, _) = send(s.addr, "POST", "/api/projects/nope/resume", Some(TOKEN), "").await;
    assert_eq!(st, 404);
    for route in ["pause", "resume"] {
        let (st, _) = send(
            s.addr,
            "POST",
            &format!("/api/projects/kiln/{route}"),
            None,
            "",
        )
        .await;
        assert_eq!(st, 401);
        let (st, _) = send(
            s.addr,
            "POST",
            &format!("/api/projects/kiln/{route}"),
            Some("wrong"),
            "",
        )
        .await;
        assert_eq!(st, 401);
    }
    assert!(!s.marker().exists());
}
