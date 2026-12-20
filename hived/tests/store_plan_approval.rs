//! Plans waiting for approval in the needs-you list (`[workflow] approve_plans`, T3): with
//! `approve_plans = "yes"`, each task in `spec` is a `decision` item that leaves the list once
//! it moves to `planned`; unset or `"no"`, `spec` tasks are not listed. Each test uses its own
//! temporary folder.

use hived::event::NeedsYouReason;
use hived::http::Store;
use hived::model::Stage;
use hived::store::SqliteStore;
use hived::tools::{HiveTools, MoveTaskInput};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const BOARD: &str = "# Board: kiln\n\n\
## T1: Spec'd first\n- status: spec\n- depends: none\n- owner: none\n- files: a/**\n\n\
## T2: Spec'd second\n- status: spec\n- depends: T1\n- owner: none\n- files: b/**\n\n\
## T3: Already planned\n- status: planned\n- depends: none\n- owner: none\n- files: c/**\n";

const DETAIL: &str = "plan to approve: move it to planned to start it";

/// A fresh folder holding `hive.toml` (if given) and a board, registered as project `kiln`.
struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(toml: Option<&str>) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "hived-plan-approval-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".hive")).unwrap();
        if let Some(t) = toml {
            std::fs::write(dir.join("hive.toml"), t).unwrap();
        }
        std::fs::write(dir.join(".hive/board.md"), BOARD).unwrap();
        let p = Project { dir };
        let s = p.store();
        s.register_project("kiln", &p.dir.to_string_lossy(), "")
            .unwrap();
        s.sync_board("kiln", &p.dir.join(".hive/board.md")).unwrap();
        p
    }

    fn store(&self) -> SqliteStore {
        SqliteStore::open(&self.dir.join("hive.db"))
            .unwrap()
            .with_project("kiln")
    }

    /// `(reason, task, detail)` of each needs-you item.
    fn needs(&self) -> Vec<(NeedsYouReason, Option<String>, String)> {
        self.store()
            .project("kiln")
            .unwrap()
            .unwrap()
            .needs_you
            .into_iter()
            .map(|n| (n.reason, n.task, n.detail))
            .collect()
    }

    fn summary_count(&self) -> usize {
        self.store()
            .projects()
            .unwrap()
            .into_iter()
            .find(|p| p.name == "kiln")
            .unwrap()
            .needs_you
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn plan_item(id: &str) -> (NeedsYouReason, Option<String>, String) {
    (NeedsYouReason::Decision, Some(id.into()), DETAIL.into())
}

#[test]
fn approve_plans_yes_lists_each_spec_task_until_it_is_planned() {
    let p = Project::new(Some("[workflow]\napprove_plans = \"yes\"\n"));
    let s = p.store();
    let tasks = s.project("kiln").unwrap().unwrap().tasks;
    assert_eq!(
        tasks.iter().filter(|t| t.task.stage == Stage::Spec).count(),
        2
    );
    assert_eq!(p.needs(), vec![plan_item("T1"), plan_item("T2")]);
    assert_eq!(p.summary_count(), 2);

    s.move_task(MoveTaskInput {
        id: "T1".into(),
        to: Stage::Planned,
        reason: Some("plan approved".into()),
    })
    .unwrap();
    assert_eq!(p.needs(), vec![plan_item("T2")]);
    assert_eq!(p.summary_count(), 1);

    s.move_task(MoveTaskInput {
        id: "T2".into(),
        to: Stage::Planned,
        reason: Some("plan approved".into()),
    })
    .unwrap();
    assert!(p.needs().is_empty());
    assert_eq!(p.summary_count(), 0);
}

#[test]
fn approve_plans_no_or_unset_lists_no_spec_tasks() {
    for toml in [
        None,
        Some("[workflow]\napprove_plans = \"no\"\n"),
        Some("[workflow]\nneeds_you = \"failures\"\n"),
        // The key outside [workflow] doesn't count.
        Some("approve_plans = \"yes\"\n"),
    ] {
        let p = Project::new(toml);
        assert!(p.needs().is_empty(), "{toml:?}: {:?}", p.needs());
        assert_eq!(p.summary_count(), 0, "{toml:?}");
    }
}

#[test]
fn plan_items_sit_beside_other_needs_you_items() {
    let p = Project::new(Some(
        "# hive\n[project]\nname = \"kiln\"\n\n[workflow]\napprove_plans = \"yes\" # sign off plans\n",
    ));
    let s = p.store();
    // A question with no task is listed too, after the plans (oldest first).
    s.ask(hived::tools::AskInput {
        question: "which colour?".into(),
        task: None,
        about: None,
        context: None,
    })
    .unwrap();
    let needs = p.needs();
    assert_eq!(needs.len(), 3, "{needs:?}");
    assert_eq!(&needs[..2], &[plan_item("T1"), plan_item("T2")]);
    assert_eq!(needs[2].0, NeedsYouReason::Answer);
}
