//! The dashboard's Timeline view (T23): the script is served and loaded, the events route pages
//! a long log completely, and the script's pure half (`TL`) builds the lanes it should.
//! Servers bind 127.0.0.1 port 0 on an in-memory database; nothing touches `~/.hive`.

use hived::event::Event;
use hived::http::{self, Store};
use hived::store::SqliteStore;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

async fn start(store: Arc<SqliteStore>) -> SocketAddr {
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, store, TOKEN.into()));
    addr
}

/// GET `path`: (status, head, body). HTTP/1.0, so the body isn't chunked.
async fn get(addr: SocketAddr, path: &str) -> (u16, String, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.0\r\nHost: {addr}\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, head.to_lowercase(), body.to_string())
}

fn store() -> SqliteStore {
    let s = SqliteStore::open_in_memory().unwrap();
    s.register_project("kiln", "/src/kiln", "").unwrap();
    s
}

fn gate(n: usize, task: Option<&str>) -> Event {
    let mut v = json!({
        "ts": format!("2026-12-21T{:02}:{:02}:{:02}Z", n / 3600, n / 60 % 60, n % 60),
        "project": "kiln",
        "kind": "gate.run",
        "branch": "main",
        "data": {"result": "pass", "attempt": 1, "max": 3, "seconds": n},
    });
    if let Some(t) = task {
        v["task"] = json!(t);
    }
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn the_page_loads_the_timeline_script_before_the_dashboard() {
    let addr = start(Arc::new(store())).await;
    let (status, _, page) = get(addr, "/").await;
    assert_eq!(status, 200);
    let timeline = page.find("/assets/timeline.js").expect("page loads it");
    assert!(timeline < page.find("/assets/dashboard.js").unwrap());

    let (status, head, js) = get(addr, "/assets/timeline.js").await;
    assert_eq!(status, 200);
    assert!(head.contains("content-type: text/javascript"), "{head}");
    assert!(js.contains("const TL = "));
}

/// The page reads the log 1,000 events at a time, `after` the last id it got.
#[tokio::test]
async fn the_events_route_pages_2000_events_with_none_lost_or_repeated() {
    let s = store();
    for n in 0..2000 {
        s.append_event(&gate(n, None)).unwrap();
    }
    let addr = start(Arc::new(s)).await;
    let mut ids = Vec::new();
    let mut after = 0;
    for _ in 0..5 {
        let path = format!("/api/projects/kiln/events?limit=1000&after={after}");
        let (status, _, body) = get(addr, &path).await;
        assert_eq!(status, 200, "{body}");
        let page: Vec<Value> = serde_json::from_str(&body).unwrap();
        ids.extend(page.iter().map(|e| e["id"].as_i64().unwrap()));
        if page.len() < 1000 {
            break;
        }
        after = *ids.last().unwrap();
    }
    assert_eq!(ids.len(), 2000);
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "in order");
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 2000);
}

#[tokio::test]
async fn gate_runs_with_no_task_keep_none() {
    let s = store();
    s.append_event(&gate(1, None)).unwrap();
    s.append_event(&gate(2, Some("T1"))).unwrap();
    let addr = start(Arc::new(s)).await;
    let (_, _, body) = get(addr, "/api/projects/kiln/events?limit=1000&after=0").await;
    let got: Vec<Value> = serde_json::from_str(&body).unwrap();
    assert!(got[0].get("task").is_none_or(Value::is_null), "{}", got[0]);
    assert_eq!(got[0]["branch"], "main");
    assert_eq!(got[1]["task"], "T1");
}

/// Runs the script's pure half under node. Node isn't needed to build or run hived, so without it
/// this says so and passes.
#[test]
fn timeline_ranges_lanes_axis_and_clusters() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: node isn't installed, so timeline.js's functions weren't run");
        return;
    }
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/timeline.js");
    let out = Command::new("node")
        .args(["-e", CHECKS, script])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

const CHECKS: &str = r#"
const assert = require("assert");
const TL = require(process.argv[1]);
const MIN = 60000, H = 3600000;
const now = Date.UTC(2026, 11, 22, 12, 0, 0);
let id = 0;
const ev = (ago, kind, task, data = {}, extra = {}) =>
  ({ id: ++id, ts: new Date(now - ago).toISOString(), kind, task, data, ...extra });
const move = (ago, task, from, to, reason) => ev(ago, "task.stage", task, { from, to, reason });
const snap = (id, stage, ago) => ({ id, title: `title ${id}`, stage, stage_since: new Date(now - ago).toISOString() });

// ----- ranges
const log = [ev(40 * H, "tool.use"), ev(39.5 * H, "tool.use"), ev(5 * H, "tool.use"), ev(4.5 * H, "tool.use")];
const list = TL.timed(log);
assert.equal(TL.range(list, { kind: "day" }, now).from, now - TL.DAY);
assert.equal(TL.range(list, { kind: "run" }, now).from, now - 5 * H, "after the latest hour of silence");
assert.equal(TL.range(list, { kind: "since", since: now - 39.6 * H }, now).from, now - 39.6 * H);

// ----- stage history and lanes
const events = [
  ev(50 * H, "task.added", "T1", { title: "one" }),
  move(49 * H, "T1", "planned", "building"),            // before the range
  move(3 * H, "T1", "building", "verifying"),
  ev(3 * H, "gate.run", "T1", { result: "fail", attempt: 1, max: 3, seconds: 41 }),
  move(2 * H, "T2", "review", "needs-you", "merge"),    // only a later move: `from` carries back
  ev(2 * H, "needs-you", "T2", { reason: "merge" }),
  move(1.5 * H, "T2", "needs-you", "done"),
  ev(H, "gate.run", null, { result: "pass" }, { branch: "main" }),
  ev(H, "review.finding", null, { severity: "minor", file: "a", summary: "b" }),
  ev(0.5 * H, "task.removed", "T9", { title: "gone" }),
];
const tasks = [snap("T1", "verifying", 3 * H), snap("T2", "done", 1.5 * H), snap("T3", "planned", 90 * H),
  snap("T4", "done", 90 * H), snap("T5", "backlog", 90 * H)];
const m = TL.build({ events, tasks, range: { kind: "day" }, now });
assert.deepEqual(m.lanes.map((l) => l.id), [null, "T1", "T2", "T9", "T3"], "No task first, then by first activity");
const lane = (i) => m.lanes.find((l) => l.id === i);
assert.deepEqual(lane("T1").segs.map((s) => [s.stage, s.t0 - now]), [["building", -TL.DAY], ["verifying", -3 * H]]);
assert.equal(lane("T1").segs[0].real0, now - 49 * H);
assert.deepEqual(lane("T2").segs.map((s) => s.stage), ["review", "needs-you", "done"]);
assert.equal(lane("T2").segs[1].needs.length, 1);
assert.equal(lane("T3").segs[0].stage, "planned", "from the snapshot's stage_since");
assert.equal(lane("T9").title, "gone");
assert.equal(lane(null).gates.length, 1, "a gate run with no task stays with no task");
assert.equal(lane("T1").gates.length, 1);

// ----- axis: quiet hours collapse, and twenty of them still leave room
const times = [];
for (let i = 20; i >= 0; i--) times.push(now - i * 3 * H - MIN, now - i * 3 * H);
const from = times[0];
for (const width of [1024 - 160, 1300]) {
  const ax = TL.axis(from, now, times, width);
  const breaks = ax.pieces.filter((p) => p.quiet);
  assert.equal(breaks.length, 20);
  const taken = breaks.reduce((n, p) => n + p.x1 - p.x0, 0);
  assert(taken <= width / 3 + 0.001 && breaks.every((p) => p.x1 - p.x0 <= 32.001), `breaks take ${taken}`);
  assert(Math.abs(ax.pieces[ax.pieces.length - 1].x1 - width) < 0.001);
  let last = -1;
  for (const t of times) {
    const x = ax.x(t);
    assert(x >= last, "x grows with time");
    assert(Math.abs(ax.t(x) - t) < 1000, "and back");
    last = x;
  }
  const ticks = TL.ticks(ax);
  assert(ticks.length > 1 && ticks.every((t, i) => !i || t.x - ticks[i - 1].x >= 80), "labels at least 80px apart");
}
assert.equal(TL.axis(now - H / 2, now, [], 500).pieces.length, 1);

// ----- clusters, short stages, tooltips
const ax = TL.axis(now - 1000, now, [], 1000);   // 1px a millisecond
const marks = [now - 1000, now - 995, now - 989, now - 987, now - 500].map((t) => ({ t }));
assert.deepEqual(TL.cluster(marks, ax, 12).map((c) => c.list.length), [3, 1, 1]);

const short = [
  move(2 * H, "T6", "planned", "building"),
  move(H, "T6", "building", "verifying"),
  move(H - 1000, "T6", "verifying", "review", "gate passed"),
  move(H - 2000, "T6", "review", "done"),
];
const s = TL.build({ events: short, tasks: [], range: { kind: "since", since: now - 2 * H }, now });
const laid = TL.layout(s, 800);
const merged = laid.lanes[0].items.find((i) => i.type === "merged");
assert.equal(merged.w, 6);
assert.equal(merged.stage, "verifying", "colour of the longest that isn't done");
const ctx = { lane: "T6", from: s.from, to: s.to, labels: {} };
assert.equal(TL.tip(merged, ctx).length, 3);
const building = laid.lanes[0].items[0];
assert(/1h$/.test(TL.tip(building, ctx)[0]), TL.tip(building, ctx)[0]);
const mid = TL.tip(building, ctx, now - 1.5 * H)[0];
assert(/from .* 30m so far$/.test(mid), "nothing after the playhead: " + mid);

const found = [];
for (let i = 0; i < 10; i++) found.push(ev(H, "review.finding", "T7", { severity: i ? (i < 5 ? "medium" : "minor") : "high", file: "f", summary: "<b>" }));
const f = TL.layout(TL.build({ events: found, tasks: [], range: { kind: "day" }, now }), 800).lanes[0].items[0];
assert.equal(f.worst, "high");
const text = TL.tip(f, { lane: "T7" });
assert.equal(text[0], "10 findings · 1 high, 4 medium, 5 low");
assert.equal(text.length, 10);
assert.equal(text[9], "+2 more");

// ----- critical and the drawer's other bad words are high; the row keeps the word
for (const word of ["critical", "blocking", "High"]) {
  const l = TL.layout(TL.build({ events: [ev(H, "review.finding", "T8", { severity: word, file: "f", summary: "s" })], tasks: [], range: { kind: "day" }, now }), 800);
  const mark = l.lanes[0].items[0];
  assert.equal(mark.worst, "high", word);
  assert.deepEqual(TL.tip(mark, { lane: "T8" }), ["1 finding · 1 high", `${word} · f: s`]);
}

// ----- 2,000 events stay quick
const many = [];
let at = 6 * 24 * H;
for (let i = 0; i < 2000; i++) {
  at -= i % 90 === 89 ? 5 * H : 20000;
  const task = `T${i % 20}`;
  many.push(i % 3 === 0 ? move(at, task, "building", i % 2 ? "verifying" : "building")
    : ev(at, i % 3 === 1 ? "gate.run" : "review.finding", i % 7 ? task : null, { result: "pass", severity: "low" }));
}
const began = process.hrtime.bigint();
const big = TL.build({ events: many, tasks: [], range: { kind: "since", since: now - 30 * 24 * H }, now });
TL.layout(big, 1000);
const ms = Number(process.hrtime.bigint() - began) / 1e6;
assert(big.inRange === 2000 && ms < 1000, `${big.inRange} events took ${ms} ms`);
"#;
