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
    assert_eq!(
        stage_of(&s, "T1"),
        Stage::Spec,
        "question left T1 in spec"
    );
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
