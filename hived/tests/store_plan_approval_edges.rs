//! Edge cases for plans waiting for approval in needs-you (T9, `[workflow] approve_plans`):
//! `hive.toml` edited after registration, odd values, spec tasks moved or questioned, a missing
//! or unreadable project root, a large board, and reads racing a settings write.
//!
//! Each test uses its own folders under the system temp dir: the project root (holding
//! `hive.toml` and `.hive/board.md`) and a separate database folder, so deleting the root
//! never removes the database. Nothing touches `~/.hive` or port 7473.

use hived::event::NeedsYouReason;
use hived::http::Store;
use hived::model::Stage;
use hived::settings;
use hived::store::SqliteStore;
use hived::tools::{AskInput, HiveTools, MoveTaskInput};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const BOARD: &str = "# Board: kiln\n\n\
## T1: Spec'd first\n- status: spec\n- depends: none\n- owner: none\n- files: a/**\n\n\
## T2: Spec'd second\n- status: spec\n- depends: T1\n- owner: none\n- files: b/**\n\n\
## T3: Already planned\n- status: planned\n- depends: none\n- owner: none\n- files: c/**\n";

const DETAIL: &str = "plan to approve: move it to planned to start it";
const YES: &str = "[workflow]\napprove_plans = \"yes\"\n";

/// Unique folder names per process and per fixture.
fn unique(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hived-plan-edges-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A project root (with `hive.toml` if given) and a database kept outside it.
struct Fixture {
    root: PathBuf,
    db_dir: PathBuf,
}

impl Fixture {
    fn new(toml: Option<&str>, board: &str) -> Self {
        let f = Fixture {
            root: unique("root"),
            db_dir: unique("db"),
        };
        std::fs::create_dir_all(f.root.join(".hive")).unwrap();
        std::fs::create_dir_all(&f.db_dir).unwrap();
        if let Some(t) = toml {
            std::fs::write(f.toml(), t).unwrap();
        }
        std::fs::write(f.root.join(".hive/board.md"), board).unwrap();
        let s = f.store();
        s.register_project("kiln", &f.root.to_string_lossy(), "")
            .unwrap();
        s.sync_board("kiln", &f.root.join(".hive/board.md"))
            .unwrap();
        f
    }

    fn toml(&self) -> PathBuf {
        self.root.join("hive.toml")
    }

    fn store(&self) -> SqliteStore {
        SqliteStore::open(&self.db_dir.join("hive.db"))
            .unwrap()
            .with_project("kiln")
    }

    fn set_toml(&self, text: &str) {
        std::fs::write(self.toml(), text).unwrap();
    }

    /// Every needs-you item of project kiln, as the dashboard and roundup see them.
    fn items(&self) -> Vec<hived::http::NeedsYouItem> {
        self.store().project("kiln").unwrap().unwrap().needs_you
    }

    /// Decision items only, as (task, detail).
    fn decisions(&self) -> Vec<(String, String)> {
        self.items()
            .into_iter()
            .filter(|i| i.reason == NeedsYouReason::Decision)
            .map(|i| (i.task.unwrap_or_default(), i.detail))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.db_dir);
    }
}

fn decision(id: &str) -> (String, String) {
    (id.to_string(), DETAIL.to_string())
}

#[test]
fn toml_edits_after_registration_take_effect_on_the_next_read() {
    let f = Fixture::new(Some(YES), BOARD);
    assert_eq!(f.decisions(), [decision("T1"), decision("T2")]);

    f.set_toml("[workflow]\napprove_plans = \"no\"\n");
    assert!(f.decisions().is_empty(), "yes -> no must hide the plans");
    assert_eq!(f.store().projects().unwrap()[0].needs_you, 0);

    f.set_toml(YES);
    assert_eq!(f.decisions(), [decision("T1"), decision("T2")], "no -> yes");

    std::fs::remove_file(f.toml()).unwrap();
    assert!(f.decisions().is_empty(), "deleting hive.toml turns it off");
}

#[test]
fn values_other_than_the_quoted_lowercase_yes_stay_off() {
    for toml in [
        "[workflow]\napprove_plans = \"Yes\"\n",
        "[workflow]\napprove_plans = \"YES\"\n",
        "[workflow]\napprove_plans = true\n",
        "[workflow]\napprove_plans = 1\n",
        "[workflow]\napprove_plans = \"\"\n",
        "[workflow]\napprove_plans = \"yes \"\n",
        "[workflow]\n# approve_plans = \"yes\"\n",
        "[other]\napprove_plans = \"yes\"\n[workflow]\nneeds_you = \"failures\"\n",
    ] {
        let f = Fixture::new(None, BOARD);
        f.set_toml(toml);
        assert!(f.decisions().is_empty(), "{toml:?} must be off");
    }
}

#[test]
fn bare_unquoted_yes_is_read_as_yes() {
    // Characterisation: the parser decodes a bare `yes` to the string "yes", so it turns the
    // setting on. Documented shape is the quoted form; this pins what the code does today.
    let f = Fixture::new(Some("[workflow]\napprove_plans = yes\n"), BOARD);
    assert_eq!(f.decisions().len(), 2);
}

#[test]
fn spec_task_moved_to_blocked_leaves_the_list_and_returns_with_a_new_since() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    let before = s
        .project("kiln")
        .unwrap()
        .unwrap()
        .tasks
        .into_iter()
        .find(|t| t.task.id == "T1")
        .unwrap()
        .stage_since;

    s.move_task(MoveTaskInput {
        id: "T1".into(),
        to: Stage::Blocked,
        reason: None,
    })
    .unwrap();
    assert_eq!(f.decisions(), [decision("T2")]);

    s.move_task(MoveTaskInput {
        id: "T1".into(),
        to: Stage::Spec,
        reason: None,
    })
    .unwrap();
    let back = f
        .items()
        .into_iter()
        .find(|i| i.task.as_deref() == Some("T1"))
        .expect("T1 is back in spec, so it is listed again");
    let now = s
        .project("kiln")
        .unwrap()
        .unwrap()
        .tasks
        .into_iter()
        .find(|t| t.task.id == "T1")
        .unwrap()
        .stage_since;
    assert_eq!(back.since, now, "since is the task's current stage_since");
    assert!(back.since >= before);
}

#[test]
fn a_question_on_a_spec_task_keeps_its_plan_decision() {
    // Expected by T9: a spec task awaiting approval stays one decision item when a question
    // is asked about it: `ask` leaves the task in spec (T15).
    let f = Fixture::new(Some(YES), BOARD);
    f.store()
        .ask(AskInput {
            question: "is the plan too big?".into(),
            task: Some("T1".into()),
            about: None,
            context: None,
        })
        .unwrap();
    let items = f.items();
    let t1_decisions = items
        .iter()
        .filter(|i| i.task.as_deref() == Some("T1") && i.reason == NeedsYouReason::Decision)
        .count();
    assert_eq!(
        t1_decisions, 1,
        "spec task lost its decision item: {items:?}"
    );
    assert_eq!(f.decisions(), [decision("T1"), decision("T2")]);
}

#[test]
fn a_question_on_a_spec_task_leaves_the_plan_approvable_after_answer() {
    // Probe: after the question is answered, can the plan still be approved (spec -> planned)?
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    s.ask(AskInput {
        question: "is the plan too big?".into(),
        task: Some("T1".into()),
        about: None,
        context: None,
    })
    .unwrap();
    s.answer(hived::tools::AnswerInput {
        id: "Q1".into(),
        text: "split it".into(),
    })
    .unwrap();
    assert_eq!(stage_of(&s, "T1"), Stage::Spec, "question left T1 in spec");
    s.move_task(MoveTaskInput {
        id: "T1".into(),
        to: Stage::Planned,
        reason: None,
    })
    .expect("approving the plan after the answer");
}

#[test]
fn roundup_next_step_puts_ready_tasks_ahead_of_plans_awaiting_approval() {
    let f = Fixture::new(Some(YES), BOARD);
    let step = f.store().roundup().unwrap().next_step;
    assert!(step.starts_with("Claim T3"), "got: {step}");
}

#[test]
fn roundup_next_step_still_puts_an_open_question_ahead_of_ready_tasks() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    s.ask(AskInput {
        question: "is the plan too big?".into(),
        task: Some("T1".into()),
        about: None,
        context: None,
    })
    .unwrap();
    let step = s.roundup().unwrap().next_step;
    assert!(step.contains("is the plan too big?"), "got: {step}");
}

fn stage_of(s: &SqliteStore, id: &str) -> Stage {
    s.project("kiln")
        .unwrap()
        .unwrap()
        .tasks
        .into_iter()
        .find(|t| t.task.id == id)
        .unwrap()
        .task
        .stage
}

#[test]
fn deleted_root_or_unreadable_hive_toml_turns_plans_off_without_error() {
    // Root folder removed after registration: the database is elsewhere, so reads still work.
    let f = Fixture::new(Some(YES), BOARD);
    assert_eq!(f.decisions().len(), 2);
    std::fs::remove_dir_all(&f.root).unwrap();
    assert!(f.decisions().is_empty());
    assert_eq!(f.store().projects().unwrap()[0].needs_you, 0);

    // hive.toml replaced by a directory: reading it fails, which must read as off.
    let g = Fixture::new(None, BOARD);
    std::fs::create_dir(g.toml()).unwrap();
    assert!(g.decisions().is_empty());
}

#[test]
fn large_board_lists_every_spec_task_once() {
    const N: usize = 500;
    let mut board = String::from("# Board: kiln\n\n");
    for i in 0..N {
        board.push_str(&format!(
            "## T{i}: Plan {i}\n- status: spec\n- files: plans/p{i}/**\n\n"
        ));
    }
    let f = Fixture::new(Some(YES), &board);
    let items = f.decisions();
    assert_eq!(items.len(), N);
    let mut ids: Vec<String> = items.into_iter().map(|(t, _)| t).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), N, "no task listed twice");
    assert_eq!(f.store().projects().unwrap()[0].needs_you, N);
}

#[test]
fn reads_racing_settings_saves_always_see_none_or_all_plans() {
    let f = Fixture::new(Some("[workflow]\napprove_plans = \"no\"\n"), BOARD);
    let path = f.toml();
    let db = f.db_dir.join("hive.db");

    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            for i in 0..60 {
                let value = if i % 2 == 0 { "yes" } else { "no" };
                let current = settings::load(&path).unwrap();
                let mut new = BTreeMap::new();
                new.insert("workflow.approve_plans".to_string(), value.to_string());
                settings::save(&path, &new, &current.etag).unwrap();
            }
        });
        let reader = scope.spawn(|| {
            let s = SqliteStore::open(&db).unwrap().with_project("kiln");
            for _ in 0..200 {
                let n = s
                    .project("kiln")
                    .unwrap()
                    .unwrap()
                    .needs_you
                    .iter()
                    .filter(|i| i.reason == NeedsYouReason::Decision)
                    .count();
                assert!(n == 0 || n == 2, "torn read: {n} plan items");
            }
        });
        writer.join().unwrap();
        reader.join().unwrap();
    });
}

// ---- T15 edge tests: questions on spec tasks, and next_step ordering ----

/// Spec tasks only, plus one planned task that is ready.
const SPEC_ONLY: &str = "# Board: kiln\n\n\
## T1: Only plan\n- status: spec\n- depends: none\n- owner: none\n- files: a/**\n";

/// A needs-you task with no reason in its history (reads as a decision), a ready task, and a plan.
const NEEDS_DECISION: &str = "# Board: kiln\n\n\
## T1: Plan\n- status: spec\n- depends: none\n- owner: none\n- files: a/**\n\n\
## T2: Waiting on a decision\n- status: needs-you\n- depends: none\n- owner: none\n- files: b/**\n\n\
## T3: Ready\n- status: planned\n- depends: none\n- owner: none\n- files: c/**\n";

fn ask_on(s: &SqliteStore, task: Option<&str>, question: &str) -> hived::model::Question {
    s.ask(AskInput {
        question: question.into(),
        task: task.map(String::from),
        about: None,
        context: None,
    })
    .unwrap()
}

#[test]
fn ask_on_spec_task_with_approve_plans_off_keeps_spec_and_shows_only_the_question() {
    let f = Fixture::new(None, BOARD);
    let s = f.store();
    ask_on(&s, Some("T1"), "why?");
    assert_eq!(stage_of(&s, "T1"), Stage::Spec);
    assert!(
        f.decisions().is_empty(),
        "approve_plans is off: no plan items"
    );
    let items = f.items();
    assert!(
        items
            .iter()
            .any(|i| i.task.as_deref() == Some("T1") && i.reason == NeedsYouReason::Answer),
        "question still listed: {items:?}"
    );
    // The plan can still be approved once the question is answered (or ignored).
    s.move_task(MoveTaskInput {
        id: "T1".into(),
        to: Stage::Planned,
        reason: None,
    })
    .expect("spec -> planned with approve_plans off");
}

#[test]
fn ask_on_planned_task_still_moves_it_to_needs_you_with_an_answer_reason() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    ask_on(&s, Some("T3"), "which crate?");
    assert_eq!(stage_of(&s, "T3"), Stage::NeedsYou);
    let items = f.items();
    let t3 = items
        .iter()
        .find(|i| i.task.as_deref() == Some("T3"))
        .expect("T3 listed");
    assert_eq!(t3.reason, NeedsYouReason::Answer);
}

#[test]
fn ask_on_building_task_moves_it_to_needs_you() {
    let board = "# Board: kiln\n\n## T1: Busy\n- status: building\n- depends: none\n- owner: wt/busy\n- files: a/**\n";
    let f = Fixture::new(Some(YES), board);
    let s = f.store();
    ask_on(&s, Some("T1"), "stuck?");
    assert_eq!(stage_of(&s, "T1"), Stage::NeedsYou);
}

#[test]
fn ask_on_done_task_does_not_move_it() {
    let board = "# Board: kiln\n\n## T1: Finished\n- status: done\n- depends: none\n- owner: none\n- files: a/**\n";
    let f = Fixture::new(Some(YES), board);
    let s = f.store();
    ask_on(&s, Some("T1"), "late question");
    assert_eq!(stage_of(&s, "T1"), Stage::Done);
}

#[test]
fn ask_with_no_task_records_the_question_and_moves_nothing() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    let before = s.roundup().unwrap().counts;
    let q = ask_on(&s, None, "is the project on track?");
    assert_eq!(q.task, None);
    let after = s.roundup().unwrap();
    assert_eq!(after.counts, before, "no stage changed");
    assert_eq!(after.open_questions.len(), 1);
    assert_eq!(after.open_questions[0].id, q.id);
    assert!(
        after.next_step.contains("is the project on track?"),
        "got: {}",
        after.next_step
    );
}

#[test]
fn ask_with_unknown_or_wrong_case_task_fails_and_records_nothing() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    for id in ["T99", "t1", ""] {
        let err = s.ask(AskInput {
            question: "?".into(),
            task: Some(id.into()),
            about: None,
            context: None,
        });
        assert!(err.is_err(), "task {id:?} must be rejected");
    }
    assert!(s.roundup().unwrap().open_questions.is_empty());
    assert_eq!(stage_of(&s, "T1"), Stage::Spec);
}

#[test]
fn empty_and_hostile_question_text_is_stored_verbatim_and_keeps_the_spec_task() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    let texts = [
        "",
        "'); DROP TABLE questions; --",
        "line one\nline two\r\n\tindented \"quoted\" \\ back",
        "emoji 🐝 and RTL \u{202e}txt",
        "\0 nul byte",
    ];
    for t in texts {
        let r = s.ask(AskInput {
            question: t.into(),
            task: Some("T1".into()),
            about: None,
            context: None,
        });
        if let Ok(q) = r {
            assert_eq!(q.text, t);
        }
        assert_eq!(stage_of(&s, "T1"), Stage::Spec, "after {t:?}");
    }
    let open = s.roundup().unwrap().open_questions;
    assert!(open.iter().all(|q| q.task.as_deref() == Some("T1")));
    assert_eq!(
        f.decisions().len(),
        2,
        "both plans still listed as decisions"
    );
}

#[test]
fn one_megabyte_question_on_a_spec_task_round_trips() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    let big = "x".repeat(1 << 20);
    let q = ask_on(&s, Some("T1"), &big);
    assert_eq!(stage_of(&s, "T1"), Stage::Spec);
    let r = s.roundup().unwrap();
    assert_eq!(r.open_questions.len(), 1);
    assert_eq!(r.open_questions[0].text.len(), 1 << 20);
    assert_eq!(r.open_questions[0].id, q.id);
    assert!(!r.next_step.is_empty());
}

#[test]
fn asking_twice_on_a_spec_task_keeps_one_plan_decision_and_two_questions() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    let q1 = ask_on(&s, Some("T1"), "first");
    let q2 = ask_on(&s, Some("T1"), "second");
    assert_eq!(q1.id, "Q1");
    assert_eq!(q2.id, "Q2");
    assert_eq!(stage_of(&s, "T1"), Stage::Spec);
    let t1_decisions = f
        .items()
        .iter()
        .filter(|i| i.task.as_deref() == Some("T1") && i.reason == NeedsYouReason::Decision)
        .count();
    assert_eq!(t1_decisions, 1);
    assert_eq!(s.roundup().unwrap().open_questions.len(), 2);
}

#[test]
fn question_on_spec_task_survives_blocked_and_back_and_the_plan_stays_approvable() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    ask_on(&s, Some("T1"), "hold on");
    s.move_task(MoveTaskInput {
        id: "T1".into(),
        to: Stage::Blocked,
        reason: Some("waiting".into()),
    })
    .unwrap();
    s.move_task(MoveTaskInput {
        id: "T1".into(),
        to: Stage::Spec,
        reason: None,
    })
    .unwrap();
    assert_eq!(s.roundup().unwrap().open_questions.len(), 1);
    s.move_task(MoveTaskInput {
        id: "T1".into(),
        to: Stage::Planned,
        reason: None,
    })
    .expect("approve after blocked round trip");
    assert_eq!(stage_of(&s, "T1"), Stage::Planned);
}

#[test]
fn approving_a_spec_task_with_an_open_question_turns_the_question_into_an_answer_item() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    ask_on(&s, Some("T1"), "ok to go?");
    s.move_task(MoveTaskInput {
        id: "T1".into(),
        to: Stage::Planned,
        reason: None,
    })
    .unwrap();
    assert_eq!(stage_of(&s, "T1"), Stage::Planned);
    assert!(
        f.decisions().iter().all(|(t, _)| t != "T1"),
        "approved plan must not stay a decision"
    );
    assert!(
        f.items()
            .iter()
            .any(|i| i.task.as_deref() == Some("T1") && i.reason == NeedsYouReason::Answer)
    );
}

#[test]
fn answering_the_spec_question_lets_ready_work_lead_again() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    let q = ask_on(&s, Some("T1"), "split?");
    assert!(s.roundup().unwrap().next_step.contains("split?"));
    s.answer(hived::tools::AnswerInput {
        id: q.id,
        text: "yes".into(),
    })
    .unwrap();
    let r = s.roundup().unwrap();
    assert!(r.open_questions.is_empty());
    assert!(r.next_step.starts_with("Claim T3"), "got: {}", r.next_step);
}

#[test]
fn next_step_with_only_a_plan_and_nothing_ready_shows_the_plan() {
    let f = Fixture::new(Some(YES), SPEC_ONLY);
    let step = f.store().roundup().unwrap().next_step;
    assert!(
        step.starts_with("T1 needs you") && step.contains("plan to approve"),
        "got: {step}"
    );
}

#[test]
fn next_step_with_only_a_plan_and_approve_plans_off_says_nothing_about_plans() {
    let f = Fixture::new(None, SPEC_ONLY);
    let step = f.store().roundup().unwrap().next_step;
    assert!(!step.contains("plan to approve"), "got: {step}");
}

#[test]
fn a_needs_you_decision_still_beats_ready_tasks_and_plans() {
    let f = Fixture::new(Some(YES), NEEDS_DECISION);
    let r = f.store().roundup().unwrap();
    assert_eq!(r.ready, ["T3"]);
    assert!(
        r.next_step.starts_with("T2 needs you"),
        "got: {}",
        r.next_step
    );
}

#[test]
fn roundup_lists_ready_before_plans_even_when_the_plan_is_older() {
    // T1 (a plan) has the oldest stage_since; T3 is ready and newer. Ready still leads.
    let f = Fixture::new(Some(YES), BOARD);
    let r = f.store().roundup().unwrap();
    assert!(r.next_step.starts_with("Claim T3"), "got: {}", r.next_step);
    assert!(
        r.next_step.contains("(Already planned)"),
        "title is shown: {}",
        r.next_step
    );
}

#[test]
fn roundup_is_stable_when_read_repeatedly_with_the_same_state() {
    let f = Fixture::new(Some(YES), BOARD);
    let s = f.store();
    let first = s.roundup().unwrap().next_step;
    for _ in 0..50 {
        assert_eq!(s.roundup().unwrap().next_step, first);
    }
}

#[test]
fn many_questions_on_spec_tasks_get_sequential_ids_past_nine() {
    let mut board = String::from("# Board: kiln\n\n");
    for i in 0..12 {
        board.push_str(&format!(
            "## T{i}: Plan {i}\n- status: spec\n- depends: none\n- owner: none\n- files: p{i}/**\n\n"
        ));
    }
    let f = Fixture::new(Some(YES), &board);
    let s = f.store();
    for i in 0..12 {
        let q = ask_on(&s, Some(&format!("T{i}")), "q");
        assert_eq!(q.id, format!("Q{}", i + 1));
    }
    for i in 0..12 {
        assert_eq!(stage_of(&s, &format!("T{i}")), Stage::Spec);
    }
    assert_eq!(s.roundup().unwrap().open_questions.len(), 12);
}

#[test]
fn concurrent_asks_on_spec_tasks_from_separate_connections_all_land() {
    const THREADS: usize = 8;
    const PER: usize = 10;
    let mut board = String::from("# Board: kiln\n\n");
    for i in 0..THREADS * PER {
        board.push_str(&format!(
            "## T{i}: Plan {i}\n- status: spec\n- depends: none\n- owner: none\n- files: p{i}/**\n\n"
        ));
    }
    let f = Fixture::new(Some(YES), &board);
    let db = f.db_dir.join("hive.db");
    std::thread::scope(|scope| {
        for th in 0..THREADS {
            let db = db.clone();
            scope.spawn(move || {
                let s = SqliteStore::open(&db).unwrap().with_project("kiln");
                for k in 0..PER {
                    let id = format!("T{}", th * PER + k);
                    s.ask(AskInput {
                        question: format!("q from {th}/{k}"),
                        task: Some(id),
                        about: None,
                        context: None,
                    })
                    .expect("ask under contention must not fail");
                }
            });
        }
    });
    let s = f.store();
    let open = s.roundup().unwrap().open_questions;
    assert_eq!(open.len(), THREADS * PER);
    let mut ids: Vec<&str> = open.iter().map(|q| q.id.as_str()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), THREADS * PER, "question ids must be unique");
    for i in 0..THREADS * PER {
        assert_eq!(stage_of(&s, &format!("T{i}")), Stage::Spec, "T{i} moved");
    }
}

#[test]
fn asks_racing_a_move_to_planned_end_in_planned_or_needs_you_never_elsewhere() {
    let f = Fixture::new(Some(YES), BOARD);
    let db = f.db_dir.join("hive.db");
    std::thread::scope(|scope| {
        let asker = scope.spawn(|| {
            let s = SqliteStore::open(&db).unwrap().with_project("kiln");
            for k in 0..30 {
                s.ask(AskInput {
                    question: format!("race {k}"),
                    task: Some("T1".into()),
                    about: None,
                    context: None,
                })
                .unwrap();
            }
        });
        let mover = scope.spawn(|| {
            let s = SqliteStore::open(&db).unwrap().with_project("kiln");
            s.move_task(MoveTaskInput {
                id: "T1".into(),
                to: Stage::Planned,
                reason: None,
            })
            .unwrap();
        });
        asker.join().unwrap();
        mover.join().unwrap();
    });
    let st = stage_of(&f.store(), "T1");
    assert!(
        matches!(st, Stage::Planned | Stage::NeedsYou),
        "unexpected stage {st:?}"
    );
}

#[test]
fn roundup_reads_while_questions_are_being_asked_never_error() {
    let mut board = String::from("# Board: kiln\n\n");
    for i in 0..20 {
        board.push_str(&format!(
            "## T{i}: Plan {i}\n- status: spec\n- depends: none\n- owner: none\n- files: p{i}/**\n\n"
        ));
    }
    let f = Fixture::new(Some(YES), &board);
    let db = f.db_dir.join("hive.db");
    std::thread::scope(|scope| {
        let asker = scope.spawn(|| {
            let s = SqliteStore::open(&db).unwrap().with_project("kiln");
            for k in 0..200 {
                s.ask(AskInput {
                    question: format!("q{k}"),
                    task: Some(format!("T{}", k % 20)),
                    about: None,
                    context: None,
                })
                .unwrap();
            }
        });
        let reader = scope.spawn(|| {
            let s = SqliteStore::open(&db).unwrap().with_project("kiln");
            for _ in 0..100 {
                let r = s.roundup().unwrap();
                assert!(!r.next_step.is_empty());
            }
        });
        asker.join().unwrap();
        reader.join().unwrap();
    });
    assert_eq!(f.store().roundup().unwrap().open_questions.len(), 200);
}

#[cfg(unix)]
#[test]
fn ask_on_a_read_only_database_fails_cleanly_and_leaves_the_spec_task() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new(Some(YES), BOARD);
    let db = f.db_dir.join("hive.db");
    let set_mode = |mode: u32| {
        for name in ["hive.db", "hive.db-wal", "hive.db-shm"] {
            let p = f.db_dir.join(name);
            if p.exists() {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            }
        }
    };
    set_mode(0o444);
    let opened = SqliteStore::open(&db);
    match opened {
        Err(_) => {} // refusing to open read-only is an acceptable outcome
        Ok(s) => {
            let s = s.with_project("kiln");
            let r = s.ask(AskInput {
                question: "read only?".into(),
                task: Some("T1".into()),
                about: None,
                context: None,
            });
            assert!(
                r.is_err(),
                "write on a read-only db must fail, not succeed silently"
            );
        }
    }
    set_mode(0o644);
    assert_eq!(stage_of(&f.store(), "T1"), Stage::Spec);
}
