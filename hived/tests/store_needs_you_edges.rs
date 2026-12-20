//! Edge cases for `TaskView.needs_you_reason` (T1): re-entry in the same second, odd reason
//! strings, questions and answers, out-of-band events, concurrent moves, and the HTTP JSON
//! (`GET /api/projects/{p}`) and old-client parsing.
//!
//! Tests marked `#[ignore = "finding ..."]` assert the behaviour the spec asks for and fail
//! on this branch; run them with `cargo test --test store_needs_you_edges -- --ignored`.
//! Servers bind 127.0.0.1 port 0 with a fixed token (`serve_with`), in-memory SQLite only:
//! nothing touches `~/.hive`, port 7473 or the kiln folder.

use hived::board;
use hived::event::{Event, EventKind, NeedsYouReason};
use hived::http::{self, ProjectState, Store};
use hived::model::{Level, Stage};
use hived::store::SqliteStore;
use hived::tools::*;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "edgecafeedgecafeedgecafeedgecafeedgecafeedgecafeedgecafeedgecafe";

const BOARD: &str = "\
# Board: kiln

## T1: One
- status: review
- files: a/**

## T2: Two
- status: planned
- files: b/**

## T3: Three
- status: verifying
- files: c/**
- done-when:
  - [ ] Manual check: reads well

## T4: Four
- status: review
- files: d/**
";

fn store() -> SqliteStore {
    let s = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s1");
    s.register_project("kiln", "/src/kiln", "[project]\nname = \"kiln\"\n")
        .unwrap();
    s.import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    s
}

fn claim(s: &SqliteStore, id: &str) {
    s.claim_task(ClaimTaskInput {
        id: id.into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: format!("wt/{id}"),
    })
    .unwrap();
}

fn mv(s: &SqliteStore, id: &str, to: Stage, reason: Option<&str>) -> TaskView {
    s.move_task(MoveTaskInput {
        id: id.into(),
        to,
        reason: reason.map(String::from),
    })
    .unwrap()
}

fn listed(s: &SqliteStore, id: &str) -> TaskView {
    s.list_tasks(ListTasksInput { stage: None })
        .unwrap()
        .into_iter()
        .find(|v| v.task.id == id)
        .unwrap()
}

fn event(json: &str) -> Event {
    serde_json::from_str(json).unwrap()
}

// ---------- stage coverage ----------

#[test]
fn reason_is_none_in_every_stage_but_needs_you() {
    let s = store();
    for st in Stage::ALL {
        if st == Stage::NeedsYou {
            continue;
        }
        for v in s.list_tasks(ListTasksInput { stage: None }).unwrap() {
            if v.task.stage == st {
                assert_eq!(v.needs_you_reason, None, "{} in {st}", v.task.id);
            }
        }
    }
    // Walk T2 (planned) through Building and Verifying: no reason until it reaches needs-you.
    claim(&s, "T2");
    assert_eq!(listed(&s, "T2").needs_you_reason, None);
    mv(&s, "T2", Stage::Verifying, None);
    assert_eq!(listed(&s, "T2").needs_you_reason, None);
    mv(&s, "T2", Stage::NeedsYou, Some("permission: rm"));
    assert_eq!(
        listed(&s, "T2").needs_you_reason,
        Some(NeedsYouReason::Permission)
    );
    mv(&s, "T2", Stage::Done, None);
    assert_eq!(listed(&s, "T2").needs_you_reason, None);
}

#[test]
fn done_after_needs_you_clears_the_reason() {
    let s = store();
    mv(&s, "T1", Stage::NeedsYou, Some("merge"));
    assert_eq!(
        listed(&s, "T1").needs_you_reason,
        Some(NeedsYouReason::Merge)
    );
    let v = mv(&s, "T1", Stage::Done, None);
    assert_eq!(v.needs_you_reason, None);
    assert_eq!(listed(&s, "T1").needs_you_reason, None);
}

// ---------- re-entry and staleness ----------

#[test]
fn reentry_in_the_same_second_takes_the_new_reason_not_the_old() {
    // Everything here happens within one wall-clock second (ts has 1 s resolution).
    let s = store();
    mv(&s, "T1", Stage::NeedsYou, Some("decision: a"));
    mv(&s, "T1", Stage::Review, None);
    let v = mv(&s, "T1", Stage::NeedsYou, Some("permission: rm"));
    assert_eq!(v.needs_you_reason, Some(NeedsYouReason::Permission));
    assert_eq!(
        listed(&s, "T1").needs_you_reason,
        Some(NeedsYouReason::Permission)
    );
}

#[test]
fn reentry_without_a_reason_does_not_keep_the_previous_stay_reason() {
    let s = store();
    mv(&s, "T1", Stage::NeedsYou, Some("permission: rm"));
    mv(&s, "T1", Stage::Review, None);
    // From review with no reason: `merge`, not the old `permission`.
    let v = mv(&s, "T1", Stage::NeedsYou, None);
    assert_eq!(v.needs_you_reason, Some(NeedsYouReason::Merge));
}

#[test]
fn needs_you_to_building_to_needs_you_recomputes() {
    let s = store();
    claim(&s, "T2");
    mv(&s, "T2", Stage::Verifying, None);
    mv(&s, "T2", Stage::NeedsYou, Some("decision: x"));
    let b = mv(&s, "T2", Stage::Building, None);
    assert_eq!(b.needs_you_reason, None);
    mv(&s, "T2", Stage::Verifying, None);
    let v = mv(&s, "T2", Stage::NeedsYou, None);
    assert_eq!(v.needs_you_reason, Some(NeedsYouReason::GateExhausted));
}

#[test]
fn many_fast_cycles_end_on_the_last_reason() {
    let s = store();
    let reasons = [
        "merge",
        "decision: a",
        "permission: b",
        "answer: c",
        "gate-exhausted",
    ];
    for i in 0..200 {
        let r = reasons[i % reasons.len()];
        mv(&s, "T1", Stage::NeedsYou, Some(r));
        mv(&s, "T1", Stage::Review, None);
    }
    mv(&s, "T1", Stage::NeedsYou, Some("permission: last"));
    assert_eq!(
        listed(&s, "T1").needs_you_reason,
        Some(NeedsYouReason::Permission)
    );
}

// ---------- reason strings ----------

#[test]
fn reason_word_is_matched_case_and_punctuation_insensitively() {
    let s = store();
    for (r, want) in [
        ("PERMISSION!: rm", NeedsYouReason::Permission),
        ("Decision: which crate", NeedsYouReason::Decision),
        ("manual-check: tick it", NeedsYouReason::ManualCheck),
        ("gate-exhausted", NeedsYouReason::GateExhausted),
        ("merge", NeedsYouReason::Merge),
    ] {
        let v = mv(&s, "T1", Stage::NeedsYou, Some(r));
        assert_eq!(v.needs_you_reason, Some(want), "reason {r:?}");
        mv(&s, "T1", Stage::Review, None);
    }
}

#[test]
fn unknown_or_empty_reason_words_fall_back_by_origin() {
    let s = store();
    // From review: merge. From verifying: gate-exhausted.
    for r in [
        "",
        "bogus: x",
        "merge-ready",
        "décision: x",
        "!!!",
        "answered: x",
    ] {
        let v = mv(&s, "T1", Stage::NeedsYou, Some(r));
        assert_eq!(
            v.needs_you_reason,
            Some(NeedsYouReason::Merge),
            "reason {r:?}"
        );
        mv(&s, "T1", Stage::Review, None);
    }
}

#[test]
fn huge_reason_does_not_break_the_derivation() {
    let s = store();
    let big = format!("permission: {}", "x".repeat(1_000_000));
    let v = mv(&s, "T1", Stage::NeedsYou, Some(&big));
    assert_eq!(v.needs_you_reason, Some(NeedsYouReason::Permission));
    mv(&s, "T1", Stage::Review, None);
    let junk = "é".repeat(500_000);
    let v = mv(&s, "T1", Stage::NeedsYou, Some(&junk));
    assert_eq!(v.needs_you_reason, Some(NeedsYouReason::Merge));
}

#[test]
#[ignore = "finding F4 (low): a leading space makes the first word empty, so the named reason is ignored"]
fn leading_whitespace_before_the_reason_word_is_ignored() {
    let s = store();
    let v = mv(&s, "T1", Stage::NeedsYou, Some("  permission: rm"));
    assert_eq!(v.needs_you_reason, Some(NeedsYouReason::Permission));
}

// ---------- questions and answers ----------

#[test]
fn an_ask_on_a_task_gives_answer_and_answering_keeps_it_in_needs_you() {
    let s = store();
    claim(&s, "T2");
    let q = s
        .ask(AskInput {
            question: "Which size?".into(),
            task: Some("T2".into()),
            about: None,
            context: None,
        })
        .unwrap();
    assert_eq!(
        listed(&s, "T2").needs_you_reason,
        Some(NeedsYouReason::Answer)
    );
    s.answer(AnswerInput {
        id: q.id.clone(),
        text: "medium".into(),
    })
    .unwrap();
    // The answer does not move the task: it is still in needs-you.
    assert_eq!(listed(&s, "T2").task.stage, Stage::NeedsYou);
}

#[test]
#[ignore = "finding F2 (medium): after the question is answered the task still reads `answer` although nothing is asked"]
fn answered_question_does_not_leave_a_stale_answer_reason() {
    let s = store();
    claim(&s, "T2");
    let q = s
        .ask(AskInput {
            question: "Which size?".into(),
            task: Some("T2".into()),
            about: None,
            context: None,
        })
        .unwrap();
    s.answer(AnswerInput {
        id: q.id.clone(),
        text: "medium".into(),
    })
    .unwrap();
    assert_ne!(
        listed(&s, "T2").needs_you_reason,
        Some(NeedsYouReason::Answer),
        "no question is open on T2 any more"
    );
}

#[test]
#[ignore = "finding F3 (low): an open question on a task already in needs-you overrides its reason; the spec says the reason comes from the move"]
fn a_question_asked_while_in_needs_you_does_not_replace_the_move_reason() {
    let s = store();
    mv(&s, "T1", Stage::NeedsYou, Some("decision: which crate"));
    s.ask(AskInput {
        question: "Also which size?".into(),
        task: Some("T1".into()),
        about: None,
        context: None,
    })
    .unwrap();
    assert_eq!(
        listed(&s, "T1").needs_you_reason,
        Some(NeedsYouReason::Decision)
    );
}

#[test]
fn a_project_question_never_gives_a_task_a_reason() {
    let s = store();
    s.ask(AskInput {
        question: "Project question".into(),
        task: None,
        about: None,
        context: None,
    })
    .unwrap();
    assert_eq!(listed(&s, "T1").needs_you_reason, None);
}

// ---------- events that do not come from a stage move ----------

#[test]
fn a_needs_you_event_older_than_the_stage_is_ignored() {
    let s = store();
    mv(&s, "T1", Stage::NeedsYou, Some("decision: x"));
    s.append_event(&event(
        r#"{"ts":"2000-01-01T00:00:00Z","project":"kiln","kind":"needs-you","task":"T1","data":{"reason":"merge"}}"#,
    ))
    .unwrap();
    assert_eq!(
        listed(&s, "T1").needs_you_reason,
        Some(NeedsYouReason::Decision)
    );
}

#[test]
#[ignore = "finding F1 (low): POST /events (token-guarded) accepts a needs-you event for a task already in needs-you and that changes its reason without a stage move"]
fn an_out_of_band_needs_you_event_does_not_change_the_reason() {
    let s = store();
    mv(&s, "T1", Stage::NeedsYou, Some("decision: x"));
    s.append_event(&event(
        r#"{"ts":"2999-01-01T00:00:00Z","project":"kiln","kind":"needs-you","task":"T1","data":{"reason":"merge"}}"#,
    ))
    .unwrap();
    assert_eq!(
        listed(&s, "T1").needs_you_reason,
        Some(NeedsYouReason::Decision)
    );
}

// ---------- concurrency ----------

#[test]
fn concurrent_moves_of_distinct_tasks_keep_their_own_reasons() {
    let s = store();
    let board_ids = ["T1", "T4"];
    // Two review tasks, each moved in from several threads with a different reason each.
    let reasons = ["merge", "permission: a", "decision: b", "gate-exhausted"];
    std::thread::scope(|scope| {
        for (i, id) in board_ids.iter().enumerate() {
            let s = &s;
            scope.spawn(move || {
                let r = reasons[i * 2];
                let v = mv(s, id, Stage::NeedsYou, Some(r));
                assert!(v.needs_you_reason.is_some());
                mv(s, id, Stage::Review, None);
                mv(s, id, Stage::NeedsYou, Some(reasons[i * 2 + 1]));
            });
        }
        // Concurrent readers must always see a self-consistent view.
        for _ in 0..4 {
            let s = &s;
            scope.spawn(move || {
                for _ in 0..200 {
                    for v in s.list_tasks(ListTasksInput { stage: None }).unwrap() {
                        if v.task.stage != Stage::NeedsYou {
                            assert_eq!(v.needs_you_reason, None);
                        }
                    }
                }
            });
        }
    });
    assert_eq!(
        listed(&s, "T1").needs_you_reason,
        Some(NeedsYouReason::Permission)
    );
    assert_eq!(
        listed(&s, "T4").needs_you_reason,
        Some(NeedsYouReason::GateExhausted)
    );
}

#[test]
fn concurrent_flip_flops_on_one_task_end_on_the_latest_needs_you_event() {
    let s = store();
    std::thread::scope(|scope| {
        for t in 0..2 {
            let s = &s;
            scope.spawn(move || {
                for i in 0..30 {
                    let r = if (i + t) % 2 == 0 {
                        "permission: x"
                    } else {
                        "decision: y"
                    };
                    // Moves may be refused by the stage check; that is fine, not a failure.
                    let _ = s.move_task(MoveTaskInput {
                        id: "T1".into(),
                        to: Stage::NeedsYou,
                        reason: Some(r.into()),
                    });
                    let _ = s.move_task(MoveTaskInput {
                        id: "T1".into(),
                        to: Stage::Review,
                        reason: None,
                    });
                }
            });
        }
    });
    let v = listed(&s, "T1");
    if v.task.stage == Stage::NeedsYou {
        let last = s
            .events_after("kiln", 0, 100_000)
            .unwrap()
            .into_iter()
            .rev()
            .find(|e| e.kind == EventKind::NeedsYou && e.task.as_deref() == Some("T1"))
            .expect("a needs-you event");
        let want: NeedsYouReason = serde_json::from_value(last.data["reason"].clone()).unwrap();
        assert_eq!(v.needs_you_reason, Some(want));
    } else {
        assert_eq!(v.needs_you_reason, None);
    }
}

// ---------- JSON and old clients ----------

#[test]
fn a_task_view_without_the_field_still_parses() {
    let s = store();
    let mut v = serde_json::to_value(listed(&s, "T1")).unwrap();
    assert!(
        v.get("needs_you_reason").is_some(),
        "field is always serialised"
    );
    v.as_object_mut().unwrap().remove("needs_you_reason");
    let parsed: TaskView = serde_json::from_value(v).unwrap();
    assert_eq!(parsed.needs_you_reason, None);
}

#[test]
fn a_task_view_with_null_or_an_extra_unknown_field_parses() {
    let s = store();
    let mut v = serde_json::to_value(listed(&s, "T1")).unwrap();
    v["future_field"] = json!({"x": 1});
    v["needs_you_reason"] = Value::Null;
    let parsed: TaskView = serde_json::from_value(v).unwrap();
    assert_eq!(parsed.needs_you_reason, None);
}

#[test]
fn every_reason_serialises_to_the_kebab_name_the_items_use() {
    for (r, name) in [
        (NeedsYouReason::ManualCheck, "manual-check"),
        (NeedsYouReason::Merge, "merge"),
        (NeedsYouReason::Decision, "decision"),
        (NeedsYouReason::Answer, "answer"),
        (NeedsYouReason::Permission, "permission"),
        (NeedsYouReason::GateExhausted, "gate-exhausted"),
    ] {
        assert_eq!(serde_json::to_value(r).unwrap(), json!(name));
    }
}

// ---------- HTTP ----------

struct Server {
    addr: SocketAddr,
    store: Arc<SqliteStore>,
}

async fn start() -> Server {
    let store = Arc::new(store());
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
}

async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &str,
) -> Reply {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let token = token.map_or(String::new(), |t| format!("X-Hive-Token: {t}\r\n"));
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
    Reply {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        body: body.to_string(),
    }
}

async fn get(addr: SocketAddr, path: &str) -> Reply {
    send(addr, "GET", path, None, "").await
}

async fn post(addr: SocketAddr, path: &str, body: Value) -> Reply {
    send(addr, "POST", path, Some(TOKEN), &body.to_string()).await
}

fn task_json(project: &Value, id: &str) -> Value {
    project["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .cloned()
        .unwrap()
}

#[tokio::test]
async fn get_project_carries_the_reason_per_task_and_null_elsewhere() {
    let s = start().await;
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T1/move",
        json!({"to": "needs-you", "reason": "permission: rm"}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["needs_you_reason"], "permission");
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T3/move",
        json!({"to": "needs-you"}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);

    let p = get(s.addr, "/api/projects/kiln").await;
    assert_eq!(p.status, 200, "{}", p.body);
    let j = p.json();
    assert_eq!(task_json(&j, "T1")["needs_you_reason"], "permission");
    // T3 has an unticked manual item, which wins over its verifying origin (manual-check).
    assert_eq!(task_json(&j, "T3")["needs_you_reason"], "manual-check");
    for id in ["T2", "T4"] {
        let t = task_json(&j, id);
        assert!(t.get("needs_you_reason").is_some(), "{id} key present");
        assert!(t["needs_you_reason"].is_null(), "{id}");
    }
    // The body parses with the client-side struct too.
    let ps: ProjectState = serde_json::from_str(&p.body).unwrap();
    let t1 = ps.tasks.iter().find(|t| t.task.id == "T1").unwrap();
    assert_eq!(t1.needs_you_reason, Some(NeedsYouReason::Permission));
}

#[tokio::test]
async fn the_task_reason_agrees_with_the_needs_you_item_for_the_same_task() {
    let s = start().await;
    post(
        s.addr,
        "/api/projects/kiln/tasks/T1/move",
        json!({"to": "needs-you", "reason": "decision: a crate"}),
    )
    .await;
    post(
        s.addr,
        "/api/projects/kiln/tasks/T4/move",
        json!({"to": "needs-you"}),
    )
    .await;
    let ps: ProjectState =
        serde_json::from_str(&get(s.addr, "/api/projects/kiln").await.body).unwrap();
    assert!(!ps.needs_you.is_empty());
    for item in &ps.needs_you {
        let Some(id) = &item.task else { continue };
        let t = ps.tasks.iter().find(|t| &t.task.id == id).unwrap();
        assert_eq!(t.needs_you_reason, Some(item.reason), "{id}");
    }
}

#[tokio::test]
async fn a_task_that_leaves_needs_you_over_http_drops_the_reason() {
    let s = start().await;
    post(
        s.addr,
        "/api/projects/kiln/tasks/T1/move",
        json!({"to": "needs-you", "reason": "merge"}),
    )
    .await;
    let r = post(
        s.addr,
        "/api/projects/kiln/tasks/T1/move",
        json!({"to": "review"}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["needs_you_reason"].is_null());
    let ps = get(s.addr, "/api/projects/kiln").await.json();
    assert!(task_json(&ps, "T1")["needs_you_reason"].is_null());
}

#[tokio::test]
async fn approving_a_merge_keeps_the_reason() {
    let s = start().await;
    post(
        s.addr,
        "/api/projects/kiln/tasks/T1/move",
        json!({"to": "needs-you"}),
    )
    .await;
    let r = post(s.addr, "/api/projects/kiln/tasks/T1/approve", json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["needs_you_reason"], "merge");
    assert_eq!(r.json()["approved"], true);
}

#[tokio::test]
async fn an_answer_over_http_leaves_the_task_in_needs_you_with_the_reason_it_had() {
    let s = start().await;
    // Asked through the store (there is no ask route); the move into needs-you is the ask's.
    s.store
        .ask(AskInput {
            question: "Which size?".into(),
            task: Some("T4".into()),
            about: None,
            context: None,
        })
        .unwrap();
    let ps = get(s.addr, "/api/projects/kiln").await.json();
    assert_eq!(task_json(&ps, "T4")["needs_you_reason"], "answer");
    let r = post(
        s.addr,
        "/api/projects/kiln/questions/Q1/answer",
        json!({"text": "medium"}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let ps = get(s.addr, "/api/projects/kiln").await.json();
    assert_eq!(task_json(&ps, "T4")["stage"], "needs-you");
}

#[tokio::test]
async fn a_bad_token_on_a_move_changes_nothing() {
    let s = start().await;
    let r = send(
        s.addr,
        "POST",
        "/api/projects/kiln/tasks/T1/move",
        Some("wrong"),
        r#"{"to":"needs-you","reason":"merge"}"#,
    )
    .await;
    assert_eq!(r.status, 401, "{}", r.body);
    let ps = get(s.addr, "/api/projects/kiln").await.json();
    assert!(task_json(&ps, "T1")["needs_you_reason"].is_null());
}
