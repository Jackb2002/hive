//! Edge cases for the live stream's `: ping` comment, beyond `http_stream_ping.rs`: cadence,
//! interleaving with events, bad input, big backlogs, concurrent streams, client disconnects
//! and a failing store. Binds 127.0.0.1 port 0; touches no `~/.hive` state and not port 7473.

use hived::event::Event;
use hived::http::{self, ProjectState, ProjectSummary, Store};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep, timeout_at};

const PATH: &str = "/api/projects/quiet/stream";

/// An in-memory log for project `quiet`. `calls` counts `events_after` polls; `fail` makes
/// every poll return an error.
#[derive(Default)]
struct LogStore {
    events: Mutex<Vec<Event>>,
    calls: AtomicUsize,
    fail: bool,
}

impl LogStore {
    fn push(&self, id: i64, model: &str) {
        let mut e: Event = serde_json::from_value(json!({
            "ts": "2026-12-20T10:00:00Z",
            "project": "quiet",
            "kind": "session.start",
            "data": {"source": "startup", "model": model},
        }))
        .unwrap();
        e.id = Some(id);
        self.events.lock().unwrap().push(e);
    }
}

impl Store for LogStore {
    fn projects(&self) -> anyhow::Result<Vec<ProjectSummary>> {
        Ok(vec![])
    }
    fn project(&self, name: &str) -> anyhow::Result<Option<ProjectState>> {
        Ok((name == "quiet").then(|| ProjectState {
            rules: Default::default(),
            paused: None,
            name: name.into(),
            root: "/nonexistent/quiet".into(),
            tasks: vec![],
            agents: vec![],
            needs_you: vec![],
            open_questions: vec![],
            events: self.events.lock().unwrap().clone(),
        }))
    }
    fn append_event(&self, _event: &Event) -> anyhow::Result<i64> {
        Ok(1)
    }
    fn events_after(&self, _p: &str, after: i64, limit: usize) -> anyhow::Result<Vec<Event>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(anyhow::anyhow!("disk gone"));
        }
        Ok(self
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.id.unwrap_or(0) > after)
            .take(limit)
            .cloned()
            .collect())
    }
}

async fn start(store: &Arc<LogStore>) -> SocketAddr {
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, store.clone(), "t".repeat(64)));
    addr
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// A raw HTTP/1.1 client that reads the response head, then decodes chunked framing and
/// splits the SSE body into frames.
struct Conn {
    s: TcpStream,
    raw: Vec<u8>,
    body: Vec<u8>,
    chunked: bool,
    /// The server ended the body or closed the socket.
    done: bool,
    status: String,
}

impl Conn {
    async fn get(addr: SocketAddr, path: &str, extra_headers: &str) -> Conn {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n{extra_headers}\r\n"
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut c = Conn {
            s,
            raw: vec![],
            body: vec![],
            chunked: false,
            done: false,
            status: String::new(),
        };
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(p) = find(&c.raw, b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&c.raw[..p]).to_string();
                c.status = head.lines().next().unwrap_or("").to_string();
                c.chunked = head
                    .to_ascii_lowercase()
                    .contains("transfer-encoding: chunked");
                c.raw.drain(..p + 4);
                return c;
            }
            assert!(
                c.fill(until).await,
                "no response head; got {:?}",
                String::from_utf8_lossy(&c.raw)
            );
        }
    }

    /// Reads more bytes. False on timeout or when the server closed the socket.
    async fn fill(&mut self, until: Instant) -> bool {
        let mut buf = [0u8; 16 * 1024];
        match timeout_at(until, self.s.read(&mut buf)).await {
            Err(_) => false,
            Ok(Ok(0)) => {
                self.done = true;
                false
            }
            Ok(Ok(n)) => {
                self.raw.extend_from_slice(&buf[..n]);
                true
            }
            Ok(Err(e)) => panic!("socket read failed: {e}"),
        }
    }

    /// Moves complete chunks (or all raw bytes, when not chunked) into `body`.
    fn decode(&mut self) {
        if !self.chunked {
            let raw = std::mem::take(&mut self.raw);
            self.body.extend(raw);
            return;
        }
        while let Some(p) = find(&self.raw, b"\r\n") {
            let size_text = std::str::from_utf8(&self.raw[..p]).expect("chunk size is UTF-8");
            let size = usize::from_str_radix(size_text.trim(), 16).expect("chunk size is hex");
            if size == 0 {
                self.done = true;
                self.raw.clear();
                return;
            }
            if self.raw.len() < p + 2 + size + 2 {
                return;
            }
            self.body.extend_from_slice(&self.raw[p + 2..p + 2 + size]);
            self.raw.drain(..p + 2 + size + 2);
        }
    }

    /// The next SSE frame's text (without its blank line). `None` at `until`, or when the
    /// stream ended (check `done`).
    async fn next_frame(&mut self, until: Instant) -> Option<String> {
        loop {
            self.decode();
            if let Some(p) = find(&self.body, b"\n\n") {
                let frame: Vec<u8> = self.body.drain(..p + 2).collect();
                return Some(String::from_utf8(frame[..p].to_vec()).expect("frame is UTF-8"));
            }
            if self.done || !self.fill(until).await {
                return None;
            }
        }
    }

    /// Everything received so far, decoded or not.
    fn text(&self) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&self.body),
            String::from_utf8_lossy(&self.raw)
        )
    }
}

#[derive(Debug)]
enum Frame {
    Ping,
    Event { id: i64, json: Value },
    Comment(String),
}

/// Panics on anything that is not `: ping`, a comment, or a well-formed `id:`/`data:` event.
fn classify(frame: &str) -> Frame {
    if frame == ": ping" {
        return Frame::Ping;
    }
    if frame.lines().all(|l| l.starts_with(':')) {
        return Frame::Comment(frame.to_string());
    }
    let (mut id, mut data) = (None, None);
    for line in frame.lines() {
        if let Some(v) = line.strip_prefix("id: ") {
            id = Some(
                v.parse::<i64>()
                    .unwrap_or_else(|_| panic!("bad id in {frame:?}")),
            );
        } else if let Some(v) = line.strip_prefix("data: ") {
            data = Some(v);
        } else {
            panic!("malformed line {line:?} in frame {frame:?}");
        }
    }
    let (Some(id), Some(data)) = (id, data) else {
        panic!("frame lacks id or data: {frame:?}");
    };
    let json =
        serde_json::from_str(data).unwrap_or_else(|e| panic!("data is not JSON ({e}): {frame:?}"));
    Frame::Event { id, json }
}

/// Cadence: the second ping follows the first about 5 s later, and the first comes about 5 s
/// after the stream opened. Not more often than every ~5 s.
#[tokio::test]
async fn second_ping_follows_about_five_seconds_after_the_first() {
    let store = Arc::new(LogStore::default());
    let addr = start(&store).await;
    let t0 = Instant::now();
    let mut c = Conn::get(addr, PATH, "").await;
    let deadline = t0 + Duration::from_secs(12);
    let mut pings = vec![];
    while pings.len() < 2 {
        let f = c
            .next_frame(deadline)
            .await
            .unwrap_or_else(|| panic!("fewer than 2 pings by 12 s; got {:?}", c.text()));
        match classify(&f) {
            Frame::Ping => pings.push(Instant::now()),
            other => panic!("quiet stream sent {other:?}"),
        }
    }
    let first = pings[0] - t0;
    let gap = pings[1] - pings[0];
    assert!(
        (Duration::from_millis(4500)..=Duration::from_secs(6)).contains(&first),
        "first ping after {first:?}, want about 5 s"
    );
    assert!(
        (Duration::from_millis(4500)..=Duration::from_secs(6)).contains(&gap),
        "gap between pings {gap:?}, want about 5 s"
    );
}

/// Nothing is sent before the first ping is due.
#[tokio::test]
async fn quiet_stream_sends_nothing_for_the_first_four_and_a_half_seconds() {
    let store = Arc::new(LogStore::default());
    let addr = start(&store).await;
    let mut c = Conn::get(addr, PATH, "").await;
    let until = Instant::now() + Duration::from_millis(4500);
    if let Some(f) = c.next_frame(until).await {
        panic!("quiet stream sent {f:?} before 4.5 s");
    }
    assert!(!c.done, "stream closed while quiet: {:?}", c.text());
}

/// The ping timer restarts at each event: with events at 1 s and 3 s, the ping comes about
/// 5 s after the second event (not 5 s after the stream opened), and events are well formed.
#[tokio::test]
async fn ping_comes_five_seconds_after_the_last_event_and_events_are_well_formed() {
    let store = Arc::new(LogStore::default());
    let addr = start(&store).await;
    let mut c = Conn::get(addr, PATH, "").await;
    let s = store.clone();
    tokio::spawn(async move {
        sleep(Duration::from_secs(1)).await;
        s.push(1, "m1");
        sleep(Duration::from_secs(2)).await;
        s.push(2, "m2");
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut ids = vec![];
    let mut last_event_at = None;
    let ping_at = loop {
        let f = c
            .next_frame(deadline)
            .await
            .unwrap_or_else(|| panic!("no ping by 10 s; events {ids:?}; got {:?}", c.text()));
        match classify(&f) {
            Frame::Event { id, json } => {
                assert_eq!(json["id"].as_i64(), Some(id), "id line and JSON id differ");
                assert_eq!(json["kind"], "session.start");
                assert_eq!(json["project"], "quiet");
                ids.push(id);
                last_event_at = Some(Instant::now());
            }
            Frame::Ping => break Instant::now(),
            Frame::Comment(text) => panic!("unexpected comment {text:?}"),
        }
    };
    assert_eq!(ids, vec![1, 2], "events out of order or missing");
    let gap = ping_at - last_event_at.expect("an event arrived before the ping");
    assert!(
        (Duration::from_millis(4500)..=Duration::from_secs(6)).contains(&gap),
        "ping {gap:?} after the last event, want about 5 s"
    );
}

/// Events every 0.8 s keep the stream busy, so no ping is sent while they flow.
#[tokio::test]
async fn steady_events_keep_pings_away() {
    let store = Arc::new(LogStore::default());
    let addr = start(&store).await;
    let mut c = Conn::get(addr, PATH, "").await;
    let s = store.clone();
    tokio::spawn(async move {
        for i in 1..=6 {
            sleep(Duration::from_millis(800)).await;
            s.push(i, "m");
        }
    });
    let until = Instant::now() + Duration::from_secs(7);
    let mut seen = 0;
    while let Some(f) = c.next_frame(until).await {
        match classify(&f) {
            Frame::Event { id, .. } => {
                seen += 1;
                assert_eq!(id, seen, "event out of order");
            }
            Frame::Ping => panic!("ping while events were flowing, after {seen} events"),
            Frame::Comment(text) => panic!("unexpected comment {text:?}"),
        }
    }
    assert!(!c.done, "stream closed: {:?}", c.text());
    assert_eq!(seen, 6, "events lost");
}

/// Three streams opened together each get their own ping.
#[tokio::test]
async fn every_open_stream_gets_its_own_ping() {
    async fn ping_within(addr: SocketAddr, until: Instant) -> bool {
        let mut c = Conn::get(addr, PATH, "").await;
        match c.next_frame(until).await {
            Some(f) => match classify(&f) {
                Frame::Ping => true,
                other => panic!("quiet stream sent {other:?}"),
            },
            None => false,
        }
    }
    let store = Arc::new(LogStore::default());
    let addr = start(&store).await;
    let until = Instant::now() + Duration::from_secs(7);
    let (a, b, c) = tokio::join!(
        ping_within(addr, until),
        ping_within(addr, until),
        ping_within(addr, until)
    );
    assert!(a && b && c, "streams without a ping: {:?}", (a, b, c));
}

/// An unknown project is a 404 with a JSON body, and no stream (so no ping) follows.
#[tokio::test]
async fn unknown_project_is_404_and_never_pings() {
    let store = Arc::new(LogStore::default());
    let addr = start(&store).await;
    let mut c = Conn::get(addr, "/api/projects/nope/stream", "").await;
    assert!(
        c.status.starts_with("HTTP/1.1 404"),
        "status {:?}",
        c.status
    );
    let until = Instant::now() + Duration::from_millis(2500);
    assert!(c.next_frame(until).await.is_none(), "404 body made a frame");
    assert!(!c.text().contains("ping"), "ping after 404: {:?}", c.text());
}

/// Once the client is gone the poll loop stops, rather than polling a dead stream.
#[tokio::test]
async fn dropped_client_ends_the_poll_loop() {
    let store = Arc::new(LogStore::default());
    let addr = start(&store).await;
    let c = Conn::get(addr, PATH, "").await;
    sleep(Duration::from_millis(1200)).await;
    assert!(
        store.calls.load(Ordering::SeqCst) > 0,
        "stream never polled"
    );
    drop(c);
    sleep(Duration::from_millis(1500)).await;
    let settled = store.calls.load(Ordering::SeqCst);
    sleep(Duration::from_millis(2000)).await;
    let later = store.calls.load(Ordering::SeqCst);
    assert!(
        later <= settled + 1,
        "poll loop kept running after the client left: {settled} -> {later} polls"
    );
}

/// A failing store sends `: store error` comments and the stream stays open. Pings are not
/// the signal here; the count is printed (run with --nocapture) to show the error cadence.
#[tokio::test]
async fn failing_store_reports_errors_as_comments_and_stays_open() {
    let store = Arc::new(LogStore {
        fail: true,
        ..Default::default()
    });
    let addr = start(&store).await;
    let mut c = Conn::get(addr, PATH, "").await;
    let until = Instant::now() + Duration::from_secs(3);
    let mut errors = 0;
    while let Some(f) = c.next_frame(until).await {
        match classify(&f) {
            Frame::Comment(text) if text.contains("store error") => errors += 1,
            other => panic!("unexpected frame {other:?}"),
        }
    }
    println!("store error comments in 3 s: {errors}");
    assert!(errors >= 1, "no error comment reported");
    assert!(!c.done, "stream closed on store error: {:?}", c.text());
}

/// A 450-event backlog (one event with a 300 KB field) arrives whole, in order, and every
/// frame is well formed.
#[tokio::test]
async fn large_backlog_arrives_whole_and_in_order() {
    let store = Arc::new(LogStore::default());
    let big = "m".repeat(300_000);
    for i in 1..=450 {
        store.push(i, if i == 1 { &big } else { "small" });
    }
    let addr = start(&store).await;
    let mut c = Conn::get(addr, &format!("{PATH}?after=0"), "").await;
    let until = Instant::now() + Duration::from_secs(10);
    let mut ids = vec![];
    while ids.len() < 450 {
        let f = c
            .next_frame(until)
            .await
            .unwrap_or_else(|| panic!("stalled at {} of 450 events", ids.len()));
        match classify(&f) {
            Frame::Event { id, json } => {
                if id == 1 {
                    assert_eq!(
                        json["data"]["model"].as_str().map(str::len),
                        Some(300_000),
                        "big event was truncated"
                    );
                }
                ids.push(id);
            }
            Frame::Ping => {}
            Frame::Comment(text) => panic!("unexpected comment {text:?}"),
        }
    }
    assert!(ids.iter().copied().eq(1..=450), "ids not 1..=450 in order");
}

/// An unparseable `Last-Event-ID` is ignored: the stream starts at the newest event, so the
/// backlog is skipped and the next event arrives as the first frame.
#[tokio::test]
async fn unparseable_last_event_id_falls_back_to_newest() {
    let store = Arc::new(LogStore::default());
    for i in 1..=3 {
        store.push(i, "old");
    }
    let addr = start(&store).await;
    let mut c = Conn::get(addr, PATH, "Last-Event-ID: banana\r\n").await;
    store.push(4, "new");
    let until = Instant::now() + Duration::from_secs(5);
    let f = c
        .next_frame(until)
        .await
        .unwrap_or_else(|| panic!("no event 4; got {:?}", c.text()));
    match classify(&f) {
        Frame::Event { id, .. } => assert_eq!(id, 4, "backlog replayed"),
        other => panic!("expected event 4, got {other:?}"),
    }
}
