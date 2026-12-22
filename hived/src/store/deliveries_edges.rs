//! T17 edge cases, beyond the happy paths in deliveries.rs: races (in one process, across two
//! connections on one file, and over HTTP), re-claims, questions with no session or task,
//! gone askers, stale actions, bad input to the take route, cross-project isolation, a long
//! queue, and the import path. Failing tests here are findings: they are left failing on purpose.

use super::*;
use crate::board;
use crate::event::EventKind;
use crate::http::{self, ActionError, Delivery};
use crate::tools::{AskInput, ClaimTaskInput, HiveTools, MoveTaskInput, TaskIdInput};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Barrier;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "e1e1cafee1e1cafee1e1cafee1e1cafee1e1cafee1e1cafee1e1cafee1e1cafe";

const BOARD: &str = "\
# Board: kiln

## T1: Approve me
- status: planned
- files: a/**

## T2: Send me back
- status: planned
- files: b/**

## T3: Tick me
- status: planned
- files: c/**
- done-when:
  - [ ] Manual check: 1. Open it; you should see it.
  - [ ] Manual check: 2. Open the other one.
  - [ ] tests pass

## T4: Ask about me
- status: planned
- files: d/**

## T5: Release me
- status: planned
- files: e/**

## T6: Re-claim me
- status: planned
- files: f/**

## T7: Move me back to planned
- status: planned
- files: g/**
";

fn store() -> SqliteStore {
    let s = SqliteStore::open_in_memory().unwrap();
    s.register_project("kiln", "/src/kiln", "").unwrap();
    s.import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    s
}

/// The store as `session` (or no session) would act through MCP, on project kiln.
fn as_session(s: &SqliteStore, session: Option<&str>) -> SqliteStore {
    SqliteStore {
        conn: s.conn.clone(),
        project: Some("kiln".into()),
        session: session.map(String::from),
        actor: None,
        worktree: false,
    }
}

fn open_deliveries(s: &SqliteStore) -> Vec<Delivery> {
    s.pending_deliveries("kiln").unwrap().unwrap()
}

fn claim(s: &SqliteStore, session: &str, task: &str) {
    as_session(s, Some(session))
        .claim_task(ClaimTaskInput {
            id: task.into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: format!("wt/{task}"),
        })
        .unwrap();
}

fn move_as(s: &SqliteStore, session: Option<&str>, task: &str, to: Stage, reason: Option<&str>) {
    as_session(s, session)
        .move_task(MoveTaskInput {
            id: task.into(),
            to,
            reason: reason.map(String::from),
        })
        .unwrap();
}

/// `task` claimed by `session` and moved to `needs-you` by it.
fn to_needs_you(s: &SqliteStore, session: &str, task: &str) {
    claim(s, session, task);
    move_as(s, Some(session), task, Stage::Verifying, None);
    move_as(s, Some(session), task, Stage::NeedsYou, None);
}

/// A session lifecycle event (`session.start` / `session.end`) for `session`.
fn life(s: &SqliteStore, session: &str, kind: EventKind) {
    let e = Event {
        id: None,
        ts: time::now(),
        project: "kiln".into(),
        kind,
        task: None,
        agent: None,
        level: None,
        session: Some(session.into()),
        branch: None,
        data: json!({}),
    };
    insert_event(&s.lock(), &e).unwrap();
}

/// Asks as `session` (or with none); returns the question id.
fn ask_as(s: &SqliteStore, session: Option<&str>, task: Option<&str>, text: &str) -> String {
    as_session(s, session)
        .ask(AskInput {
            question: text.into(),
            task: task.map(String::from),
            about: None,
            context: None,
        })
        .unwrap()
        .id
}

fn you_answer(s: &SqliteStore, id: &str, text: &str) {
    s.answer_as_you("kiln", id, text.into()).unwrap();
}

fn you_move(s: &SqliteStore, task: &str, to: Stage, reason: Option<&str>) {
    s.move_as_you("kiln", task, to, reason.map(String::from))
        .unwrap();
}

fn event_ids_taken(s: &SqliteStore, event: i64) -> usize {
    let conn = s.lock();
    conn.query_row(
        "SELECT COUNT(*) FROM events WHERE project = 'kiln' AND kind = 'action.delivered'
         AND json_extract(data, '$.event') = ?1",
        [event],
        |r| r.get::<_, i64>(0),
    )
    .unwrap() as usize
}

// ---- races ----------------------------------------------------------------------------------

/// Sixteen threads take the same organiser action on one store: exactly one wins, the rest get
/// 409, and one `action.delivered` is recorded.
#[test]
fn racing_threads_take_an_action_exactly_once() {
    let s = Arc::new(store());
    to_needs_you(&s, "s-t1", "T1");
    s.approve_as_you("kiln", "T1", None).unwrap();
    let ev = open_deliveries(&s)[0].event;
    let barrier = Arc::new(Barrier::new(16));
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let (s, b) = (s.clone(), barrier.clone());
            std::thread::spawn(move || {
                b.wait();
                s.deliver("kiln", ev, format!("s-org-{i}"))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| matches!(e, ActionError::Conflict(_))),
        "every loser is a 409"
    );
    assert_eq!(event_ids_taken(&s, ev), 1);
    assert!(open_deliveries(&s).is_empty());
}

/// Two connections on one database file (two hived processes on one hive.db): the take is
/// still once. Each thread opens its own store.
#[test]
fn two_connections_on_one_file_take_an_action_once() {
    let dir = temp_dir("two-conn");
    let path = dir.join("hive.db");
    let first = SqliteStore::open(&path).unwrap();
    first.register_project("kiln", "/src/kiln", "").unwrap();
    first
        .import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    to_needs_you(&first, "s-t1", "T1");
    first.approve_as_you("kiln", "T1", None).unwrap();
    let ev = open_deliveries(&first)[0].event;
    drop(first);

    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let (p, b) = (path.clone(), barrier.clone());
            std::thread::spawn(move || {
                let me = SqliteStore::open(&p).unwrap();
                b.wait();
                me.deliver("kiln", ev, format!("s-org-{i}"))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let wins = results.iter().filter(|r| r.is_ok()).count();
    let other = results
        .iter()
        .filter_map(|r| r.as_ref().err())
        .filter(|e| !matches!(e, ActionError::Conflict(_)))
        .count();
    assert_eq!(wins, 1, "one connection wins");
    assert_eq!(other, 0, "every other take is a 409, not a storage error");
    let check = SqliteStore::open(&path).unwrap();
    assert_eq!(event_ids_taken(&check, ev), 1);
    drop(dir_guard(dir));
}

/// Twelve HTTP takes at once against a server on port 0: one 200, eleven 409.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn racing_http_takes_get_one_200() {
    let srv = scratch("http-race").await;
    to_needs_you(&srv.store, "s-t1", "T1");
    srv.store.approve_as_you("kiln", "T1", None).unwrap();
    let ev = open_deliveries(&srv.store)[0].event;
    let path = format!("/api/projects/kiln/deliveries/{ev}");
    let tasks: Vec<_> = (0..12)
        .map(|i| {
            let (addr, path) = (srv.addr, path.clone());
            tokio::spawn(async move {
                send(
                    addr,
                    "POST",
                    &path,
                    &json!({"session": format!("s-org-{i}")}).to_string(),
                )
                .await
                .0
            })
        })
        .collect();
    let mut statuses = vec![];
    for t in tasks {
        statuses.push(t.await.unwrap());
    }
    assert_eq!(
        statuses.iter().filter(|s| **s == 200).count(),
        1,
        "{statuses:?}"
    );
    assert_eq!(
        statuses.iter().filter(|s| **s == 409).count(),
        11,
        "{statuses:?}"
    );
    assert_eq!(event_ids_taken(&srv.store, ev), 1);
}

// ---- re-claims and releases -----------------------------------------------------------------

/// A send-back is for the session that held T6 when it was sent back. That session then lets
/// go and another session claims T6: the action still waits for the first session, not the
/// new claim.
#[test]
fn a_reclaim_leaves_the_action_with_the_session_it_was_for() {
    let s = store();
    to_needs_you(&s, "s-a", "T6");
    you_move(&s, "T6", Stage::Building, Some("redo it"));
    move_as(&s, Some("s-a"), "T6", Stage::Planned, None);
    claim(&s, "s-b", "T6");
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].to.session.as_deref(), Some("s-a"));
}

/// After s-b holds T6, a release by you goes to s-b (the claim before the release), and only
/// to s-b.
#[test]
fn a_release_after_a_reclaim_goes_to_the_new_holder() {
    let s = store();
    claim(&s, "s-a", "T6");
    as_session(&s, Some("s-a"))
        .release_task(TaskIdInput { id: "T6".into() })
        .unwrap();
    claim(&s, "s-b", "T6");
    s.release_as_you("kiln", "T6").unwrap();
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].kind, EventKind::TaskRelease);
    assert_eq!(p[0].to.session.as_deref(), Some("s-b"));
}

/// Releasing a task by you is one action for the holder. The stage move that follows the
/// release is not a second prompt.
#[test]
fn a_release_by_you_is_delivered_once_to_the_holder() {
    let s = store();
    claim(&s, "s-t5", "T5");
    s.release_as_you("kiln", "T5").unwrap();
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].to.session.as_deref(), Some("s-t5"));
}

/// Expected to FAIL (finding): moving a claimed task back to `planned` by you is a release.
/// `move_task` writes the stage event before the `task.release`, so `after_release` never
/// suppresses the stage event, and the holder gets two prompts for one action.
#[test]
fn a_move_back_to_planned_by_you_is_delivered_once() {
    let s = store();
    claim(&s, "s-t7", "T7");
    you_move(&s, "T7", Stage::Planned, Some("park it"));
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "expected one prompt for one action, got {p:?}");
}

// ---- questions ------------------------------------------------------------------------------

/// A question with no session and no task: the answer goes to the organiser.
#[test]
fn an_answer_to_a_question_with_no_session_or_task_goes_to_the_organiser() {
    let s = store();
    let q = ask_as(&s, None, None, "Which colour?");
    you_answer(&s, &q, "blue");
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(p[0].to.organiser && p[0].to.session.is_none(), "{p:?}");
    assert_eq!(p[0].question.as_deref(), Some(q.as_str()));
}

/// A question asked from a session with no task goes back to that session.
#[test]
fn an_answer_to_a_taskless_question_goes_to_the_session_that_asked() {
    let s = store();
    let q = ask_as(&s, Some("s-q"), None, "Which colour?");
    you_answer(&s, &q, "blue");
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].to.session.as_deref(), Some("s-q"));
}

/// A question about T4 asked with no session of its own goes to T4's claim holder.
#[test]
fn an_answer_to_a_question_asked_without_a_session_goes_to_the_task_holder() {
    let s = store();
    claim(&s, "s-t4", "T4");
    let q = ask_as(&s, None, Some("T4"), "Which crate?");
    you_answer(&s, &q, "arboard");
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].to.session.as_deref(), Some("s-t4"), "{p:?}");
}

/// The asker ended: the answer waits, marked gone, until that session is back.
#[test]
fn an_answer_to_a_question_whose_asker_ended_waits_as_gone() {
    let s = store();
    life(&s, "s-q", EventKind::SessionStart);
    let q = ask_as(&s, Some("s-q"), None, "Which colour?");
    life(&s, "s-q", EventKind::SessionEnd);
    you_answer(&s, &q, "blue");
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(p[0].gone, "{p:?}");
    assert_eq!(p[0].to.session.as_deref(), Some("s-q"));
}

/// A second answer to a question is refused by the tools, and adds no action.
#[test]
fn a_second_answer_adds_no_second_action() {
    let s = store();
    let q = ask_as(&s, Some("s-q"), None, "Which colour?");
    you_answer(&s, &q, "blue");
    assert!(s.answer_as_you("kiln", &q, "red".into()).is_err());
    assert_eq!(open_deliveries(&s).len(), 1);
}

/// The question on T4 asks sets T4 to needs-you; the answer is pending until T4 is done, and
/// then it drops out.
#[test]
fn a_pending_answer_drops_out_when_its_task_is_done() {
    let s = store();
    claim(&s, "s-t4", "T4");
    let q = ask_as(&s, Some("s-t4"), Some("T4"), "Which crate?");
    you_answer(&s, &q, "arboard");
    assert_eq!(open_deliveries(&s).len(), 1);
    you_move(&s, "T4", Stage::Done, None);
    assert!(open_deliveries(&s).is_empty(), "{:?}", open_deliveries(&s));
}

// ---- ticks and done -------------------------------------------------------------------------

/// Ticking one of two manual checks says nothing about review; ticking the second does. An
/// automated item ticked while a manual one is open says nothing either.
#[test]
fn a_tick_says_move_to_review_only_when_no_manual_check_is_open() {
    let s = store();
    to_needs_you(&s, "s-t3", "T3");
    s.tick_as_you("kiln", "T3", 1, true).unwrap();
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(!p[0].text.contains("to review"), "{}", p[0].text);

    s.tick_as_you("kiln", "T3", 3, true).unwrap();
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 2, "{p:?}");
    assert!(!p[1].text.contains("to review"), "{}", p[1].text);

    s.tick_as_you("kiln", "T3", 2, true).unwrap();
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 3, "{p:?}");
    assert!(p[2].text.contains("move T3 to review"), "{}", p[2].text);
}

/// A manual tick on a task that is still building says nothing about review.
#[test]
fn a_tick_while_building_says_nothing_about_review() {
    let s = store();
    claim(&s, "s-t3", "T3");
    s.tick_as_you("kiln", "T3", 1, true).unwrap();
    s.tick_as_you("kiln", "T3", 2, true).unwrap();
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 2, "{p:?}");
    assert!(p.iter().all(|d| !d.text.contains("to review")), "{p:?}");
}

/// Ticks on a task that's later done: all drop out with it.
#[test]
fn actions_on_a_task_that_is_later_done_drop_out() {
    let s = store();
    to_needs_you(&s, "s-t3", "T3");
    s.tick_as_you("kiln", "T3", 1, true).unwrap();
    s.approve_as_you("kiln", "T3", Some("ok".into())).unwrap();
    assert_eq!(open_deliveries(&s).len(), 2);
    you_move(&s, "T3", Stage::Done, Some("merged"));
    assert!(open_deliveries(&s).is_empty(), "{:?}", open_deliveries(&s));
}

/// The approval of a task that's later sent back is not pending either.
#[test]
fn an_approval_then_a_send_back_leaves_nothing_for_the_organiser() {
    let s = store();
    to_needs_you(&s, "s-t1", "T1");
    s.approve_as_you("kiln", "T1", None).unwrap();
    you_move(&s, "T1", Stage::Building, Some("no"));
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].kind, EventKind::TaskStage);
}

// ---- text ------------------------------------------------------------------------------------

/// An empty note is no note: the organiser is not told about a note of nothing.
/// Expected to FAIL (finding, minor): the empty note is stored and quoted as `“”`.
#[test]
fn an_empty_approval_note_is_not_quoted() {
    let s = store();
    to_needs_you(&s, "s-t1", "T1");
    s.approve_as_you("kiln", "T1", Some(String::new())).unwrap();
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(!p[0].text.contains("with this note"), "{}", p[0].text);
}

/// A blank reason on a send-back is left out, with no stray colon.
#[test]
fn a_blank_reason_is_left_out_of_the_send_back() {
    let s = store();
    to_needs_you(&s, "s-t2", "T2");
    you_move(&s, "T2", Stage::Building, Some("   "));
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(!p[0].text.contains(": “"), "{}", p[0].text);
    assert!(
        p[0].text
            .contains("sent T2 back to building on the hive dashboard. Fix"),
        "{}",
        p[0].text
    );
}

/// A 1 MB note comes back whole, in one action, and the queue still answers.
#[test]
fn a_one_megabyte_note_round_trips() {
    let s = store();
    to_needs_you(&s, "s-t1", "T1");
    let note = "n".repeat(1 << 20);
    s.approve_as_you("kiln", "T1", Some(note.clone())).unwrap();
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1);
    assert!(p[0].text.contains(&note));
}

// ---- take route: bad and stale input ---------------------------------------------------------

/// Ids that are not pending actions (zero, negative, the largest i64, a claim event, an event
/// of another project, an unknown project) are refused and record nothing.
#[test]
fn deliver_refuses_ids_that_are_not_pending_actions() {
    let s = store();
    claim(&s, "s-t5", "T5");
    let claim_event: i64 = {
        let conn = s.lock();
        conn.query_row(
            "SELECT MAX(id) FROM events WHERE project = 'kiln'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    for ev in [0, -5, i64::MAX, claim_event] {
        let r = s.deliver("kiln", ev, "s-t5".into());
        assert!(matches!(r, Err(ActionError::NotFound(_))), "{ev}: {r:?}");
    }
    assert!(s.deliver("nope", claim_event, "s-t5".into()).is_err());
    let real = {
        s.release_as_you("kiln", "T5").unwrap();
        open_deliveries(&s)[0].event
    };
    assert!(s.deliver("nope", real, "s-t5".into()).is_err());
    assert_eq!(event_ids_taken(&s, real), 0);
}

/// An action in one project is not visible or takeable in another.
#[test]
fn an_action_is_only_for_its_own_project() {
    let s = store();
    s.register_project("other", "/src/other", "").unwrap();
    s.import_board("other", &board::parse(BOARD).unwrap())
        .unwrap();
    to_needs_you(&s, "s-t1", "T1");
    s.approve_as_you("kiln", "T1", None).unwrap();
    let ev = open_deliveries(&s)[0].event;
    assert!(s.pending_deliveries("other").unwrap().unwrap().is_empty());
    assert!(matches!(
        s.deliver("other", ev, "s-x".into()),
        Err(ActionError::NotFound(_))
    ));
    assert_eq!(open_deliveries(&s).len(), 1);
}

/// Actions before the floor are never pending and can't be taken; actions after it are.
#[test]
fn the_floor_is_exclusive_and_takes_are_refused_below_it() {
    let s = store();
    to_needs_you(&s, "s-t2", "T2");
    you_move(&s, "T2", Stage::Building, Some("old"));
    let old = open_deliveries(&s)[0].event;
    s.lock()
        .execute(
            "UPDATE delivery_floor SET event = (SELECT MAX(id) FROM events)",
            [],
        )
        .unwrap();
    assert!(matches!(
        s.deliver("kiln", old, "s-t2".into()),
        Err(ActionError::NotFound(_))
    ));
    move_as(&s, Some("s-t2"), "T2", Stage::Verifying, None);
    move_as(&s, Some("s-t2"), "T2", Stage::NeedsYou, None);
    you_move(&s, "T2", Stage::Building, Some("new"));
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(p[0].text.contains("“new”"), "{}", p[0].text);
}

/// Imports from `.hive/events.jsonl` go through the same validation as POST /events, which
/// refuses `action.delivered`. Expected to FAIL (finding): an imported line can mark a pending
/// action as taken, so it silently drops out.
#[test]
fn an_imported_events_file_cannot_forge_a_delivery() {
    let s = store();
    to_needs_you(&s, "s-t1", "T1");
    s.approve_as_you("kiln", "T1", None).unwrap();
    let ev = open_deliveries(&s)[0].event;
    let dir = temp_dir("import");
    let file = dir.join("events.jsonl");
    std::fs::write(
        &file,
        format!(
            "{{\"ts\":\"2026-12-20T10:00:00Z\",\"project\":\"kiln\",\"kind\":\"action.delivered\",\"session\":\"s-x\",\"data\":{{\"event\":{ev}}}}}\n"
        ),
    )
    .unwrap();
    let report = s.import_events_file(&file).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(report.rejected.is_empty(), "{report:?}");
    assert_eq!(
        open_deliveries(&s).len(),
        1,
        "an imported line must not take a pending action"
    );
}

/// A long queue: 300 ticks by you come back oldest first, and each is taken once.
#[test]
fn a_long_queue_is_oldest_first_and_every_action_is_taken_once() {
    let s = store();
    to_needs_you(&s, "s-t3", "T3");
    for _ in 0..150 {
        s.tick_as_you("kiln", "T3", 1, true).unwrap();
        s.tick_as_you("kiln", "T3", 1, false).unwrap();
    }
    let p = open_deliveries(&s);
    assert_eq!(p.len(), 300);
    assert!(
        p.windows(2).all(|w| w[0].event < w[1].event),
        "not oldest first"
    );
    for d in &p {
        s.deliver("kiln", d.event, "s-t3".into()).unwrap();
    }
    assert!(open_deliveries(&s).is_empty());
}

// ---- HTTP: bad bodies, unknown projects ------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_take_route_refuses_bad_bodies_and_unknown_projects() {
    let srv = scratch("http-bad").await;
    to_needs_you(&srv.store, "s-t1", "T1");
    srv.store.approve_as_you("kiln", "T1", None).unwrap();
    let ev = open_deliveries(&srv.store)[0].event;
    let path = format!("/api/projects/kiln/deliveries/{ev}");
    let (st, _) = send(srv.addr, "POST", &path, "not json").await;
    assert_eq!(st, 400, "non-JSON body");
    let (st, _) = send(srv.addr, "POST", &path, "{}").await;
    assert_eq!(st, 400, "missing session");
    let (st, _) = send(srv.addr, "POST", &path, r#"{"session":"   "}"#).await;
    assert_eq!(st, 400, "blank session");
    let (st, _) = send(
        srv.addr,
        "POST",
        &format!("/api/projects/nope/deliveries/{ev}"),
        r#"{"session":"s-x"}"#,
    )
    .await;
    assert_eq!(st, 404, "unknown project");
    let (st, _) = send(srv.addr, "GET", "/api/projects/nope/deliveries", "").await;
    assert_eq!(st, 404, "unknown project list");
    assert_eq!(
        event_ids_taken(&srv.store, ev),
        0,
        "none of those recorded a take"
    );
}

// ---- scratch helpers -------------------------------------------------------------------------

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("hived-edges-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Removes a temp dir when dropped (the two-connection test drops its stores first).
struct DirGuard(std::path::PathBuf);

impl Drop for DirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir_guard(dir: std::path::PathBuf) -> DirGuard {
    DirGuard(dir)
}

struct Scratch {
    addr: SocketAddr,
    store: Arc<SqliteStore>,
    _dir: DirGuard,
}

/// A scratch hived on a temp DB file and port 0, with the board loaded.
async fn scratch(tag: &str) -> Scratch {
    let dir = temp_dir(tag);
    let store = SqliteStore::open(&dir.join("hive.db")).unwrap();
    store.register_project("kiln", "/src/kiln", "").unwrap();
    store
        .import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    let store = Arc::new(store);
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, store.clone(), TOKEN.into()));
    Scratch {
        addr,
        store,
        _dir: dir_guard(dir),
    }
}

async fn send(addr: SocketAddr, method: &str, path: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\
         X-Hive-Token: {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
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
