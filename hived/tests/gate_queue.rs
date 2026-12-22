//! T20: the stop gates' queue (src/gate_queue.rs) and its routes. Times are given to the queue
//! directly; servers bind port 0 with an in-memory store, so nothing touches `~/.hive`.

use hived::board;
use hived::gate_queue::{Answer, Check, GateState, Queue};
use hived::http::{self, Guard};
use hived::model::Level;
use hived::store::SqliteStore;
use hived::tools::{ClaimTaskInput, HiveTools};
use hived::upgrade::{Server, this_build};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const LEASE: Duration = Duration::from_secs(30);
const GRACE: Duration = Duration::from_secs(5);

fn check(id: &str, project: &str, state: GateState, since: Option<u64>, max: Value) -> Check {
    serde_json::from_value(json!({
        "id": id, "project": project, "branch": format!("wt/{id}"), "max_parallel": max,
        "state": state, "since": since,
    }))
    .unwrap()
}

fn wait(q: &Queue, id: &str, at: Instant) -> Answer {
    q.check_at(check(id, "kiln", GateState::Waiting, None, json!(1)), at)
}

#[test]
fn one_slot_is_granted_first_come_first_served_across_projects() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    assert!(wait(&q, "a", t).granted);
    let b = q.check_at(check("b", "hive", GateState::Waiting, None, json!(1)), t);
    assert_eq!((b.granted, b.position, b.running), (false, 1, 1));
    assert_eq!(wait(&q, "c", t).position, 2);
    // The one behind never jumps the head, even once the slot is free.
    q.release_at("a", t);
    let c = wait(&q, "c", t);
    assert_eq!((c.granted, c.position), (false, 2));
    let b = q.check_at(check("b", "hive", GateState::Waiting, None, json!(1)), t);
    assert!(b.granted);
    assert_eq!(wait(&q, "c", t).position, 1);
}

#[test]
fn max_parallel_sets_the_slots_and_a_bad_one_means_one() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    let two = |id| q.check_at(check(id, "kiln", GateState::Waiting, None, json!("2")), t);
    assert!(two("a").granted);
    assert!(two("b").granted);
    assert!(!two("c").granted);
    q.release_at("a", t);
    q.release_at("b", t);
    q.release_at("c", t);
    for (i, bad) in [json!(0), json!(""), json!("lots"), json!(-3), Value::Null]
        .into_iter()
        .enumerate()
    {
        let q = Queue::new(LEASE, Duration::ZERO);
        let ask =
            |id: String| q.check_at(check(&id, "kiln", GateState::Waiting, None, bad.clone()), t);
        assert!(ask(format!("a{i}")).granted);
        assert!(!ask(format!("b{i}")).granted, "max_parallel {bad}");
    }
}

#[test]
fn a_gate_not_heard_from_loses_its_slot_or_place() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    assert!(wait(&q, "dead", t).granted);
    assert!(!wait(&q, "gone-waiting", t).granted);
    let later = t + LEASE - Duration::from_secs(1);
    assert!(!wait(&q, "next", later).granted);
    let after = t + LEASE + Duration::from_secs(1);
    assert!(wait(&q, "next", after).granted);
    assert_eq!(q.view_at("kiln", after).len(), 1);
    // And with nobody asking, the view empties by itself.
    assert!(q.view_at("kiln", after + LEASE).is_empty());
}

#[test]
fn a_new_queue_takes_back_running_gates_keeps_places_and_grants_nothing_at_first() {
    let t0 = Instant::now();
    let old = Queue::new(LEASE, Duration::ZERO);
    assert!(wait(&old, "a", t0).granted);
    let b = wait(&old, "b", t0);
    std::thread::sleep(Duration::from_millis(5));
    let c = wait(&old, "c", t0);
    assert!(b.since < c.since);

    let q = Queue::new(LEASE, GRACE);
    let t = Instant::now();
    let rejoin = |id, since, at| {
        q.check_at(
            check(id, "kiln", GateState::Waiting, Some(since), json!(1)),
            at,
        )
    };
    // The later waiter gets there first, and the running gate after both: nothing is granted.
    assert!(!rejoin("c", c.since, t).granted);
    let bb = rejoin("b", b.since, t);
    assert_eq!((bb.granted, bb.position, bb.since), (false, 1, b.since));
    let a = q.check_at(check("a", "kiln", GateState::Running, Some(1), json!(1)), t);
    assert!(a.granted);
    assert_eq!(a.running, 1);
    let late = t + GRACE + Duration::from_secs(1);
    assert!(!rejoin("b", b.since, late).granted, "a still runs");
    q.release_at("a", late);
    assert!(!rejoin("c", c.since, late).granted);
    assert!(rejoin("b", b.since, late).granted);
}

#[test]
fn nothing_is_granted_in_the_first_seconds_even_with_free_slots() {
    let q = Queue::new(LEASE, GRACE);
    let t = Instant::now();
    assert!(!wait(&q, "a", t).granted);
    assert!(wait(&q, "a", t + GRACE).granted);
}

#[test]
fn release_is_final_and_idempotent() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    assert!(wait(&q, "a", t).granted);
    q.release_at("a", t);
    q.release_at("a", t);
    // A heartbeat that was on its way doesn't bring it back.
    let late = q.check_at(check("a", "kiln", GateState::Running, Some(1), json!(1)), t);
    assert!(!late.granted);
    assert!(q.view_at("kiln", t).is_empty());
    assert!(wait(&q, "b", t).granted);
}

async fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    body: &str,
) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}:{}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    let status = raw.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = raw.split_once("\r\n\r\n").unwrap().1;
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

/// A server on port 0 with project `kiln` (T1 claimed on `wt/a`) and the given lease.
async fn serve(lease: Duration) -> SocketAddr {
    let store = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s-agent");
    store.register_project("kiln", "/src/kiln", "").unwrap();
    let board = "# Board: kiln\n\n## T1: Core\n- status: planned\n- files: core/**\n";
    store
        .import_board("kiln", &board::parse(board).unwrap())
        .unwrap();
    store
        .claim_task(ClaimTaskInput {
            id: "T1".into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: "wt/a".into(),
        })
        .unwrap();
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let guard = Guard {
        token: "t".into(),
        port: Some(addr.port()),
    };
    let app = http::router_with(
        Arc::new(store),
        guard,
        Arc::new(Server::new(this_build())),
        Arc::new(Queue::new(lease, Duration::ZERO)),
    );
    tokio::spawn(async move { axum::serve(listener, app).await });
    addr
}

fn ask(id: &str) -> String {
    json!({"id": id, "project": "kiln", "branch": format!("wt/{id}"), "max_parallel": "1",
           "agent": "implementer", "state": "waiting", "since": null})
    .to_string()
}

#[tokio::test]
async fn the_routes_need_no_token_but_check_host_and_show_gates_on_their_task() {
    let addr = serve(LEASE).await;
    let project = || async {
        request(addr, "GET", "/api/projects/kiln", "localhost", "")
            .await
            .1
    };
    assert!(project().await.get("gates").is_none());

    let (st, a) = request(addr, "POST", "/gate", "127.0.0.1", &ask("a")).await;
    assert_eq!((st, a["granted"].as_bool()), (200, Some(true)));
    let (_, b) = request(addr, "POST", "/gate", "localhost", &ask("b")).await;
    assert_eq!(
        (b["granted"].as_bool(), b["position"].as_u64()),
        (Some(false), Some(1))
    );
    assert_eq!(
        project().await["gates"],
        json!([
            {"branch": "wt/a", "agent": "implementer", "state": "running", "position": 0, "task": "T1"},
            {"branch": "wt/b", "agent": "implementer", "state": "waiting", "position": 1},
        ])
    );
    for id in ["a", "b"] {
        let body = json!({ "id": id }).to_string();
        let (st, _) = request(addr, "POST", "/gate/release", "localhost", &body).await;
        assert_eq!(st, 200);
    }
    assert!(project().await.get("gates").is_none());

    let (st, _) = request(addr, "POST", "/gate", "evil.example", &ask("c")).await;
    assert_eq!(st, 421);
    let (st, _) = request(addr, "POST", "/gate", "localhost", "{}").await;
    assert_eq!(st, 400);
}

/// Reads the stream until `done` holds for all read so far.
async fn read_until(s: &mut TcpStream, seen: &mut String, done: impl Fn(&str) -> bool) {
    let mut buf = [0u8; 1024];
    while !done(seen) {
        let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut buf))
            .await
            .expect("the stream said nothing")
            .unwrap();
        assert!(n > 0, "stream closed: {seen}");
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
}

#[tokio::test]
async fn the_stream_says_when_the_gates_change_without_an_event_id() {
    let addr = serve(Duration::from_secs(2)).await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET /api/projects/kiln/stream HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
        addr.port()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut seen = String::new();
    read_until(&mut s, &mut seen, |t| t.contains("\r\n\r\n")).await;
    let notes = |t: &str| t.matches("event: gate").count();

    request(addr, "POST", "/gate", "localhost", &ask("a")).await;
    read_until(&mut s, &mut seen, |t| notes(t) == 1).await;
    assert!(seen.contains(r#"data: {"kind":"gate.queue"}"#), "{seen}");
    // Nothing else happens: the lease runs out and that is said too.
    read_until(&mut s, &mut seen, |t| notes(t) == 2).await;
    assert!(!seen.contains("\nid:"), "{seen}");
}
