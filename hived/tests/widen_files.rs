//! T22: `widen_files` (docs/hived-contract.md#asking-for-more-files): grants, refusals and the
//! question they leave, who may ask, what is recorded and what the project route shows.
//! Projects are temp git repos with a real `hive.toml`, databases are in the same temp folder
//! and servers bind port 0: nothing touches `~/.hive`.

use hived::board;
use hived::event::{Event, EventKind};
use hived::http::{self, Store};
use hived::model::{Level, QuestionStatus, Risk, Stage};
use hived::store::SqliteStore;
use hived::tools::{
    AnswerInput, ClaimTaskInput, DecideAction, DecideInput, Decision, EditTaskInput, HiveTools,
    ListTasksInput, MoveTaskInput, Overlap, ToolError, WidenInput, Widened,
};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";

const BOARD: &str = "\
# Board: kiln

## T1: Core
- status: planned
- files: core/**

## T2: Ui
- status: planned
- files: ui/**

## T3: Waits for T1
- status: planned
- depends: T1
- files: after/**

## T4: Manifest
- status: planned
- files: app/**

## T5: Idle
- status: planned
- files: idle/**
";

const REFUSE: &str = "[project]\nname = \"kiln\"\nserial_files = \"Cargo.lock\"\n";

fn rebase() -> String {
    format!("{REFUSE}\n[organiser]\noverlap = \"rebase\"\n")
}

struct Project {
    dir: PathBuf,
    org: Arc<SqliteStore>,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn project(tag: &str, toml: &str) -> Project {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hived-widen-{tag}-{}-{}",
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
    std::fs::write(root.join("hive.toml"), toml).unwrap();
    let org = SqliteStore::open(&dir.join("hive.db"))
        .unwrap()
        .with_project("kiln")
        .with_session("s-org");
    org.register_project("kiln", &root.to_string_lossy(), toml)
        .unwrap();
    org.import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    Project {
        dir,
        org: Arc::new(org),
    }
}

impl Project {
    fn session(&self, session: &str) -> SqliteStore {
        SqliteStore::open(&self.dir.join("hive.db"))
            .unwrap()
            .with_project("kiln")
            .with_session(session)
    }

    /// A child session `s-<id>` holding `id`.
    fn claim(&self, id: &str) -> SqliteStore {
        let s = self.session(&format!("s-{id}"));
        s.claim_task(ClaimTaskInput {
            id: id.into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: format!("wt/{id}"),
        })
        .unwrap();
        s
    }

    fn files(&self, id: &str) -> Vec<String> {
        self.org
            .list_tasks(ListTasksInput::default())
            .unwrap()
            .into_iter()
            .find(|v| v.task.id == id)
            .unwrap()
            .task
            .files
    }

    fn events(&self, kind: EventKind) -> Vec<Event> {
        self.org
            .events_after("kiln", 0, 10_000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == kind)
            .collect()
    }
}

fn input(id: &str, globs: &[&str], why: &str) -> WidenInput {
    WidenInput {
        id: id.into(),
        globs: strings(globs),
        why: why.into(),
    }
}

fn widen(s: &SqliteStore, id: &str, globs: &[&str]) -> Widened {
    s.widen_files(input(id, globs, "the test lives there"))
        .unwrap()
}

fn strings(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

fn overlap(task: &str, files: &[&str]) -> Overlap {
    Overlap {
        task: task.into(),
        files: strings(files),
    }
}

#[test]
fn a_grant_adds_the_globs_and_records_why_without_moving_the_task() {
    let p = project("grant", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");

    let w = widen(&t1, "T1", &["docs/a.md", "core/x.rs", "docs/a.md"]);
    assert!(w.granted);
    // `core/**` already covers core/x.rs, and a repeat is added once.
    assert_eq!(w.added, strings(&["docs/a.md"]));
    assert!(w.refused.is_none() && w.question.is_none() && w.overlaps.is_empty());
    assert_eq!(p.files("T1"), strings(&["core/**", "docs/a.md"]));
    assert_eq!(w.task.view.task.files, p.files("T1"));
    assert_eq!(w.task.view.task.stage, Stage::Building);
    assert_eq!(w.task.view.claim.as_ref().unwrap().branch, "wt/T1");

    let events = p.events(EventKind::TaskFiles);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].task.as_deref(), Some("T1"));
    assert_eq!(events[0].session.as_deref(), Some("s-T1"));
    assert_eq!(
        events[0].data,
        json!({"added": ["docs/a.md"], "why": "the test lives there"})
    );
    assert_eq!(w.task.widened.len(), 1);
    assert_eq!(w.task.widened[0].files, strings(&["docs/a.md"]));
    assert_eq!(w.task.widened[0].why, "the test lives there");
    let all = HiveTools::widened(&*p.org).unwrap();
    assert_eq!(all.keys().collect::<Vec<_>>(), ["T1"]);
}

#[test]
fn globs_already_covered_are_granted_with_nothing_added() {
    let p = project("covered", REFUSE);
    let t1 = p.claim("T1");
    let w = widen(&t1, "T1", &["core/deep/x.rs"]);
    assert!(w.granted && w.added.is_empty());
    assert!(p.events(EventKind::TaskFiles).is_empty());
    assert_eq!(p.files("T1"), strings(&["core/**"]));
}

#[test]
fn a_dependency_does_not_stop_a_grant() {
    let p = project("depends", REFUSE);
    let t1 = p.claim("T1");
    // T2 is claimed, so it holds its files: refused until it is made to wait for T1.
    p.claim("T2");
    assert!(!widen(&t1, "T1", &["ui/a.ts"]).granted);
    p.org
        .edit_task(EditTaskInput {
            id: "T2".into(),
            depends: Some(strings(&["T1"])),
            ..Default::default()
        })
        .unwrap();
    assert!(widen(&t1, "T1", &["ui/a.ts"]).granted);
}

#[test]
fn an_overlap_is_refused_and_asked_of_the_organiser_once() {
    let p = project("overlap", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");

    // All or nothing: the free glob is refused with the taken one.
    let w = widen(&t1, "T1", &["docs/a.md", "ui/panel.ts"]);
    assert!(!w.granted && w.added.is_empty());
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    assert_eq!(w.overlaps, [overlap("T2", &["ui/**"])]);
    let refused = w.refused.as_deref().unwrap();
    assert!(refused.contains("T2"), "{refused}");
    let q = w.question.unwrap();
    assert_eq!(q.task.as_deref(), Some("T1"));
    assert_eq!(q.status, QuestionStatus::Open);
    for part in [
        "T1",
        "`docs/a.md`",
        "`ui/panel.ts`",
        "the test lives there",
        refused,
    ] {
        assert!(q.text.contains(part), "{part} not in {}", q.text);
    }
    assert_eq!(
        q.context.as_deref(),
        Some("- Yes: add to T1's files\n- No: T1 goes without")
    );
    assert_eq!(p.events(EventKind::QuestionOpen).len(), 1);
    assert!(p.events(EventKind::TaskFiles).is_empty());
    assert!(p.events(EventKind::NeedsYou).is_empty());
    assert_eq!(w.task.view.task.stage, Stage::Building);

    let again = widen(&t1, "T1", &["ui/panel.ts", "docs/a.md"]);
    assert_eq!(again.question.unwrap().id, q.id);
    assert_eq!(p.events(EventKind::QuestionOpen).len(), 1);
    // Another request is another question.
    let other = widen(&t1, "T1", &["ui/other.ts"]);
    assert_ne!(other.question.unwrap().id, q.id);
}

#[test]
fn the_persons_answer_reaches_the_session_that_asked() {
    let p = project("answer", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");
    let q = widen(&t1, "T1", &["ui/a.ts"]).question.unwrap();

    p.org
        .act_answer("kiln", &q.id, "yes, after T2".into())
        .unwrap();
    let deliveries = p.org.deliveries("kiln").unwrap().unwrap();
    let d = deliveries
        .iter()
        .find(|d| d.kind == EventKind::QuestionAnswered)
        .unwrap();
    assert_eq!(d.to.session.as_deref(), Some("s-T1"));
    assert!(d.text.contains("yes, after T2"), "{}", d.text);
}

#[test]
fn once_the_other_task_is_out_of_the_way_the_same_request_is_granted() {
    let p = project("later", REFUSE);
    let t1 = p.claim("T1");
    let t2 = p.claim("T2");
    assert!(!widen(&t1, "T1", &["ui/a.ts"]).granted);
    let to = |to| {
        t2.move_task(MoveTaskInput {
            id: "T2".into(),
            to,
            reason: None,
        })
        .unwrap();
    };
    to(Stage::Verifying);
    assert!(!widen(&t1, "T1", &["ui/a.ts"]).granted);
    to(Stage::Review);
    to(Stage::Done);
    assert!(widen(&t1, "T1", &["ui/a.ts"]).granted);
    // The grant settles the question the first refusal left.
    let answered = p.events(EventKind::QuestionAnswered);
    assert_eq!(answered.len(), 1);
    assert_eq!(answered[0].task.as_deref(), Some("T1"));
    assert!(open(&p).is_empty());
}

/// The ids of the questions still open.
fn open(p: &Project) -> Vec<String> {
    let answered: Vec<Value> = p
        .events(EventKind::QuestionAnswered)
        .iter()
        .map(|e| e.data["id"].clone())
        .collect();
    p.events(EventKind::QuestionOpen)
        .iter()
        .filter(|e| !answered.contains(&e.data["id"]))
        .map(|e| e.data["id"].as_str().unwrap().to_string())
        .collect()
}

fn answered(p: &Project) -> String {
    let events = p.events(EventKind::QuestionAnswered);
    events.last().unwrap().data["text"].as_str().unwrap().into()
}

const CONVEYOR: &str = "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"on\"\n\
    autonomy = \"all\"\n";

fn decide_yes(p: &Project, q: &str) -> Result<Decision, ToolError> {
    // The organiser decides nothing on a task with no level.
    let t1 = EditTaskInput {
        id: "T1".into(),
        ..Default::default()
    };
    p.org
        .act_edit_task_risk("kiln", t1, Some(Some(Risk::Low)), None)
        .unwrap();
    p.org.decide(DecideInput {
        action: DecideAction::Answer,
        reason: "it needs them".into(),
        task: None,
        question: Some(q.into()),
        item: None,
        text: Some("yes".into()),
        risk: None,
        asks: None,
    })
}

#[derive(Debug, Clone, Copy)]
enum Who {
    Person,
    Organiser,
    Session,
}

/// T1's session asks for `glob` while T2 runs, then `who` answers `text`.
fn asked_and_answered(glob: &str, who: Who, text: &str) -> (Project, SqliteStore, String) {
    let p = project("yes", CONVEYOR);
    let t1 = p.claim("T1");
    let w = widen(&t1, "T1", &[glob]);
    assert!(!w.granted, "{glob}");
    let q = w.question.unwrap().id;
    match who {
        Who::Person => {
            p.org.act_answer("kiln", &q, text.into()).unwrap();
        }
        Who::Organiser => {
            decide_yes(&p, &q).unwrap();
        }
        Who::Session => {
            t1.answer(AnswerInput {
                id: q.clone(),
                text: text.into(),
            })
            .unwrap();
        }
    }
    (p, t1, q)
}

#[test]
fn a_yes_adds_nothing_while_another_task_has_the_files() {
    for (who, text) in [
        (Who::Person, "yes"),
        (Who::Person, "Yes: add to T1's files"),
        (Who::Organiser, "yes"),
    ] {
        // `..` is refused as hive's own rules; `serial.lock` here is simply free.
        let p = project("yes-serial", CONVEYOR);
        let t1 = p.claim("T1");
        let t2 = p.claim("T2");
        widen(&t2, "T2", &["Cargo.lock"]);
        let q = widen(&t1, "T1", &["Cargo.lock"]).question.unwrap().id;
        // While T2 still has the file, a yes adds nothing and says so.
        let say = |q: &str| match who {
            Who::Organiser => {
                decide_yes(&p, q).unwrap();
            }
            _ => {
                p.org.act_answer("kiln", q, text.into()).unwrap();
            }
        };
        say(&q);
        assert_eq!(p.files("T1"), strings(&["core/**"]), "{who:?}");
        let said = answered(&p);
        assert!(said.contains("nothing was added"), "{said}");
        assert!(said.contains("T2"), "{said}");
        // Once T2 is out of the way, asking again is granted.
        p.org
            .release_task(hived::tools::TaskIdInput { id: "T2".into() })
            .unwrap();
        assert!(widen(&t1, "T1", &["Cargo.lock"]).granted);
        assert_eq!(p.files("T1"), strings(&["core/**", "Cargo.lock"]));
    }
}

#[test]
fn a_yes_to_hives_own_rules_is_the_persons_alone() {
    let (p, ..) = asked_and_answered("hooks/x.json", Who::Person, "Yes: add to T1's files");
    assert_eq!(p.files("T1"), strings(&["core/**", "hooks/x.json"]));
    let events = p.events(EventKind::TaskFiles);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data["added"], json!(["hooks/x.json"]));
    assert!(answered(&p).contains("hive added `hooks/x.json`"));
    assert_eq!(
        HiveTools::widened(&*p.org).unwrap()["T1"][0].why,
        "the test lives there"
    );

    let p = project("own-organiser", CONVEYOR);
    let t1 = p.claim("T1");
    let q = widen(&t1, "T1", &["hive.toml"]).question.unwrap().id;
    let e = decide_yes(&p, &q).unwrap_err();
    assert!(matches!(e, ToolError::NotDecided(_)), "{e}");
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    assert_eq!(open(&p), [q]);

    let (p, ..) = asked_and_answered("hive.toml", Who::Session, "yes");
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    assert!(p.events(EventKind::TaskFiles).is_empty());
}

#[test]
fn an_overlap_yes_adds_once_free_and_a_session_or_a_no_adds_nothing() {
    for who in ["person", "organiser", "session", "no"] {
        let p = project("free", CONVEYOR);
        let t1 = p.claim("T1");
        p.claim("T2");
        let q = widen(&t1, "T1", &["ui/a.ts"]).question.unwrap().id;
        // T2 is done with `ui/`.
        p.org
            .edit_task(EditTaskInput {
                id: "T2".into(),
                files: Some(strings(&["elsewhere/**"])),
                ..Default::default()
            })
            .unwrap();
        match who {
            "person" => {
                p.org.act_answer("kiln", &q, "Yes.".into()).unwrap();
            }
            "organiser" => {
                decide_yes(&p, &q).unwrap();
            }
            text => {
                let text = if text == "no" {
                    "No: T1 goes without"
                } else {
                    "yes"
                };
                let input = AnswerInput {
                    id: q.clone(),
                    text: text.into(),
                };
                if who == "no" {
                    p.org.act_answer("kiln", &q, input.text).unwrap();
                } else {
                    t1.answer(input).unwrap();
                }
            }
        }
        let yes = matches!(who, "person" | "organiser");
        assert_eq!(p.files("T1").len(), if yes { 2 } else { 1 }, "{who}");
        assert_eq!(p.events(EventKind::TaskFiles).len(), usize::from(yes));
        assert!(open(&p).is_empty(), "{who}");
    }
}

#[test]
fn an_empty_choice_in_braces_is_seen_through() {
    let p = project("empty-choice", &rebase());
    let t1 = p.claim("T1");
    for glob in [
        "hive.toml{,.bak}",
        "{,x}hive.toml",
        "scripts/gate{,x}.sh",
        ".claude/settings{,.local}.json",
    ] {
        let w = widen(&t1, "T1", &[glob]);
        assert!(!w.granted, "{glob} was granted");
        assert!(w.refused.unwrap().contains("hive's own rules"), "{glob}");
    }

    let p = project("empty-overlap", REFUSE);
    let t1 = p.claim("T1");
    let t2 = p.claim("T2");
    assert!(widen(&t2, "T2", &["docs/a.ts"]).granted);
    for glob in ["docs/a{,_test}.ts", "docs/{,x}a.ts", "{,x}docs/a.ts"] {
        let w = widen(&t1, "T1", &[glob]);
        assert!(!w.granted, "{glob} was granted");
    }
}

#[test]
fn dollar_and_bracket_names_are_ordinary_and_dot_wildcards_are_not() {
    let p = project("names", &rebase());
    let t1 = p.claim("T1");
    for glob in [
        "app/[...slug]/page.tsx",
        "app/routes/$id.tsx",
        "[...slug]/page.tsx",
        "docs/[.]/a.md",
    ] {
        let w = widen(&t1, "T1", &[glob]);
        assert!(w.granted, "{glob}: {:?}", w.refused);
    }
    for glob in [
        "$HOME/x",
        "./$HOME/x",
        "*[.]/hive.toml",
        "[.]/hive.toml",
        ".claude/[.]/settings.json",
        "[.]/[.]/hive.toml",
        "[.]/hooks/a",
        "docs/??/x",
        "{,x}/hive.toml",
        ".claude/{,x}/settings.json",
        "scripts/{,x}/gate.sh",
        "docs/{,sub}/a.ts",
        "docs/{a,}/{,b}/c.ts",
    ] {
        let e = t1.widen_files(input("T1", &[glob], "why")).unwrap_err();
        assert!(matches!(e, ToolError::BadTask(_)), "{glob}: {e}");
    }
    // Neither does the edit_task guard take them for hive's own.
    let mut files = p.files("T1");
    files.extend(strings(&["web/[...all]/page.tsx", "web/$x.ts"]));
    t1.edit_task(EditTaskInput {
        id: "T1".into(),
        files: Some(files),
        ..Default::default()
    })
    .unwrap();
}

#[test]
fn releasing_the_claim_is_no_way_round_edit_task() {
    let p = project("release", REFUSE);
    let t1 = p.claim("T1");
    t1.release_task(hived::tools::TaskIdInput { id: "T1".into() })
        .unwrap();
    let e = t1
        .edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(strings(&["core/**", "hive.toml"])),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(e, ToolError::BadTask(_)), "{e}");
    assert_eq!(p.files("T1"), strings(&["core/**"]));
}

#[test]
fn a_building_session_cannot_add_a_dependency_to_get_past_an_overlap() {
    let p = project("depend-round", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");
    let depend = |s: &SqliteStore, id: &str, on: &str| {
        s.edit_task(EditTaskInput {
            id: id.into(),
            depends: Some(strings(&[on])),
            ..Default::default()
        })
    };
    let tree = p.session("s-tree").with_worktree(true);
    for s in [&t1, &tree] {
        for (id, on) in [("T2", "T1"), ("T1", "T2")] {
            let e = depend(s, id, on).unwrap_err();
            assert!(matches!(e, ToolError::BadTask(_)), "{id} on {on}: {e}");
        }
    }
    assert!(!widen(&t1, "T1", &["ui/a.ts"]).granted);
    // Nor after letting go of its own claim.
    t1.release_task(hived::tools::TaskIdInput { id: "T1".into() })
        .unwrap();
    depend(&t1, "T2", "T1").unwrap_err();
    // Tasks nobody holds are free, and the organiser still can.
    depend(&tree, "T5", "T4").unwrap();
    depend(&p.org, "T2", "T1").unwrap();
}

#[test]
fn a_yes_settles_another_open_question_it_covers() {
    let p = project("second", &rebase());
    let t1 = p.claim("T1");
    let first = widen(&t1, "T1", &["hooks/a"]).question.unwrap().id;
    let second = widen(&t1, "T1", &["hooks/a", "hooks/b"])
        .question
        .unwrap()
        .id;
    assert_ne!(first, second);
    p.org.act_answer("kiln", &second, "yes".into()).unwrap();
    assert!(open(&p).is_empty());
    let events = p.events(EventKind::QuestionAnswered);
    let settled = events.iter().find(|e| e.data["id"] == first.as_str());
    let text = settled.unwrap().data["text"].as_str().unwrap().to_string();
    assert!(text.contains("now in T1's files"), "{text}");
}

#[test]
fn a_yes_sent_back_takes_out_what_it_added_and_no_more() {
    let p = project("sent-back", CONVEYOR);
    let t1 = p.claim("T1");
    p.claim("T2");
    let q = widen(&t1, "T1", &["ui/a.ts", "ui/b.ts"])
        .question
        .unwrap()
        .id;
    // T2 lets go of `ui/`, and one of the two gets covered before the yes.
    let edit = |id: &str, files: &[&str]| {
        p.org
            .edit_task(EditTaskInput {
                id: id.into(),
                files: Some(strings(files)),
                ..Default::default()
            })
            .unwrap();
    };
    edit("T2", &["elsewhere/**"]);
    edit("T1", &["core/**", "ui/b.ts"]);
    let d = decide_yes(&p, &q).unwrap();
    assert_eq!(p.files("T1"), strings(&["core/**", "ui/b.ts", "ui/a.ts"]));
    assert_eq!(HiveTools::widened(&*p.org).unwrap()["T1"].len(), 1);

    p.org
        .act_return_decision("kiln", d.event, Some("not yet".into()))
        .unwrap();
    assert_eq!(p.files("T1"), strings(&["core/**", "ui/b.ts"]));
    assert!(HiveTools::widened(&*p.org).unwrap().is_empty());
    let events = p.events(EventKind::TaskFiles);
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].data["added"], json!([]));
    assert_eq!(events[1].data["removed"], json!(["ui/a.ts"]));
    assert_eq!(events[1].agent.as_deref(), Some("you"));
    let status: String = rusqlite::Connection::open(p.dir.join("hive.db"))
        .unwrap()
        .query_row("SELECT status FROM questions WHERE id = ?1", [&q], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "open");
    // A grant of something else leaves it so.
    assert!(widen(&t1, "T1", &["docs/x.md"]).granted);
    // Nor does asking again get round the person, in the same words or others.
    for globs in [
        &["ui/a.ts", "ui/b.ts"][..],
        &["ui/a.ts"],
        &["ui/*.ts", "docs/y.md"],
    ] {
        let again = widen(&t1, "T1", globs);
        assert!(!again.granted, "{globs:?}");
        assert_eq!(again.question.unwrap().id, q);
    }
    let e = t1
        .edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(strings(&["core/**", "ui/b.ts", "docs/x.md", "ui/a.ts"])),
            ..Default::default()
        })
        .unwrap_err();
    assert!(e.to_string().contains(&q), "{e}");
    assert_eq!(p.files("T1"), strings(&["core/**", "ui/b.ts", "docs/x.md"]));
    p.org
        .act_answer("kiln", &q, "Yes: add to T1's files".into())
        .unwrap();
    // A later grant of the same glob shows again.
    let widened = HiveTools::widened(&*p.org).unwrap();
    assert_eq!(widened["T1"].last().unwrap().files, strings(&["ui/a.ts"]));
}

#[test]
fn an_edit_that_adds_the_globs_settles_the_question() {
    let p = project("settle", &rebase());
    let t1 = p.claim("T1");
    let q = widen(&t1, "T1", &["hooks/x.json"]).question.unwrap().id;
    let edit = |s: &SqliteStore, files: &[&str]| {
        s.edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(strings(files)),
            ..Default::default()
        })
    };
    edit(&p.org, &["core/**", "docs/a.md"]).unwrap();
    assert_eq!(open(&p), [q]);
    edit(&p.org, &["core/**", "hooks/**"]).unwrap();
    assert!(open(&p).is_empty());
    assert!(answered(&p).contains("now in T1's files"));
}

#[test]
fn a_building_session_cannot_edit_its_way_to_hives_own_rules() {
    let p = project("edit", &rebase());
    let t1 = p.claim("T1");
    let edit = |s: &SqliteStore, id: &str, glob: &str| {
        s.edit_task(EditTaskInput {
            id: id.into(),
            files: Some(strings(&["core/**", glob])),
            ..Default::default()
        })
    };
    for glob in ["hive.toml", "scripts/gate.sh", "**", "./hooks/a", "D:/x"] {
        for s in [&t1, &p.session("s-tree").with_worktree(true)] {
            let e = edit(s, "T1", glob).unwrap_err();
            assert!(
                matches!(&e, ToolError::BadTask(m) if m.contains("widen_files")),
                "{glob}: {e}"
            );
        }
    }
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    edit(&t1, "T1", "docs/a.md").unwrap();
    // The organiser and the person still can.
    edit(&p.org, "T1", "hive.toml").unwrap();
    let e = edit(&p.session("s-tree").with_worktree(true), "T5", "hive.toml").unwrap_err();
    assert!(matches!(e, ToolError::BadTask(_)), "{e}");
    edit(&p.org, "T5", "hive.toml").unwrap();
    p.org
        .act_edit_task_risk(
            "kiln",
            EditTaskInput {
                id: "T1".into(),
                files: Some(strings(&["core/**", "hooks/**"])),
                ..Default::default()
            },
            None,
            None,
        )
        .unwrap();
}

#[test]
fn a_claim_holder_may_ask_in_needs_you_and_blocked() {
    for (stage, reason) in [(Stage::NeedsYou, "a check"), (Stage::Blocked, "stuck")] {
        let p = project("stages", REFUSE);
        let t1 = p.claim("T1");
        if stage == Stage::NeedsYou {
            t1.move_task(MoveTaskInput {
                id: "T1".into(),
                to: Stage::Verifying,
                reason: None,
            })
            .unwrap();
        }
        t1.move_task(MoveTaskInput {
            id: "T1".into(),
            to: stage,
            reason: Some(reason.into()),
        })
        .unwrap();
        let w = widen(&t1, "T1", &["docs/a.md"]);
        assert!(w.granted, "{stage}");
        assert_eq!(w.task.view.task.stage, stage);
    }
}

#[test]
fn stored_long_patterns_load_and_new_ones_are_refused() {
    let p = project("long", REFUSE);
    let long = "a/".repeat(3000);
    let c = rusqlite::Connection::open(p.dir.join("hive.db")).unwrap();
    c.execute(
        "UPDATE tasks SET files = ?1 WHERE id = 'T1'",
        [json!([long]).to_string()],
    )
    .unwrap();
    assert_eq!(p.files("T1"), std::slice::from_ref(&long));
    let t1 = p.claim("T1");
    let e = t1
        .widen_files(input("T1", &[long.as_str()], "why"))
        .unwrap_err();
    assert!(matches!(e, ToolError::BadTask(_)), "{e}");
    let e = p
        .org
        .edit_task(EditTaskInput {
            id: "T5".into(),
            files: Some(vec![long]),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(e, ToolError::BadTask(_)), "{e}");
}

#[test]
fn rebase_grants_an_overlap_with_a_warning_about_the_new_globs_only() {
    let p = project("rebase", &rebase());
    let t1 = p.claim("T1");
    p.claim("T2");
    p.claim("T4");
    assert!(widen(&t1, "T1", &["app/main.rs"]).granted);
    let w = widen(&t1, "T1", &["ui/a.ts"]);
    assert!(w.granted);
    assert_eq!(w.overlaps, [overlap("T2", &["ui/**"])]);
}

#[test]
fn serial_files_are_refused_under_either_setting() {
    for (tag, toml) in [("serial", REFUSE.to_string()), ("serial-r", rebase())] {
        let p = project(tag, &toml);
        let t1 = p.claim("T1");
        let t2 = p.claim("T2");
        assert!(widen(&t2, "T2", &["Cargo.lock"]).granted);
        let w = widen(&t1, "T1", &["Cargo.lock"]);
        assert!(!w.granted);
        assert_eq!(w.overlaps, [overlap("T2", &["Cargo.lock"])]);
        assert!(w.question.is_some());
        assert_eq!(p.files("T1"), strings(&["core/**"]));
    }
}

#[test]
fn hives_own_rules_and_gate_scripts_are_never_granted() {
    let p = project("own", &rebase());
    let t1 = p.claim("T1");
    for glob in [
        "hive.toml",
        ".claude/settings.json",
        ".claude/settings.local.json",
        "hooks/hooks.json",
        "hooks",
        ".claude-plugin/plugin.json",
        "scripts/gate.sh",
        "scripts/pause.sh",
        "scripts/lib.sh",
        "scripts/run-checks.sh",
        "scripts/event.sh",
        "scripts/events.sh",
        "scripts/lifecycle.sh",
        "scripts/post-edit.sh",
        "scripts/run-*",
        "scripts/**",
        "**",
        "*.toml",
        "docs/../hive.toml",
        "core/../x.rs",
        "{docs/a,scripts/gate.sh}",
    ] {
        let w = widen(&t1, "T1", &["docs/ok.md", glob]);
        assert!(!w.granted, "{glob} was granted");
        assert!(w.overlaps.is_empty(), "{glob}");
        let refused = w.refused.unwrap();
        assert!(refused.contains("hive's own rules"), "{refused}");
        assert!(w.question.is_some(), "{glob}");
    }
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    for glob in [
        "scripts/test-pause.sh",
        "docs/hooks/a.md",
        "hived/src/gate.rs",
    ] {
        assert!(widen(&t1, "T1", &[glob]).granted, "{glob} was refused");
    }
}

#[test]
fn only_the_session_holding_the_claim_may_ask() {
    let p = project("who", REFUSE);
    let e = p
        .org
        .widen_files(input("T5", &["x"], "because"))
        .unwrap_err();
    assert!(matches!(e, ToolError::NotClaimed { .. }), "{e}");
    let e = p
        .org
        .widen_files(input("T99", &["x"], "because"))
        .unwrap_err();
    assert!(matches!(e, ToolError::UnknownTask(_)), "{e}");

    p.claim("T1");
    let unknown = SqliteStore::open(&p.dir.join("hive.db"))
        .unwrap()
        .with_project("kiln")
        .with_session_from(None);
    for s in [&p.session("s-other"), &unknown] {
        let e = s.widen_files(input("T1", &["x"], "because")).unwrap_err();
        assert!(matches!(e, ToolError::BadTask(_)), "{e}");
    }
    assert!(p.events(EventKind::TaskFiles).is_empty());
    assert!(p.events(EventKind::QuestionOpen).is_empty());
}

#[test]
fn bad_globs_and_why_change_nothing() {
    let p = project("bad", REFUSE);
    let t1 = p.claim("T1");
    for (globs, why) in [
        (&[][..], "why"),
        (&["  "][..], "why"),
        (&["a,b"][..], "why"),
        (&["{a"][..], "why"),
        (&["a\nb"][..], "why"),
        (&["x"][..], " "),
        (&["x"][..], "two\nlines"),
    ] {
        let e = t1.widen_files(input("T1", globs, why)).unwrap_err();
        assert!(matches!(e, ToolError::BadTask(_)), "{globs:?} {why:?}: {e}");
    }
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    assert!(p.events(EventKind::TaskFiles).is_empty());
}

#[test]
fn a_glob_taken_out_of_files_leaves_widened_and_posted_events_never_count() {
    let p = project("taken-out", REFUSE);
    let t1 = p.claim("T1");
    widen(&t1, "T1", &["docs/a.md", "docs/b.md"]);
    p.org
        .edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(strings(&["core/**", "docs/b.md", "fake.rs"])),
            ..Default::default()
        })
        .unwrap();
    let mut posted: Event = serde_json::from_value(json!({
        "ts": "2026-12-22T10:00:00Z", "project": "kiln", "kind": "task.files", "task": "T1",
        "data": {"added": ["fake.rs"], "why": "not hived's"}
    }))
    .unwrap();
    hived::store::mark_unverified(&mut posted);
    assert_eq!(posted.data["unverified"], json!(true));
    p.org.append_event(&posted).unwrap();

    let widened = HiveTools::widened(&*p.org).unwrap();
    assert_eq!(widened["T1"].len(), 1);
    assert_eq!(widened["T1"][0].files, strings(&["docs/b.md"]));
}

async fn send(addr: SocketAddr, method: &str, path: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\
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

#[tokio::test]
async fn the_project_route_shows_grants_and_ignores_posted_ones() {
    let p = project("route", REFUSE);
    let t1 = p.claim("T1");
    widen(&t1, "T1", &["docs/a.md"]);
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, p.org.clone(), TOKEN.into()));

    let body = json!({
        "ts": "2026-12-22T10:00:00Z", "project": "kiln", "kind": "task.files", "task": "T2",
        "data": {"added": ["ui/**"], "why": "posted"}
    });
    assert_eq!(
        send(addr, "POST", "/events", &body.to_string()).await.0,
        202
    );

    let (status, state) = send(addr, "GET", "/api/projects/kiln", "").await;
    assert_eq!(status, 200);
    let tasks = state["tasks"].as_array().unwrap();
    let t = |id: &str| tasks.iter().find(|t| t["id"] == id).unwrap();
    assert_eq!(t("T1")["files"], json!(["core/**", "docs/a.md"]));
    assert_eq!(t("T1")["widened"][0]["files"], json!(["docs/a.md"]));
    assert_eq!(t("T1")["widened"][0]["why"], "the test lives there");
    assert!(t("T1")["widened"][0]["ts"].is_string());
    assert!(t("T2").get("widened").is_none());
}

#[test]
fn migration_0011_keeps_events_ids_and_the_counter_and_takes_the_new_kind() {
    let mut c = rusqlite::Connection::open_in_memory().unwrap();
    for sql in &hived::db::MIGRATIONS[..10] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 10).unwrap();
    let add = |c: &rusqlite::Connection, kind: &str| {
        c.execute(
            "INSERT INTO events (ts, project, kind, task) VALUES ('t', 'kiln', ?1, 'T1')",
            [kind],
        )
    };
    add(&c, "task.stage").unwrap();
    add(&c, "task.tick").unwrap();
    assert!(add(&c, "task.files").is_err());
    c.execute("DELETE FROM events WHERE id = 2", []).unwrap();
    hived::db::migrate(&mut c).unwrap();
    add(&c, "task.files").unwrap();
    // AUTOINCREMENT: the deleted id 2 is not reused.
    assert_eq!(c.last_insert_rowid(), 3);
    let indexes: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index'
               AND name IN ('events_by_project', 'events_by_task')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(indexes, 2);
}
