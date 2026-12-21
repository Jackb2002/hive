//! v2 write routes and the events route over HTTP, on a real `SqliteStore` (in memory):
//! the Host check, the token, move, tick, release, approve, answer and event filters.
//! Servers bind 127.0.0.1 port 0 with a fixed token (`serve_with`): nothing touches
//! `~/.hive` or port 7473.

use hived::board;
use hived::http;
use hived::model::Level;
use hived::store::SqliteStore;
use hived::tools::{AskInput, ClaimTaskInput, HiveTools};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface";

const BOARD: &str = "\
# Board: kiln

## T1: Core
- status: planned
- files: core/**

## T2: Clipboard
- status: review
- files: clip/**
- done-when:
  - [ ] Manual check: paste works
  - [ ] tests pass

## T3: Docs
- status: backlog
- files: docs/**
";

struct Server {
    addr: SocketAddr,
    store: Arc<SqliteStore>,
}

async fn start() -> Server {
    let store = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s-agent");
    store.register_project("kiln", "/src/kiln", "").unwrap();
    store
        .import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    let store = Arc::new(store);
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, store.clone(), TOKEN.into()));
    Server { addr, store }
}

struct Reply {
    status: u16,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
    fn error(&self) -> String {
        self.json()["error"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }
}

/// One HTTP/1.1 request with `Host: 127.0.0.1:<port>` unless `host` is given.
async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    host: Option<&str>,
    token: Option<&str>,
    body: &str,
) -> Reply {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let host = host.map_or_else(|| format!("127.0.0.1:{}", addr.port()), String::from);
    let token = token.map_or(String::new(), |t| format!("X-Hive-Token: {t}\r\n"));
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{token}\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    Reply {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        body: body.to_string(),
    }
}

async fn get(addr: SocketAddr, path: &str) -> Reply {
    send(addr, "GET", path, None, None, "").await
}

/// A write with the right token.
async fn post(addr: SocketAddr, path: &str, body: Value) -> Reply {
    send(addr, "POST", path, None, Some(TOKEN), &body.to_string()).await
}

fn task(p: &Value, id: &str) -> Value {
    p["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .cloned()
        .unwrap()
}

async fn state(addr: SocketAddr) -> Value {
    let r = get(addr, "/api/projects/kiln").await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

/// Every event the project has, oldest first.
async fn all_events(addr: SocketAddr) -> Vec<Value> {
    let r = get(addr, "/api/projects/kiln/events?limit=1000").await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json().as_array().unwrap().clone()
}

// ---------- safety ----------

#[tokio::test]
async fn foreign_hosts_are_refused_on_every_route() {
    let s = start().await;
    let port = s.addr.port();
    for host in [
        "evil.example".to_string(),
        format!("evil.example:{port}"),
        format!("localhost:{}", port.wrapping_add(1)),
        format!("127.0.0.1.nip.io:{port}"),
    ] {
        for (method, path) in [
            ("GET", "/"),
            ("GET", "/api/projects"),
            ("GET", "/api/presets"),
            ("POST", "/events"),
            ("POST", "/api/projects/kiln/tasks/T3/move"),
        ] {
            let r = send(s.addr, method, path, Some(&host), Some(TOKEN), "{}").await;
            assert_eq!(
                r.status, 421,
                "{method} {path} with Host {host}: {}",
                r.body
            );
            assert!(r.error().contains("127.0.0.1 or localhost"), "{}", r.body);
        }
    }
    for host in [format!("127.0.0.1:{port}"), format!("localhost:{port}")] {
        let r = send(s.addr, "GET", "/api/projects", Some(&host), None, "").await;
        assert_eq!(r.status, 200, "Host {host}");
    }
}

#[tokio::test]
async fn write_routes_need_the_token() {
    let s = start().await;
    let routes = [
        (
            "POST",
            "/api/projects/kiln/tasks/T3/move",
            r#"{"to":"spec"}"#,
        ),
        ("POST", "/api/projects/kiln/tasks/T2/tick", r#"{"item":1}"#),
        ("POST", "/api/projects/kiln/tasks/T1/release", ""),
        ("POST", "/api/projects/kiln/tasks/T2/approve", "{}"),
        (
            "POST",
            "/api/projects/kiln/questions/Q1/answer",
            r#"{"text":"x"}"#,
        ),
        (
            "PUT",
            "/api/projects/kiln/settings",
            r#"{"values":{},"etag":""}"#,
        ),
        // Checked before the project is looked up.
        (
            "POST",
            "/api/projects/nope/tasks/T3/move",
            r#"{"to":"spec"}"#,
        ),
    ];
    for (method, path, body) in routes {
        let r = send(s.addr, method, path, None, None, body).await;
        assert_eq!(r.status, 401, "{method} {path} without token: {}", r.body);
        assert!(r.error().contains("X-Hive-Token"), "{}", r.body);
        let wrong = TOKEN.replace('f', "0");
        let r = send(s.addr, method, path, None, Some(&wrong), body).await;
        assert_eq!(r.status, 401, "{method} {path} wrong token: {}", r.body);
        assert_eq!(r.error(), "wrong X-Hive-Token");
    }
    // Nothing moved.
    assert_eq!(task(&state(s.addr).await, "T3")["stage"], "backlog");
    // Reads and hooks need no token.
    assert_eq!(get(s.addr, "/api/projects/kiln/events").await.status, 200);
    let hook = json!({"ts": "2026-12-21T10:42:07Z", "project": "kiln", "kind": "session.start"});
    let r = send(s.addr, "POST", "/events", None, None, &hook.to_string()).await;
    assert_eq!(r.status, 202, "{}", r.body);
}

#[tokio::test]
async fn dashboard_carries_the_token() {
    let s = start().await;
    let r = get(s.addr, "/").await;
    assert_eq!(r.status, 200);
    assert!(
        r.body
            .contains(&format!(r#"<meta name="hive-token" content="{TOKEN}">"#)),
        "{}",
        &r.body[..r.body.len().min(600)]
    );
    assert!(r.body.contains("/assets/dashboard.js"));
}

// ---------- actions ----------

#[tokio::test]
async fn move_task_as_you() {
    let s = start().await;
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T3/move",
        json!({"to": "spec", "reason": "go"}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["stage"], "spec");
    assert_eq!(r.json()["approved"], false);
    let last = all_events(s.addr).await.pop().unwrap();
    assert_eq!(last["kind"], "task.stage");
    assert_eq!(last["agent"], "you");
    assert!(
        last.get("session").is_none() && last.get("level").is_none(),
        "{last}"
    );
    assert_eq!(
        last["data"],
        json!({"from": "backlog", "to": "spec", "reason": "go"})
    );

    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T3/move",
        json!({"to": "done"}),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(r.error().contains("can't move T3"), "{}", r.body);
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T3/move",
        json!({"to": "sideways"}),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = post(s.addr, "/api/projects/kiln/tasks/T3/move", json!({})).await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = send(
        s.addr,
        "POST",
        "/api/projects/kiln/tasks/T3/move",
        None,
        Some(TOKEN),
        "{nope",
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T9/move",
        json!({"to": "spec"}),
    )
    .await;
    assert_eq!(
        (r.status, r.error()),
        (404, "no task T9 in this project".into())
    );
    let r = post(
        s.addr,
        "/api/projects/nope/tasks/T3/move",
        json!({"to": "spec"}),
    )
    .await;
    assert_eq!((r.status, r.error()), (404, "no project nope".into()));
    // Planned → building needs a claim: the route asks the organiser to start it instead (T13).
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T1/move",
        json!({"to": "building"}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["requested"], true);
    assert_eq!(r.json()["task"]["stage"], "planned");
}

#[tokio::test]
async fn tick_as_you() {
    let s = start().await;
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T2/tick",
        json!({"item": 1}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["done_when"][0]["done"], true);
    let last = all_events(s.addr).await.pop().unwrap();
    assert_eq!(
        (last["kind"].clone(), last["agent"].clone()),
        (json!("task.tick"), json!("you"))
    );
    assert_eq!(last["data"]["item"], 1);

    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T2/tick",
        json!({"item": 1, "done": false}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["done_when"][0]["done"], false);

    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T2/tick",
        json!({"item": 9}),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(r.error().contains("no done-when item 9"), "{}", r.body);
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T2/tick",
        json!({"item": "one"}),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T9/tick",
        json!({"item": 1}),
    )
    .await;
    assert_eq!(r.status, 404, "{}", r.body);
}

#[tokio::test]
async fn release_as_you() {
    let s = start().await;
    s.store
        .claim_task(ClaimTaskInput {
            id: "T1".into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: "wt/t1".into(),
        })
        .unwrap();
    let r = post(s.addr, "/api/projects/kiln/tasks/T1/release", json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["stage"], "planned");
    assert!(r.json()["claim"].is_null());
    let evs = all_events(s.addr).await;
    let release = evs.iter().find(|e| e["kind"] == "task.release").unwrap();
    assert_eq!(release["agent"], "you");
    assert_eq!(release["branch"], "wt/t1");
    assert!(release.get("session").is_none(), "{release}");

    // No body at all is fine too; now it isn't claimed.
    let r = send(
        s.addr,
        "POST",
        "/api/projects/kiln/tasks/T1/release",
        None,
        Some(TOKEN),
        "",
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.error(), "T1 is not claimed");
    let r = post(s.addr, "/api/projects/kiln/tasks/T9/release", json!({})).await;
    assert_eq!(r.status, 404, "{}", r.body);
}

#[tokio::test]
async fn approve_a_merge() {
    let s = start().await;
    let url = "/api/projects/kiln/tasks/T2/approve";
    // Not in needs-you yet.
    let r = post(s.addr, url, json!({})).await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(r.error().contains("`review`"), "{}", r.body);

    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T2/move",
        json!({"to": "needs-you", "reason": "merge"}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["approved"], false);

    let r = post(s.addr, url, json!({"note": "looks good"})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["approved"], true);
    assert_eq!(r.json()["stage"], "needs-you");
    assert_eq!(task(&state(s.addr).await, "T2")["approved"], true);
    let last = all_events(s.addr).await.pop().unwrap();
    assert_eq!(last["kind"], "merge.approved");
    assert_eq!(last["task"], "T2");
    assert_eq!(last["agent"], "you");
    assert_eq!(last["data"], json!({"note": "looks good"}));

    let r = post(s.addr, url, json!({})).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.error(), "T2 is already approved");

    // Leaving needs-you clears it; coming back needs a new approval.
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T2/move",
        json!({"to": "review"}),
    )
    .await;
    assert_eq!(r.json()["approved"], false);
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T2/move",
        json!({"to": "needs-you"}),
    )
    .await;
    assert_eq!(r.json()["approved"], false);
    let r = send(s.addr, "POST", url, None, Some(TOKEN), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["approved"], true);
    let last = all_events(s.addr).await.pop().unwrap();
    assert!(last.get("data").is_none(), "no note: {last}");

    let r = post(s.addr, "/api/projects/kiln/tasks/T9/approve", json!({})).await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = post(s.addr, "/api/projects/nope/tasks/T2/approve", json!({})).await;
    assert_eq!(r.status, 404, "{}", r.body);
}

#[tokio::test]
async fn answer_a_question() {
    let s = start().await;
    s.store
        .ask(AskInput {
            question: "Which clipboard crate?".into(),
            task: Some("T2".into()),
            about: None,
            context: None,
        })
        .unwrap();
    let url = "/api/projects/kiln/questions/Q1/answer";
    let r = post(s.addr, url, json!({"text": "   "})).await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = post(s.addr, url, json!({})).await;
    assert_eq!(r.status, 400, "{}", r.body);

    let r = post(s.addr, url, json!({"text": "arboard"})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["status"], "answered");
    assert_eq!(r.json()["answer"], "arboard");
    let last = all_events(s.addr).await.pop().unwrap();
    assert_eq!(last["kind"], "question.answered");
    assert_eq!(last["agent"], "you");
    assert!(last.get("session").is_none(), "{last}");

    let r = post(s.addr, url, json!({"text": "again"})).await;
    assert_eq!(r.status, 409, "{}", r.body);
    let r = post(
        s.addr,
        "/api/projects/kiln/questions/Q7/answer",
        json!({"text": "x"}),
    )
    .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = post(
        s.addr,
        "/api/projects/nope/questions/Q1/answer",
        json!({"text": "x"}),
    )
    .await;
    assert_eq!(r.status, 404, "{}", r.body);
}

// ---------- events ----------

#[tokio::test]
async fn events_filters_and_limits() {
    let s = start().await;
    for _ in 0..3 {
        post(
            s.addr,
            "/api/projects/kiln/tasks/T2/tick",
            json!({"item": 2}),
        )
        .await;
    }
    post(
        s.addr,
        "/api/projects/kiln/tasks/T3/move",
        json!({"to": "spec"}),
    )
    .await;
    let hook = |i: usize| {
        json!({"ts": "2026-12-21T10:42:07Z", "project": "kiln", "kind": "tool.use",
               "task": "T1", "data": {"tool": format!("Bash{i}")}})
        .to_string()
    };
    for i in 0..250 {
        send(s.addr, "POST", "/events", None, None, &hook(i)).await;
    }
    let all = all_events(s.addr).await;
    assert_eq!(all.len(), 254);
    let ids: Vec<i64> = all.iter().map(|e| e["id"].as_i64().unwrap()).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "oldest first");

    let ev = |q: &'static str| async move {
        get(s.addr, &format!("/api/projects/kiln/events{q}")).await
    };
    // Default limit 200.
    assert_eq!(ev("").await.json().as_array().unwrap().len(), 200);
    // Asking for more than 1000 gives at most 1000 (here: all of them).
    assert_eq!(
        ev("?limit=5000").await.json().as_array().unwrap().len(),
        254
    );
    assert_eq!(ev("?limit=2").await.json().as_array().unwrap().len(), 2);

    let t2 = ev("?task=T2").await.json();
    assert_eq!(t2.as_array().unwrap().len(), 3);
    assert!(t2.as_array().unwrap().iter().all(|e| e["task"] == "T2"));

    let stage = ev("?kind=task.stage").await.json();
    assert_eq!(stage.as_array().unwrap().len(), 1);
    assert_eq!(stage[0]["task"], "T3");
    let two = ev("?kind=task.stage,task.tick").await.json();
    assert_eq!(two.as_array().unwrap().len(), 4);

    let after = ids[1];
    let later = get(
        s.addr,
        &format!("/api/projects/kiln/events?after={after}&limit=3"),
    )
    .await
    .json();
    let got: Vec<i64> = later
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_i64().unwrap())
        .collect();
    assert_eq!(got, ids[2..5]);
    let mixed = ev("?task=T1&kind=tool.use&limit=5").await.json();
    assert_eq!(mixed.as_array().unwrap().len(), 5);
    assert_eq!(mixed[0]["data"]["tool"], "Bash0");

    for bad in ["?kind=task.moved", "?limit=0", "?limit=lots", "?after=x"] {
        let r = ev(bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    let r = get(s.addr, "/api/projects/nope/events").await;
    assert_eq!((r.status, r.error()), (404, "no project nope".into()));
}
