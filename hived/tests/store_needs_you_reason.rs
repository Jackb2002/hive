//! `TaskView.needs_you_reason`: set by the move into `needs-you`, cleared when it leaves.

use hived::board;
use hived::event::NeedsYouReason;
use hived::model::{Level, Stage};
use hived::store::SqliteStore;
use hived::tools::*;

const BOARD: &str = "\
# Board: kiln

## T1: One
- status: planned
- files: a/**

## T2: Two
- status: planned
- files: b/**
- done-when:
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

/// Moves `id` (already in `from`) to needs-you, checks the reason, then moves it out.
fn round_trip(s: &SqliteStore, id: &str, from: Stage, why: Option<&str>, want: NeedsYouReason) {
    let v = mv(s, id, Stage::NeedsYou, why);
    assert_eq!(v.needs_you_reason, Some(want), "{id} from {from} ({why:?})");
    assert_eq!(listed(s, id).needs_you_reason, Some(want));
    let out = mv(s, id, Stage::Review, None);
    assert_eq!(out.needs_you_reason, None);
    assert_eq!(listed(s, id).needs_you_reason, None);
}

#[test]
fn each_reason_is_set_on_the_way_in_and_cleared_on_the_way_out() {
    let s = store();
    claim(&s, "T1");
    assert_eq!(listed(&s, "T1").needs_you_reason, None);
    mv(&s, "T1", Stage::Verifying, None);
    round_trip(
        &s,
        "T1",
        Stage::Verifying,
        None,
        NeedsYouReason::GateExhausted,
    );
    round_trip(&s, "T1", Stage::Review, None, NeedsYouReason::Merge);
    round_trip(
        &s,
        "T1",
        Stage::Review,
        Some("decision: which crate"),
        NeedsYouReason::Decision,
    );
    round_trip(
        &s,
        "T1",
        Stage::Review,
        Some("permission: run rm"),
        NeedsYouReason::Permission,
    );
    round_trip(
        &s,
        "T1",
        Stage::Review,
        Some("answer: see Q"),
        NeedsYouReason::Answer,
    );

    // Unticked manual item.
    claim(&s, "T2");
    mv(&s, "T2", Stage::Verifying, None);
    round_trip(
        &s,
        "T2",
        Stage::Verifying,
        None,
        NeedsYouReason::ManualCheck,
    );
}

#[test]
fn an_ask_with_a_task_gives_answer_and_clears_on_answer() {
    let s = store();
    claim(&s, "T1");
    let q = s
        .ask(AskInput {
            question: "Which size?".into(),
            task: Some("T1".into()),
            about: None,
            context: None,
        })
        .unwrap();
    assert_eq!(
        listed(&s, "T1").needs_you_reason,
        Some(NeedsYouReason::Answer)
    );
    mv(&s, "T1", Stage::Building, None);
    assert_eq!(listed(&s, "T1").needs_you_reason, None);
    let _ = q;
}
