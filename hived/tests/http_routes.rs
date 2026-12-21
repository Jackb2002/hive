//! HTTP routes and the live stream, against an in-memory fake `Store` with realistic data.
//! Servers bind 127.0.0.1 port 0; nothing touches `~/.hive/hive.db` or port 7473.
//!
//! To look at the dashboard with this sample data:
//! `cargo test --test http_routes demo_server -- --ignored --nocapture`
//! (port `$HIVED_DEMO_PORT`, default 7480; set `HIVED_ASSETS=assets` to edit the page live).

use hived::event::{Event, EventKind, NeedsYouReason};
use hived::http::{self, AgentView, NeedsYouItem, ProjectState, ProjectSummary, Store};
use hived::model::{CheckItem, Level, Question, QuestionAbout, QuestionStatus, Stage, Task};
use hived::tools::{Claim, TaskView};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The write token these servers use (`serve_with`, so `~/.hive/token` is never read).
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

// ---------- fake store ----------

#[derive(Default)]
struct Inner {
    projects: Vec<ProjectState>,
    events: Vec<Event>,
}

/// Holds whole `ProjectState`s and the event log. Applies `task.stage` and `needs-you`
/// events to the board, so the demo moves like the real thing.
#[derive(Default)]
struct FakeStore(Mutex<Inner>);

impl Store for FakeStore {
    fn projects(&self) -> anyhow::Result<Vec<ProjectSummary>> {
        let inner = self.0.lock().unwrap();
        Ok(inner
            .projects
            .iter()
            .map(|p| ProjectSummary {
                name: p.name.clone(),
                root: p.root.clone(),
                agents_active: p.agents.len(),
                counts: Stage::ALL
                    .into_iter()
                    .map(|s| (s, p.tasks.iter().filter(|t| t.task.stage == s).count()))
                    .collect(),
                needs_you: p.needs_you.len(),
            })
            .collect())
    }

    fn project(&self, name: &str) -> anyhow::Result<Option<ProjectState>> {
        let inner = self.0.lock().unwrap();
        Ok(inner.projects.iter().find(|p| p.name == name).map(|p| {
            let mut p = p.clone();
            let mine: Vec<Event> = inner
                .events
                .iter()
                .filter(|e| e.project == name)
                .cloned()
                .collect();
            p.events = mine[mine.len().saturating_sub(100)..].to_vec();
            p
        }))
    }

    fn append_event(&self, event: &Event) -> anyhow::Result<i64> {
        let mut inner = self.0.lock().unwrap();
        let id = inner.events.len() as i64 + 1;
        let mut e = event.clone();
        e.id = Some(id);
        if let Some(p) = inner.projects.iter_mut().find(|p| p.name == e.project) {
            apply(p, &e);
        }
        inner.events.push(e);
        Ok(id)
    }

    fn events_after(&self, project: &str, after: i64, limit: usize) -> anyhow::Result<Vec<Event>> {
        let inner = self.0.lock().unwrap();
        Ok(inner
            .events
            .iter()
            .filter(|e| e.project == project && e.id.unwrap_or(0) > after)
            .take(limit)
            .cloned()
            .collect())
    }
}

fn apply(p: &mut ProjectState, e: &Event) {
    let Some(id) = &e.task else { return };
    match e.kind {
        EventKind::TaskStage => {
            let Some(to) = e.data["to"].as_str().and_then(|s| s.parse::<Stage>().ok()) else {
                return;
            };
            if let Some(t) = p.tasks.iter_mut().find(|t| &t.task.id == id) {
                t.task.stage = to;
                t.stage_since = e.ts.clone();
                if to == Stage::Done {
                    t.claim = None;
                }
            }
            if to != Stage::NeedsYou {
                p.needs_you.retain(|n| n.task.as_ref() != Some(id));
            }
            if to == Stage::Done {
                p.agents.retain(|a| a.task.as_ref() != Some(id));
            }
        }
        EventKind::NeedsYou => {
            let Ok(reason) = serde_json::from_value::<NeedsYouReason>(e.data["reason"].clone())
            else {
                return;
            };
            p.needs_you.retain(|n| n.task.as_ref() != Some(id));
            p.needs_you.push(NeedsYouItem {
                reason,
                task: Some(id.clone()),
                question: None,
                detail: match reason {
                    NeedsYouReason::Merge => "reviewed, ready to merge".into(),
                    NeedsYouReason::GateExhausted => "gate gave up, needs a decision".into(),
                    NeedsYouReason::ManualCheck => "manual checks to tick".into(),
                    _ => "waiting for you".into(),
                },
                since: e.ts.clone(),
            });
        }
        _ => {}
    }
}

// ---------- sample data ----------

/// UTC ISO 8601 for `secs_ago` seconds before now.
fn iso(secs_ago: u64) -> String {
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - secs_ago;
    let (days, rem) = ((t / 86_400) as i64, t % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

fn task(id: &str, title: &str, stage: Stage, depends: &[&str], files: &[&str]) -> Task {
    Task {
        id: id.into(),
        title: title.into(),
        stage,
        depends: depends.iter().map(|s| s.to_string()).collect(),
        owner: None,
        files: files.iter().map(|s| s.to_string()).collect(),
        spec: format!("docs/tasks/{}.md", id.to_lowercase()),
        done_when: vec![],
        role: None,
    }
}

fn view(t: Task, since: u64) -> TaskView {
    TaskView {
        ready: false,
        claim: None,
        stage_since: iso(since),
        blocked_reason: None,
        approved: false,
        needs_you_reason: None,
        start_requested: None,
        task: t,
    }
}

fn claimed(mut v: TaskView, agent: &str, level: Level, branch: &str, since: u64) -> TaskView {
    v.claim = Some(Claim {
        agent: agent.into(),
        level,
        branch: branch.into(),
        session: Some(format!("s-{branch}")),
        since: iso(since),
    });
    v.task.owner = Some(branch.into());
    v
}

fn agent(
    id: i64,
    role: &str,
    level: Level,
    model: &str,
    task: Option<&str>,
    since: u64,
) -> AgentView {
    AgentView {
        id,
        role: role.into(),
        level,
        model: Some(model.into()),
        session: Some(format!("s{id}")),
        task: task.map(Into::into),
        branch: task.map(|t| format!("wt/{}", t.to_lowercase())),
        since: iso(since),
    }
}

fn ev(
    secs_ago: u64,
    kind: &str,
    task: Option<&str>,
    agent: Option<(&str, &str)>,
    data: Value,
) -> Event {
    let mut v = json!({"ts": iso(secs_ago), "project": "kiln", "kind": kind, "data": data});
    if let Some(t) = task {
        v["task"] = json!(t);
        v["branch"] = json!(format!("wt/{}", t.to_lowercase()));
    }
    if let Some((a, l)) = agent {
        v["agent"] = json!(a);
        v["level"] = json!(l);
    }
    let e: Event = serde_json::from_value(v).unwrap();
    e.validate().unwrap();
    e
}

/// A project mid-flight, like the mock-up in docs/components/dashboard.md, and a quiet one.
fn sample() -> FakeStore {
    use Level::*;
    use Stage::*;
    let mut t1 = task("T1", "core types", Done, &[], &["kiln-core/**"]);
    t1.done_when = vec![CheckItem::new("cargo test passes", true)];
    let mut t2 = view(task("T2", "app shell", NeedsYou, &["T1"], &["app/**"]), 600);
    t2.task.done_when = vec![
        CheckItem::new("window opens", true),
        CheckItem::new("Manual check: the menu bar icon shows", true),
    ];
    let t2 = claimed(t2, "implementer", Senior, "wt/t2", 5400);
    let mut t3 = view(
        task("T3", "procmon", Building, &["T1"], &["kiln-procmon/**"]),
        720,
    );
    t3.task.done_when = vec![
        CheckItem::new("lists processes with CPU and memory", true),
        CheckItem::new("updates every second", false),
        CheckItem::new("Manual check: sort by clicking a column", false),
    ];
    let t3 = claimed(t3, "implementer", Senior, "wt/t3", 720);
    let t4 = claimed(
        view(
            task("T4", "diskmap", NeedsYou, &["T1"], &["kiln-diskmap/**"]),
            300,
        ),
        "implementer",
        Senior,
        "wt/t4",
        4000,
    );
    let mut t5 = view(
        task(
            "T5",
            "clipboard history",
            Verifying,
            &["T1"],
            &["kiln-clip/**"],
        ),
        95,
    );
    t5.task.done_when = vec![
        CheckItem::new("keeps the last 50 items", true),
        CheckItem::new("tests pass", false),
    ];
    let t5 = claimed(t5, "implementer", Senior, "wt/t5", 2100);
    let t6 = claimed(
        view(
            task(
                "T6",
                "settings window",
                Review,
                &["T2"],
                &["app/settings/**"],
            ),
            240,
        ),
        "reviewer",
        Lead,
        "wt/t6",
        240,
    );
    let mut t7 = view(
        task("T7", "color picker", Planned, &["T1"], &["kiln-picker/**"]),
        9000,
    );
    t7.ready = true;
    let t8 = view(
        task("T8", "hotkeys", Planned, &["T2", "T7"], &["app/hotkeys/**"]),
        9000,
    );
    let mut t9 = view(
        task("T9", "auto-update", Blocked, &[], &["app/update/**"]),
        3000,
    );
    t9.blocked_reason = Some("needs a signing certificate".into());
    let t10 = view(task("T10", "menu bar weather", Backlog, &[], &[]), 20000);

    let kiln = ProjectState {
        rules: Default::default(),
        paused: None,
        name: "kiln".into(),
        root: "/Users/me/Projects/kiln".into(),
        tasks: vec![view(t1, 86000), t2, t3, t4, t5, t6, t7, t8, t9, t10],
        agents: vec![
            agent(1, "organiser", Lead, "opus", None, 7200),
            agent(2, "implementer", Senior, "sonnet", Some("T3"), 720),
            agent(3, "implementer", Senior, "sonnet", Some("T5"), 2100),
            agent(4, "reviewer", Lead, "opus", Some("T6"), 240),
            agent(5, "tester", Junior, "haiku", Some("T6"), 200),
        ],
        needs_you: vec![
            NeedsYouItem {
                reason: NeedsYouReason::GateExhausted,
                task: Some("T4".into()),
                question: None,
                detail: "gate failed 3×, needs a decision".into(),
                since: iso(300),
            },
            NeedsYouItem {
                reason: NeedsYouReason::Merge,
                task: Some("T2".into()),
                question: None,
                detail: "reviewed, ready to merge".into(),
                since: iso(120),
            },
        ],
        open_questions: vec![Question {
            id: "Q1".into(),
            text: "Should diskmap follow symlinks?".into(),
            task: Some("T4".into()),
            about: QuestionAbout::Project,
            context: None,
            status: QuestionStatus::Open,
            answer: None,
            raised_at: iso(280),
            answered_at: None,
        }],
        events: vec![],
    };
    let hive = ProjectState {
        rules: Default::default(),
        paused: None,
        name: "hive".into(),
        root: "/Users/me/Projects/hive".into(),
        tasks: vec![view(
            task("H1", "storage", Planned, &[], &["hived/src/store/**"]),
            100,
        )],
        agents: vec![],
        needs_you: vec![],
        open_questions: vec![],
        events: vec![],
    };

    let imp = Some(("implementer", "senior"));
    let history = vec![
        ev(
            7300,
            "session.start",
            None,
            None,
            json!({"source": "startup", "model": "claude-opus-5-5"}),
        ),
        ev(5400, "task.claim", Some("T2"), imp, json!({})),
        ev(
            5400,
            "task.stage",
            Some("T2"),
            imp,
            json!({"from": "planned", "to": "building"}),
        ),
        ev(4000, "task.claim", Some("T4"), imp, json!({})),
        ev(
            4000,
            "task.stage",
            Some("T4"),
            imp,
            json!({"from": "planned", "to": "building"}),
        ),
        ev(2100, "task.claim", Some("T5"), imp, json!({})),
        ev(
            2100,
            "task.stage",
            Some("T5"),
            imp,
            json!({"from": "planned", "to": "building"}),
        ),
        ev(
            1500,
            "gate.run",
            Some("T4"),
            imp,
            json!({"result": "fail", "attempt": 1, "max": 2, "seconds": 41}),
        ),
        ev(
            1400,
            "task.stage",
            Some("T2"),
            imp,
            json!({"from": "building", "to": "verifying"}),
        ),
        ev(
            1380,
            "gate.run",
            Some("T2"),
            imp,
            json!({"result": "pass", "attempt": 1, "max": 2, "seconds": 37}),
        ),
        ev(
            1379,
            "task.stage",
            Some("T2"),
            None,
            json!({"from": "verifying", "to": "review"}),
        ),
        ev(
            1200,
            "review.finding",
            Some("T2"),
            Some(("reviewer", "lead")),
            json!({"severity": "minor", "file": "app/src/menu.rs", "summary": "unwrap on a missing icon"}),
        ),
        ev(
            900,
            "gate.run",
            Some("T4"),
            imp,
            json!({"result": "fail", "attempt": 2, "max": 2, "seconds": 44}),
        ),
        ev(720, "task.claim", Some("T3"), imp, json!({})),
        ev(
            720,
            "task.stage",
            Some("T3"),
            imp,
            json!({"from": "planned", "to": "building"}),
        ),
        ev(
            700,
            "agent.start",
            Some("T3"),
            imp,
            json!({"role": "implementer", "model": "sonnet", "id": "a2"}),
        ),
        ev(
            600,
            "task.stage",
            Some("T2"),
            None,
            json!({"from": "review", "to": "needs-you"}),
        ),
        ev(
            600,
            "needs-you",
            Some("T2"),
            None,
            json!({"reason": "merge"}),
        ),
        ev(
            310,
            "gate.run",
            Some("T4"),
            imp,
            json!({"result": "fail", "attempt": 3, "max": 2, "seconds": 39}),
        ),
        ev(
            300,
            "task.stage",
            Some("T4"),
            imp,
            json!({"from": "verifying", "to": "needs-you", "reason": "gate gave up"}),
        ),
        ev(
            300,
            "needs-you",
            Some("T4"),
            imp,
            json!({"reason": "gate-exhausted"}),
        ),
        ev(
            280,
            "question.open",
            Some("T4"),
            imp,
            json!({"id": "Q1", "text": "Should diskmap follow symlinks?"}),
        ),
        ev(
            240,
            "task.stage",
            Some("T6"),
            None,
            json!({"from": "verifying", "to": "review"}),
        ),
        ev(
            200,
            "agent.start",
            Some("T6"),
            Some(("tester", "junior")),
            json!({"role": "tester", "model": "haiku", "id": "a5"}),
        ),
        ev(
            150,
            "review.finding",
            Some("T6"),
            Some(("reviewer", "lead")),
            json!({"severity": "blocking", "file": "app/settings/mod.rs", "summary": "settings are not saved on quit"}),
        ),
        ev(
            140,
            "review.finding",
            Some("T6"),
            Some(("tester", "junior")),
            json!({"severity": "minor", "file": "app/settings/view.rs", "summary": "tab order skips the theme picker"}),
        ),
        ev(
            95,
            "task.stage",
            Some("T5"),
            imp,
            json!({"from": "building", "to": "verifying"}),
        ),
        ev(
            60,
            "gate.run",
            Some("T5"),
            imp,
            json!({"result": "fail", "attempt": 1, "max": 3, "seconds": 52}),
        ),
        ev(
            30,
            "gate.run",
            Some("T5"),
            imp,
            json!({"result": "pass", "attempt": 2, "max": 3, "seconds": 48}),
        ),
    ];
    let mut events = history;
    for (i, e) in events.iter_mut().enumerate() {
        e.id = Some(i as i64 + 1);
    }
    FakeStore(Mutex::new(Inner {
        projects: vec![kiln, hive],
        events,
    }))
}

// ---------- a tiny HTTP client ----------

async fn start(store: Arc<FakeStore>) -> SocketAddr {
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, store, TOKEN.into()));
    addr
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
}

async fn request(addr: SocketAddr, method: &str, path: &str, body: &str) -> Reply {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Reply {
        status,
        head: head.to_lowercase(),
        body: body.to_string(),
    }
}

/// Opens a stream and returns the socket once the response head has arrived.
async fn open_stream(addr: SocketAddr, path: &str, extra: &str) -> (TcpStream, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n{extra}\r\n"
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let got = read_until(&mut s, "\r\n\r\n", String::new()).await;
    (s, got)
}

/// Reads until `needle` shows up (or panics after 5 s); returns everything read so far.
async fn read_until(s: &mut TcpStream, needle: &str, mut got: String) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut buf = [0u8; 4096];
    while !got.contains(needle) {
        let n = tokio::time::timeout_at(deadline, s.read(&mut buf))
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {needle:?}; got:\n{got}"))
            .unwrap();
        assert!(n > 0, "stream closed waiting for {needle:?}; got:\n{got}");
        got.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    got
}

fn new_event(kind: &str, task: &str, data: Value) -> String {
    json!({"ts": iso(0), "project": "kiln", "kind": kind, "task": task, "data": data}).to_string()
}

// ---------- tests ----------

#[tokio::test]
async fn binds_loopback_only() {
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    assert!(addr.ip().is_loopback(), "{addr}");
    assert_ne!(addr.port(), http::PORT);
}

#[tokio::test]
async fn dashboard_page_and_assets() {
    let addr = start(Arc::new(sample())).await;
    let r = request(addr, "GET", "/", "").await;
    assert_eq!(r.status, 200);
    assert!(r.head.contains("content-type: text/html"), "{}", r.head);
    assert!(r.body.contains("/assets/dashboard.js") && r.body.contains("/assets/dashboard.css"));

    let r = request(addr, "GET", "/assets/dashboard.js", "").await;
    assert_eq!(r.status, 200);
    assert!(
        r.head.contains("content-type: text/javascript"),
        "{}",
        r.head
    );
    assert!(r.body.contains("EventSource"));

    let r = request(addr, "GET", "/assets/dashboard.css", "").await;
    assert_eq!(r.status, 200);
    assert!(r.head.contains("content-type: text/css"));
    assert!(r.body.contains("prefers-color-scheme: dark"));

    let r = request(addr, "GET", "/assets/secret.txt", "").await;
    assert_eq!(r.status, 404);
    assert_eq!(r.json(), json!({"error": "no asset secret.txt"}));
}

#[tokio::test]
async fn post_events() {
    let store = Arc::new(sample());
    let addr = start(store.clone()).await;
    let body = new_event(
        "task.stage",
        "T3",
        json!({"from": "building", "to": "verifying"}),
    );
    let r = request(addr, "POST", "/events", &body).await;
    assert_eq!(r.status, 202);
    let id = r.json()["id"].as_i64().unwrap();
    assert_eq!(id, 30);

    // Stored, applied, and in the project's events.
    let state = store.project("kiln").unwrap().unwrap();
    assert_eq!(state.events.last().unwrap().id, Some(id));
    let t3 = state.tasks.iter().find(|t| t.task.id == "T3").unwrap();
    assert_eq!(t3.task.stage, Stage::Verifying);

    // A sent id is ignored.
    let mut with_id: Value = serde_json::from_str(&body).unwrap();
    with_id["id"] = json!(999);
    let r = request(addr, "POST", "/events", &with_id.to_string()).await;
    assert_eq!(r.json(), json!({"id": 31}));

    let r = request(addr, "POST", "/events", "{not json").await;
    assert_eq!(r.status, 400);
    assert!(r.json()["error"].is_string());

    let r = request(
        addr,
        "POST",
        "/events",
        &new_event("gate.run", "T3", json!({})),
    )
    .await;
    assert_eq!(r.status, 400);
    assert!(
        r.json()["error"].as_str().unwrap().contains("gate.run"),
        "{}",
        r.body
    );
}

#[tokio::test]
async fn project_routes() {
    let addr = start(Arc::new(sample())).await;
    let r = request(addr, "GET", "/api/projects", "").await;
    assert_eq!(r.status, 200);
    let list: Vec<ProjectSummary> = serde_json::from_str(&r.body).unwrap();
    assert_eq!(list.len(), 2);
    let kiln = &list[0];
    assert_eq!(
        (kiln.name.as_str(), kiln.agents_active, kiln.needs_you),
        ("kiln", 5, 2)
    );
    assert_eq!(kiln.counts.len(), Stage::ALL.len());
    assert_eq!(kiln.counts[&Stage::NeedsYou], 2);
    assert_eq!(r.json()[0]["counts"]["needs-you"], json!(2));

    let r = request(addr, "GET", "/api/projects/kiln", "").await;
    assert_eq!(r.status, 200);
    let state: ProjectState = serde_json::from_str(&r.body).unwrap();
    assert_eq!(state.tasks.len(), 10);
    assert_eq!(state.events.len(), 29);
    assert_eq!(state.needs_you[0].reason, NeedsYouReason::GateExhausted);
    let v = r.json();
    assert_eq!(v["tasks"][2]["claim"]["level"], json!("senior"));
    assert_eq!(v["needs_you"][0]["reason"], json!("gate-exhausted"));

    let r = request(addr, "GET", "/api/projects/nope", "").await;
    assert_eq!(r.status, 404);
    assert_eq!(r.json(), json!({"error": "no project nope"}));
}

#[tokio::test]
async fn stream_sends_new_events() {
    let addr = start(Arc::new(sample())).await;
    let (mut s, head) = open_stream(addr, "/api/projects/kiln/stream", "").await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(
        head.to_lowercase()
            .contains("content-type: text/event-stream"),
        "{head}"
    );

    // No cursor: only events after the newest, so nothing from history.
    let body = new_event(
        "task.stage",
        "T3",
        json!({"from": "building", "to": "verifying"}),
    );
    let r = request(addr, "POST", "/events", &body).await;
    let id = r.json()["id"].as_i64().unwrap();
    let got = read_until(&mut s, &format!("id: {id}\n"), head).await;
    assert!(!got.contains("id: 29\n"), "replayed history:\n{got}");
    let data = got
        .lines()
        .find_map(|l| l.strip_prefix("data: "))
        .expect("a data line");
    let e: Event = serde_json::from_str(data).unwrap();
    assert_eq!(
        (e.id, e.kind, e.task.as_deref()),
        (Some(id), EventKind::TaskStage, Some("T3"))
    );

    // And the next one too.
    let r = request(
        addr,
        "POST",
        "/events",
        &new_event("needs-you", "T3", json!({"reason": "decision"})),
    )
    .await;
    let id2 = r.json()["id"].as_i64().unwrap();
    let got = read_until(&mut s, &format!("id: {id2}\n"), got).await;
    assert!(got.contains(r#""kind":"needs-you""#), "{got}");
}

#[tokio::test]
async fn stream_resumes_after_cursor() {
    let addr = start(Arc::new(sample())).await;
    // `?after=27`: events 28 and 29 come straight away.
    let (mut s, head) = open_stream(addr, "/api/projects/kiln/stream?after=27", "").await;
    let got = read_until(&mut s, "id: 29\n", head).await;
    assert!(
        got.contains("id: 28\n") && !got.contains("id: 27\n"),
        "{got}"
    );

    // A reconnecting browser's Last-Event-ID wins over the URL's `after`.
    let (mut s, head) = open_stream(
        addr,
        "/api/projects/kiln/stream?after=5",
        "Last-Event-ID: 28\r\n",
    )
    .await;
    let got = read_until(&mut s, "id: 29\n", head).await;
    assert!(
        !got.contains("id: 6\n") && !got.contains("id: 28\n"),
        "{got}"
    );

    // Only this project's events.
    let (mut s, head) = open_stream(addr, "/api/projects/hive/stream?after=0", "").await;
    request(
        addr,
        "POST",
        "/events",
        &json!({"ts": iso(0), "project": "hive", "kind": "session.start"}).to_string(),
    )
    .await;
    let got = read_until(&mut s, "id: 30\n", head).await;
    assert!(!got.contains("id: 29\n"), "{got}");
}

#[tokio::test]
async fn stream_unknown_project_is_404() {
    let addr = start(Arc::new(sample())).await;
    let r = request(addr, "GET", "/api/projects/nope/stream", "").await;
    assert_eq!(r.status, 404);
    assert_eq!(r.json(), json!({"error": "no project nope"}));
}

/// Not a test: serves the sample data and keeps it moving, to look at the dashboard.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn demo_server() {
    let port = std::env::var("HIVED_DEMO_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(7480);
    assert_ne!(port, http::PORT, "use another port than hived's own");
    let store = Arc::new(sample());
    let listener = http::bind(port).await.unwrap();
    eprintln!(
        "demo dashboard on http://{}",
        listener.local_addr().unwrap()
    );
    let sim = store.clone();
    tokio::spawn(async move {
        let imp = Some(("implementer", "senior"));
        let script = [
            (
                "gate.run",
                "T3",
                imp,
                json!({"result": "fail", "attempt": 1, "max": 3, "seconds": 33}),
            ),
            (
                "task.stage",
                "T5",
                imp,
                json!({"from": "verifying", "to": "review"}),
            ),
            (
                "review.finding",
                "T5",
                Some(("reviewer", "lead")),
                json!({"severity": "minor", "file": "kiln-clip/src/lib.rs", "summary": "history cap is hard-coded"}),
            ),
            (
                "task.stage",
                "T3",
                imp,
                json!({"from": "building", "to": "verifying"}),
            ),
            (
                "gate.run",
                "T3",
                imp,
                json!({"result": "pass", "attempt": 2, "max": 3, "seconds": 35}),
            ),
            (
                "task.stage",
                "T3",
                None,
                json!({"from": "verifying", "to": "review"}),
            ),
            (
                "task.stage",
                "T5",
                None,
                json!({"from": "review", "to": "needs-you"}),
            ),
            ("needs-you", "T5", None, json!({"reason": "merge"})),
            (
                "tool.use",
                "T6",
                Some(("tester", "junior")),
                json!({"tool": "Bash"}),
            ),
        ];
        for (kind, task, who, data) in script.into_iter().cycle() {
            tokio::time::sleep(Duration::from_secs(6)).await;
            sim.append_event(&ev(0, kind, Some(task), who, data))
                .unwrap();
        }
    });
    http::serve_with(listener, store, TOKEN.into())
        .await
        .unwrap();
}
