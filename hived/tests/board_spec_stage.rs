//! The `spec` stage as the plan and organise skills rely on it: a board file with
//! `- status: spec` parses and syncs in at `spec`; `move_task` spec → planned is allowed;
//! spec tasks are never returned by `next_ready` or claimed; tasks depending on a spec task
//! are not ready. Each test uses its own temporary folder (or an in-memory database).

use hived::board;
use hived::model::{Level, Stage};
use hived::store::SqliteStore;
use hived::tools::{ClaimTaskInput, HiveTools, ListTasksInput, MoveTaskInput, TaskView, ToolError};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A fresh folder with a registered project `kiln` whose board is `.hive/board.md`.
struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(board: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "hived-board-spec-stage-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".hive")).unwrap();
        let p = Project { dir };
        p.store()
            .register_project("kiln", &p.dir.to_string_lossy(), "")
            .unwrap();
        p.write(board);
        p
    }

    fn store(&self) -> SqliteStore {
        SqliteStore::open(&self.dir.join("hive.db"))
            .unwrap()
            .with_project("kiln")
    }

    fn board(&self) -> PathBuf {
        self.dir.join(".hive/board.md")
    }

    fn write(&self, text: &str) {
        std::fs::write(self.board(), text).unwrap();
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// T1 is done. T2 is a spec task with no dependencies. T3 depends on the spec task T2.
/// T4 is planned and independent. T5 is a spec task that depends on nothing.
const BOARD: &str = "\
# Board: kiln

## T1: Core
- status: done
- files: crates/core/**

## T2: Approve me
- status: spec
- files: crates/approve/**
- spec: docs/approve.md

## T3: Depends on the plan
- status: planned
- depends: T2
- files: crates/after/**

## T4: Independent
- status: planned
- depends: T1
- files: crates/indep/**

## T5: Another plan
- status: spec
- files: crates/five/**
";

fn mem_store() -> SqliteStore {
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

fn ids(v: &[TaskView]) -> Vec<&str> {
    v.iter().map(|t| t.task.id.as_str()).collect()
}

fn stage_of(s: &SqliteStore, id: &str) -> Stage {
    s.list_tasks(ListTasksInput::default())
        .unwrap()
        .into_iter()
        .find(|t| t.task.id == id)
        .unwrap()
        .task
        .stage
}

fn mv(s: &SqliteStore, id: &str, to: Stage) -> Result<TaskView, ToolError> {
    s.move_task(MoveTaskInput {
        id: id.into(),
        to,
        reason: None,
    })
}

fn claim(s: &SqliteStore, id: &str) -> Result<TaskView, ToolError> {
    s.claim_task(ClaimTaskInput {
        id: id.into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: format!("wt/{}", id.to_lowercase()),
    })
}

// --- parse and import -----------------------------------------------------------------

#[test]
fn board_file_status_spec_parses_to_the_spec_stage() {
    let b = board::parse(BOARD).unwrap();
    let stages: Vec<(&str, Stage)> = b.tasks.iter().map(|t| (t.id.as_str(), t.stage)).collect();
    assert_eq!(
        stages,
        [
            ("T1", Stage::Done),
            ("T2", Stage::Spec),
            ("T3", Stage::Planned),
            ("T4", Stage::Planned),
            ("T5", Stage::Spec),
        ]
    );
}

#[test]
fn spec_status_round_trips_through_the_file_writer() {
    let b = board::parse(BOARD).unwrap();
    let text = board::render(&b);
    let again = board::parse(&text).unwrap();
    assert_eq!(again.tasks[1].stage, Stage::Spec);
    assert_eq!(again.tasks[4].stage, Stage::Spec);
}

#[test]
fn import_keeps_spec_stage_in_the_store() {
    let s = mem_store();
    assert_eq!(stage_of(&s, "T2"), Stage::Spec);
    assert_eq!(stage_of(&s, "T5"), Stage::Spec);
    assert_eq!(stage_of(&s, "T3"), Stage::Planned);
}

#[test]
fn one_time_import_brings_spec_tasks_in_at_spec() {
    let p = Project::new(BOARD);
    let s = p.store();
    let r = s.import_board_once("kiln", &p.dir).unwrap().unwrap();
    assert_eq!(r.added, ["T1", "T2", "T3", "T4", "T5"]);
    assert_eq!(stage_of(&s, "T2"), Stage::Spec);
    assert_eq!(stage_of(&s, "T5"), Stage::Spec);
    // The export reads spec back the same way.
    let back = board::parse(&s.export_markdown("kiln").unwrap()).unwrap();
    assert_eq!(back.tasks[1].stage, Stage::Spec);
    assert_eq!(back.tasks[4].stage, Stage::Spec);
    assert_eq!(back.tasks[2].stage, Stage::Planned);
    assert!(!p.board().exists(), "the file is renamed once imported");
}

#[test]
fn new_spec_task_added_with_add_task_lands_at_spec() {
    let p = Project::new(BOARD);
    let s = p.store();
    s.import_board_once("kiln", &p.dir).unwrap();
    let v = s
        .add_task(hived::tools::AddTaskInput {
            title: "Late plan".into(),
            files: vec!["crates/late/**".into()],
            stage: Some(Stage::Spec),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(v.task.id, "T6");
    assert_eq!(stage_of(&s, "T6"), Stage::Spec);
    assert!(!ids(&s.next_ready().unwrap()).contains(&"T6"));
}

// --- move_task ------------------------------------------------------------------------

#[test]
fn move_spec_to_planned_is_allowed_and_only_that_way_out() {
    let s = mem_store();
    let v = mv(&s, "T2", Stage::Planned).unwrap();
    assert_eq!(v.task.stage, Stage::Planned);
    assert_eq!(stage_of(&s, "T2"), Stage::Planned);
}

#[test]
fn spec_cannot_jump_past_planned() {
    let s = mem_store();
    for to in [
        Stage::Building,
        Stage::Verifying,
        Stage::Review,
        Stage::NeedsYou,
        Stage::Done,
        Stage::Backlog,
    ] {
        assert!(
            matches!(mv(&s, "T2", to), Err(ToolError::BadMove { .. })),
            "spec -> {to:?} should be refused"
        );
    }
    assert_eq!(stage_of(&s, "T2"), Stage::Spec);
}

#[test]
fn approving_a_plan_releases_its_dependents_only_when_done() {
    let s = mem_store();
    mv(&s, "T2", Stage::Planned).unwrap();
    // T2 is now planned and ready, but T3 still waits on it (not done).
    let next = s.next_ready().unwrap();
    let ready = ids(&next);
    assert!(ready.contains(&"T2"), "approved plan is ready: {ready:?}");
    assert!(
        !ready.contains(&"T3"),
        "dependent waits for T2 done: {ready:?}"
    );
}

#[test]
fn approving_one_spec_task_leaves_the_others_in_spec() {
    let s = mem_store();
    mv(&s, "T2", Stage::Planned).unwrap();
    assert_eq!(stage_of(&s, "T5"), Stage::Spec);
}

// --- next_ready and claim_task --------------------------------------------------------

#[test]
fn next_ready_never_returns_spec_tasks() {
    let s = mem_store();
    // T4 is planned with T1 done; T2 and T5 are spec; T3 waits on T2.
    assert_eq!(ids(&s.next_ready().unwrap()), ["T4"]);
    let all = s.list_tasks(ListTasksInput::default()).unwrap();
    for t in all.iter().filter(|t| t.task.stage == Stage::Spec) {
        assert!(!t.ready, "{} is spec but marked ready", t.task.id);
    }
}

#[test]
fn tasks_depending_on_a_spec_task_are_not_ready() {
    let s = mem_store();
    let all = s.list_tasks(ListTasksInput::default()).unwrap();
    let t3 = all.iter().find(|t| t.task.id == "T3").unwrap();
    assert!(!t3.ready, "T3 is planned but depends on spec T2");
    match claim(&s, "T3") {
        Err(ToolError::NotReady {
            stage, waiting_on, ..
        }) => {
            assert_eq!(stage, Stage::Planned);
            assert_eq!(waiting_on, ["T2"]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn dependent_of_spec_stays_blocked_after_the_plan_is_approved() {
    let s = mem_store();
    mv(&s, "T2", Stage::Planned).unwrap();
    match claim(&s, "T3") {
        Err(ToolError::NotReady { waiting_on, .. }) => assert_eq!(waiting_on, ["T2"]),
        other => panic!("{other:?}"),
    }
    // Once T2 is claimed and finished, T3 becomes ready.
    claim(&s, "T2").unwrap();
    mv(&s, "T2", Stage::Verifying).unwrap();
    mv(&s, "T2", Stage::Review).unwrap();
    mv(&s, "T2", Stage::Done).unwrap();
    assert!(ids(&s.next_ready().unwrap()).contains(&"T3"));
}

#[test]
fn claiming_a_spec_task_is_refused_and_changes_nothing() {
    let s = mem_store();
    match claim(&s, "T2") {
        Err(ToolError::NotReady {
            stage, waiting_on, ..
        }) => {
            assert_eq!(stage, Stage::Spec);
            assert!(waiting_on.is_empty());
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(stage_of(&s, "T2"), Stage::Spec);
    let all = s.list_tasks(ListTasksInput::default()).unwrap();
    assert!(
        all.iter()
            .find(|t| t.task.id == "T2")
            .unwrap()
            .claim
            .is_none()
    );
}

#[test]
fn roundup_counts_spec_tasks_and_does_not_list_them_as_ready() {
    let s = mem_store();
    let r = s.roundup().unwrap();
    assert_eq!(r.counts.get(&Stage::Spec).copied(), Some(2));
    assert_eq!(r.ready, ["T4"]);
}

// --- edge cases -----------------------------------------------------------------------

#[test]
fn spec_task_can_be_blocked_and_returns_to_spec() {
    let s = mem_store();
    mv(&s, "T5", Stage::Blocked).unwrap();
    assert_eq!(stage_of(&s, "T5"), Stage::Blocked);
    mv(&s, "T5", Stage::Spec).unwrap();
    assert_eq!(stage_of(&s, "T5"), Stage::Spec);
}

#[test]
fn a_file_with_only_spec_tasks_yields_no_ready_work() {
    let p = Project::new("# Board: kiln\n\n## T1: Only a plan\n- status: spec\n- files: docs/**\n");
    let s = p.store();
    s.import_board_once("kiln", &p.dir).unwrap();
    assert!(s.next_ready().unwrap().is_empty());
    assert_eq!(stage_of(&s, "T1"), Stage::Spec);
}

#[test]
fn empty_status_and_unknown_spelling_are_not_spec() {
    // A typo must not silently become spec, and an empty status must not either.
    let bad = board::parse("# Board: kiln\n\n## T1: X\n- status: Spec\n");
    if let Ok(b) = bad {
        assert_ne!(
            b.tasks[0].stage,
            Stage::Spec,
            "capitalised 'Spec' parsed as spec"
        );
    }
    let empty = board::parse("# Board: kiln\n\n## T1: X\n- status:\n");
    if let Ok(b) = empty {
        assert_ne!(b.tasks[0].stage, Stage::Spec);
    }
}
