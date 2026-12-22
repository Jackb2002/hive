//! Edge cases for the Timeline view (T23, docs/components/dashboard.md#timeline-t23), beyond
//! `http_timeline.rs`: the pure half of `assets/timeline.js` under node (empty and odd logs,
//! ids and times out of order, removed and re-added tasks, DST days, narrow plots, the replay's
//! cut-off, odd `data`), and the events route's paging and bad-input edges. Each script check is
//! its own test so a failure names its input. Servers bind 127.0.0.1 port 0 on an in-memory
//! database; nothing touches `~/.hive` or port 7473.

use hived::event::Event;
use hived::http::{self, Store};
use hived::store::SqliteStore;
use serde_json::{Value, json};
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

/// GET `path`: (status, body). HTTP/1.0, so the body isn't chunked.
async fn get(addr: SocketAddr, path: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.0\r\nHost: {addr}\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, body.to_string())
}

fn store() -> SqliteStore {
    let s = SqliteStore::open_in_memory().unwrap();
    s.register_project("kiln", "/src/kiln", "").unwrap();
    s
}

fn gate(n: usize, task: Option<&str>) -> Event {
    let mut v = json!({
        "ts": format!("2026-12-21T{:02}:{:02}:{:02}Z", n / 3600 % 24, n / 60 % 60, n % 60),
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

// ---------- the script's pure half, under node ----------

/// The shared prelude of every script check: `TL`, a fixed `now`, and builders for events in the
/// shape the stored log has (`id`, `ts`, `kind`, `task`, `data`).
const PRELUDE: &str = r#"
const assert = require("assert");
const TL = require(process.argv[1]);
const MIN = 60000, H = 3600000, DAY = 24 * H;
const now = Date.UTC(2026, 11, 22, 12, 0, 0);
let id = 0;
const iso = (ago) => new Date(now - ago).toISOString();
const ev = (ago, kind, task, data = {}, extra = {}) => ({ id: ++id, ts: iso(ago), kind, task, data, ...extra });
const move = (ago, task, from, to, reason) => ev(ago, "task.stage", task, { from, to, reason });
const gate = (ago, task, result = "pass", extra = {}) => ev(ago, "gate.run", task, { result, attempt: 1, max: 3, seconds: 30 }, extra);
const finding = (ago, task, severity, file = "a.rs", summary = "s") => ev(ago, "review.finding", task, { severity, file, summary });
const snap = (id, stage, ago, title = `title ${id}`) => ({ id, title, stage, stage_since: iso(ago) });
const build = (events, tasks = [], r = { kind: "day" }) => TL.build({ events, tasks, range: r, now });
const breaks = (ax) => ax.pieces.filter((p) => p.quiet);
const broken = (ax) => breaks(ax).reduce((n, p) => n + p.x1 - p.x0, 0);
const lane = (m, id) => m.lanes.find((l) => l.id === id);
// The view places a gate at its centre (left = x - 6) and a finding's left at x - 5; bars start at x.
const inBounds = (lay) => {
  for (const l of lay.lanes) for (const i of l.items) {
    const [a, b] = i.type === "gate" ? [i.x - 6, i.x + 6] : i.type === "finding" ? [i.x - 5, i.x + 5] : [i.x, i.x + i.w];
    assert(Number.isFinite(i.x) && a >= -1e-9 && b <= lay.ax.width + 1e-9, `${i.type} at ${i.x} outside 0..${lay.ax.width}`);
  }
};
// Quiet background (no task, no lane) from 20 h to 2 h ago, so a short stage later is short on the axis.
const background = () => { const out = []; for (let a = 20 * H; a >= 2 * H; a -= 30 * MIN) out.push(ev(a, "tool.use", null)); return out; };
"#;

/// Runs `PRELUDE` + `body` under node with `TZ` set (if given). Without node this says so and
/// passes, as `http_timeline.rs` does.
fn js(tz: Option<&str>, body: &str) {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: node isn't installed, so timeline.js's functions weren't run");
        return;
    }
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/timeline.js");
    let code = format!("{PRELUDE}\n{body}");
    let mut cmd = Command::new("node");
    cmd.args(["-e", &code, script]);
    if let Some(zone) = tz {
        cmd.env("TZ", zone);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

// ----- empty and tiny logs

#[test]
fn empty_log_builds_an_empty_model_in_every_range() {
    js(
        None,
        r#"
for (const r of [{ kind: "day" }, { kind: "run" }, { kind: "since", since: now - H }]) {
  const m = build([], [], r);
  assert.equal(m.lanes.length, 0);
  assert.equal(m.inRange, 0);
  assert.equal(m.firstT, null);
  assert.equal(m.to, now);
  const lay = TL.layout(m, 800);
  assert.equal(lay.lanes.length, 0);
  assert(TL.ticks(lay.ax).every((t) => Number.isFinite(t.x)));
}
"#,
    );
}

/// Spec: "breaks narrow so they never take over a third". An empty day is one quiet hour or more,
/// so it's a break; it must not fill the plot.
#[test]
fn empty_log_break_stays_within_a_third_of_the_plot() {
    js(
        None,
        r#"
for (const w of [800, 1300]) {
  const lay = TL.layout(build([]), w);
  assert(broken(lay.ax) <= w / 3 + 0.001, `an empty day's break takes ${broken(lay.ax)} of ${w}px`);
}
"#,
    );
}

#[test]
fn one_event_with_no_task_is_one_mark_in_the_no_task_lane() {
    js(
        None,
        r#"
const m = build([gate(H, null)]);
assert.equal(m.lanes.length, 1);
assert.equal(m.lanes[0].id, null);
assert.equal(m.lanes[0].gates.length, 1);
const lay = TL.layout(m, 600);
inBounds(lay);
assert.equal(lay.lanes[0].items.length, 1);
assert.equal(lay.lanes[0].items[0].type, "gate");
"#,
    );
}

/// Spec: the page reads what the store gives. A `ts` that isn't a readable UTC time is dropped
/// from the lanes and the count; it must not break the rest.
#[test]
fn invalid_or_missing_ts_is_dropped_and_the_rest_still_builds() {
    js(
        None,
        r#"
const bads = ["", "yesterday", "2026-13-01T00:00:00Z", "not a date", "18446744073709551616"];
const events = [gate(H, null)];
bads.forEach((ts, i) => events.push({ ...gate(H / 2, null), id: 100 + i, ts }));
events.push({ id: 200, kind: "gate.run", project: "kiln", data: { result: "pass" } });
events.push({ id: 201, kind: "gate.run", ts: null, task: "T1", data: { result: "pass" } });
const m = build(events);
assert.equal(m.inRange, 1, "only the readable event counts");
assert.deepEqual(m.lanes.map((l) => l.id), [null]);
assert.equal(m.firstT, now - H);
inBounds(TL.layout(m, 500));
"#,
    );
}

// ----- equal and out-of-order times and ids

/// Two moves in the same millisecond keep the order they were logged in (by id).
#[test]
fn equal_timestamps_keep_their_logged_order() {
    js(
        None,
        r#"
const added = ev(3 * H, "task.added", "T1", { title: "one" });
const a = move(H, "T1", "planned", "building");
const b = move(H, "T1", "building", "verifying");
const m = build([added, a, b]);
const segs = lane(m, "T1").segs;
assert.deepEqual(segs.map((s) => s.stage), ["planned", "building", "verifying"]);
assert.equal(segs[2].t1, now);
"#,
    );
}

/// Ids out of time order (the clock of one writer ran behind): the lanes follow the time.
#[test]
fn ids_out_of_time_order_follow_the_time() {
    js(
        None,
        r#"
const added = { id: 10, ts: iso(3 * H), kind: "task.added", task: "T1", data: { title: "one" } };
const later = { id: 20, ts: iso(H), kind: "task.stage", task: "T1", data: { from: "building", to: "verifying" } };
const earlier = { id: 50, ts: iso(2 * H), kind: "task.stage", task: "T1", data: { from: "planned", to: "building" } };
const m = build([added, later, earlier]);
assert.deepEqual(lane(m, "T1").segs.map((s) => s.stage), ["planned", "building", "verifying"]);
assert.equal(lane(m, "T1").segs[1].real0, now - 2 * H);
"#,
    );
}

/// Stage names the page has no colour for still draw, and their tooltips say the name.
#[test]
fn unknown_stage_names_draw_and_say_their_name() {
    js(
        None,
        r#"
const events = [ev(3 * H, "task.added", "T1"), move(2 * H, "T1", "???", "limbo"), move(H, "T1", "limbo", "verifying")];
const m = build(events);
assert.deepEqual(lane(m, "T1").segs.map((s) => s.stage), ["???", "limbo", "verifying"]);
const lay = TL.layout(m, 700);
inBounds(lay);
const item = lay.lanes.find((l) => l.id === "T1").items.find((i) => i.stage === "limbo");
assert(item, "a bar for limbo");
assert(TL.tip(item, { lane: "T1", from: m.from, to: m.to })[0].includes("limbo"));
"#,
    );
}

/// Spec: a task whose events are gone (removed) ends at its removal and keeps its title.
#[test]
fn removed_task_ends_at_its_removal_and_keeps_its_title() {
    js(
        None,
        r#"
const events = [
  ev(10 * H, "task.added", "T1", { title: "one" }),
  move(9 * H, "T1", "planned", "building"),
  ev(4 * H, "task.removed", "T1", { title: "gone" }),
];
const m = build(events);
const l = lane(m, "T1");
assert.equal(l.title, "gone");
const last = l.segs[l.segs.length - 1];
assert.equal(last.stage, "building");
assert.equal(last.real1, now - 4 * H);
assert(l.segs.every((s) => s.t1 <= now - 4 * H), "nothing after the removal");
"#,
    );
}

/// A task removed and added again with the same id: its second life must show. Spec: the lane
/// shows the stage over time from the event log; the current stage since the re-add is part of it.
#[test]
fn re_added_task_shows_its_second_life() {
    js(
        None,
        r#"
const events = [
  ev(10 * H, "task.added", "T1", { title: "one" }),
  move(9 * H, "T1", "planned", "building"),
  ev(8 * H, "task.removed", "T1", { title: "one" }),
  ev(6 * H, "task.added", "T1", { title: "again" }),
  move(5 * H, "T1", "planned", "building"),
];
const m = build(events, [snap("T1", "building", 5 * H)]);
const segs = lane(m, "T1").segs;
const last = segs[segs.length - 1];
assert.equal(last.stage, "building", JSON.stringify(segs.map((s) => [s.stage, s.real0 - now])));
assert.equal(last.real0, now - 5 * H, "the second life's stage starts at its move");
assert.equal(last.t1, now, "and runs to now");
"#,
    );
}

/// A task with events in the range but no stage events, and not in the state: a lane with no
/// bars (spec: a task with an event in the range gets a lane).
#[test]
fn task_with_no_stage_events_gets_a_lane_without_bars() {
    js(
        None,
        r#"
const m = build([ev(H, "tool.use", "T8", { tool: "Bash" }), ev(2 * H, "task.tick", "T8", {})]);
const l = lane(m, "T8");
assert(l, "lane T8 exists");
assert.equal(l.segs.length, 0);
const lay = TL.layout(m, 500);
inBounds(lay);
assert.equal(lay.lanes.find((x) => x.id === "T8").items.length, 0);
"#,
    );
}

/// A stage begun before the range shows from the range's start, with its real start in the text.
#[test]
fn stage_begun_before_the_range_is_clipped_and_says_since() {
    js(
        None,
        r#"
const events = [ev(40 * H, "task.added", "T2"), move(30 * H, "T2", "planned", "building"), move(2 * H, "T2", "building", "done")];
const m = build(events);
const seg = lane(m, "T2").segs[0];
assert.equal(seg.stage, "building");
assert.equal(seg.t0, m.from);
assert.equal(seg.real0, now - 30 * H);
const ctx = { lane: "T2", from: m.from, to: m.to };
const lay = TL.layout(m, 800);
const bar = lay.lanes.find((l) => l.id === "T2").items.find((i) => i.stage === "building");
assert(/^T2 · building · since /.test(TL.tip(bar, ctx)[0]), TL.tip(bar, ctx)[0]);
"#,
    );
}

// ----- axis

/// Spec: "An hour or more with no events collapses". Exactly 1 h collapses; 1 h less does not.
#[test]
fn a_gap_of_exactly_one_hour_collapses_and_one_ms_less_does_not() {
    js(
        None,
        r#"
const from = now - 10 * H, to = from + 2 * H;
const exact = TL.axis(from, to, [from, from + H], 800);
const short = TL.axis(from, to, [from, from + H - 1], 800);
assert.equal(breaks(exact).length, 2, "the middle hour, then the trailing one");
assert.equal(breaks(short).length, 1, "only the trailing hour");
"#,
    );
}

/// The "Last run" range starts after a gap of exactly 1 h, and not after one 1 ms shorter.
#[test]
fn last_run_starts_after_a_gap_of_exactly_one_hour() {
    js(
        None,
        r#"
const exact = TL.timed([ev(5 * H, "tool.use", null), ev(4 * H, "tool.use", null)]);
assert.equal(TL.range(exact, { kind: "run" }, now).from, now - 4 * H);
const near = TL.timed([ev(5 * H, "tool.use", null), ev(4 * H + 1, "tool.use", null)]);
assert.equal(TL.range(near, { kind: "run" }, now).from, now - 5 * H);
"#,
    );
}

/// Many gaps in a narrow plot: x stays monotonic and in bounds, breaks stay within a third, and
/// labels stay 80 px apart. Widths include 0 (a hidden view) and 1 px.
#[test]
fn many_gaps_in_a_narrow_plot_keep_the_axis_monotonic_and_in_bounds() {
    js(
        None,
        r#"
const times = [];
for (let i = 0; i < 300; i++) times.push(now - (300 - i) * 2 * H, now - (300 - i) * 2 * H + MIN);
const from = times[0];
for (const w of [0, 1, 7, 60, 100, 500]) {
  const ax = TL.axis(from, now, times, w);
  let last = -Infinity;
  for (const t of times) {
    const x = ax.x(t);
    assert(Number.isFinite(x) && x >= 0 && x <= w + 1e-9, `x ${x} at width ${w}`);
    assert(x >= last, `x went back at width ${w}`);
    last = x;
  }
  assert(broken(ax) <= w / 3 + 1e-9, `breaks take ${broken(ax)} of ${w}px`);
  const ticks = TL.ticks(ax);
  assert(ticks.every((t, i) => !i || t.x - ticks[i - 1].x >= 80 - 1e-9), `labels closer than 80px at width ${w}`);
}
"#,
    );
}

/// Spec: a one-burst "Last run" (every event in one second, then silence until now). The break
/// after it must not take over more than a third. Today the burst leaves no stretch of activity
/// and the one quiet break fills the whole plot.
#[test]
fn single_event_last_run_break_stays_within_a_third() {
    js(
        None,
        r#"
const m = build([ev(5 * H, "task.added", "T1", { title: "one" })], [], { kind: "run" });
const lay = TL.layout(m, 800);
assert(broken(lay.ax) <= 800 / 3 + 0.001, `the break takes ${broken(lay.ax)} of 800px`);
inBounds(lay);
"#,
    );
}

/// 2,000 events in the same second, with silence after: one cluster per kind, nothing off the plot.
#[test]
fn all_events_in_one_second_cluster_and_stay_in_the_plot() {
    js(
        None,
        r#"
const events = [];
for (let i = 0; i < 2000; i++) events.push(i % 2 ? gate(MIN, null) : finding(MIN, null, i % 3 ? "low" : "high"));
const m = build(events, [], { kind: "day" });
assert.equal(m.inRange, 2000);
const lay = TL.layout(m, 900);
inBounds(lay);
assert(broken(lay.ax) <= 300 + 0.001, `breaks take ${broken(lay.ax)}px`);
assert(lay.lanes[0].items.length <= 4, `${lay.lanes[0].items.length} marks for one second`);
"#,
    );
}

/// A stage that has started but whose time runs past the plot's right edge stays inside it.
#[test]
fn right_edge_marks_stay_inside_the_plot() {
    js(
        None,
        r#"
const events = [gate(0, null), gate(1000, null), finding(0, null, "high"), move(0, "T1", "planned", "building")];
events.unshift(ev(H, "task.added", "T1"));
const m = build(events);
const lay = TL.layout(m, 120);
inBounds(lay);
"#,
    );
}

/// Short stages in a row become one mark that lists them (spec: "very short stages in a row become one
/// mark"). 40 one-second stages make one merged mark of 40; the final long stage stays a bar.
#[test]
fn a_run_of_one_second_stages_becomes_one_merged_mark() {
    js(
        None,
        r#"
const events = [ev(2 * H, "task.added", "T1"), ...background()];
const stages = ["building", "verifying"];
for (let i = 0; i < 40; i++) events.push(move(2 * H - i * 1000, "T1", stages[i % 2 ? 0 : 1], stages[i % 2 ? 1 : 0]));
const m = build(events);
const lay = TL.layout(m, 800);
const items = lay.lanes.find((l) => l.id === "T1").items;
assert.deepEqual(items.map((i) => i.type), ["merged", "bar"]);
assert.equal(items[0].segs.length, 40);
inBounds(lay);
"#,
    );
}

/// A task whose stage began 90 h ago, with the log's first event only 1 h ago: the state says when
/// the stage began (`stage_since`), so its band starts at that time, which is before the range.
/// Today the code starts it at the log's first event instead.
#[test]
fn a_stage_since_before_the_log_starts_at_its_stage_since() {
    js(
        None,
        r#"
const m = build([ev(H, "tool.use", null)], [snap("T5", "needs-you", 90 * H)]);
const seg = lane(m, "T5").segs[0];
assert.equal(seg.real0, now - 90 * H, "since when the state says");
assert.equal(seg.t0, m.from);
"#,
    );
}

// ----- ranges and lanes

/// Spec: "Last run ... everything after the latest hour or more with no events" and no task is first.
#[test]
fn lanes_put_no_task_first_then_by_first_activity_then_by_number() {
    js(
        None,
        r#"
const events = [finding(H, "T10", "low"), finding(H, "T9", "low"), gate(H, null)];
const m = build(events);
assert.deepEqual(m.lanes.map((l) => l.id), [null, "T9", "T10"]);
"#,
    );
}

/// Spec lane rule: a task shows if it has an event in the range, or a stage other than done or
/// backlog during it. Done or backlog with nothing in the range gets no lane; needs-you shows its
/// waiting band from the range start.
#[test]
fn snapshot_only_tasks_get_lanes_by_the_spec_rule() {
    js(
        None,
        r#"
const tasks = [snap("T3", "done", 90 * H), snap("T4", "backlog", 90 * H), snap("T5", "needs-you", 90 * H), snap("T6", "done", 90 * H)];
const events = [ev(H, "tool.use", "T6", {})];
const m = build(events, tasks);
assert.equal(lane(m, "T3"), undefined);
assert.equal(lane(m, "T4"), undefined);
assert(lane(m, "T5"), "waiting from before the range");
assert(lane(m, "T6"), "done, but it has an event in the range");
const lay = TL.layout(m, 600);
const wait = lay.lanes.find((l) => l.id === "T5").items;
assert.equal(wait.length, 1);
assert.equal(wait[0].type, "wait");
inBounds(lay);
"#,
    );
}

/// A snapshot's `stage_since` that isn't a date, or is missing, falls back to the log's start; it
/// must not put NaN in the axis.
#[test]
fn bad_stage_since_in_the_state_never_puts_nan_on_the_axis() {
    js(
        None,
        r#"
const tasks = [
  { id: "T7", title: "a", stage: "planned", stage_since: "soon" },
  { id: "T8", title: "b", stage: "planned" },
  { id: "T9", title: "c", stage: "planned", stage_since: "" },
];
const events = [ev(H, "tool.use", "T7", {}), ev(H, "tool.use", "T8", {}), ev(H, "tool.use", "T9", {})];
const m = build(events, tasks);
for (const l of m.lanes) for (const s of l.segs) assert(Number.isFinite(s.t0) && Number.isFinite(s.t1), JSON.stringify(s));
inBounds(TL.layout(m, 500));
"#,
    );
}

/// Spec: "Gate runs with no task must sit in a lane of their own, never guessed". A gate with a
/// null, empty, or missing task, or one whose branch or data names a task, stays in No task.
#[test]
fn gate_runs_without_a_task_never_go_to_a_task_lane() {
    js(
        None,
        r#"
const g = (task, extra = {}) => ({ ...gate(H, null), ...extra, ...(task === undefined ? {} : { task }), id: ++id });
const events = [
  g(null, { branch: "t5-fix" }),
  g(""),
  g(undefined, { branch: "T5" }),
  g(null, { data: { result: "fail", task: "T5" } }),
  move(2 * H, "T5", "planned", "building"),
];
const m = build(events);
assert.equal(lane(m, null).gates.length, 4);
assert.equal(lane(m, "T5").gates.length, 0);
assert(!m.lanes.some((l) => l.id === ""), "no lane for an empty task id");
"#,
    );
}

/// Event kinds the page doesn't know still count: with a task they open its lane (spec: a task
/// with an event in the range); without one they add no lane.
#[test]
fn unknown_event_kinds_open_a_task_lane_but_not_the_no_task_lane() {
    js(
        None,
        r#"
const m = build([ev(H, "future.kind", "T5", {}), ev(H, "organiser.decided", null, { x: 1 })]);
assert.deepEqual(m.lanes.map((l) => l.id), ["T5"]);
assert.equal(m.inRange, 2);
inBounds(TL.layout(m, 400));
"#,
    );
}

/// Spec: "Gate runs (green dot, red diamond) ... findings by worst of high, medium, low; other
/// words count as low." A word that is neither bad (see `severity()`) nor medium counts as low.
#[test]
fn severity_words_other_than_high_medium_low_count_as_low() {
    js(
        None,
        r#"
const m = build([finding(H, "T1", "minor"), finding(H, "T1", ""), finding(H, "T1", null)]);
const lay = TL.layout(m, 600);
const item = lay.lanes[0].items.find((i) => i.type === "finding");
assert.equal(item.worst, "low");
const text = TL.tip(item, { lane: "T1" });
assert.equal(text[0], "3 findings · 3 low");
"#,
    );
}

/// Spec: "close ones share a mark with a count". Anchored on the first mark, within the px gap.
#[test]
fn close_marks_share_a_mark_and_far_marks_do_not() {
    js(
        None,
        r#"
const ax = TL.axis(now - 1000, now, [], 1000);
const marks = [now - 1000, now - 995, now - 989, now - 987, now - 500].map((t) => ({ t }));
assert.deepEqual(TL.cluster(marks, ax, 12).map((c) => c.list.length), [3, 1, 1]);
assert.deepEqual(TL.cluster([], ax, 12), []);
"#,
    );
}

/// The range edges: a "since" date in the future is an empty range, not an error; a "since" date
/// before every event gives a plot that still lays out.
#[test]
fn since_dates_at_the_edges_still_lay_out() {
    js(
        None,
        r#"
const events = [ev(H, "tool.use", "T1", {}), gate(2 * H, null)];
const future = build(events, [], { kind: "since", since: now + H });
assert.equal(future.from, future.to);
inBounds(TL.layout(future, 500));
const old = build(events, [], { kind: "since", since: Date.UTC(1900, 0, 1) });
const lay = TL.layout(old, 800);
inBounds(lay);
assert(TL.ticks(lay.ax).length < 30);
"#,
    );
}

// ----- replay cut-off

/// The replay's cut-off in the middle of a stage: the tip says "so far", never an end.
#[test]
fn replay_cut_inside_a_stage_says_so_far_and_gives_no_end() {
    js(
        None,
        r#"
const events = [ev(3 * H, "task.added", "T1"), move(2 * H, "T1", "planned", "building", "start"), move(H, "T1", "building", "verifying")];
const m = build(events);
const lay = TL.layout(m, 800);
const it = lay.lanes.find((l) => l.id === "T1").items.find((i) => i.stage === "building");
const txt = TL.tip(it, { lane: "T1", from: m.from, to: m.to }, now - 1.5 * H);
assert(/ so far$/.test(txt[0]), txt[0]);
assert(!txt[0].includes("–"), txt[0]);
assert(txt.includes("start"));
"#,
    );
}

/// Replay: a stage that starts after the cut-off must tell nothing about it. The page makes such
/// marks inert, so the tooltip isn't reached from the page today; the text function still speaks.
#[test]
fn replay_cut_before_a_stage_tells_nothing_of_it() {
    js(
        None,
        r#"
const events = [ev(3 * H, "task.added", "T1"), move(2 * H, "T1", "planned", "building"), move(H, "T1", "building", "verifying", "gate passed")];
const m = build(events);
const lay = TL.layout(m, 800);
const it = lay.lanes.find((l) => l.id === "T1").items.find((i) => i.stage === "verifying");
const txt = TL.tip(it, { lane: "T1", from: m.from, to: m.to }, now - 2 * H).join("\n");
assert(!txt.includes("verifying"), `the cut at -2h tells of the later stage: ${txt}`);
assert(!txt.includes("gate passed"), `and its reason: ${txt}`);
"#,
    );
}

/// Replay: a gate cluster counts only the runs the replay has passed.
#[test]
fn replay_cut_counts_only_the_gate_runs_passed() {
    js(
        None,
        r#"
const events = [...background(), gate(2 * H, null, "pass", { branch: "main" }), gate(2 * H - 1000, null, "fail", { branch: "main" }), gate(2 * H - 2000, null, "pass", { branch: "feat" })];
const m = build(events);
const lay = TL.layout(m, 800);
const it = lay.lanes[0].items[0];
assert.equal(it.list.length, 3, "one cluster of three");
const txt = TL.tip(it, { lane: null, from: m.from, to: m.to }, now - 2 * H + 1500);
assert.equal(txt[0], "2 gate runs · 1 failed");
assert(!txt.join("\n").includes("feat"), "the third run's branch stays hidden");
"#,
    );
}

/// Replay: a merged mark lists only the short stages begun by the cut-off.
#[test]
fn replay_cut_lists_only_the_short_stages_begun() {
    js(
        None,
        r#"
const events = [ev(2 * H, "task.added", "T1"), ...background()];
const stages = ["building", "verifying"];
for (let i = 0; i < 40; i++) events.push(move(2 * H - i * 1000, "T1", stages[i % 2 ? 0 : 1], stages[i % 2 ? 1 : 0]));
const m = build(events);
const lay = TL.layout(m, 800);
const merged = lay.lanes.find((l) => l.id === "T1").items.find((i) => i.type === "merged");
const cut = now - 2 * H + 9500;
const want = merged.segs.filter((s) => s.real0 <= cut).length;
assert.equal(TL.tip(merged, { lane: "T1", from: m.from, to: m.to }, cut)[0], `T1 · ${want} short stages`);
"#,
    );
}

/// Replay: a waiting band shows only the needs-you events passed by the cut-off.
#[test]
fn replay_cut_shows_only_the_needs_you_passed() {
    js(
        None,
        r#"
const events = [
  ev(3 * H, "task.added", "T2"),
  move(2 * H, "T2", "review", "needs-you", "merge"),
  ev(2 * H, "needs-you", "T2", { reason: "merge" }),
  ev(1.5 * H, "needs-you", "T2", { reason: "answer" }),
  move(H, "T2", "needs-you", "done"),
];
const m = build(events);
const lay = TL.layout(m, 800);
const wait = lay.lanes.find((l) => l.id === "T2").items.find((i) => i.type === "wait");
const txt = TL.tip(wait, { lane: "T2", from: m.from, to: m.to }, now - 1.8 * H).join("\n");
assert(txt.includes("merge"), txt);
assert(!txt.includes("answer"), `a need after the cut-off is told: ${txt}`);
"#,
    );
}

// ----- odd data

/// Odd or missing `data` never throws: not an object, null, missing, or with the wrong types.
#[test]
fn odd_data_fields_do_not_throw_anywhere() {
    js(
        None,
        r#"
const odd = [null, undefined, "text", [1, 2], 7, {}, { result: 5, attempt: "x" }, { seconds: null }, { severity: 7, file: 3 }, { to: {} }, { from: 0, to: 0 }];
const events = [];
for (const data of odd) {
  events.push({ id: ++id, ts: iso(H), kind: "gate.run", task: null, data });
  events.push({ id: ++id, ts: iso(H), kind: "review.finding", task: "T1", data });
  events.push({ id: ++id, ts: iso(H), kind: "task.stage", task: "T2", data });
}
events.push(ev(2 * H, "task.added", "T2"));
const m = build(events);
const lay = TL.layout(m, 700);
inBounds(lay);
for (const l of lay.lanes) for (const i of l.items) TL.tip(i, { lane: l.id, from: m.from, to: m.to });
"#,
    );
}

/// A gate with `seconds` that isn't a number must not print "NaN" in its tooltip.
#[test]
fn seconds_that_are_not_numbers_do_not_print_nan() {
    js(
        None,
        r#"
const m = build([{ id: 1, ts: iso(H), kind: "gate.run", task: null, data: { result: "pass", seconds: "soon" } }]);
const lay = TL.layout(m, 500);
const txt = TL.tip(lay.lanes[0].items[0], { lane: null, from: m.from, to: m.to }).join("\n");
assert(!txt.includes("NaN"), txt);
"#,
    );
}

/// A stage event whose `to` is not a stage name is not a move (nothing drawn, nothing thrown).
#[test]
fn a_stage_event_with_no_to_is_not_a_move() {
    js(
        None,
        r#"
const events = [ev(3 * H, "task.added", "T1"), ev(2 * H, "task.stage", "T1", { from: "planned" }), ev(H, "task.stage", "T1", { to: "" })];
const m = build(events);
const l = lane(m, "T1");
assert(l, "the task is still in the log");
assert.equal(l.segs.length, 0, "no move with a `to`, so no stage is drawn: " + JSON.stringify(l.segs.map((s) => s.stage)));
inBounds(TL.layout(m, 400));
"#,
    );
}

// ----- days, zones and daylight saving

/// Spec: "Last 24 h" is 24 hours, so on a daylight-saving day it is still 24 hours long.
#[test]
fn last_24_hours_is_exactly_24_hours_on_a_clock_change_day() {
    js(
        Some("Europe/London"),
        r#"
const at = Date.UTC(2026, 2, 29, 12, 0, 0);
const m = TL.build({ events: [], tasks: [], range: { kind: "day" }, now: at });
assert.equal(m.to - m.from, DAY);
"#,
    );
}

/// Date inputs round-trip across the clock change days in London, and in Santiago where midnight
/// itself doesn't exist on the change day.
#[test]
fn since_dates_round_trip_on_clock_change_days() {
    for zone in ["Europe/London", "America/Santiago"] {
        js(
            Some(zone),
            r#"
for (const d of ["2026-03-29", "2026-10-25", "2026-09-06", "2026-04-05"]) {
  const t = TL.fromDateValue(d);
  assert(Number.isFinite(t), d);
  assert.equal(TL.dateValue(t), d, `round trip of ${d}`);
}
"#,
        );
    }
}

/// The page's ticks and axis across a clock change (London spring forward): monotone, in bounds,
/// labels 80 px apart, and no label twice at one x.
#[test]
fn axis_and_ticks_across_a_clock_change_stay_sane() {
    js(
        Some("Europe/London"),
        r#"
const from = TL.fromDateValue("2026-03-27");
const events = [];
for (let t = from; t < from + 4 * DAY; t += 7 * H + 13 * MIN) events.push({ id: ++id, ts: new Date(t).toISOString(), kind: "gate.run", task: null, data: { result: "pass" } });
const m = TL.build({ events, tasks: [], range: { kind: "since", since: from }, now: from + 4 * DAY });
const lay = TL.layout(m, 900);
inBounds(lay);
const ticks = lay.ticks;
assert(ticks.length > 1);
assert(ticks.every((t, i) => !i || t.x - ticks[i - 1].x >= 80 - 1e-9), "labels closer than 80px");
assert(ticks.every((t, i) => !i || t.x >= ticks[i - 1].x), "labels in order");
"#,
    );
}

/// Spec: the date input's day is local midnight of that day. Years 0050 to 0099 must keep their year.
#[test]
fn a_since_date_before_year_100_keeps_its_year() {
    js(
        None,
        r#"
assert.equal(new Date(TL.fromDateValue("0050-06-01")).getFullYear(), 50);
"#,
    );
}

/// A string the date regex accepts but that isn't a day ("2026-02-30") must not become another day.
#[test]
fn a_since_date_that_is_not_a_day_is_not_accepted() {
    js(
        None,
        r#"
assert(Number.isNaN(TL.fromDateValue("2026-02-30")), `became ${new Date(TL.fromDateValue("2026-02-30")).toISOString()}`);
assert(Number.isNaN(TL.fromDateValue("")));
assert(Number.isNaN(TL.fromDateValue("garbage")));
assert(Number.isNaN(TL.fromDateValue(undefined)));
"#,
    );
}

// ----- scale

/// Spec item 4: responsive with 2,000 events. Narrow plot, 30 days, 20 tasks, a stage per task.
/// The bound is generous.
#[test]
fn two_thousand_events_lay_out_quickly_on_a_narrow_plot() {
    js(
        None,
        r#"
const events = [];
let at = 30 * DAY;
for (let i = 0; i < 2000; i++) {
  at -= i % 90 === 89 ? 5 * H : 20000;
  const task = `T${i % 20}`;
  if (i % 3 === 0) events.push(move(at, task, "building", i % 2 ? "verifying" : "building", "r"));
  else if (i % 3 === 1) events.push(gate(at, i % 7 ? task : null));
  else events.push(finding(at, i % 5 ? task : null, i % 2 ? "low" : "high"));
}
const began = Date.now();
const m = build(events, [], { kind: "since", since: now - 31 * DAY });
const lay = TL.layout(m, 240);
const ms = Date.now() - began;
assert.equal(m.inRange, 2000);
inBounds(lay);
assert(ms < 3000, `${ms} ms`);
"#,
    );
}

// ----- the events route

/// Starts a server on a store with `n` gate runs for kiln.
async fn with_events(n: usize) -> SocketAddr {
    let s = store();
    for i in 0..n {
        s.append_event(&gate(i, None)).unwrap();
    }
    start(Arc::new(s)).await
}

fn count(body: &str) -> usize {
    serde_json::from_str::<Vec<Value>>(body).unwrap().len()
}

/// `limit`: 0, negatives, words, and fractions are 400; above 1,000 is capped to 1,000; empty is the
/// default (200).
#[tokio::test]
async fn events_limit_edges_are_400_or_capped() {
    let addr = with_events(1500).await;
    for (q, want) in [("0", 400), ("-1", 400), ("abc", 400), ("1.5", 400)] {
        let (status, body) = get(addr, &format!("/api/projects/kiln/events?limit={q}")).await;
        assert_eq!(status, want, "limit={q}: {body}");
    }
    for q in ["1001", "5000"] {
        let (status, body) = get(addr, &format!("/api/projects/kiln/events?limit={q}")).await;
        assert_eq!(status, 200, "limit={q}");
        assert_eq!(count(&body), 1000, "limit={q}");
    }
    let (status, body) = get(addr, "/api/projects/kiln/events?limit=").await;
    assert_eq!(status, 200);
    assert_eq!(count(&body), 200, "empty limit is the default");
}

/// `after`: words and fractions are 400; a negative id reads from the start; the largest i64 reads
/// nothing; one past it is 400, not a wrap.
#[tokio::test]
async fn events_after_edges_are_checked() {
    let addr = with_events(50).await;
    for q in ["abc", "1.5", "9223372036854775808"] {
        let (status, body) = get(addr, &format!("/api/projects/kiln/events?after={q}")).await;
        assert_eq!(status, 400, "after={q}: {body}");
    }
    let (status, body) = get(addr, "/api/projects/kiln/events?after=-5&limit=1000").await;
    assert_eq!(status, 200);
    assert_eq!(count(&body), 50);
    let (status, body) = get(addr, "/api/projects/kiln/events?after=9223372036854775807").await;
    assert_eq!(status, 200);
    assert_eq!(count(&body), 0);
}

/// `kind`: an unknown name is 400 (even inside a list); spaces and empty items are ignored, and an
/// empty `kind` is every kind.
#[tokio::test]
async fn events_kind_edges_are_checked() {
    let s = store();
    for i in 0..20 {
        s.append_event(&gate(i, None)).unwrap();
    }
    s.append_event(
        &serde_json::from_value(json!({
            "ts": "2026-12-21T10:00:00Z", "project": "kiln", "kind": "task.added",
            "task": "T1", "data": {"title": "one"},
        }))
        .unwrap(),
    )
    .unwrap();
    let addr = start(Arc::new(s)).await;
    for q in ["bogus", "gate.run,bogus"] {
        let (status, body) = get(addr, &format!("/api/projects/kiln/events?kind={q}")).await;
        assert_eq!(status, 400, "kind={q}: {body}");
    }
    let (status, body) = get(addr, "/api/projects/kiln/events?kind=").await;
    assert_eq!(status, 200);
    assert_eq!(count(&body), 21, "empty kind is every kind");
    let (status, body) = get(addr, "/api/projects/kiln/events?kind=%20gate.run%20,%20").await;
    assert_eq!(status, 200);
    assert_eq!(count(&body), 20);
}

#[tokio::test]
async fn events_for_an_unknown_project_are_404() {
    let addr = with_events(3).await;
    let (status, _) = get(addr, "/api/projects/nowhere/events?limit=10").await;
    assert_eq!(status, 404);
}

/// The page's paging loop: a full page of 1,000 is followed by a call that returns none, and a
/// log of 1,001 comes back as 1,000 then 1. Another project's events interleave, so the ids the
/// page sees have gaps.
#[tokio::test]
async fn paging_at_exactly_one_thousand_loses_and_repeats_nothing() {
    for kiln_events in [1000usize, 1001] {
        let s = store();
        s.register_project("other", "/src/other", "").unwrap();
        for i in 0..kiln_events {
            s.append_event(&gate(i, None)).unwrap();
            let mut o = gate(i, None);
            o.project = "other".into();
            s.append_event(&o).unwrap();
        }
        let addr = start(Arc::new(s)).await;
        let mut sizes = Vec::new();
        let mut ids = Vec::new();
        let mut after = 0;
        loop {
            let (status, body) = get(
                addr,
                &format!("/api/projects/kiln/events?limit=1000&after={after}"),
            )
            .await;
            assert_eq!(status, 200);
            let page: Vec<Value> = serde_json::from_str(&body).unwrap();
            sizes.push(page.len());
            ids.extend(page.iter().map(|e| e["id"].as_i64().unwrap()));
            if page.len() < 1000 {
                break;
            }
            after = *ids.last().unwrap();
        }
        assert_eq!(ids.len(), kiln_events, "{kiln_events} events");
        assert!(ids.windows(2).all(|w| w[0] < w[1]), "in order, no repeats");
        assert_eq!(sizes.iter().sum::<usize>(), kiln_events);
        assert_eq!(sizes.last().copied(), Some(kiln_events % 1000), "{sizes:?}");
    }
}

/// `task=`: only that task's events; an empty value is no filter; a task with none is [].
#[tokio::test]
async fn task_filter_edges() {
    let s = store();
    for i in 0..10 {
        s.append_event(&gate(i, Some(if i % 2 == 0 { "T1" } else { "T2" })))
            .unwrap();
    }
    s.append_event(&gate(20, None)).unwrap();
    let addr = start(Arc::new(s)).await;
    let (_, body) = get(addr, "/api/projects/kiln/events?task=T1&limit=1000").await;
    assert_eq!(count(&body), 5);
    let (_, body) = get(addr, "/api/projects/kiln/events?task=&limit=1000").await;
    assert_eq!(count(&body), 11, "empty task is no filter");
    let (status, body) = get(addr, "/api/projects/kiln/events?task=T9&limit=1000").await;
    assert_eq!(status, 200);
    assert_eq!(count(&body), 0, "{body}");
}

/// Twenty clients page the same 2,000 events at once: each gets all of them, in order.
#[tokio::test]
async fn concurrent_pages_each_get_the_whole_log() {
    let addr = with_events(2000).await;
    let mut handles = Vec::new();
    for _ in 0..20 {
        handles.push(tokio::spawn(async move {
            let mut ids = Vec::new();
            let mut after = 0;
            loop {
                let (status, body) = get(
                    addr,
                    &format!("/api/projects/kiln/events?limit=1000&after={after}"),
                )
                .await;
                assert_eq!(status, 200);
                let page: Vec<Value> = serde_json::from_str(&body).unwrap();
                ids.extend(page.iter().map(|e| e["id"].as_i64().unwrap()));
                if page.len() < 1000 {
                    break;
                }
                after = *ids.last().unwrap();
            }
            ids
        }));
    }
    for h in handles {
        let ids = h.await.unwrap();
        assert_eq!(ids.len(), 2000);
        assert!(ids.windows(2).all(|w| w[0] < w[1]));
    }
}
