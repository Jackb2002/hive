//! T22 edge cases for `widen_files` (docs/hived-contract.md#asking-for-more-files): tries to
//! break the grant and refusal rules with odd spellings, races, stages, sessions, forged
//! events, huge input and migration 0011. The existing tests in `widen_files.rs` aren't repeated.
//! Projects are temp git repos, databases and servers live in the same temp folder and bind
//! port 0: nothing touches `~/.hive`, port 7473 or the kiln folder.

use hived::board;
use hived::db::{self, MIGRATIONS};
use hived::event::{Event, EventKind};
use hived::http::{self, Store};
use hived::model::{Level, QuestionStatus, Stage};
use hived::store::SqliteStore;
use hived::tools::{
    ClaimTaskInput, EditTaskInput, HiveTools, ListTasksInput, Listed, MoveTaskInput, Overlap,
    TaskIdInput, ToolError, WidenInput, Widened,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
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
        "hived-widen-edges-{tag}-{}-{}",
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
    fn db(&self) -> PathBuf {
        self.dir.join("hive.db")
    }

    fn session(&self, session: &str) -> SqliteStore {
        SqliteStore::open(&self.db())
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
            .events_after("kiln", 0, 100_000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == kind)
            .collect()
    }

    /// The board as the MCP `list_tasks` answers it: `Listed` with the widened grants.
    fn board(&self) -> Vec<Value> {
        let mut overlaps = HiveTools::overlaps(&*self.org).unwrap();
        let risks = HiveTools::risks(&*self.org).unwrap();
        let widened = HiveTools::widened(&*self.org).unwrap();
        HiveTools::list_tasks(&*self.org, ListTasksInput::default())
            .unwrap()
            .into_iter()
            .map(|v| {
                let mut widened = widened.clone();
                serde_json::to_value(
                    Listed::new(v, &mut overlaps)
                        .with_widened(&mut widened)
                        .with_risk(&risks),
                )
                .unwrap()
            })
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

fn try_widen(s: &SqliteStore, id: &str, globs: &[&str]) -> Result<Widened, ToolError> {
    s.widen_files(input(id, globs, "the test lives there"))
}

fn widen(s: &SqliteStore, id: &str, globs: &[&str]) -> Widened {
    try_widen(s, id, globs).unwrap()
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

fn move_to(s: &SqliteStore, id: &str, to: Stage, reason: Option<&str>) {
    s.move_task(MoveTaskInput {
        id: id.into(),
        to,
        reason: reason.map(String::from),
    })
    .unwrap();
}

/// Each glob asked alone of a fresh claimed T1 (own project, so no grant covers the next).
/// Returns what didn't come out as `expect` says.
fn each_alone<F>(tag: &str, toml: &str, globs: &[String], with_t2: bool, expect: F) -> Vec<String>
where
    F: Fn(&Project, &Result<Widened, ToolError>) -> Option<String>,
{
    let mut bad = vec![];
    for g in globs {
        let p = project(tag, toml);
        let t1 = p.claim("T1");
        if with_t2 {
            p.claim("T2");
        }
        let r = try_widen(&t1, "T1", &[g.as_str()]);
        if let Some(why) = expect(&p, &r) {
            bad.push(format!("{g:?}: {why}"));
        }
    }
    bad
}

// ----- odd spellings against hive's own rules -----------------------------------------------

#[test]
fn own_rules_hold_under_odd_spellings() {
    let mut globs: Vec<String> = [
        "./hive.toml",
        ".//hive.toml",
        "hive.toml/",
        "hive.toml/.",
        "hive.toml ",
        "[h]ive.toml",
        "hive.tom?",
        "hive.{toml,json}",
        "{hive,x}.toml",
        "h*",
        ".claude/./settings.json",
        ".claude//settings.json",
        ".claude/*.json",
        ".claude/**",
        ".claude",
        "./.claude/settings.local.json",
        "docs/..//hive.toml",
        "docs/./../hive.toml",
        "hooks/",
        "./hooks/x.json",
        "hooks//x.json",
        // Any file in any folder, so it can name hooks/x.json: a broad glob counts.
        "**/x.ts",
        "scripts/[g]ate.sh",
        "scripts/gat?.sh",
        "scripts/g*",
        "scripts/{gate,x}.sh",
        "scripts/",
        "scripts/gate*",
    ]
    .map(String::from)
    .to_vec();
    if cfg!(windows) {
        globs.extend(
            [
                "HIVE.TOML",
                "Hive.Toml",
                ".CLAUDE/settings.json",
                ".\\hive.toml",
                "docs\\..\\hive.toml",
                "..\\hive.toml",
                ".claude\\settings.json",
                "hooks\\x.json",
                "scripts\\gate.sh",
                "SCRIPTS/GATE.SH",
            ]
            .map(String::from),
        );
    }
    let bad = each_alone("own-odd", &rebase(), &globs, false, |_, r| match r {
        Ok(w)
            if !w.granted
                && w.refused
                    .as_deref()
                    .is_some_and(|r| r.contains("hive's own rules")) =>
        {
            None
        }
        Ok(w) => Some(format!("granted={} refused={:?}", w.granted, w.refused)),
        Err(e) => Some(format!("error {e}")),
    });
    assert!(bad.is_empty(), "own rules leaked:\n{}", bad.join("\n"));
}

/// `None` when the glob was `BadTask` and nothing changed.
fn not_a_path(p: &Project, r: &Result<Widened, ToolError>) -> Option<String> {
    match r {
        Err(ToolError::BadTask(_))
            if p.files("T1") == ["core/**"] && p.events(EventKind::TaskFiles).is_empty() =>
        {
            None
        }
        Ok(w) => Some(format!("granted={} refused={:?}", w.granted, w.refused)),
        Err(e) => Some(format!("error {e}")),
    }
}

/// Paths that aren't written from the project root are `BadTask`, before anything is granted
/// or dropped as covered.
#[test]
fn paths_not_from_the_project_root_are_bad_task() {
    let mut globs = strings(&[
        "/hive.toml",
        "//hooks/x.json",
        "D:/kiln/hive.toml",
        "~/.claude/settings.json",
        "$HOME/hive.toml",
        "core/a:b",
        "core/a.",
        "core/ /x",
        "[.]/hive.toml",
        "{.,x}/hive.toml",
        "core/.[.]/x",
        ".",
        "./",
    ]);
    if !cfg!(windows) {
        globs.push("hive\\.toml".into());
        globs.push("core\\x".into());
    }
    let bad = each_alone("not-path", &rebase(), &globs, false, not_a_path);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Windows names the same file under spellings that no segment check sees through: alternate
/// data streams, trailing dots (stripped by Windows) and 8.3 short names.
#[test]
fn windows_names_for_hives_own_files_are_refused() {
    if !cfg!(windows) {
        return;
    }
    let globs: Vec<String> = [
        "hive.toml::$DATA",
        "hive.toml:stream",
        "hive.toml.",
        "hive.toml..",
        ".claude./settings.json",
        ".claude/settings.json.",
        "HIVE~1.TOM",
    ]
    .map(String::from)
    .to_vec();
    let bad = each_alone("own-win", &rebase(), &globs, false, not_a_path);
    assert!(
        bad.is_empty(),
        "Windows spellings of hive's own files were granted:\n{}",
        bad.join("\n")
    );
}

/// Globs that reach `ui/**` (T2, building) by odd spelling are refused with T2 named, and the
/// ones that don't reach it are granted.
#[test]
fn overlap_holds_under_odd_spellings() {
    let mut refuse: Vec<String> = [
        "ui/panel.ts",
        "ui",
        "ui/",
        "./ui/panel.ts",
        "ui//panel.ts",
        "ui/{a,b}.ts",
        "ui/[a-z].ts",
        "ui/?.ts",
        "u*/x.ts",
        "ui/**/x.ts",
        "{ui,x}/a.ts",
        "ui/a..b.ts",
    ]
    .map(String::from)
    .to_vec();
    if cfg!(any(windows, target_os = "macos")) {
        refuse.extend(["UI/panel.ts", "Ui"].map(String::from));
    }
    let bad = each_alone("ov-odd", REFUSE, &refuse, true, |_, r| match r {
        Ok(w) if !w.granted && w.overlaps.iter().any(|o| o.task == "T2") => None,
        Ok(w) => Some(format!("granted={} overlaps={:?}", w.granted, w.overlaps)),
        Err(e) => Some(format!("error {e}")),
    });
    assert!(bad.is_empty(), "overlap leaked:\n{}", bad.join("\n"));

    let grant: Vec<String> = ["uiz/x.ts", "ui.ts", "docs/ui/x.ts", "ui-x/a.ts"]
        .map(String::from)
        .to_vec();
    let bad = each_alone("ov-clear", REFUSE, &grant, true, |_, r| match r {
        Ok(w) if w.granted => None,
        Ok(w) => Some(format!("refused {:?} {:?}", w.refused, w.overlaps)),
        Err(e) => Some(format!("error {e}")),
    });
    assert!(
        bad.is_empty(),
        "clear globs were refused:\n{}",
        bad.join("\n")
    );
}

/// The same file under two spellings in one request is one grant: `not_covered` only drops what
/// the task already had, so `docs/a.md` and `./docs/a.md` both go in. (Low: a duplicate entry.)
#[test]
fn a_repeat_in_another_spelling_is_one_grant() {
    let p = project("repeat", REFUSE);
    let t1 = p.claim("T1");
    let w = widen(
        &t1,
        "T1",
        &["docs/a.md", "./docs/a.md", "docs//a.md", "docs/a.md "],
    );
    assert!(w.granted);
    assert_eq!(
        w.added,
        strings(&["docs/a.md"]),
        "files {:?}",
        p.files("T1")
    );
    assert_eq!(p.files("T1"), strings(&["core/**", "docs/a.md"]));
}

#[test]
fn a_granted_glob_in_another_spelling_is_already_covered() {
    let p = project("covered-spelling", REFUSE);
    let t1 = p.claim("T1");
    widen(&t1, "T1", &["docs/a.md"]);
    for g in ["./docs/a.md", "docs//a.md", "DOCS/A.MD", "docs/./a.md"] {
        let w = widen(&t1, "T1", &[g]);
        assert!(
            w.granted && w.added.is_empty(),
            "{g} was added: {:?}",
            w.added
        );
    }
    assert_eq!(p.events(EventKind::TaskFiles).len(), 1);
}

/// `ToolError::NotClaimed` and `UnknownTask` for ids that are not exactly a task's id.
#[test]
fn ids_that_are_not_exact_change_nothing() {
    let p = project("ids", REFUSE);
    let t1 = p.claim("T1");
    let huge = "T".repeat(100_000);
    for id in [
        "t1",
        " T1",
        "T1 ",
        "T01",
        "",
        "T1\n",
        "T1/../T2",
        huge.as_str(),
    ] {
        match try_widen(&t1, id, &["docs/x.md"]) {
            Err(
                ToolError::UnknownTask(_) | ToolError::BadTask(_) | ToolError::NotClaimed { .. },
            ) => {}
            other => panic!("id {:?} answered {other:?}", &id[..id.len().min(20)]),
        }
    }
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    assert!(p.events(EventKind::TaskFiles).is_empty());
    assert!(p.events(EventKind::QuestionOpen).is_empty());
}

// ----- races -----------------------------------------------------------------------------------

/// Four sessions ask for the same new glob at the same instant. Under `refuse` exactly one is
/// granted and the rest name the winner; under `rebase` all are granted and the overlaps warn
/// about each other once (0 + 1 + 2 + 3 in total).
#[test]
fn concurrent_overlapping_requests_settle_one_winner() {
    for round in 0..10 {
        for (toml, rebased) in [(REFUSE.to_string(), false), (rebase(), true)] {
            let p = project("race", &toml);
            let stores: Vec<(String, SqliteStore)> = ["T1", "T2", "T4", "T5"]
                .iter()
                .map(|id| (id.to_string(), p.claim(id)))
                .collect();
            let barrier = Arc::new(Barrier::new(stores.len()));
            let handles: Vec<_> = stores
                .into_iter()
                .map(|(id, s)| {
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        barrier.wait();
                        let r = s.widen_files(input(&id, &["shared/**"], "race"));
                        (id, r)
                    })
                })
                .collect();
            let results: Vec<(String, Result<Widened, ToolError>)> =
                handles.into_iter().map(|h| h.join().unwrap()).collect();
            let answers: Vec<(String, Widened)> = results
                .into_iter()
                .map(|(id, r)| (id.clone(), r.unwrap_or_else(|e| panic!("{id}: {e}"))))
                .collect();
            let holders: Vec<&String> = answers
                .iter()
                .map(|(id, _)| id)
                .filter(|id| p.files(id).contains(&"shared/**".to_string()))
                .collect();
            if rebased {
                assert!(answers.iter().all(|(_, w)| w.granted), "round {round}");
                assert_eq!(holders.len(), 4, "round {round}");
                let mut sizes: Vec<usize> = answers.iter().map(|(_, w)| w.overlaps.len()).collect();
                sizes.sort();
                assert_eq!(
                    sizes,
                    [0, 1, 2, 3],
                    "round {round}: {answers:?}",
                    answers = answers
                        .iter()
                        .map(|(i, w)| (i, &w.overlaps))
                        .collect::<Vec<_>>()
                );
            } else {
                let winners: Vec<&(String, Widened)> =
                    answers.iter().filter(|(_, w)| w.granted).collect();
                assert_eq!(winners.len(), 1, "round {round}");
                let winner = &winners[0].0;
                assert_eq!(holders, vec![winner], "round {round}");
                for (id, w) in answers.iter().filter(|(_, w)| !w.granted) {
                    assert!(
                        w.overlaps
                            .iter()
                            .any(|o| &o.task == winner && o.files == strings(&["shared/**"])),
                        "round {round}: {id} refused without naming {winner}: {:?}",
                        w.overlaps
                    );
                    assert!(w.question.is_some(), "round {round}: {id}");
                }
            }
        }
    }
}

/// Four asks from one session for the same refused glob at once: each answer is the same
/// question, and only one is written.
#[test]
fn concurrent_identical_refusals_leave_one_question() {
    for round in 0..10 {
        let p = project("qrace", REFUSE);
        let t1 = p.claim("T1");
        p.claim("T2");
        let stores: Vec<SqliteStore> = std::iter::once(t1)
            .chain((0..3).map(|_| p.session("s-T1")))
            .collect();
        let barrier = Arc::new(Barrier::new(stores.len()));
        let handles: Vec<_> = stores
            .into_iter()
            .map(|s| {
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    s.widen_files(input("T1", &["ui/a.ts"], "race"))
                })
            })
            .collect();
        let ids: Vec<String> = handles
            .into_iter()
            .map(|h| {
                let w = h.join().unwrap().unwrap();
                assert!(!w.granted);
                w.question.unwrap().id
            })
            .collect();
        assert!(ids.iter().all(|i| i == &ids[0]), "round {round}: {ids:?}");
        assert_eq!(p.events(EventKind::QuestionOpen).len(), 1, "round {round}");
    }
}

/// The owner releases its claim while the same session asks: the ask either lands first (granted,
/// and the glob is in `files`) or finds no claim (`NotClaimed`, and nothing is added).
#[test]
fn release_racing_a_request_is_one_or_the_other() {
    for round in 0..20 {
        let p = project("rel-race", REFUSE);
        let owner = p.claim("T1");
        let asker = p.session("s-T1");
        let barrier = Arc::new(Barrier::new(2));
        let b = barrier.clone();
        let rel = std::thread::spawn(move || {
            b.wait();
            owner.release_task(TaskIdInput { id: "T1".into() })
        });
        let b = barrier.clone();
        let ask = std::thread::spawn(move || {
            b.wait();
            asker.widen_files(input("T1", &["docs/a.md"], "race"))
        });
        assert!(rel.join().unwrap().is_ok(), "round {round}");
        let added = p.files("T1").contains(&"docs/a.md".to_string());
        match ask.join().unwrap() {
            Ok(w) => {
                assert!(w.granted, "round {round}");
                assert!(added, "round {round}: granted but not in files");
            }
            Err(ToolError::NotClaimed { .. }) => {
                assert!(!added, "round {round}: added after release")
            }
            Err(e) => panic!("round {round}: {e}"),
        }
        assert_eq!(
            p.events(EventKind::TaskFiles).len(),
            usize::from(added),
            "round {round}"
        );
    }
}

// ----- answers, questions and the yes ----------------------------------------------------------

/// Under `refuse` a yes can't be carried out: the organiser's `edit_task` adding the glob is
/// refused with `FilesOverlap` as long as T2 is building (spec: edit_task decides the same way).
/// Under `rebase` the same edit goes through and the next request is covered.
#[test]
fn a_yes_under_refuse_is_still_an_overlap_for_edit_task() {
    let p = project("yes-refuse", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");
    let q = widen(&t1, "T1", &["ui/a.ts"]).question.unwrap();
    p.org.act_answer("kiln", &q.id, "yes".into()).unwrap();
    let e = p
        .org
        .edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(strings(&["core/**", "ui/a.ts"])),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(e, ToolError::FilesOverlap { .. }), "{e}");
}

#[test]
fn a_yes_under_rebase_lets_the_next_request_through_covered() {
    let p = project("yes-rebase", &rebase());
    let t1 = p.claim("T1");
    p.claim("T2");
    // Under rebase the glob is granted outright: a warning, not a question.
    assert!(widen(&t1, "T1", &["ui/a.ts"]).granted);
    p.org
        .edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(strings(&["core/**", "ui/a.ts"])),
            ..Default::default()
        })
        .unwrap();
    let w = widen(&t1, "T1", &["ui/a.ts"]);
    assert!(w.granted && w.added.is_empty() && w.question.is_none());
}

#[test]
fn an_answered_question_does_not_stop_a_new_request_asking_again() {
    let p = project("after-answer", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");
    let first = widen(&t1, "T1", &["ui/a.ts"]).question.unwrap();
    p.org.act_answer("kiln", &first.id, "no".into()).unwrap();
    let second = widen(&t1, "T1", &["ui/a.ts"]);
    let q = second.question.expect("a new question");
    assert_ne!(q.id, first.id);
    assert_eq!(q.status, QuestionStatus::Open);
    assert_eq!(p.events(EventKind::QuestionOpen).len(), 2);
    assert!(p.files("T1") == strings(&["core/**"]));
}

/// A refusal's question text is built from the sorted globs and a prefix match finds the open
/// question. A glob with backticks can make one request's question prefix look like another's:
/// the second request must get its own question, not one about `ui/b` too. (Low: contrived.)
#[test]
fn a_glob_that_spells_another_request_does_not_get_its_question() {
    let p = project("collide", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");
    let crafted = "ui/a` to T1's files? Add `ui/b";
    let qb = widen(&t1, "T1", &[crafted]).question.unwrap();
    assert!(qb.text.contains("ui/b"));
    let qa = widen(&t1, "T1", &["ui/a"]).question.unwrap();
    assert!(
        !qa.text.contains("ui/b"),
        "the question for ui/a is {:?}",
        qa.text
    );
    assert_ne!(qa.id, qb.id);
}

/// Two refusals: the second, for a different glob, is a second question, and the task's
/// stage and claim are unchanged by either.
#[test]
fn a_refusal_leaves_the_stage_and_claim_as_they_were() {
    let p = project("stage-kept", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");
    let before = t1.list_tasks(ListTasksInput::default()).unwrap();
    let w = widen(&t1, "T1", &["ui/a.ts"]);
    assert!(!w.granted);
    let after = p.board();
    let t = after.iter().find(|v| v["id"] == "T1").unwrap();
    assert_eq!(t["stage"], "building");
    assert_eq!(t["claim"]["session"], "s-T1");
    assert_eq!(before.len(), after.len());
}

// ----- stages ----------------------------------------------------------------------------------

/// Only building, verifying and review are "at work" for overlap. A claim held in needs-you
/// doesn't block an overlapping glob, but still holds a serial file until it is done.
#[test]
fn needs_you_holds_serial_files_but_not_overlapping_ones() {
    let p = project("needs-you", REFUSE);
    let t1 = p.claim("T1");
    let t2 = p.claim("T2");
    assert!(widen(&t2, "T2", &["Cargo.lock"]).granted);
    move_to(&t2, "T2", Stage::Verifying, None);
    move_to(&t2, "T2", Stage::Review, None);
    move_to(&t2, "T2", Stage::NeedsYou, Some("check"));

    assert!(
        widen(&t1, "T1", &["ui/a.ts"]).granted,
        "needs-you T2 blocked an overlap"
    );
    let w = widen(&t1, "T1", &["Cargo.lock"]);
    assert!(!w.granted);
    assert_eq!(w.overlaps, [overlap("T2", &["Cargo.lock"])]);

    move_to(&t2, "T2", Stage::Done, None);
    assert!(
        widen(&t1, "T1", &["Cargo.lock"]).granted,
        "done T2 still holds Cargo.lock"
    );
}

#[test]
fn blocked_holds_serial_files_too() {
    let p = project("blocked", REFUSE);
    let t1 = p.claim("T1");
    let t2 = p.claim("T2");
    assert!(widen(&t2, "T2", &["Cargo.lock"]).granted);
    move_to(&t2, "T2", Stage::Blocked, Some("waiting on a person"));
    let w = widen(&t1, "T1", &["Cargo.lock"]);
    assert!(!w.granted, "blocked T2 with a claim holds Cargo.lock");
    assert_eq!(w.overlaps, [overlap("T2", &["Cargo.lock"])]);
}

/// The asking task may be in any stage: a grant from needs-you or blocked is still a grant,
/// while the claim is open. (Done releases the claim, so a done task can't ask.)
#[test]
fn the_asking_task_may_be_in_any_stage_with_its_claim_open() {
    let p = project("own-stage", REFUSE);
    let t1 = p.claim("T1");
    move_to(&t1, "T1", Stage::Verifying, None);
    assert!(widen(&t1, "T1", &["docs/a.md"]).granted);
    move_to(&t1, "T1", Stage::Review, None);
    assert!(widen(&t1, "T1", &["docs/b.md"]).granted);
    move_to(&t1, "T1", Stage::NeedsYou, Some("check"));
    assert!(widen(&t1, "T1", &["docs/c.md"]).granted);
    move_to(&t1, "T1", Stage::Blocked, Some("waiting"));
    assert!(widen(&t1, "T1", &["docs/d.md"]).granted);
    assert_eq!(p.files("T1").len(), 5);
}

#[test]
fn a_done_task_asks_as_unclaimed() {
    let p = project("done-ask", REFUSE);
    let t1 = p.claim("T1");
    move_to(&t1, "T1", Stage::Verifying, None);
    move_to(&t1, "T1", Stage::Review, None);
    move_to(&t1, "T1", Stage::Done, None);
    let e = try_widen(&t1, "T1", &["docs/a.md"]).unwrap_err();
    assert!(matches!(e, ToolError::NotClaimed { .. }), "{e}");
    assert!(p.events(EventKind::TaskFiles).is_empty());
}

#[test]
fn planned_and_unclaimed_tasks_ask_as_not_claimed_and_are_not_at_work() {
    let p = project("planned", REFUSE);
    let t1 = p.claim("T1");
    // T4 is planned with app/**: nobody at work holds it, so a grant over it is free.
    assert!(widen(&t1, "T1", &["app/x.rs"]).granted);
    let e = try_widen(&p.session("s-T4"), "T4", &["docs/a.md"]).unwrap_err();
    assert!(matches!(e, ToolError::NotClaimed { .. }), "{e}");
}

/// A grant is part of the other task's `files` from then on: the next claim of an overlapping
/// task is refused.
#[test]
fn a_grant_is_seen_by_the_next_claim() {
    let p = project("next-claim", REFUSE);
    let t1 = p.claim("T1");
    assert!(widen(&t1, "T1", &["idle/x.rs"]).granted);
    let e = p
        .session("s-T5")
        .claim_task(ClaimTaskInput {
            id: "T5".into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: "wt/T5".into(),
        })
        .unwrap_err();
    assert!(matches!(e, ToolError::FilesOverlap { .. }), "{e}");
}

/// Mixed refusal: T2 holds both `ui/**` and `Cargo.lock` (serial). The one overlap names both.
#[test]
fn a_refusal_naming_overlap_and_serial_files_names_both() {
    let p = project("mixed", REFUSE);
    let t1 = p.claim("T1");
    let t2 = p.claim("T2");
    assert!(widen(&t2, "T2", &["Cargo.lock"]).granted);
    let w = widen(&t1, "T1", &["ui/a.ts", "Cargo.lock"]);
    assert!(!w.granted);
    assert_eq!(w.overlaps, [overlap("T2", &["ui/**", "Cargo.lock"])]);
    assert!(w.refused.as_deref().unwrap().contains("T2"));
    assert_eq!(p.files("T1"), strings(&["core/**"]));
}

// ----- sessions ----------------------------------------------------------------------------------

/// The spec: a caller and a claim that both have no session id count as the same caller.
#[test]
fn no_session_on_both_sides_is_the_same_caller() {
    let p = project("nosession", REFUSE);
    let none = || {
        SqliteStore::open(&p.db())
            .unwrap()
            .with_project("kiln")
            .with_session_from(None)
    };
    none()
        .claim_task(ClaimTaskInput {
            id: "T1".into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: "wt/T1".into(),
        })
        .unwrap();
    assert!(try_widen(&none(), "T1", &["docs/a.md"]).unwrap().granted);
    let e = try_widen(&p.session("s-x"), "T1", &["docs/b.md"]).unwrap_err();
    assert!(matches!(e, ToolError::BadTask(_)), "{e}");
}

/// A blank session id is no session, so it can't take a claim held by one.
#[test]
fn a_blank_session_is_no_session() {
    let p = project("blank", REFUSE);
    p.claim("T1");
    let blank = SqliteStore::open(&p.db())
        .unwrap()
        .with_project("kiln")
        .with_session_from(Some("   ".into()));
    let e = try_widen(&blank, "T1", &["docs/a.md"]).unwrap_err();
    assert!(matches!(e, ToolError::BadTask(_)), "{e}");
}

/// The claim is taken from its session id trimmed, so a padded session id is the same session.
#[test]
fn a_padded_session_id_is_the_same_session() {
    let p = project("padded", REFUSE);
    p.claim("T1");
    let padded = SqliteStore::open(&p.db())
        .unwrap()
        .with_project("kiln")
        .with_session_from(Some(" s-T1\n".into()));
    assert!(try_widen(&padded, "T1", &["docs/a.md"]).unwrap().granted);
}

#[test]
fn a_released_claim_taken_by_another_session_moves_the_right_to_ask() {
    let p = project("taken", REFUSE);
    let t1 = p.claim("T1");
    t1.release_task(TaskIdInput { id: "T1".into() }).unwrap();
    assert!(matches!(
        try_widen(&t1, "T1", &["docs/a.md"]),
        Err(ToolError::NotClaimed { .. })
    ));
    let other = p.session("s-other");
    other
        .claim_task(ClaimTaskInput {
            id: "T1".into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: "wt/T1-again".into(),
        })
        .unwrap();
    assert!(matches!(
        try_widen(&t1, "T1", &["docs/a.md"]),
        Err(ToolError::BadTask(_))
    ));
    assert!(try_widen(&other, "T1", &["docs/a.md"]).unwrap().granted);
    assert_eq!(p.events(EventKind::TaskFiles).len(), 1);
}

// ----- input -----------------------------------------------------------------------------------

#[test]
fn line_breaks_and_nul_in_globs_or_why_change_nothing() {
    let p = project("breaks", REFUSE);
    let t1 = p.claim("T1");
    for ch in [
        '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}', '\n',
    ] {
        let glob = format!("docs/a{ch}b.md");
        let e = try_widen(&t1, "T1", &[glob.as_str()]).unwrap_err();
        assert!(matches!(e, ToolError::BadTask(_)), "{ch:?} in a glob: {e}");
        let why = format!("a{ch}b");
        let e = t1
            .widen_files(input("T1", &["docs/x.md"], &why))
            .unwrap_err();
        assert!(matches!(e, ToolError::BadTask(_)), "{ch:?} in why: {e}");
    }
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    assert!(p.events(EventKind::TaskFiles).is_empty());
}

/// A NUL is no path on any system. Either it is refused, or it is kept exactly as written.
#[test]
fn a_nul_in_a_glob_is_refused_or_kept_as_written() {
    let p = project("nul", REFUSE);
    let t1 = p.claim("T1");
    let glob = "docs/a\u{0}b.md";
    match try_widen(&t1, "T1", &[glob]) {
        Err(ToolError::BadTask(_)) => {}
        Ok(w) => {
            assert!(w.granted);
            assert_eq!(p.files("T1"), strings(&["core/**", glob]));
        }
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn long_and_non_ascii_input_is_kept_as_written() {
    let p = project("text", REFUSE);
    let t1 = p.claim("T1");
    let long = format!("docs/{}.md", "x".repeat(4000));
    let uni = "docs/café/naïve 日本語 🙂.md".to_string();
    let quoted = r#"docs/"quoted" it's.md"#.to_string();
    let tab = "docs/tab\tname.md".to_string();
    let why = format!("{}🙂", "w".repeat(100_000));
    let w = t1
        .widen_files(WidenInput {
            id: "T1".into(),
            globs: vec![long.clone(), uni.clone(), quoted.clone(), tab.clone()],
            why: why.clone(),
        })
        .unwrap();
    assert!(w.granted);
    assert_eq!(
        w.added,
        vec![long.clone(), uni.clone(), quoted.clone(), tab.clone()]
    );
    assert_eq!(
        p.files("T1"),
        vec!["core/**".to_string(), long, uni, quoted, tab]
    );
    let ev = p.events(EventKind::TaskFiles);
    assert_eq!(ev[0].data["why"], json!(why));
    // The board and the card read it back the same.
    let row = p.board().into_iter().find(|v| v["id"] == "T1").unwrap();
    assert_eq!(row["widened"][0]["why"], json!(why));
}

/// A few thousand globs in one request: granted as a whole, and one refused one among them
/// refuses all of them.
#[test]
fn thousands_of_globs_are_granted_whole_or_refused_whole() {
    let p = project("many", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");
    let many: Vec<String> = (0..3000).map(|i| format!("docs/f{i}.md")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    let w = widen(&t1, "T1", &refs);
    assert!(w.granted);
    assert_eq!(w.added.len(), 3000);
    assert_eq!(p.files("T1").len(), 3001);

    let mut mixed = many.clone();
    mixed.push("ui/x.ts".into());
    let refs: Vec<&str> = mixed.iter().map(String::as_str).collect();
    let w = widen(&t1, "T1", &refs);
    assert!(!w.granted && w.added.is_empty());
    assert_eq!(p.files("T1").len(), 3001);
}

/// A child process runs one deep glob (so a stack overflow can't take the test binary with it):
/// `**/a/a/…/x.md` in the own-rules check and the overlap check. It must answer, not crash.
#[test]
fn a_deep_glob_is_answered_not_crashed_on() {
    if let Ok(depth) = std::env::var("HIVE_WIDEN_EDGE_DEPTH") {
        deep_child(depth.parse().unwrap());
        return;
    }
    for depth in [500usize, 5_000, 50_000] {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_deep_glob_is_answered_not_crashed_on",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("HIVE_WIDEN_EDGE_DEPTH", depth.to_string())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("answered"),
            "depth {depth}: exit {:?}, stderr tail {:?}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .rev()
                .take(3)
                .collect::<Vec<_>>()
        );
    }
}

fn deep_child(depth: usize) {
    let glob = format!("**/{}x.md", "a/".repeat(depth));
    let p = project("deep", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");
    let w = try_widen(&t1, "T1", &[glob.as_str()]);
    if glob.len() > 4096 {
        assert!(matches!(w, Err(ToolError::BadTask(_))), "{w:?}");
    } else {
        assert!(w.is_ok(), "{w:?}");
    }
    println!("answered at depth {depth}");
}

// ----- forged task.files events ----------------------------------------------------------------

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

/// Posted `task.files` events with odd data and claimed `unverified` values, for T1 with a glob
/// T1 already has (so an unmarked one would show). None may count: the route marks them.
#[tokio::test]
async fn posted_task_files_never_count_whatever_their_data() {
    let p = project("forged", REFUSE);
    p.claim("T1");
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, p.org.clone(), TOKEN.into()));

    let bodies = [
        json!({"added": ["core/**"], "why": "forged"}),
        json!({"added": ["core/**"], "why": "forged", "unverified": false}),
        json!({"added": ["core/**"], "why": "forged", "unverified": null}),
        json!({"added": ["core/**"], "why": "forged", "unverified": "no"}),
        json!({"added": ["core/**"], "why": "forged", "unverified": 0}),
        json!({"added": "core/**", "why": "forged"}),
        json!({"added": null}),
        json!({"added": [1, 2]}),
        json!({"added": ["core/**"], "why": 5}),
        json!({}),
        json!("core/**"),
        json!([1]),
        json!(null),
    ];
    for data in bodies {
        let body = json!({
            "ts": "2026-12-22T10:00:00Z", "project": "kiln", "kind": "task.files",
            "task": "T1", "data": data
        });
        let (status, _) = send(addr, "POST", "/events", &body.to_string()).await;
        assert!(
            status == 202 || status == 400 || status == 422,
            "{status} for {data}"
        );
    }
    // Another project's name on a T1 event: not kiln's grant either.
    let other = json!({
        "ts": "2026-12-22T10:00:00Z", "project": "other", "kind": "task.files", "task": "T1",
        "data": {"added": ["core/**"], "why": "other project"}
    });
    send(addr, "POST", "/events", &other.to_string()).await;

    let (status, state) = send(addr, "GET", "/api/projects/kiln", "").await;
    assert_eq!(status, 200);
    let t1 = state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "T1")
        .unwrap();
    assert!(t1.get("widened").is_none(), "{t1}");
    assert!(!HiveTools::widened(&*p.org).unwrap().contains_key("T1"));
    assert!(
        p.board()
            .iter()
            .find(|v| v["id"] == "T1")
            .unwrap()
            .get("widened")
            .is_none()
    );
}

/// The same forgeries through an events file: import marks them too.
#[test]
fn imported_task_files_never_count_whatever_their_data() {
    let p = project("forged-import", REFUSE);
    p.claim("T1");
    let lines: Vec<String> = [
        json!({"added": ["core/**"], "why": "forged", "unverified": false}),
        json!({"added": "core/**", "why": "forged"}),
        json!({"added": ["core/**"], "why": "forged"}),
    ]
    .iter()
    .map(|d| {
        json!({"ts": "2026-12-22T10:00:00Z", "project": "kiln", "kind": "task.files", "task": "T1", "data": d})
            .to_string()
    })
    .collect();
    let path = p.dir.join("forged.jsonl");
    std::fs::write(&path, lines.join("\n")).unwrap();
    let report = p.org.import_events_file(&path).unwrap();
    // The third line is the first once marked (same data, no `unverified`): a duplicate.
    assert_eq!(
        report.imported + report.duplicates + report.rejected.len(),
        3,
        "{report:?}"
    );
    assert!(!HiveTools::widened(&*p.org).unwrap().contains_key("T1"));
}

/// A grant that `edit_task` removed, then added by hand: the grant shows again only when hived
/// granted those globs and they are still in `files`. Here the second grant's why must be the
/// one shown, not the first grant's (my reading: one line per glob in effect).
#[test]
fn a_glob_granted_twice_shows_its_latest_grant_once() {
    let p = project("twice", REFUSE);
    let t1 = p.claim("T1");
    t1.widen_files(input("T1", &["docs/a.md"], "first"))
        .unwrap();
    p.org
        .edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(strings(&["core/**"])),
            ..Default::default()
        })
        .unwrap();
    assert!(!HiveTools::widened(&*p.org).unwrap().contains_key("T1"));
    t1.widen_files(input("T1", &["docs/a.md"], "second"))
        .unwrap();
    let widened = HiveTools::widened(&*p.org).unwrap();
    let grants = &widened["T1"];
    assert_eq!(grants.len(), 1, "{grants:?}");
    assert_eq!(grants[0].why, "second");
}

// ----- the board ---------------------------------------------------------------------------------

#[test]
fn the_board_shows_grants_and_drops_them_with_the_glob() {
    let p = project("board", REFUSE);
    let t1 = p.claim("T1");
    widen(&t1, "T1", &["docs/a.md"]);
    let row = |p: &Project| p.board().into_iter().find(|v| v["id"] == "T1").unwrap();
    assert_eq!(row(&p)["widened"][0]["files"], json!(["docs/a.md"]));
    assert!(
        p.board()
            .iter()
            .find(|v| v["id"] == "T2")
            .unwrap()
            .get("widened")
            .is_none()
    );
    p.org
        .edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(strings(&["core/**"])),
            ..Default::default()
        })
        .unwrap();
    assert!(row(&p).get("widened").is_none());
}

// ----- migration 0011 ----------------------------------------------------------------------------

/// A schema-10 `events` with rows of every shape, a counter above its highest id (rows deleted),
/// and NULLs. The migration must keep every value, id and the counter, the indexes, and the
/// kind and level checks.
fn schema_10_with_rows(path: &Path) -> Connection {
    let c = Connection::open(path).unwrap();
    for sql in &MIGRATIONS[..10] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 10).unwrap();
    let kinds = [
        "task.stage",
        "task.tick",
        "gate.run",
        "question.open",
        "organiser.decided",
        "decision.returned",
        "task.edited",
        "needs-you",
        "rules.changed",
        "start.requested",
    ];
    for i in 0..40 {
        let data = if i % 3 == 0 {
            "{}".to_string()
        } else {
            json!({"n": i, "text": format!("ünï {i} \"q\" 🙂")}).to_string()
        };
        c.execute(
            "INSERT INTO events (ts, project, kind, task, agent, level, session, branch, data)
             VALUES (?1, 'kiln', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                format!("2026-12-22T10:{:02}:00Z", i % 60),
                kinds[i % kinds.len()],
                (i % 4 != 0).then(|| format!("T{}", i % 5 + 1)),
                (i % 2 == 0).then_some("implementer"),
                (i % 5 == 0).then_some("senior"),
                format!("s-{i}"),
                None::<String>,
                data,
            ],
        )
        .unwrap();
    }
    c.execute("DELETE FROM events WHERE id > 30", []).unwrap();
    c
}

const COLUMNS: &str = "quote(id), quote(ts), quote(project), quote(kind), quote(task), quote(agent), \
                       quote(level), quote(session), quote(branch), quote(data)";

fn rows(c: &Connection) -> Vec<Vec<String>> {
    let mut stmt = c
        .prepare(&format!("SELECT {COLUMNS} FROM events ORDER BY id"))
        .unwrap();
    stmt.query_map([], |r| (0..10).map(|i| r.get::<_, String>(i)).collect())
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn seq(c: &Connection) -> Option<i64> {
    c.query_row(
        "SELECT seq FROM sqlite_sequence WHERE name = 'events'",
        [],
        |r| r.get(0),
    )
    .ok()
}

fn index_columns(c: &Connection, name: &str) -> String {
    c.query_row(
        "SELECT group_concat(name) FROM pragma_index_info(?1)",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}

/// The indexes and checks of the migrated table. The inserts are inside a savepoint that is
/// rolled back, so the counter the caller checks is left as it was.
fn assert_schema_11_shape(c: &Connection) {
    assert_eq!(index_columns(c, "events_by_project"), "project,id");
    assert_eq!(index_columns(c, "events_by_task"), "project,task,id");
    c.execute_batch("SAVEPOINT shape").unwrap();
    let files = c.execute(
        "INSERT INTO events (ts, project, kind) VALUES ('t', 'kiln', 'task.files')",
        [],
    );
    let typo = c.execute(
        "INSERT INTO events (ts, project, kind) VALUES ('t', 'kiln', 'task.filez')",
        [],
    );
    let level = c.execute(
        "INSERT INTO events (ts, project, kind, level) VALUES ('t', 'kiln', 'task.stage', 'chief')",
        [],
    );
    c.execute_batch("ROLLBACK TO shape; RELEASE shape").unwrap();
    assert!(files.is_ok(), "task.files is refused by the migrated table");
    assert!(typo.is_err());
    assert!(level.is_err());
}

#[test]
fn migration_0011_keeps_every_row_its_id_and_the_counter() {
    let dir = std::env::temp_dir().join(format!("hived-widen-edges-mig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("schema10.db");
    let mut c = schema_10_with_rows(&path);
    let before = rows(&c);
    let counter = seq(&c);
    assert_eq!(counter, Some(40));
    assert!(before.len() == 30, "{}", before.len());

    db::migrate(&mut c).unwrap();
    assert_eq!(rows(&c), before, "rows changed");
    assert_eq!(seq(&c), counter, "counter changed");
    let version: i64 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 11);
    assert_schema_11_shape(&c);
    c.execute(
        "INSERT INTO events (ts, project, kind) VALUES ('t', 'kiln', 'task.stage')",
        [],
    )
    .unwrap();
    assert_eq!(
        c.last_insert_rowid(),
        41,
        "a deleted id is reused or the counter reset"
    );
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migration_0011_keeps_the_counter_of_an_emptied_table() {
    let mut c = Connection::open_in_memory().unwrap();
    for sql in &MIGRATIONS[..10] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 10).unwrap();
    for _ in 0..5 {
        c.execute(
            "INSERT INTO events (ts, project, kind) VALUES ('t', 'kiln', 'task.stage')",
            [],
        )
        .unwrap();
    }
    c.execute("DELETE FROM events", []).unwrap();
    db::migrate(&mut c).unwrap();
    assert_eq!(seq(&c), Some(5));
    c.execute(
        "INSERT INTO events (ts, project, kind) VALUES ('t', 'kiln', 'task.files')",
        [],
    )
    .unwrap();
    assert_eq!(c.last_insert_rowid(), 6);
}

#[test]
fn migration_0011_of_an_empty_table_starts_at_one() {
    let mut c = Connection::open_in_memory().unwrap();
    for sql in &MIGRATIONS[..10] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 10).unwrap();
    db::migrate(&mut c).unwrap();
    assert_schema_11_shape(&c);
    c.execute("DELETE FROM events", []).unwrap();
    c.execute(
        "INSERT INTO events (ts, project, kind) VALUES ('t', 'kiln', 'task.files')",
        [],
    )
    .unwrap();
    assert_eq!(c.last_insert_rowid(), 1);
}

/// A schema-10 file with rows, opened by the real `db::open` (what the server does on start):
/// migrated, the old rows kept, and the project then registers, claims and grants on it.
#[test]
fn a_schema_10_file_opens_and_grants_after_the_migration() {
    let p = project("file-mig", REFUSE);
    let path = p.dir.join("old.db");
    drop(schema_10_with_rows(&path));
    let c = db::open(&path).unwrap();
    let version: i64 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 11);
    assert_eq!(seq(&c), Some(40));
    assert_eq!(rows(&c).len(), 30);
    drop(c);

    let s = SqliteStore::open(&path)
        .unwrap()
        .with_project("kiln")
        .with_session("s-org");
    s.register_project("kiln", &p.dir.join("repo").to_string_lossy(), REFUSE)
        .unwrap();
    s.import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    let t1 = SqliteStore::open(&path)
        .unwrap()
        .with_project("kiln")
        .with_session("s-T1");
    t1.claim_task(ClaimTaskInput {
        id: "T1".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "wt/T1".into(),
    })
    .unwrap();
    let w = widen(&t1, "T1", &["docs/a.md"]);
    assert!(w.granted, "{w:?}");
    assert_eq!(w.added, strings(&["docs/a.md"]));
}

// ----- odd input ids and the ask on an unclaimed task --------------------------------------------
