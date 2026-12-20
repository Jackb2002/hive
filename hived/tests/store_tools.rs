//! `HiveTools` on `SqliteStore`: every tool, its errors and the events it sends.

use hived::board;
use hived::event::{EventKind, NeedsYouReason};
use hived::http::Store;
use hived::model::{Level, QuestionAbout, QuestionStatus, Stage};
use hived::store::SqliteStore;
use hived::tools::*;

const BOARD: &str = "\
# Board: kiln

## T1: Core
- status: done
- files: crates/core/**

## T2: App shell
- status: planned
- depends: T1
- files: crates/app/**

## T3: Process monitor
- status: planned
- depends: T1
- files: crates/app/src/procmon.rs, crates/procmon/**

## T4: Menus
- status: planned
- depends: T2
- files: crates/app/**

## T5: Settings
- status: spec

## T10: Docs
- status: planned
- files: docs/**
- done-when:
  - [x] written
  - [ ] Manual check: reads well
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

fn claim(s: &SqliteStore, id: &str) -> ToolResult<TaskView> {
    s.claim_task(ClaimTaskInput {
        id: id.into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: format!("wt/{}", id.to_lowercase()),
    })
}

fn mv(s: &SqliteStore, id: &str, to: Stage, reason: Option<&str>) -> ToolResult<TaskView> {
    s.move_task(MoveTaskInput {
        id: id.into(),
        to,
        reason: reason.map(String::from),
    })
}

fn ids(v: &[TaskView]) -> Vec<&str> {
    v.iter().map(|t| t.task.id.as_str()).collect()
}

/// (kind, task) of every event, oldest first.
fn events(s: &SqliteStore) -> Vec<(EventKind, Option<String>)> {
    s.events_after("kiln", 0, 1000)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.task))
        .collect()
}

fn ev(kind: EventKind, task: &str) -> (EventKind, Option<String>) {
    (kind, Some(task.to_string()))
}

#[test]
fn tools_need_a_registered_project() {
    let unbound = SqliteStore::open_in_memory().unwrap();
    assert!(matches!(
        unbound.list_tasks(ListTasksInput::default()),
        Err(ToolError::NoProject)
    ));
    let unregistered = SqliteStore::open_in_memory().unwrap().with_project("nope");
    assert!(matches!(unregistered.roundup(), Err(ToolError::NoProject)));
    assert!(matches!(
        claim(&unregistered, "T1"),
        Err(ToolError::NoProject)
    ));
}

#[test]
fn list_tasks_in_board_order_and_by_stage() {
    let s = store();
    let all = s.list_tasks(ListTasksInput::default()).unwrap();
    assert_eq!(ids(&all), ["T1", "T2", "T3", "T4", "T5", "T10"]);
    let planned = s
        .list_tasks(ListTasksInput {
            stage: Some(Stage::Planned),
        })
        .unwrap();
    assert_eq!(ids(&planned), ["T2", "T3", "T4", "T10"]);
    let t10 = &all[5];
    assert_eq!(t10.task.done_when.len(), 2);
    assert!(t10.task.done_when[1].manual);
    assert!(t10.claim.is_none() && t10.blocked_reason.is_none());
    assert!(!t10.stage_since.is_empty());
}

#[test]
fn next_ready_skips_waiting_and_overlapping_tasks() {
    let s = store();
    // T2 and T3 overlap each other, but neither is in progress yet.
    assert_eq!(ids(&s.next_ready().unwrap()), ["T2", "T3", "T10"]);
    claim(&s, "T2").unwrap();
    // T3 now overlaps T2 (building); T4 waits on T2.
    assert_eq!(ids(&s.next_ready().unwrap()), ["T10"]);
    let all = s.list_tasks(ListTasksInput::default()).unwrap();
    assert!(!all[2].ready && !all[3].ready);
    // Overlap holds through verifying and review, not needs-you.
    mv(&s, "T2", Stage::Verifying, None).unwrap();
    mv(&s, "T2", Stage::Review, None).unwrap();
    assert_eq!(ids(&s.next_ready().unwrap()), ["T10"]);
    mv(&s, "T2", Stage::NeedsYou, Some("merge")).unwrap();
    assert_eq!(ids(&s.next_ready().unwrap()), ["T3", "T10"]);
}

#[test]
fn overlap_ignores_tasks_ordered_by_depends() {
    let s = store();
    let b = board::parse(
        "# Board: kiln\n\n## T20: Base\n- status: planned\n- files: lib/**\n\n\
         ## T21: On top\n- status: building\n- depends: T20\n- files: lib/x.rs\n",
    )
    .unwrap();
    s.import_board("kiln", &b).unwrap();
    // T21 is (oddly) building and shares files with T20, but depends on it: no overlap.
    assert!(ids(&s.next_ready().unwrap()).contains(&"T20"));
    claim(&s, "T20").unwrap();
}

#[test]
fn claim_task_moves_to_building_and_records_the_claim() {
    let s = store();
    let v = claim(&s, "T2").unwrap();
    assert_eq!(v.task.stage, Stage::Building);
    assert_eq!(v.task.owner.as_deref(), Some("wt/t2"));
    let c = v.claim.unwrap();
    assert_eq!(
        (
            c.agent.as_str(),
            c.level,
            c.branch.as_str(),
            c.session.as_deref()
        ),
        ("implementer", Level::Senior, "wt/t2", Some("s1"))
    );
    assert!(!v.ready);
    assert_eq!(
        events(&s),
        [
            ev(EventKind::TaskClaim, "T2"),
            ev(EventKind::TaskStage, "T2")
        ]
    );
    let stage = &s.events_after("kiln", 0, 10).unwrap()[1];
    assert_eq!(stage.data["from"], "planned");
    assert_eq!(stage.data["to"], "building");
    assert_eq!(stage.branch.as_deref(), Some("wt/t2"));
    assert_eq!(stage.level, Some(Level::Senior));
}

#[test]
fn claim_task_errors() {
    let s = store();
    assert!(matches!(claim(&s, "T99"), Err(ToolError::UnknownTask(id)) if id == "T99"));
    claim(&s, "T2").unwrap();
    match claim(&s, "T2") {
        Err(ToolError::AlreadyClaimed { id, branch }) => {
            assert_eq!((id.as_str(), branch.as_str()), ("T2", "wt/t2"))
        }
        other => panic!("{other:?}"),
    }
    match claim(&s, "T4") {
        Err(ToolError::NotReady {
            stage, waiting_on, ..
        }) => {
            assert_eq!(
                (stage, waiting_on),
                (Stage::Planned, vec!["T2".to_string()])
            )
        }
        other => panic!("{other:?}"),
    }
    match claim(&s, "T5") {
        Err(ToolError::NotReady {
            stage, waiting_on, ..
        }) => {
            assert_eq!(stage, Stage::Spec);
            assert!(waiting_on.is_empty());
        }
        other => panic!("{other:?}"),
    }
    match claim(&s, "T3") {
        Err(e @ ToolError::FilesOverlap { .. }) => {
            assert_eq!(e.to_string(), "T3 touches the same files as T2 in progress")
        }
        other => panic!("{other:?}"),
    }
    // Failed claims change nothing and send nothing.
    assert_eq!(events(&s).len(), 2);
}

#[test]
fn move_task_follows_the_stage_table() {
    let s = store();
    claim(&s, "T2").unwrap();
    for to in [
        Stage::Verifying,
        Stage::Building,
        Stage::Verifying,
        Stage::Review,
        Stage::NeedsYou,
    ] {
        assert_eq!(mv(&s, "T2", to, None).unwrap().task.stage, to);
    }
    let done = mv(&s, "T2", Stage::Done, Some("merged")).unwrap();
    assert!(done.claim.is_none() && done.task.owner.is_none());
    // T4 was waiting on T2.
    assert!(ids(&s.next_ready().unwrap()).contains(&"T4"));

    let bad = |id: &str, to: Stage| match mv(&s, id, to, None) {
        Err(ToolError::BadMove { .. }) => {}
        other => panic!("{id} → {to}: {other:?}"),
    };
    bad("T2", Stage::Blocked); // done is final
    bad("T2", Stage::Review);
    bad("T3", Stage::Done);
    bad("T3", Stage::Planned);
    bad("T3", Stage::Building); // needs claim_task
    bad("T5", Stage::Building);
    assert!(matches!(
        mv(&s, "T99", Stage::Spec, None),
        Err(ToolError::UnknownTask(_))
    ));
    mv(&s, "T5", Stage::Planned, None).unwrap();
}

#[test]
fn move_task_blocks_and_unblocks_to_where_it_was() {
    let s = store();
    claim(&s, "T2").unwrap();
    let b = mv(&s, "T2", Stage::Blocked, Some("waiting on a crate release")).unwrap();
    assert_eq!(
        b.blocked_reason.as_deref(),
        Some("waiting on a crate release")
    );
    assert!(b.claim.is_some(), "blocking keeps the claim");
    assert!(matches!(
        mv(&s, "T2", Stage::Review, None),
        Err(ToolError::BadMove { .. })
    ));
    assert!(matches!(
        mv(&s, "T2", Stage::Blocked, None),
        Err(ToolError::BadMove { .. })
    ));
    let back = mv(&s, "T2", Stage::Building, None).unwrap();
    assert_eq!(back.task.stage, Stage::Building);
    assert!(back.blocked_reason.is_none());
}

#[test]
fn move_task_to_needs_you_sends_a_reason() {
    let s = store();
    let reasons = |s: &SqliteStore| -> Vec<serde_json::Value> {
        s.events_after("kiln", 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EventKind::NeedsYou)
            .map(|e| e.data["reason"].clone())
            .collect()
    };
    claim(&s, "T10").unwrap();
    mv(&s, "T10", Stage::Verifying, None).unwrap();
    mv(&s, "T10", Stage::NeedsYou, None).unwrap(); // unticked manual item
    claim(&s, "T2").unwrap();
    mv(&s, "T2", Stage::Verifying, None).unwrap();
    mv(&s, "T2", Stage::NeedsYou, None).unwrap(); // gate gave up
    mv(&s, "T2", Stage::Review, None).unwrap();
    mv(&s, "T2", Stage::NeedsYou, Some("decision: which crate")).unwrap();
    assert_eq!(reasons(&s), ["manual-check", "gate-exhausted", "decision"]);
}

#[test]
fn release_task_returns_it_to_planned() {
    let s = store();
    assert!(matches!(
        s.release_task(TaskIdInput { id: "T2".into() }),
        Err(ToolError::NotClaimed { .. })
    ));
    assert!(matches!(
        s.release_task(TaskIdInput { id: "T99".into() }),
        Err(ToolError::UnknownTask(_))
    ));
    claim(&s, "T2").unwrap();
    let v = s.release_task(TaskIdInput { id: "T2".into() }).unwrap();
    assert_eq!(v.task.stage, Stage::Planned);
    assert!(v.claim.is_none() && v.ready);
    assert_eq!(
        events(&s)[2..],
        [
            ev(EventKind::TaskRelease, "T2"),
            ev(EventKind::TaskStage, "T2")
        ]
    );
    // Claimable again; move_task building → planned releases too.
    claim(&s, "T2").unwrap();
    let v = mv(&s, "T2", Stage::Planned, None).unwrap();
    assert!(v.claim.is_none());
    assert!(events(&s).contains(&ev(EventKind::TaskRelease, "T2")));
    claim(&s, "T2").unwrap();
}

#[test]
fn ask_opens_a_question_and_parks_the_task() {
    let s = store();
    claim(&s, "T2").unwrap();
    let q = s
        .ask(AskInput {
            question: "Which tray icon size?".into(),
            task: Some("T2".into()),
            about: None,
            context: None,
        })
        .unwrap();
    assert_eq!((q.id.as_str(), q.status), ("Q1", QuestionStatus::Open));
    assert_eq!(q.task.as_deref(), Some("T2"));
    let t2 = &s
        .list_tasks(ListTasksInput {
            stage: Some(Stage::NeedsYou),
        })
        .unwrap()[0];
    assert_eq!(t2.task.id, "T2");
    let kinds: Vec<_> = events(&s)[2..].to_vec();
    assert_eq!(
        kinds,
        [
            ev(EventKind::QuestionOpen, "T2"),
            ev(EventKind::TaskStage, "T2"),
            ev(EventKind::NeedsYou, "T2")
        ]
    );
    let q2 = s
        .ask(AskInput {
            question: "MIT or Apache?".into(),
            task: None,
            about: None,
            context: None,
        })
        .unwrap();
    assert_eq!(q2.id, "Q2");
    assert!(matches!(
        s.ask(AskInput {
            question: "?".into(),
            task: Some("T99".into()),
            about: None,
            context: None,
        }),
        Err(ToolError::UnknownTask(_))
    ));
}

#[test]
fn answer_closes_a_question_once() {
    let s = store();
    s.ask(AskInput {
        question: "MIT or Apache?".into(),
        task: None,
        about: None,
        context: None,
    })
    .unwrap();
    let a = s
        .answer(AnswerInput {
            id: "Q1".into(),
            text: "Both".into(),
        })
        .unwrap();
    assert_eq!(a.status, QuestionStatus::Answered);
    assert_eq!(a.answer.as_deref(), Some("Both"));
    assert!(a.answered_at.is_some());
    assert!(matches!(
        s.answer(AnswerInput {
            id: "Q1".into(),
            text: "x".into()
        }),
        Err(ToolError::AlreadyAnswered(_))
    ));
    assert!(matches!(
        s.answer(AnswerInput {
            id: "Q9".into(),
            text: "x".into()
        }),
        Err(ToolError::UnknownQuestion(_))
    ));
    let last = s.events_after("kiln", 0, 100).unwrap().pop().unwrap();
    assert_eq!(last.kind, EventKind::QuestionAnswered);
    assert_eq!(last.data["id"], "Q1");
}

#[test]
fn roundup_counts_every_stage_and_names_a_next_step() {
    let s = store();
    let r = s.roundup().unwrap();
    assert_eq!(r.counts.len(), Stage::ALL.len());
    assert_eq!(r.counts[&Stage::Planned], 4);
    assert_eq!(r.counts[&Stage::Blocked], 0);
    assert_eq!(r.ready, ["T2", "T3", "T10"]);
    assert!(r.open_questions.is_empty());
    assert_eq!(r.next_step, "Claim T2 (App shell): it is ready.");

    claim(&s, "T2").unwrap();
    s.ask(AskInput {
        question: "Which tray icon size?".into(),
        task: Some("T2".into()),
        about: None,
        context: None,
    })
    .unwrap();
    let r = s.roundup().unwrap();
    assert_eq!(r.counts[&Stage::NeedsYou], 1);
    assert_eq!(r.open_questions.len(), 1);
    assert!(r.next_step.starts_with("T2 needs you"), "{}", r.next_step);
    assert!(r.next_step.contains("Q1"), "{}", r.next_step);
}

#[test]
fn needs_you_items_carry_the_reason() {
    let s = store();
    claim(&s, "T10").unwrap();
    mv(&s, "T10", Stage::Verifying, None).unwrap();
    mv(&s, "T10", Stage::NeedsYou, None).unwrap();
    let p = s.project("kiln").unwrap().unwrap();
    assert_eq!(p.needs_you.len(), 1);
    assert_eq!(p.needs_you[0].reason, NeedsYouReason::ManualCheck);
    assert_eq!(p.needs_you[0].detail, "1 manual check(s) to tick");
}

#[test]
fn tick_ticks_and_unticks_an_item_and_sends_task_tick() {
    let s = store();
    claim(&s, "T10").unwrap();
    let v = s
        .tick(TickInput {
            id: "T10".into(),
            item: 2,
            done: true,
        })
        .unwrap();
    let done: Vec<bool> = v.task.done_when.iter().map(|c| c.done).collect();
    assert_eq!(done, [true, true]);
    assert_eq!(v.task.manual_open(), 0);
    let stored = &s
        .list_tasks(ListTasksInput { stage: None })
        .unwrap()
        .into_iter()
        .find(|t| t.task.id == "T10")
        .unwrap();
    assert_eq!(stored.task.done_when, v.task.done_when);

    let e = s.events_after("kiln", 0, 100).unwrap().pop().unwrap();
    assert_eq!(
        (e.kind, e.task.as_deref()),
        (EventKind::TaskTick, Some("T10"))
    );
    assert_eq!(
        e.data,
        serde_json::json!({"item": 2, "text": "Manual check: reads well", "done": true})
    );
    // The claim's agent and branch, and this session, like the other tools' events.
    assert_eq!(e.branch.as_deref(), Some("wt/t10"));
    assert_eq!(e.session.as_deref(), Some("s1"));
    e.validate().unwrap();

    let v = s
        .tick(TickInput {
            id: "T10".into(),
            item: 1,
            done: false,
        })
        .unwrap();
    let done: Vec<bool> = v.task.done_when.iter().map(|c| c.done).collect();
    assert_eq!(done, [false, true]);
    let e = s.events_after("kiln", 0, 100).unwrap().pop().unwrap();
    assert_eq!(e.data["done"], false);
    assert_eq!(e.data["text"], "written");
}

#[test]
fn tick_errors() {
    let s = store();
    let tick = |id: &str, item: u32| {
        s.tick(TickInput {
            id: id.into(),
            item,
            done: true,
        })
    };
    assert!(matches!(tick("T99", 1), Err(ToolError::UnknownTask(id)) if id == "T99"));
    for item in [0, 3] {
        let e = tick("T10", item).unwrap_err();
        assert!(
            matches!(&e, ToolError::UnknownItem { id, item: i, count: 2 } if id == "T10" && *i == item),
            "{e:?}"
        );
        assert_eq!(
            e.to_string(),
            format!("T10 has no done-when item {item}: it has 2 (numbered from 1)")
        );
    }
    // T2 has no done-when list at all.
    let e = tick("T2", 1).unwrap_err();
    assert_eq!(
        e.to_string(),
        "T2 has no done-when item 1: it has 0 (numbered from 1)"
    );
    assert!(
        !events(&s).iter().any(|(k, _)| *k == EventKind::TaskTick),
        "a failed tick sends nothing"
    );
}

#[test]
fn ask_stores_about_and_context() {
    let s = store();
    let q = s
        .ask(AskInput {
            question: "Should hive tick manual items itself?".into(),
            task: None,
            about: Some(QuestionAbout::Hive),
            context: Some("https://example.com/notes/f3".into()),
        })
        .unwrap();
    assert_eq!(q.about, QuestionAbout::Hive);
    assert_eq!(q.context.as_deref(), Some("https://example.com/notes/f3"));
    let open = &s.roundup().unwrap().open_questions;
    assert_eq!(open, &vec![q]);

    let plain = s
        .ask(AskInput {
            question: "MIT or Apache?".into(),
            task: None,
            about: None,
            context: None,
        })
        .unwrap();
    assert_eq!((plain.about, plain.context), (QuestionAbout::Project, None));
}

/// F1: a claim made in a session is ended on the dashboard by that session's `session.end`.
#[test]
fn session_end_stops_the_agent_its_claim_started() {
    let s = store();
    let v = claim(&s, "T2").unwrap();
    assert_eq!(v.claim.unwrap().session.as_deref(), Some("s1"));
    let p = s.project("kiln").unwrap().unwrap();
    assert_eq!(p.agents.len(), 1);
    assert_eq!(p.agents[0].session.as_deref(), Some("s1"));
    assert_eq!(p.agents[0].task.as_deref(), Some("T2"));
    assert_eq!(s.projects().unwrap()[0].agents_active, 1);

    // Another session ending leaves it alone.
    let end = |session: &str| {
        serde_json::from_value::<hived::event::Event>(serde_json::json!({
            "ts": "2026-12-21T10:42:07Z", "project": "kiln", "kind": "session.end",
            "session": session, "data": {"reason": "exit"}
        }))
        .unwrap()
    };
    s.append_event(&end("s2")).unwrap();
    assert_eq!(s.projects().unwrap()[0].agents_active, 1);

    s.append_event(&end("s1")).unwrap();
    let p = s.project("kiln").unwrap().unwrap();
    assert!(p.agents.is_empty(), "{:?}", p.agents);
    assert_eq!(s.projects().unwrap()[0].agents_active, 0);
}

#[test]
fn session_comes_from_the_environment_value() {
    let s = SqliteStore::open_in_memory().unwrap();
    assert_eq!(hived::store::SESSION_ENV, "CLAUDE_CODE_SESSION_ID");
    let s = s.with_session_from(Some(" abc-123 ".into()));
    assert_eq!(s.session(), Some("abc-123"));
    let s = s.with_session_from(Some("  ".into()));
    assert_eq!(s.session(), None);
    let s = s.with_session_from(None);
    assert_eq!(s.session(), None);
}
