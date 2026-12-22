//! T45: under the Autonomous preset, as written in its file, what always asks still does and a
//! manual check still blocks a merge. Projects are temp git repos, databases are in the same
//! temp folder: nothing touches `~/.hive`.

use hived::http::Store;
use hived::model::{AlwaysAsk, Level, Stage};
use hived::settings;
use hived::store::SqliteStore;
use hived::tools::{
    AddTaskInput, AskInput, ClaimTaskInput, DecideAction, DecideInput, Decision, HiveTools,
    MoveTaskInput, TickInput, ToolError,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Project {
    dir: PathBuf,
    /// The organiser's session, in the main checkout.
    org: SqliteStore,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A project whose `hive.toml` is `autonomous.toml`, with only its name changed.
fn project(tag: &str) -> Project {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hived-preset-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let root = dir.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    let init = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["init", "-q"])
        .status()
        .unwrap();
    assert!(init.success());
    let preset = settings::presets()
        .into_iter()
        .find(|p| p.name == "autonomous")
        .unwrap();
    let name = BTreeMap::from([("project.name".to_string(), "kiln".to_string())]);
    let toml = settings::set_values(&preset.toml, &name).unwrap();
    std::fs::write(root.join("hive.toml"), &toml).unwrap();
    let org = SqliteStore::open(&dir.join("hive.db"))
        .unwrap()
        .with_project("kiln")
        .with_session("s-org");
    org.register_project("kiln", &root.to_string_lossy(), &toml)
        .unwrap();
    Project { dir, org }
}

fn input(action: DecideAction, task: Option<&str>) -> DecideInput {
    DecideInput {
        action,
        reason: "the spec says so".into(),
        task: task.map(String::from),
        question: None,
        item: None,
        text: None,
        risk: None,
        asks: None,
    }
}

fn why(r: Result<Decision, ToolError>) -> String {
    match r {
        Ok(d) => panic!("not refused: {d:?}"),
        Err(e) => e.to_string(),
    }
}

impl Project {
    fn add(&self) -> String {
        let n = self.org.list_tasks(Default::default()).unwrap().len();
        self.org
            .add_task(AddTaskInput {
                title: format!("task {n}"),
                files: vec![format!("f{n}/**")],
                done_when: vec!["tests pass".into(), "Manual check: look".into()],
                ..Default::default()
            })
            .unwrap()
            .task
            .id
    }

    /// Claimed by its own session, built and waiting in needs-you to be merged.
    fn built(&self, id: &str) -> SqliteStore {
        let child = self.claim(id);
        for (to, reason) in [(Stage::Verifying, None), (Stage::NeedsYou, Some("merge"))] {
            child
                .move_task(MoveTaskInput {
                    id: id.into(),
                    to,
                    reason: reason.map(String::from),
                })
                .unwrap();
        }
        child
    }

    fn claim(&self, id: &str) -> SqliteStore {
        let child = SqliteStore::open(&self.dir.join("hive.db"))
            .unwrap()
            .with_project("kiln")
            .with_session(&format!("s-{id}"));
        child
            .claim_task(ClaimTaskInput {
                id: id.into(),
                agent: "implementer".into(),
                level: Level::Senior,
                branch: format!("wt/{id}"),
            })
            .unwrap();
        child
    }

    fn tick(&self, id: &str) {
        self.org
            .tick(TickInput {
                id: id.into(),
                item: 2,
                done: true,
            })
            .unwrap();
    }

    fn mine(&self) -> Vec<String> {
        self.org.conveyor("kiln").unwrap().with_organiser
    }
}

#[test]
fn what_always_asks_still_asks_under_the_autonomous_preset() {
    let p = project("asks");
    for asks in AlwaysAsk::ALL {
        let rate = |id: &str| {
            p.org.decide(DecideInput {
                asks: Some(asks),
                ..input(DecideAction::Rate, Some(id))
            })
        };
        if asks.hiveds_own() {
            assert!(why(rate(&p.add())).contains("only hived sets"));
            continue;
        }
        let (to_start, to_merge, to_answer) = (p.add(), p.add(), p.add());
        p.built(&to_merge);
        p.tick(&to_merge);
        let q = p
            .claim(&to_answer)
            .ask(AskInput {
                question: "Which crate?".into(),
                task: Some(to_answer.clone()),
                about: None,
                context: None,
            })
            .unwrap()
            .id;
        for id in [&to_start, &to_merge, &to_answer] {
            rate(id).unwrap();
        }
        let answer = DecideInput {
            question: Some(q.clone()),
            text: Some("serde".into()),
            ..input(DecideAction::Answer, None)
        };
        for r in [
            p.org
                .decide(input(DecideAction::Start, Some(to_start.as_str()))),
            p.org
                .decide(input(DecideAction::Merge, Some(to_merge.as_str()))),
            p.org.decide(answer),
        ] {
            let e = why(r);
            assert!(
                e.contains("always asks, whatever the autonomy setting"),
                "{e}"
            );
        }
        let mine = p.mine();
        assert!(!mine.contains(&to_merge) && !mine.contains(&q), "{mine:?}");
    }
}

#[test]
fn a_manual_check_blocks_the_merge_and_once_passed_on_it_is_the_persons() {
    let p = project("manual");
    let id = p.add();
    p.org
        .decide(DecideInput {
            risk: Some(hived::model::Risk::High),
            ..input(DecideAction::Rate, Some(&id))
        })
        .unwrap();
    p.built(&id);
    let merge = || p.org.decide(input(DecideAction::Merge, Some(&id)));
    assert!(why(merge()).contains("unticked manual check"));
    assert!(p.mine().contains(&id), "the organiser tries it first");

    p.org.decide(input(DecideAction::Pass, Some(&id))).unwrap();
    assert!(!p.mine().contains(&id), "then it is under Needs you");
    let tick = p.org.decide(DecideInput {
        item: Some(2),
        ..input(DecideAction::Tick, Some(&id))
    });
    why(tick);
    why(merge());
}
