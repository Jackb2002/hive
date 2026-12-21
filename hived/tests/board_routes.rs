//! T24 board routes over HTTP, on a real `SqliteStore` (in memory): add, edit and remove
//! tasks and the rules, with the token and the error codes.
//! Servers bind 127.0.0.1 port 0 with a fixed token (`serve_with`): nothing touches
//! `~/.hive` or port 7473.

use hived::http;
use hived::store::SqliteStore;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface";

async fn start() -> SocketAddr {
    let store = SqliteStore::open_in_memory().unwrap();
    store.register_project("kiln", "/src/kiln", "").unwrap();
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, Arc::new(store), TOKEN.into()));
    addr
}

/// One request; `(status, JSON body)`.
async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: bool,
    body: Value,
) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let token = if token {
        format!("X-Hive-Token: {TOKEN}\r\n")
    } else {
        String::new()
    };
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n{token}\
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

#[tokio::test]
async fn tasks_are_added_edited_and_removed_over_http() {
    let addr = start().await;
    let (st, v) = send(
        addr,
        "POST",
        "/api/projects/kiln/tasks",
        true,
        json!({"title": "Core", "files": ["core/**"], "done_when": ["builds"]}),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        (v["id"].as_str(), v["stage"].as_str()),
        (Some("T1"), Some("planned"))
    );
    let (st, v) = send(
        addr,
        "POST",
        "/api/projects/kiln/tasks",
        true,
        json!({"title": "App", "depends": ["T1"], "role": "designer", "stage": "backlog"}),
    )
    .await;
    assert_eq!(
        (st, v["id"].as_str(), v["role"].as_str()),
        (200, Some("T2"), Some("designer"))
    );

    let (st, v) = send(
        addr,
        "PATCH",
        "/api/projects/kiln/tasks/T2",
        true,
        json!({"title": "App shell", "done_when": ["opens"]}),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["title"], "App shell");
    assert_eq!(v["done_when"][0]["text"], "opens");

    // T1 has a dependent: 409. T2 goes.
    let (st, v) = send(
        addr,
        "DELETE",
        "/api/projects/kiln/tasks/T1",
        true,
        Value::Null,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(v["error"], "can't remove T1: T2 depend on it");
    let (st, v) = send(
        addr,
        "DELETE",
        "/api/projects/kiln/tasks/T2",
        true,
        Value::Null,
    )
    .await;
    assert_eq!((st, v["id"].as_str()), (200, Some("T2")));

    let (_, p) = send(addr, "GET", "/api/projects/kiln", false, Value::Null).await;
    let kinds: Vec<&str> = p["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["task.added", "task.added", "task.edited", "task.removed"]
    );
    assert!(
        p["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["agent"] == "you")
    );
    assert_eq!(p["tasks"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn board_routes_need_the_token_and_say_what_is_wrong() {
    let addr = start().await;
    let (st, _) = send(
        addr,
        "POST",
        "/api/projects/kiln/tasks",
        false,
        json!({"title": "x"}),
    )
    .await;
    assert_eq!(st, 401);
    let (st, _) = send(
        addr,
        "PUT",
        "/api/projects/kiln/rules",
        false,
        json!({"rules": []}),
    )
    .await;
    assert_eq!(st, 401);
    let (st, _) = send(
        addr,
        "DELETE",
        "/api/projects/kiln/tasks/T1",
        false,
        Value::Null,
    )
    .await;
    assert_eq!(st, 401);
    let (st, v) = send(
        addr,
        "POST",
        "/api/projects/kiln/tasks",
        true,
        json!({"title": ""}),
    )
    .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (400, Some("a task needs a title"))
    );
    let (st, _) = send(
        addr,
        "POST",
        "/api/projects/kiln/tasks",
        true,
        json!({"title": "x", "role": "boss"}),
    )
    .await;
    assert_eq!(st, 400);
    let (st, _) = send(
        addr,
        "PATCH",
        "/api/projects/kiln/tasks/T9",
        true,
        json!({"title": "y"}),
    )
    .await;
    assert_eq!(st, 404);
    let (st, _) = send(
        addr,
        "POST",
        "/api/projects/nope/tasks",
        true,
        json!({"title": "x"}),
    )
    .await;
    assert_eq!(st, 404);
    let (st, _) = send(addr, "GET", "/api/projects/nope/rules", false, Value::Null).await;
    assert_eq!(st, 404);
}

#[tokio::test]
async fn rules_are_read_and_replaced_over_http() {
    let addr = start().await;
    let (st, v) = send(addr, "GET", "/api/projects/kiln/rules", false, Value::Null).await;
    assert_eq!((st, v), (200, json!({"intro": "", "rules": []})));
    let (st, v) = send(
        addr,
        "PUT",
        "/api/projects/kiln/rules",
        true,
        json!({"rules": ["One task per crate.", ""], "intro": "kiln"}),
    )
    .await;
    assert_eq!(
        (st, v.clone()),
        (
            200,
            json!({"intro": "kiln", "rules": ["One task per crate."]})
        )
    );
    let (_, got) = send(addr, "GET", "/api/projects/kiln/rules", false, Value::Null).await;
    assert_eq!(got, v);
    let (_, p) = send(addr, "GET", "/api/projects/kiln", false, Value::Null).await;
    assert_eq!(p["rules"], v);
    assert_eq!(p["events"][0]["kind"], "rules.changed");
}
