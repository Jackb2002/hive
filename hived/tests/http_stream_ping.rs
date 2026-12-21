//! A quiet live stream sends `: ping` comments. Binds 127.0.0.1 port 0; touches no
//! `~/.hive` state and not port 7473.

use hived::event::Event;
use hived::http::{self, ProjectState, ProjectSummary, Store};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// One empty project, no events.
struct QuietStore;

impl Store for QuietStore {
    fn projects(&self) -> anyhow::Result<Vec<ProjectSummary>> {
        Ok(vec![])
    }
    fn project(&self, name: &str) -> anyhow::Result<Option<ProjectState>> {
        Ok((name == "quiet").then(|| ProjectState {
            rules: Default::default(),
            paused: None,
            name: name.into(),
            root: "/tmp/quiet".into(),
            tasks: vec![],
            agents: vec![],
            needs_you: vec![],
            open_questions: vec![],
            events: vec![],
        }))
    }
    fn append_event(&self, _event: &Event) -> anyhow::Result<i64> {
        Ok(1)
    }
    fn events_after(&self, _p: &str, _after: i64, _limit: usize) -> anyhow::Result<Vec<Event>> {
        Ok(vec![])
    }
}

#[tokio::test]
async fn quiet_stream_sends_a_ping_within_six_seconds() {
    assert_eq!(http::STREAM_PING, Duration::from_secs(5));
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(
        listener,
        std::sync::Arc::new(QuietStore),
        "t".repeat(64),
    ));

    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(
        b"GET /api/projects/quiet/stream HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n\r\n",
    )
    .await
    .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut got = String::new();
    let mut buf = [0u8; 4096];
    while !got.contains(": ping\n") {
        let n = tokio::time::timeout_at(deadline, s.read(&mut buf))
            .await
            .unwrap_or_else(|_| panic!("no ping within 6 s; got:\n{got:?}"))
            .unwrap();
        assert!(n > 0, "stream closed; got:\n{got:?}");
        got.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
}
