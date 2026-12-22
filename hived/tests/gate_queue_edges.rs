//! T20 edge cases for the stop gates' queue (src/gate_queue.rs) and its routes. Written to try to
//! break the queue: late heartbeats, rubbish `since` values, malformed bodies, odd names, huge
//! input and concurrent use. Times are given to the queue directly; servers bind port 0 with an
//! in-memory store, so nothing touches `~/.hive`.

use hived::gate_queue::{Answer, Check, GateState, Queue};
use hived::http::{self, Guard};
use hived::store::SqliteStore;
use hived::upgrade::{Server, this_build};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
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

fn waiting(q: &Queue, id: &str, at: Instant) -> Answer {
    q.check_at(check(id, "kiln", GateState::Waiting, None, json!(1)), at)
}

fn running(q: &Queue, id: &str, at: Instant) -> Answer {
    q.check_at(check(id, "kiln", GateState::Running, None, json!(1)), at)
}

// ---- Queue: heartbeats that arrive late ----

/// A gate that stalled past its lease and comes back is still running its checks, so it counts
/// again, even beside the one that got its slot: nobody else starts until both are done.
#[test]
fn a_stalled_gate_that_comes_back_counts_until_it_is_done() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    assert!(running(&q, "a", t).granted);
    let later = t + LEASE + Duration::from_secs(1);
    assert!(waiting(&q, "b", later).granted, "b gets the freed slot");
    assert_eq!(running(&q, "a", later).running, 2);
    assert!(!waiting(&q, "c", later).granted);
    q.release_at("b", later);
    assert!(!waiting(&q, "c", later).granted, "a still runs");
    q.release_at("a", later);
    assert!(waiting(&q, "c", later).granted);
}

/// The machine slept: every lease ran out. Whoever asks first after waking, the running gate gets
/// the grace period to check in and keep its slot.
#[test]
fn after_a_sleep_the_running_gate_keeps_its_slot() {
    let q = Queue::new(LEASE, GRACE);
    let t = Instant::now() + GRACE;
    assert!(waiting(&q, "a", t).granted);
    assert!(!waiting(&q, "b", t).granted);
    let woke = t + Duration::from_secs(3600);
    assert!(q.view_at("kiln", woke).is_empty());
    assert!(
        !waiting(&q, "b", woke).granted,
        "b must wait for a to check in"
    );
    let a = running(&q, "a", woke + Duration::from_secs(2));
    assert_eq!((a.granted, a.running), (true, 1));
    assert!(!waiting(&q, "b", woke + GRACE + GRACE).granted);
    // A gate that really died: its slot is free once the grace is over.
    let dead = woke + LEASE + LEASE;
    assert!(!waiting(&q, "b", dead).granted);
    assert!(waiting(&q, "b", dead + GRACE).granted);
}

/// Within the lease a late heartbeat of a released gate is ignored: granted false, place 0.
#[test]
fn a_heartbeat_after_release_within_the_lease_is_ignored() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    assert!(running(&q, "a", t).granted);
    q.release_at("a", t);
    let late = running(&q, "a", t + Duration::from_secs(2));
    assert_eq!((late.granted, late.position), (false, 0));
    assert!(waiting(&q, "b", t + Duration::from_secs(2)).granted);
}

/// A waiter that is heard again keeps its lease: it never drops out while it is checking in.
#[test]
fn a_waiter_checking_in_every_2s_keeps_its_place_far_past_the_lease() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    assert!(running(&q, "holder", t).granted);
    assert_eq!(waiting(&q, "w", t).position, 1);
    // Both check in every 2 s for two minutes: four lease lengths.
    for i in 1..=60u64 {
        let at = t + Duration::from_secs(2 * i);
        let h = running(&q, "holder", at);
        assert!(h.granted, "holder lost its slot at {}s: {h:?}", 2 * i);
        let w = waiting(&q, "w", at);
        assert_eq!(w.position, 1, "w lost its place at {}s: {w:?}", 2 * i);
    }
}

// ---- Queue: the first seconds, hand-over and rejoining ----

/// Nothing is granted in the grace period, and exactly at the grace period a waiter is.
#[test]
fn nothing_is_granted_until_the_grace_period_is_over() {
    let q = Queue::new(LEASE, GRACE);
    let t = Instant::now();
    assert!(!waiting(&q, "a", t + Duration::from_secs(4)).granted);
    assert!(waiting(&q, "a", t + Duration::from_secs(6)).granted);
}

/// A running gate that checks in during the grace period gets its slot back at once.
#[test]
fn a_running_gate_is_taken_back_during_the_grace_period() {
    let q = Queue::new(LEASE, GRACE);
    let t = Instant::now();
    let back = running(&q, "old", t + Duration::from_secs(1));
    assert!(back.granted, "{back:?}");
    assert_eq!(back.running, 1);
}

/// Waiters that rejoin a new queue after a hand-over keep their order, whatever order they
/// check in: the one with the earlier `since` is first.
#[test]
fn waiters_rejoin_a_new_queue_in_the_order_they_first_joined() {
    let q = Queue::new(LEASE, GRACE);
    let t = Instant::now() + Duration::from_secs(6);
    assert!(
        q.check_at(
            check("holder", "kiln", GateState::Running, None, json!(1)),
            t
        )
        .granted
    );
    let b = q.check_at(
        check("b", "kiln", GateState::Waiting, Some(2_000), json!(1)),
        t,
    );
    let a = q.check_at(
        check("a", "kiln", GateState::Waiting, Some(1_000), json!(1)),
        t,
    );
    assert_eq!(a.since, 1_000, "a kept its time");
    assert_eq!(b.since, 2_000, "b kept its time");
    assert_eq!(a.position, 1, "{a:?}");
    let b = q.check_at(
        check("b", "kiln", GateState::Waiting, Some(2_000), json!(1)),
        t,
    );
    assert_eq!(b.position, 2, "{b:?}");
    q.release_at("holder", t);
    assert!(
        q.check_at(
            check("a", "kiln", GateState::Waiting, Some(1_000), json!(1)),
            t
        )
        .granted
    );
}

/// A `since` sent as rubbish: 0 and huge values count as "now", and a `since` in the future is
/// capped at now. None of them may panic, and the answer's `since` is never in the future.
#[test]
fn a_rubbish_since_is_clamped_to_now() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    for (i, s) in [0u64, u64::MAX, u64::MAX / 2, now_ms + 3_600_000]
        .into_iter()
        .enumerate()
    {
        let a = q.check_at(
            check(
                &format!("r{i}"),
                "kiln",
                GateState::Waiting,
                Some(s),
                json!(1),
            ),
            t,
        );
        assert!(
            a.since <= now_ms + 5_000,
            "since {s} came back as {}",
            a.since
        );
        q.release_at(&format!("r{i}"), t);
    }
}

// ---- Queue: limits and mixed values ----

/// max_parallel values that are odd but still numbers or digits: spaces are trimmed, 2.0 and
/// 1e3 (not whole digits) count as 1, and a number too big for u64 counts as 1.
#[test]
fn odd_max_parallel_values_count_as_expected() {
    let t = Instant::now();
    let cases: [(Value, usize); 6] = [
        (json!(" 2 "), 2),
        (json!("2.0"), 1),
        (json!(2.0), 1),
        (json!("1e3"), 1),
        (json!("99999999999999999999999"), 1),
        (json!(3), 3),
    ];
    for (i, (max, slots)) in cases.into_iter().enumerate() {
        let q = Queue::new(LEASE, Duration::ZERO);
        let ask =
            |id: String| q.check_at(check(&id, "kiln", GateState::Waiting, None, max.clone()), t);
        let granted = (0..5).filter(|n| ask(format!("{i}-{n}")).granted).count();
        assert_eq!(granted, slots, "max_parallel {max} gave {granted} slots");
    }
}

/// Projects with different limits share one line: the head gets a slot when fewer gates run
/// than its own limit, so a project with limit 3 can run beside one with limit 1.
#[test]
fn mixed_limits_across_projects_use_the_head_gates_own_limit() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    let a = q.check_at(check("a", "p1", GateState::Waiting, None, json!(1)), t);
    assert!(a.granted);
    let b = q.check_at(check("b", "p2", GateState::Waiting, None, json!(3)), t);
    assert!(b.granted, "head limit 3 with one running: {b:?}");
    let a2 = q.check_at(check("a2", "p1", GateState::Waiting, None, json!(1)), t);
    assert!(
        !a2.granted,
        "limit 1 project must wait with two running: {a2:?}"
    );
    assert_eq!(a2.running, 2);
}

/// Huge input in the queue: 1000 waiters keep one order, and listing them stays quick.
#[test]
fn a_thousand_waiters_keep_their_order_and_listing_is_quick() {
    let q = Queue::new(LEASE, Duration::ZERO);
    let t = Instant::now();
    assert!(waiting(&q, "holder", t).granted);
    let started = Instant::now();
    for i in 0..1000u64 {
        let a = q.check_at(
            check(
                &format!("w{i:04}"),
                "kiln",
                GateState::Waiting,
                Some(1_000 + i),
                json!(1),
            ),
            t,
        );
        assert_eq!(a.position, i as usize + 1);
    }
    let views = q.view_at("kiln", t);
    assert_eq!(views.len(), 1001);
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "took {:?}",
        started.elapsed()
    );
}

/// Concurrent use: threads ask, hold a slot briefly and give it back. No more than the limit
/// is ever held at once, as counted by the threads themselves.
#[test]
fn concurrent_gates_never_hold_more_slots_than_the_limit() {
    let q = Arc::new(Queue::new(LEASE, Duration::ZERO));
    let held = Arc::new(AtomicUsize::new(0));
    let over = Arc::new(AtomicUsize::new(0));
    let handles: Vec<_> = (0..8)
        .map(|th| {
            let (q, held, over) = (q.clone(), held.clone(), over.clone());
            std::thread::spawn(move || {
                for n in 0..40 {
                    let id = format!("t{th}-{n}");
                    let mut tries = 0;
                    loop {
                        let a = q.check(check(&id, "kiln", GateState::Waiting, None, json!(3)));
                        if a.granted {
                            break;
                        }
                        tries += 1;
                        assert!(tries < 100_000, "{id} never got a slot");
                        std::thread::yield_now();
                    }
                    if held.fetch_add(1, Ordering::SeqCst) + 1 > 3 {
                        over.fetch_add(1, Ordering::SeqCst);
                    }
                    std::thread::yield_now();
                    held.fetch_sub(1, Ordering::SeqCst);
                    q.release(&id);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("a thread panicked");
    }
    assert_eq!(
        over.load(Ordering::SeqCst),
        0,
        "more than 3 slots held at once"
    );
    assert!(q.view("kiln").is_empty(), "entries left behind");
}

// ---- HTTP: the routes with odd, malformed and huge input ----

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Sends a request and returns its status and body text (status 0 when nothing came back).
async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    body: &[u8],
) -> (u16, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes()).await;
    let _ = s.write_all(body).await;
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw).await;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map_or("", |(_, b)| b)
        .to_string();
    (status, body)
}

async fn start(project: &str) -> (SocketAddr, Arc<Queue>) {
    let store = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s-agent");
    store.register_project(project, "/src/kiln", "").unwrap();
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let guard = Guard {
        token: "t".into(),
        port: Some(addr.port()),
    };
    let gates = Arc::new(Queue::new(LEASE, Duration::ZERO));
    let app = http::router_with(
        Arc::new(store),
        guard,
        Arc::new(Server::new(this_build())),
        gates.clone(),
    );
    tokio::spawn(async move { axum::serve(listener, app).await });
    (addr, gates)
}

fn host(addr: SocketAddr) -> String {
    format!("127.0.0.1:{}", addr.port())
}

/// Malformed bodies come back as 4xx, never 5xx and never 200.
#[tokio::test]
async fn malformed_bodies_are_refused_with_a_client_error() {
    let (addr, gates) = start("kiln").await;
    let bad: Vec<(&str, String)> = vec![
        ("empty", String::new()),
        ("not json", "{".into()),
        ("array", "[]".into()),
        ("null", "null".into()),
        (
            "missing id",
            json!({"project": "kiln", "state": "waiting"}).to_string(),
        ),
        (
            "missing state",
            json!({"id": "a", "project": "kiln"}).to_string(),
        ),
        (
            "bad state",
            json!({"id": "a", "project": "kiln", "state": "running2"}).to_string(),
        ),
        (
            "id a number",
            json!({"id": 7, "project": "kiln", "state": "waiting"}).to_string(),
        ),
        (
            "empty id",
            json!({"id": "", "project": "kiln", "state": "waiting"}).to_string(),
        ),
        (
            "project null",
            json!({"id": "a", "project": null, "state": "waiting"}).to_string(),
        ),
        (
            "since text",
            json!({"id": "a", "project": "kiln", "state": "waiting", "since": "abc"}).to_string(),
        ),
        (
            "since negative",
            json!({"id": "a", "project": "kiln", "state": "waiting", "since": -5}).to_string(),
        ),
        (
            "since fraction",
            json!({"id": "a", "project": "kiln", "state": "waiting", "since": 1.5}).to_string(),
        ),
        (
            "since beyond u64",
            r#"{"id":"a","project":"kiln","state":"waiting","since":1e30}"#.into(),
        ),
        (
            "id 401 bytes",
            json!({"id": "x".repeat(401), "project": "kiln", "state": "waiting"}).to_string(),
        ),
        (
            "project 401 bytes",
            json!({"id": "a", "project": "p".repeat(401), "state": "waiting"}).to_string(),
        ),
    ];
    for (what, body) in &bad {
        let (status, text) = send(addr, "POST", "/gate", &host(addr), body.as_bytes()).await;
        assert!(
            (400..500).contains(&status),
            "{what}: status {status}, body {text}"
        );
    }
    assert!(
        gates.view("kiln").is_empty(),
        "a refused body left a gate in line"
    );
    // Unknown fields are ignored, not refused.
    let (status, _) = send(
        addr,
        "POST",
        "/gate",
        &host(addr),
        json!({"id": "a", "project": "kiln", "state": "waiting", "extra": [1, 2]})
            .to_string()
            .as_bytes(),
    )
    .await;
    assert_eq!(status, 200);
}

/// A body far beyond the limit is refused (413 or 400), without the server going down.
#[tokio::test]
async fn a_ten_megabyte_body_is_refused_and_the_server_lives_on() {
    let (addr, _gates) = start("kiln").await;
    let big = format!(
        r#"{{"id":"{}","project":"kiln","state":"waiting"}}"#,
        "x".repeat(10 * 1024 * 1024)
    );
    let (status, _) = send(addr, "POST", "/gate", &host(addr), big.as_bytes()).await;
    // 0: the server closed on the unread body and Windows reset the connection before the 413
    // reached us. The server still has to live on, checked below.
    assert!(
        status == 413 || status == 400 || status == 0,
        "status {status}"
    );
    let (status, _) = send(addr, "GET", "/api/build", &host(addr), b"").await;
    assert_eq!(
        status, 200,
        "the server stopped answering after the big body"
    );
}

/// Ids and project names with quotes, backslashes, spaces and non-ASCII letters or emoji: the
/// gate is queued under its own name, and the project route finds it under the same name.
#[tokio::test]
async fn odd_names_round_trip_through_the_queue_and_the_project_route() {
    let name = "my \"proj\" \\ ñ 🙂";
    let (addr, _gates) = start(name).await;
    let id = "1234-99 \"q\" é 🙂";
    let body = json!({"id": id, "project": name, "branch": "wt/\"x\" ñ", "agent": "implementer \"a\"",
        "session": "s\"\n\\", "state": "waiting", "max_parallel": "1"});
    let (status, text) = send(
        addr,
        "POST",
        "/gate",
        &host(addr),
        body.to_string().as_bytes(),
    )
    .await;
    assert_eq!(status, 200, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["granted"], json!(true), "{text}");
    let (status, text) = send(
        addr,
        "GET",
        &format!("/api/projects/{}", encode(name)),
        &host(addr),
        b"",
    )
    .await;
    assert_eq!(status, 200, "{text}");
    let project: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        project["gates"][0]["branch"],
        json!("wt/\"x\" ñ"),
        "{project}"
    );
    assert_eq!(project["gates"][0]["state"], json!("running"), "{project}");
    let (status, _) = send(
        addr,
        "POST",
        "/gate/release",
        &host(addr),
        json!({ "id": id }).to_string().as_bytes(),
    )
    .await;
    assert_eq!(status, 200);
    let (_, text) = send(
        addr,
        "GET",
        &format!("/api/projects/{}", encode(name)),
        &host(addr),
        b"",
    )
    .await;
    let project: Value = serde_json::from_str(&text).unwrap();
    assert!(
        project.get("gates").is_none(),
        "released gate still listed: {project}"
    );
}

/// A heartbeat over HTTP that arrives after the release: granted false, position 0.
#[tokio::test]
async fn a_late_http_heartbeat_after_release_is_not_granted() {
    let (addr, _gates) = start("kiln").await;
    let body = |state: &str| {
        json!({"id": "late", "project": "kiln", "state": state, "max_parallel": 1}).to_string()
    };
    let (s1, _) = send(
        addr,
        "POST",
        "/gate",
        &host(addr),
        body("running").as_bytes(),
    )
    .await;
    assert_eq!(s1, 200);
    let (s2, _) = send(
        addr,
        "POST",
        "/gate/release",
        &host(addr),
        br#"{"id":"late"}"#,
    )
    .await;
    assert_eq!(s2, 200);
    let (s3, text) = send(
        addr,
        "POST",
        "/gate",
        &host(addr),
        body("running").as_bytes(),
    )
    .await;
    assert_eq!(s3, 200);
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (answer["granted"].clone(), answer["position"].clone()),
        (json!(false), json!(0)),
        "{text}"
    );
}

/// The gate routes refuse a foreign Host (421), like every other route.
#[tokio::test]
async fn the_gate_routes_refuse_a_foreign_host() {
    let (addr, gates) = start("kiln").await;
    let body = json!({"id": "h", "project": "kiln", "state": "waiting"}).to_string();
    let (status, _) = send(addr, "POST", "/gate", "evil.example", body.as_bytes()).await;
    assert_eq!(status, 421);
    let (status, _) = send(
        addr,
        "POST",
        "/gate/release",
        "evil.example",
        br#"{"id":"h"}"#,
    )
    .await;
    assert_eq!(status, 421);
    assert!(gates.view("kiln").is_empty());
}
