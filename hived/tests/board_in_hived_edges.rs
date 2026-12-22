//! T24 edge cases: the board lives in hived. Tries to break add/edit/remove/rules ids and
//! refusals, the one-time import (database wins, bad and unreadable files, races), export
//! round trips, the migration from v7, and the branch-to-task fill-in.
//! Every store is in memory or a file in a temp folder; the CLI and MCP runs get HIVE_DB and a
//! spare HIVE_PORT. Nothing touches `~/.hive`, port 7473 or the kiln checkout.

// Raw v7 event rows are tuples, as they are in SQL.
#![allow(clippy::type_complexity)]

mod support;

use hived::board::{self, Board};
use hived::db;
use hived::event::{Event, EventKind};
use hived::http::Store;
use hived::model::{Level, Role, Stage, Task};
use hived::store::SqliteStore;
use hived::tools::{
    AddTaskInput, AskInput, BoardRules, ClaimTaskInput, EditTaskInput, HiveTools, ListTasksInput,
    MoveTaskInput, SetRulesInput, TaskIdInput, TickInput, ToolError,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Barrier, Mutex};

const TS: &str = "2026-12-21T10:00:00Z";

struct TempDir(PathBuf);

impl TempDir {
    fn new(what: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "hived-board-edges-{what}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Put back permissions the tests take away, so the folder can go.
        #[cfg(unix)]
        restore_all(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn restore_all(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755));
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            restore_all(&p);
        } else {
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644));
        }
    }
}

#[cfg(unix)]
fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

fn store() -> SqliteStore {
    let s = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s1");
    s.register_project("kiln", "/src/kiln", "").unwrap();
    s
}

/// A store on a file database, bound to `kiln` (registered if needed).
fn file_store(db: &Path, root: &str) -> SqliteStore {
    let s = SqliteStore::open(db).unwrap();
    s.register_project("kiln", root, "").unwrap();
    s.with_project("kiln").with_session("s1")
}

fn add(s: &SqliteStore, title: &str, depends: &[&str]) -> String {
    s.add_task(AddTaskInput {
        title: title.into(),
        spec: "docs/x.md".into(),
        files: vec![format!("{}/**", title.to_lowercase())],
        done_when: vec!["builds".into(), "Manual check: looks right".into()],
        depends: depends.iter().map(|d| d.to_string()).collect(),
        ..Default::default()
    })
    .unwrap()
    .task
    .id
}

fn claim(s: &SqliteStore, id: &str, branch: &str) {
    s.claim_task(ClaimTaskInput {
        id: id.into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: branch.into(),
    })
    .unwrap();
}

fn mv(s: &SqliteStore, id: &str, to: Stage) -> Result<(), ToolError> {
    s.move_task(MoveTaskInput {
        id: id.into(),
        to,
        reason: None,
    })
    .map(|_| ())
}

fn all_events(s: &SqliteStore) -> Vec<Event> {
    s.events_after("kiln", 0, 1_000_000).unwrap()
}

fn event_count(s: &SqliteStore) -> usize {
    all_events(s).len()
}

fn tasks(s: &SqliteStore) -> Vec<hived::tools::TaskView> {
    s.list_tasks(ListTasksInput::default()).unwrap()
}

fn task(s: &SqliteStore, id: &str) -> hived::tools::TaskView {
    tasks(s).into_iter().find(|v| v.task.id == id).unwrap()
}

fn bad(e: ToolError) -> String {
    match e {
        ToolError::BadTask(m) => m,
        other => panic!("not BadTask: {other}"),
    }
}

/// A snapshot of the board that a refused change must not alter.
fn snapshot(s: &SqliteStore) -> (String, BoardRules, usize) {
    (
        serde_json::to_string(&tasks(s)).unwrap(),
        s.get_rules().unwrap(),
        event_count(s),
    )
}

/// A `gate.run` payload (`GateData`).
fn gate() -> Value {
    json!({"result": "pass", "attempt": 1, "max": 3, "seconds": 1})
}

fn ev(
    project: &str,
    kind: EventKind,
    task: Option<&str>,
    branch: Option<&str>,
    data: Value,
) -> Event {
    Event {
        id: None,
        ts: TS.into(),
        project: project.into(),
        kind,
        task: task.map(String::from),
        agent: None,
        level: None,
        session: None,
        branch: branch.map(String::from),
        data,
    }
}

const FILE: &str = "\
# Board: kiln

Kiln is a desktop app.

## Rules
- Only T3 may change `Cargo.toml`.

## T1: Core
- status: done
- depends: none
- owner: none
- files: core/**
- spec: docs/core.md
- done-when:
  - [x] builds

## T2: App
- status: building
- depends: T1
- owner: t2-app
- files: app/**
- spec: docs/app.md
- done-when:
  - [x] shows
  - [ ] Manual check: looks right
";

/// Writes `<root>/.hive/board.md`.
fn write_board(root: &Path, text: &str) -> PathBuf {
    std::fs::create_dir_all(root.join(".hive")).unwrap();
    let p = root.join(".hive").join("board.md");
    std::fs::write(&p, text).unwrap();
    p
}

// --- ids ----------------------------------------------------------------------------------

#[test]
fn ids_are_not_reused_after_removing_the_highest_task() {
    let s = store();
    assert_eq!(add(&s, "A", &[]), "T1");
    assert_eq!(add(&s, "B", &[]), "T2");
    assert_eq!(add(&s, "C", &[]), "T3");
    s.remove_task(TaskIdInput { id: "T3".into() }).unwrap();
    assert_eq!(add(&s, "D", &[]), "T4", "T3 must not come back");
    s.remove_task(TaskIdInput { id: "T4".into() }).unwrap();
    assert_eq!(add(&s, "E", &[]), "T5");
}

#[test]
fn ids_are_not_reused_after_removing_every_task() {
    let s = store();
    let id = add(&s, "A", &[]);
    s.remove_task(TaskIdInput { id: id.clone() }).unwrap();
    assert!(tasks(&s).is_empty());
    assert_eq!(add(&s, "B", &[]), "T2");
}

#[test]
fn ids_follow_a_file_with_high_ids() {
    let dir = TempDir::new("highids");
    let text = "# Board: kiln\n\n## T40: Far\n- status: done\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n\n## T7: Near\n- status: planned\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n";
    write_board(&dir.0, text);
    let s = store();
    s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert_eq!(add(&s, "New", &[]), "T41");
    s.remove_task(TaskIdInput { id: "T41".into() }).unwrap();
    assert_eq!(add(&s, "Newer", &[]), "T42");
}

#[test]
fn an_import_with_a_lower_file_id_does_not_lower_the_counter() {
    // The database removed T9 (it was the highest). A file that only mentions T2 is imported
    // later: the next id must still be after T9.
    let dir = TempDir::new("lower");
    let s = store();
    for i in 1..=9 {
        add(&s, &format!("Task {i}"), &[]);
    }
    s.remove_task(TaskIdInput { id: "T9".into() }).unwrap();
    write_board(
        &dir.0,
        "# Board: kiln\n\n## T2: Old\n- status: planned\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n",
    );
    s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert_eq!(add(&s, "After", &[]), "T10");
}

#[test]
fn failed_adds_do_not_spend_ids() {
    let s = store();
    assert!(s.add_task(AddTaskInput::default()).is_err());
    assert!(
        s.add_task(AddTaskInput {
            title: "ok".into(),
            depends: vec!["T99".into()],
            ..Default::default()
        })
        .is_err()
    );
    assert!(
        s.add_task(AddTaskInput {
            title: "ok".into(),
            stage: Some(Stage::Done),
            ..Default::default()
        })
        .is_err()
    );
    assert_eq!(add(&s, "First real", &[]), "T1");
}

#[test]
fn a_file_id_at_the_i64_limit_does_not_panic_the_next_add() {
    let dir = TempDir::new("maxid");
    write_board(
        &dir.0,
        "# Board: kiln\n\n## T9223372036854775807: Last\n- status: planned\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n",
    );
    let s = store();
    s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    let r = catch_unwind(AssertUnwindSafe(|| {
        s.add_task(AddTaskInput {
            title: "Overflow?".into(),
            ..Default::default()
        })
    }));
    let r = r.expect("add_task panicked on an id at i64::MAX (`+ 1` overflow)");
    if let Ok(v) = r {
        assert!(
            v.task.id.starts_with('T') && !v.task.id.contains('-'),
            "wrapped to {}",
            v.task.id
        );
    }
}

#[test]
fn ids_stay_unique_under_concurrent_adds_from_two_connections() {
    let dir = TempDir::new("race-add");
    let db = dir.0.join("hive.db");
    let a = file_store(&db, "/src/kiln");
    let b = file_store(&db, "/src/kiln");
    let ids: Mutex<Vec<String>> = Mutex::new(vec![]);
    std::thread::scope(|sc| {
        for s in [&a, &b] {
            let ids = &ids;
            sc.spawn(move || {
                for i in 0..25 {
                    let v = s
                        .add_task(AddTaskInput {
                            title: format!("t{i}"),
                            ..Default::default()
                        })
                        .unwrap();
                    ids.lock().unwrap().push(v.task.id);
                }
            });
        }
    });
    let mut ids = ids.into_inner().unwrap();
    ids.sort_by_key(|i| i[1..].parse::<u32>().unwrap());
    let expect: Vec<String> = (1..=50).map(|n| format!("T{n}")).collect();
    assert_eq!(ids, expect);
}

#[test]
fn added_ids_never_repeat_while_other_connections_remove_tasks() {
    let dir = TempDir::new("race-remove");
    let db = dir.0.join("hive.db");
    let a = file_store(&db, "/src/kiln");
    let b = file_store(&db, "/src/kiln");
    for i in 0..20 {
        add(&a, &format!("old {i}"), &[]);
    }
    let added: Mutex<Vec<String>> = Mutex::new(vec![]);
    std::thread::scope(|sc| {
        sc.spawn(|| {
            for i in 1..=20 {
                b.remove_task(TaskIdInput {
                    id: format!("T{i}"),
                })
                .unwrap();
            }
        });
        sc.spawn(|| {
            for i in 0..40 {
                let id = add(&a, &format!("new {i}"), &[]);
                added.lock().unwrap().push(id);
            }
        });
    });
    let added = added.into_inner().unwrap();
    let mut uniq = added.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), 40, "an id was given out twice: {added:?}");
    assert!(
        added.iter().all(|id| id[1..].parse::<u32>().unwrap() > 20),
        "a removed id came back: {added:?}"
    );
}

// --- add_task ------------------------------------------------------------------------------

#[test]
fn add_records_exactly_one_task_added_event_and_changes_nothing_else() {
    let s = store();
    add(&s, "A", &[]);
    let before = all_events(&s);
    add(&s, "B", &["T1"]);
    let after = all_events(&s);
    assert_eq!(after.len(), before.len() + 1);
    let last = after.last().unwrap();
    assert_eq!(last.kind, EventKind::TaskAdded);
    assert_eq!(last.task.as_deref(), Some("T2"));
    assert_eq!(task(&s, "T1").task.stage, Stage::Planned);
}

#[test]
fn add_refuses_every_stage_but_the_three_new_ones() {
    let s = store();
    for st in [
        Stage::Building,
        Stage::Verifying,
        Stage::Review,
        Stage::NeedsYou,
        Stage::Done,
        Stage::Blocked,
    ] {
        let e = s
            .add_task(AddTaskInput {
                title: format!("in {st}"),
                stage: Some(st),
                ..Default::default()
            })
            .unwrap_err();
        assert!(bad(e).contains("backlog, spec or planned"), "{st}");
    }
    assert!(tasks(&s).is_empty());
    assert_eq!(event_count(&s), 0);
}

#[test]
fn add_refuses_bad_lines_and_blank_ones_are_dropped() {
    let s = store();
    let snap = snapshot(&s);
    for input in [
        AddTaskInput::default(),
        AddTaskInput {
            title: "   ".into(),
            ..Default::default()
        },
        AddTaskInput {
            title: "a\nb".into(),
            ..Default::default()
        },
        AddTaskInput {
            title: "ok".into(),
            done_when: vec!["two\nlines".into()],
            ..Default::default()
        },
        AddTaskInput {
            title: "ok".into(),
            depends: vec!["T1\nT2".into()],
            ..Default::default()
        },
    ] {
        assert!(s.add_task(input).is_err());
    }
    assert_eq!(snapshot(&s), snap, "refused adds left the board alone");

    let v = s
        .add_task(AddTaskInput {
            title: "  padded  ".into(),
            done_when: vec!["  ".into(), "builds".into(), "".into()],
            files: vec![" ".into(), "a/**".into()],
            depends: vec!["  ".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(v.task.title, "padded");
    assert_eq!(v.task.done_when.len(), 1);
    assert_eq!(v.task.files, ["a/**"]);
    assert!(v.task.depends.is_empty());
}

#[test]
fn add_dedupes_and_trims_depends() {
    let s = store();
    add(&s, "A", &[]);
    let v = s
        .add_task(AddTaskInput {
            title: "B".into(),
            depends: vec!["T1".into(), " T1 ".into(), "T1".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(v.task.depends, ["T1"]);
}

#[test]
fn add_depending_on_a_removed_task_is_refused() {
    let s = store();
    add(&s, "A", &[]);
    s.remove_task(TaskIdInput { id: "T1".into() }).unwrap();
    let e = s
        .add_task(AddTaskInput {
            title: "B".into(),
            depends: vec!["T1".into()],
            ..Default::default()
        })
        .unwrap_err();
    assert!(bad(e).contains("isn't on the board"));
}

#[test]
fn an_invalid_glob_in_files_does_not_break_next_ready_or_claims() {
    let s = store();
    s.add_task(AddTaskInput {
        title: "Broken glob".into(),
        // An unclosed `{` is refused at add (it would break the export); `[` globs aren't.
        files: vec!["src/[abc".into(), "**[".into()],
        ..Default::default()
    })
    .unwrap();
    s.add_task(AddTaskInput {
        title: "Other".into(),
        files: vec!["src/x.rs".into()],
        ..Default::default()
    })
    .unwrap();
    claim(&s, "T1", "b1");
    let r = catch_unwind(AssertUnwindSafe(|| s.next_ready()));
    assert!(r.is_ok(), "next_ready panicked on a bad glob");
    assert!(r.unwrap().is_ok());
}

#[test]
fn a_huge_task_is_stored_and_read_back_whole() {
    let s = store();
    let title = "t".repeat(100_000);
    let spec = "s".repeat(1_000_000);
    let done: Vec<String> = (0..2000).map(|i| format!("item {i}")).collect();
    let files: Vec<String> = (0..2000).map(|i| format!("dir{i}/**")).collect();
    let v = s
        .add_task(AddTaskInput {
            title: title.clone(),
            spec: spec.clone(),
            done_when: done.clone(),
            files: files.clone(),
            ..Default::default()
        })
        .unwrap();
    let got = task(&s, &v.task.id).task;
    assert_eq!(got.title, title);
    assert_eq!(got.spec.len(), spec.len());
    assert_eq!(got.done_when.len(), 2000);
    assert_eq!(got.files, files);
    // And the whole board still reads, and exports.
    assert!(s.export_markdown("kiln").unwrap().len() > 1_000_000);
}

// --- edit_task -----------------------------------------------------------------------------

#[test]
fn edit_changes_only_the_fields_given_and_keeps_claim_stage_ticks_and_since() {
    let s = store();
    let id = add(&s, "Core", &[]);
    claim(&s, &id, "t1-core");
    s.tick(TickInput {
        id: id.clone(),
        item: 1,
        done: true,
    })
    .unwrap();
    let before = task(&s, &id);
    let n = event_count(&s);

    let v = s
        .edit_task(EditTaskInput {
            id: id.clone(),
            title: Some("Core, renamed".into()),
            ..Default::default()
        })
        .unwrap();

    assert_eq!(event_count(&s), n + 1, "one event");
    let ev = all_events(&s).pop().unwrap();
    assert_eq!(ev.kind, EventKind::TaskEdited);
    assert_eq!(ev.data, json!({"fields": ["title"]}));
    assert_eq!(v.task.stage, Stage::Building);
    assert_eq!(v.stage_since, before.stage_since, "stage_since moved");
    assert_eq!(v.claim, before.claim, "claim changed");
    assert_eq!(v.task.done_when, before.task.done_when, "ticks changed");
    assert_eq!(v.task.spec, before.task.spec);
    assert_eq!(v.task.files, before.task.files);
}

#[test]
fn edit_with_nothing_new_sends_no_event_even_with_the_same_lists() {
    let s = store();
    let id = add(&s, "A", &[]);
    let n = event_count(&s);
    s.edit_task(EditTaskInput {
        id: id.clone(),
        title: Some("A".into()),
        done_when: Some(vec!["builds".into(), "Manual check: looks right".into()]),
        files: Some(vec!["a/**".into()]),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(event_count(&s), n);
}

#[test]
fn edit_keeps_ticks_by_item_text_and_drops_the_rest() {
    let s = store();
    let id = add(&s, "A", &[]);
    for item in [1, 2] {
        s.tick(TickInput {
            id: id.clone(),
            item,
            done: true,
        })
        .unwrap();
    }
    // Items: 1 "builds" (ticked), 2 "Manual check: looks right" (ticked).
    let v = s
        .edit_task(EditTaskInput {
            id: id.clone(),
            done_when: Some(vec![
                "Manual check: looks right".into(),
                "Builds".into(),
                "new item".into(),
            ]),
            ..Default::default()
        })
        .unwrap();
    let dw: Vec<(&str, bool, bool)> = v
        .task
        .done_when
        .iter()
        .map(|c| (c.text.as_str(), c.done, c.manual))
        .collect();
    assert_eq!(
        dw,
        [
            ("Manual check: looks right", true, true),
            ("Builds", false, false),
            ("new item", false, false),
        ]
    );
}

#[test]
fn edit_refuses_cycles_self_and_unknown_and_changes_nothing() {
    let s = store();
    let a = add(&s, "A", &[]);
    let b = add(&s, "B", &[&a]);
    let c = add(&s, "C", &[&b]);
    let snap = snapshot(&s);
    let try_edit = |id: &str, deps: &[&str]| {
        s.edit_task(EditTaskInput {
            id: id.into(),
            depends: Some(deps.iter().map(|d| d.to_string()).collect()),
            ..Default::default()
        })
        .unwrap_err()
    };
    assert!(bad(try_edit(&b, &[&b])).contains("can't depend on itself"));
    assert!(bad(try_edit(&b, &[&c])).contains("cycle"), "2-cycle");
    assert!(bad(try_edit(&a, &[&c])).contains("cycle"), "3-cycle");
    assert!(bad(try_edit(&a, &["T99"])).contains("isn't on the board"));
    assert_eq!(snapshot(&s), snap);
    // A removed dependency is not a valid edge either.
    s.remove_task(TaskIdInput { id: c.clone() }).unwrap();
    assert!(bad(try_edit(&a, &[&c])).contains("isn't on the board"));
}

#[test]
fn edit_refuses_an_empty_title_and_keeps_the_row() {
    let s = store();
    let id = add(&s, "Keep me", &[]);
    let snap = snapshot(&s);
    let e = s
        .edit_task(EditTaskInput {
            id: id.clone(),
            title: Some("  ".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert!(bad(e).contains("title"));
    assert_eq!(snapshot(&s), snap);
}

#[test]
fn edit_of_an_unknown_task_is_unknown_and_sends_nothing() {
    let s = store();
    let n = event_count(&s);
    let e = s
        .edit_task(EditTaskInput {
            id: "T5".into(),
            title: Some("x".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(e, ToolError::UnknownTask(_)));
    assert_eq!(event_count(&s), n);
}

#[test]
fn edit_reports_only_the_fields_that_really_changed() {
    let s = store();
    let id = add(&s, "A", &[]);
    s.edit_task(EditTaskInput {
        id: id.clone(),
        title: Some("B".into()),
        depends: Some(vec![]),
        spec: Some("docs/new.md".into()),
        ..Default::default()
    })
    .unwrap();
    let ev = all_events(&s).pop().unwrap();
    assert_eq!(ev.data, json!({"fields": ["title", "spec"]}));
}

// --- remove_task ---------------------------------------------------------------------------

#[test]
fn remove_refuses_a_claimed_task_in_every_stage_it_can_be_in() {
    let s = store();
    let id = add(&s, "A", &[]);
    claim(&s, &id, "t1-a");
    let refuse = |s: &SqliteStore| {
        matches!(
            s.remove_task(TaskIdInput { id: id.clone() }),
            Err(ToolError::CantRemove { .. })
        )
    };
    assert!(refuse(&s), "building");
    mv(&s, &id, Stage::Verifying).unwrap();
    assert!(refuse(&s), "verifying");
    mv(&s, &id, Stage::Review).unwrap();
    assert!(refuse(&s), "review");
    mv(&s, &id, Stage::NeedsYou).unwrap();
    assert!(refuse(&s), "needs-you");
    // A refused remove changes nothing.
    let snap = snapshot(&s);
    assert!(refuse(&s));
    assert_eq!(snapshot(&s), snap);
}

#[test]
fn remove_refuses_a_blocked_task_that_still_has_its_claim() {
    let s = store();
    let id = add(&s, "A", &[]);
    claim(&s, &id, "t1-a");
    mv(&s, &id, Stage::Blocked).unwrap();
    let e = s.remove_task(TaskIdInput { id: id.clone() }).unwrap_err();
    assert!(matches!(e, ToolError::CantRemove { .. }), "{e}");
    assert!(task(&s, &id).claim.is_some());
}

#[test]
fn remove_refuses_a_task_asking_you_even_when_unclaimed() {
    let s = store();
    let id = add(&s, "A", &[]);
    s.ask(AskInput {
        question: "Which crate?".into(),
        task: Some(id.clone()),
        about: None,
        context: None,
    })
    .unwrap();
    assert_eq!(task(&s, &id).task.stage, Stage::NeedsYou);
    let e = s.remove_task(TaskIdInput { id: id.clone() }).unwrap_err();
    assert!(matches!(e, ToolError::CantRemove { .. }), "{e}");
}

#[test]
fn remove_refuses_while_any_task_depends_on_it_and_names_them() {
    let s = store();
    let a = add(&s, "A", &[]);
    let b = s
        .add_task(AddTaskInput {
            title: "B".into(),
            stage: Some(Stage::Backlog),
            depends: vec![a.clone()],
            ..Default::default()
        })
        .unwrap()
        .task
        .id;
    let e = s.remove_task(TaskIdInput { id: a.clone() }).unwrap_err();
    assert!(
        matches!(&e, ToolError::CantRemove { why, .. } if why.contains(&b)),
        "{e}"
    );
    s.remove_task(TaskIdInput { id: b }).unwrap();
    assert!(s.remove_task(TaskIdInput { id: a }).is_ok());
}

#[test]
fn remove_refuses_for_a_done_dependent_too() {
    // A done task still counts as depending on what it was built on.
    let dir = TempDir::new("donedep");
    write_board(
        &dir.0,
        "# Board: kiln\n\n## T1: Base\n- status: planned\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n\n## T2: Top\n- status: done\n- depends: T1\n- owner: none\n- files: none\n- spec: \n- done-when:\n",
    );
    let s = store();
    s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert!(matches!(
        s.remove_task(TaskIdInput { id: "T1".into() }),
        Err(ToolError::CantRemove { .. })
    ));
}

#[test]
fn remove_allows_done_and_blocked_and_unclaimed_after_release() {
    let s = store();
    let done = add(&s, "Done one", &[]);
    claim(&s, &done, "t1");
    mv(&s, &done, Stage::Verifying).unwrap();
    mv(&s, &done, Stage::Review).unwrap();
    mv(&s, &done, Stage::Done).unwrap();
    assert!(task(&s, &done).claim.is_none());
    s.remove_task(TaskIdInput { id: done.clone() }).unwrap();

    let blocked = add(&s, "Blocked one", &[]);
    mv(&s, &blocked, Stage::Blocked).unwrap();
    s.remove_task(TaskIdInput { id: blocked }).unwrap();

    let released = add(&s, "Released", &[]);
    claim(&s, &released, "t2");
    s.release_task(TaskIdInput {
        id: released.clone(),
    })
    .unwrap();
    s.remove_task(TaskIdInput { id: released }).unwrap();
    assert!(tasks(&s).is_empty());
}

#[test]
fn remove_records_one_event_with_the_title_and_the_id_stays_unknown() {
    let s = store();
    let id = add(&s, "Gone soon", &[]);
    let n = event_count(&s);
    let v = s.remove_task(TaskIdInput { id: id.clone() }).unwrap();
    assert_eq!(v.task.title, "Gone soon");
    assert_eq!(event_count(&s), n + 1);
    let ev = all_events(&s).pop().unwrap();
    assert_eq!(ev.kind, EventKind::TaskRemoved);
    assert_eq!(ev.data, json!({"title": "Gone soon"}));
    assert!(matches!(
        s.claim_task(ClaimTaskInput {
            id: id.clone(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: "x".into(),
        }),
        Err(ToolError::UnknownTask(_))
    ));
    assert!(matches!(
        s.remove_task(TaskIdInput { id }),
        Err(ToolError::UnknownTask(_))
    ));
}

#[test]
fn other_tools_never_touch_a_claimed_task() {
    let s = store();
    let a = add(&s, "Claimed", &[]);
    claim(&s, &a, "t1");
    s.tick(TickInput {
        id: a.clone(),
        item: 1,
        done: true,
    })
    .unwrap();
    let before = task(&s, &a);
    add(&s, "Other", &[]);
    s.edit_task(EditTaskInput {
        id: "T2".into(),
        title: Some("Other, edited".into()),
        ..Default::default()
    })
    .unwrap();
    s.set_rules(SetRulesInput {
        rules: vec!["a rule".into()],
        intro: Some("intro".into()),
    })
    .unwrap();
    add(&s, "Doomed", &[]);
    s.remove_task(TaskIdInput { id: "T3".into() }).unwrap();
    let after = task(&s, &a);
    assert_eq!(after.task.stage, Stage::Building);
    assert_eq!(after.claim, before.claim);
    assert_eq!(after.stage_since, before.stage_since);
    assert_eq!(after.task.done_when, before.task.done_when);
}

// --- rules ---------------------------------------------------------------------------------

#[test]
fn set_rules_drops_blank_lines_records_one_event_and_keeps_the_intro() {
    let s = store();
    s.set_rules(SetRulesInput {
        rules: vec!["".into(), "  a  ".into(), "b".into(), "   ".into()],
        intro: Some("  Intro.  ".into()),
    })
    .unwrap();
    let n = event_count(&s);
    let r = s
        .set_rules(SetRulesInput {
            rules: vec!["c".into()],
            intro: None,
        })
        .unwrap();
    assert_eq!(r.intro, "Intro.", "intro kept when not given");
    assert_eq!(r.rules, ["c"]);
    assert_eq!(event_count(&s), n + 1);
    let ev = all_events(&s).pop().unwrap();
    assert_eq!(ev.kind, EventKind::RulesChanged);
    assert_eq!(ev.data, json!({"count": 1}));
    assert_eq!(
        s.set_rules(SetRulesInput {
            rules: vec![],
            intro: Some(String::new())
        })
        .unwrap(),
        BoardRules::default()
    );
}

#[test]
fn set_rules_refuses_a_multi_line_rule_and_changes_nothing() {
    let s = store();
    s.set_rules(SetRulesInput {
        rules: vec!["keep".into()],
        intro: None,
    })
    .unwrap();
    let snap = snapshot(&s);
    let e = s
        .set_rules(SetRulesInput {
            rules: vec!["ok".into(), "two\nlines".into()],
            intro: Some("new intro".into()),
        })
        .unwrap_err();
    assert!(bad(e).contains("one line"));
    assert_eq!(snapshot(&s), snap, "the intro must not change either");
}

#[test]
fn set_rules_takes_a_large_list() {
    let s = store();
    let rules: Vec<String> = (0..10_000).map(|i| format!("rule {i}")).collect();
    let r = s
        .set_rules(SetRulesInput {
            rules: rules.clone(),
            intro: None,
        })
        .unwrap();
    assert_eq!(r.rules, rules);
    assert_eq!(s.get_rules().unwrap().rules.len(), 10_000);
}

// --- the branch fill-in --------------------------------------------------------------------

#[test]
fn an_event_with_a_claimed_branch_gets_its_task_and_only_in_its_project() {
    let s = store();
    s.register_project("other", "/src/other", "").unwrap();
    let id = add(&s, "Core", &[]);
    claim(&s, &id, "t1-core");
    s.append_event(&ev(
        "kiln",
        EventKind::GateRun,
        None,
        Some("t1-core"),
        gate(),
    ))
    .unwrap();
    s.append_event(&ev(
        "other",
        EventKind::GateRun,
        None,
        Some("t1-core"),
        gate(),
    ))
    .unwrap();
    let evs = all_events(&s);
    let gate_kiln = evs
        .iter()
        .find(|e| e.kind == EventKind::GateRun && e.project == "kiln")
        .unwrap();
    assert_eq!(gate_kiln.task.as_deref(), Some("T1"));
    let other = s.events_after("other", 0, 100).unwrap();
    assert_eq!(
        other[0].task, None,
        "a claim in kiln must not reach another project"
    );
}

#[test]
fn an_explicit_task_wins_over_the_branch_claim() {
    let s = store();
    let a = add(&s, "A", &[]);
    add(&s, "B", &[]);
    claim(&s, &a, "b1");
    s.append_event(&ev(
        "kiln",
        EventKind::GateRun,
        Some("T2"),
        Some("b1"),
        gate(),
    ))
    .unwrap();
    assert_eq!(all_events(&s).pop().unwrap().task.as_deref(), Some("T2"));
}

#[test]
fn a_branch_whose_claim_ended_no_longer_fills_the_task() {
    let s = store();
    let id = add(&s, "A", &[]);
    claim(&s, &id, "b1");
    mv(&s, &id, Stage::Verifying).unwrap();
    mv(&s, &id, Stage::Review).unwrap();
    mv(&s, &id, Stage::Done).unwrap();
    s.append_event(&ev("kiln", EventKind::GateRun, None, Some("b1"), gate()))
        .unwrap();
    assert_eq!(all_events(&s).pop().unwrap().task, None);
}

#[test]
fn two_open_claims_on_one_branch_pick_one_task_without_failing() {
    let s = store();
    let a = add(&s, "A", &[]);
    let b = add(&s, "B", &[]);
    claim(&s, &a, "shared");
    claim(&s, &b, "shared");
    s.append_event(&ev(
        "kiln",
        EventKind::GateRun,
        None,
        Some("shared"),
        gate(),
    ))
    .unwrap();
    let t = all_events(&s).pop().unwrap().task.unwrap();
    assert!(t == a || t == b, "got {t}");
}

#[test]
fn a_task_stage_event_with_only_a_branch_is_accepted_and_gets_the_claimed_task() {
    // The spec says a branch with no task gets the claim's task. Event::validate rejects
    // `task.stage` without a task before that fill-in runs, so as written the fill-in never
    // reaches the kinds that need a task. This test follows the spec.
    let s = store();
    let id = add(&s, "A", &[]);
    claim(&s, &id, "b1");
    let r = s.append_event(&ev(
        "kiln",
        EventKind::TaskStage,
        None,
        Some("b1"),
        json!({"from": "building", "to": "verifying"}),
    ));
    assert!(r.is_ok(), "task.stage with a branch and no task: {r:?}");
    assert_eq!(all_events(&s).pop().unwrap().task.as_deref(), Some("T1"));
}

// --- one-time import -----------------------------------------------------------------------

#[test]
fn the_import_leaves_database_tasks_exactly_as_they_are() {
    let dir = TempDir::new("exact");
    let s = store();
    let a = add(&s, "Core", &[]);
    claim(&s, &a, "t1-core");
    s.tick(TickInput {
        id: a.clone(),
        item: 1,
        done: true,
    })
    .unwrap();
    let before = task(&s, &a);
    // The file says otherwise about T1 in every field it can.
    write_board(
        &dir.0,
        "# Board: kiln\n\n## T1: Stale title\n- status: done\n- depends: none\n- owner: none\n- files: x/**\n- spec: other.md\n- done-when:\n  - [ ] builds\n  - [ ] Manual check: nope\n",
    );
    let r = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert_eq!(r.kept, ["T1"]);
    assert!(r.added.is_empty());
    let after = task(&s, &a);
    assert_eq!(after.task, before.task, "definition changed");
    assert_eq!(after.task.stage, Stage::Building);
    assert_eq!(after.claim, before.claim, "claim changed");
    assert_eq!(after.stage_since, before.stage_since, "stage_since changed");
    assert_eq!(after.task.done_when, before.task.done_when, "ticks changed");
}

#[test]
fn the_import_adds_missing_tasks_with_an_imported_claim_and_ticks() {
    let dir = TempDir::new("adds");
    write_board(&dir.0, FILE);
    let s = store();
    let r = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert_eq!(r.added, ["T1", "T2"]);
    let t2 = task(&s, "T2");
    assert_eq!(t2.task.stage, Stage::Building);
    assert_eq!(t2.claim.as_ref().unwrap().branch, "t2-app");
    assert_eq!(t2.claim.as_ref().unwrap().agent, "imported");
    assert!(t2.task.done_when[0].done);
    assert!(!t2.task.done_when[1].done);
    assert_eq!(event_count(&s), 0, "no events for the import");
}

#[test]
fn the_import_takes_rules_only_when_the_project_has_none() {
    let dir = TempDir::new("rules");
    write_board(&dir.0, FILE);
    let s = store();
    s.set_rules(SetRulesInput {
        rules: vec!["hived's rule".into()],
        intro: None,
    })
    .unwrap();
    let r = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert!(!r.rules);
    assert_eq!(s.get_rules().unwrap().rules, ["hived's rule"]);
    assert_eq!(
        s.get_rules().unwrap().intro,
        "",
        "the intro isn't taken either"
    );
}

#[test]
fn the_import_does_not_take_file_rules_over_an_intro_alone() {
    // The contract says rules and intro are taken only when the project has neither.
    let dir = TempDir::new("intro-only");
    write_board(&dir.0, FILE);
    let s = store();
    s.set_rules(SetRulesInput {
        rules: vec![],
        intro: Some("hived's intro".into()),
    })
    .unwrap();
    s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert!(s.get_rules().unwrap().rules.is_empty());
}

#[test]
fn bad_board_files_are_refused_renamed_never_and_the_database_is_unchanged() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("unknown stage", FILE.replace("status: done", "status: sleeping").into_bytes()),
        ("unknown field", FILE.replace("- owner: none", "- colour: red").into_bytes()),
        ("duplicate id", format!("{FILE}\n## T1: Again\n- status: planned\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n").into_bytes()),
        ("missing status", FILE.replace("- status: building\n", "").into_bytes()),
        ("bad checkbox", FILE.replace("[x] shows", "[z] shows").into_bytes()),
        ("unknown dependency", FILE.replace("depends: T1", "depends: T9").into_bytes()),
        ("second heading", format!("{FILE}\n# Board: again\n").into_bytes()),
        ("not utf-8", vec![0x23, 0x20, 0xff, 0xfe, 0x00, 0x9c]),
    ];
    for (what, bytes) in cases {
        let dir = TempDir::new("bad");
        let file = write_board(&dir.0, "");
        std::fs::write(&file, &bytes).unwrap();
        let s = store();
        add(&s, "Mine", &[]);
        let snap = snapshot(&s);
        let r = s.import_board_once("kiln", &dir.0);
        assert!(r.is_err(), "{what}: accepted");
        assert!(file.exists(), "{what}: the file was renamed");
        assert!(!file.with_file_name("board.md.imported").exists(), "{what}");
        assert_eq!(snapshot(&s), snap, "{what}: the database changed");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            bytes,
            "{what}: the file changed"
        );
        assert_eq!(add(&s, "Next", &[]), "T2", "{what}: the id counter moved");
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_board_file_is_left_alone() {
    if is_root() {
        eprintln!("skipped: running as root, permissions don't stop it");
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("unreadable");
    let file = write_board(&dir.0, FILE);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let s = store();
    let r = s.import_board_once("kiln", &dir.0);
    assert!(r.is_err());
    assert!(file.exists());
    assert!(tasks(&s).is_empty());
}

#[test]
fn an_unregistered_project_errors_and_the_file_stays() {
    let dir = TempDir::new("unreg");
    let file = write_board(&dir.0, FILE);
    let s = store();
    assert!(s.import_board_once("nope", &dir.0).is_err());
    assert!(file.exists());
}

#[test]
fn a_missing_board_file_is_nothing_to_import() {
    let dir = TempDir::new("nothing");
    let s = store();
    assert!(s.import_board_once("kiln", &dir.0).unwrap().is_none());
    // A directory named board.md is not a file to import either.
    std::fs::create_dir_all(dir.0.join(".hive/board.md")).unwrap();
    assert!(s.import_board_once("kiln", &dir.0).unwrap().is_none());
}

#[test]
fn rename_picks_the_first_free_name_past_several_taken_ones() {
    let dir = TempDir::new("names");
    let hive = dir.0.join(".hive");
    std::fs::create_dir_all(&hive).unwrap();
    for name in ["board.md.imported", "board.md.imported-2"] {
        std::fs::write(hive.join(name), "old").unwrap();
    }
    write_board(&dir.0, FILE);
    let s = store();
    let r = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert_eq!(r.renamed_to, Some(hive.join("board.md.imported-3")));
    assert_eq!(
        std::fs::read_to_string(hive.join("board.md.imported")).unwrap(),
        "old"
    );
}

#[test]
fn a_file_import_with_a_cycle_is_refused() {
    let dir = TempDir::new("cycle");
    let file = write_board(
        &dir.0,
        "# Board: kiln\n\n## T1: A\n- status: planned\n- depends: T2\n- owner: none\n- files: none\n- spec: \n- done-when:\n\n## T2: B\n- status: planned\n- depends: T1\n- owner: none\n- files: none\n- spec: \n- done-when:\n",
    );
    let s = store();
    let r = s.import_board_once("kiln", &dir.0);
    assert!(
        r.is_err() && file.exists(),
        "a cycle in the file was imported: T1 and T2 depend on each other"
    );
}

#[test]
fn a_file_task_depending_on_itself_is_refused() {
    let dir = TempDir::new("selfdep");
    let file = write_board(
        &dir.0,
        "# Board: kiln\n\n## T1: A\n- status: planned\n- depends: T1\n- owner: none\n- files: none\n- spec: \n- done-when:\n",
    );
    let s = store();
    let r = s.import_board_once("kiln", &dir.0);
    assert!(
        r.is_err() && file.exists(),
        "a self-dependency was imported"
    );
}

#[test]
fn a_removed_task_does_not_come_back_when_the_file_is_imported_again() {
    let dir = TempDir::new("resurrect");
    let text = "# Board: kiln\n\n## T1: A\n- status: planned\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n\n## T2: B\n- status: planned\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n";
    let file = write_board(&dir.0, text);
    let s = store();
    s.import_board_once("kiln", &dir.0).unwrap();
    s.remove_task(TaskIdInput { id: "T2".into() }).unwrap();
    // The file is back (a rename that failed, or a crash before it).
    std::fs::write(&file, text).unwrap();
    s.import_board_once("kiln", &dir.0).unwrap();
    assert!(
        !tasks(&s).iter().any(|v| v.task.id == "T2"),
        "T2 was removed in hived and came back from the file"
    );
}

#[cfg(unix)]
#[test]
fn an_import_then_a_failed_rename_keeps_the_tasks_and_a_later_run_adds_nothing_twice() {
    if is_root() {
        eprintln!("skipped: running as root, permissions don't stop a rename");
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("norename");
    write_board(&dir.0, FILE);
    let hive = dir.0.join(".hive");
    let s = store();
    std::fs::set_permissions(&hive, std::fs::Permissions::from_mode(0o555)).unwrap();
    let first = s.import_board_once("kiln", &dir.0);
    std::fs::set_permissions(&hive, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Whatever it reported, the tasks are in the database.
    let _ = first;
    assert_eq!(tasks(&s).len(), 2, "the import committed nothing");
    let second = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert!(second.added.is_empty(), "the second run added tasks again");
    assert_eq!(tasks(&s).len(), 2);
}

#[test]
fn two_stores_importing_one_file_at_once_add_each_task_once() {
    for round in 0..10 {
        let dir = TempDir::new("race-import");
        let db = dir.0.join("hive.db");
        let root = dir.0.join("kiln");
        let file = write_board(&root, FILE);
        let a = file_store(&db, root.to_str().unwrap());
        let b = SqliteStore::open(&db).unwrap();
        let gate = Barrier::new(2);
        let (ra, rb) = std::thread::scope(|sc| {
            let h1 = sc.spawn(|| {
                gate.wait();
                a.import_board_once("kiln", &root)
            });
            let h2 = sc.spawn(|| {
                gate.wait();
                b.import_board_once("kiln", &root)
            });
            (h1.join().unwrap(), h2.join().unwrap())
        });
        let ra = ra.unwrap_or_else(|e| panic!("round {round}: first import failed: {e:#}"));
        let rb = rb.unwrap_or_else(|e| panic!("round {round}: second import failed: {e:#}"));
        let mut added: Vec<String> = [ra.as_ref(), rb.as_ref()]
            .into_iter()
            .flatten()
            .flat_map(|r| r.added.clone())
            .collect();
        added.sort();
        assert_eq!(
            added,
            ["T1", "T2"],
            "round {round}: a task was added twice or not at all"
        );
        let renamed = [ra.as_ref(), rb.as_ref()]
            .into_iter()
            .flatten()
            .filter(|r| r.renamed_to.is_some())
            .count();
        assert!(renamed <= 1, "round {round}: renamed {renamed} times");
        assert!(!file.exists(), "round {round}: the file is still there");
        assert_eq!(tasks(&a).len(), 2, "round {round}");
        assert_eq!(event_count(&a), 0, "round {round}");
    }
}

#[test]
fn a_board_with_a_thousand_tasks_imports_and_takes_the_next_id() {
    let dir = TempDir::new("big-import");
    let mut text = String::from("# Board: kiln\n");
    for i in 1..=1000 {
        let dep = if i == 1 {
            "none".to_string()
        } else {
            format!("T{}", i - 1)
        };
        text.push_str(&format!(
            "\n## T{i}: Task {i}\n- status: planned\n- depends: {dep}\n- owner: none\n- files: f{i}/**\n- spec: docs/{i}.md\n- done-when:\n  - [ ] builds\n"
        ));
    }
    write_board(&dir.0, &text);
    let s = store();
    let r = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert_eq!(r.added.len(), 1000);
    assert_eq!(add(&s, "After", &[]), "T1001");
}

// --- export --------------------------------------------------------------------------------

/// A board with most of what a file can say, from the tools.
fn busy_board() -> SqliteStore {
    let s = store();
    fill_busy(&s);
    s
}

fn fill_busy(s: &SqliteStore) {
    s.set_rules(SetRulesInput {
        rules: vec![
            "Only T3 may change `Cargo.toml`.".into(),
            "Keep `- ` lists flat.".into(),
        ],
        intro: Some("kiln, a desktop app.\n\nTwo lines of intro.".into()),
    })
    .unwrap();
    let a = add(s, "Core", &[]);
    s.add_task(AddTaskInput {
        title: "App: the screen (v2) → ok".into(),
        spec: "docs/app.md#screen".into(),
        files: vec!["app/**".into(), "ui/*.rs".into()],
        done_when: vec!["shows".into(), "Manual check: looks right".into()],
        depends: vec![a.clone()],
        role: Some(Role::Designer),
        ..Default::default()
    })
    .unwrap();
    claim(s, &a, "t1-core");
    s.tick(TickInput {
        id: a.clone(),
        item: 1,
        done: true,
    })
    .unwrap();
    s.add_task(AddTaskInput {
        title: "Empty spec".into(),
        stage: Some(Stage::Backlog),
        ..Default::default()
    })
    .unwrap();
}

fn parsed_equals_export(s: &SqliteStore) {
    let (board, rules) = s.export_board("kiln").unwrap();
    let md = s.export_markdown("kiln").unwrap();
    let back: Board =
        board::parse(&md).unwrap_or_else(|e| panic!("export does not parse: {e}\n{md}"));
    assert_eq!(back.project, "kiln");
    assert_eq!(back.rules, rules.rules);
    assert_eq!(
        back.tasks, board.tasks,
        "tasks differ after the round trip:\n{md}"
    );
}

#[test]
fn export_round_trips_through_board_parse_for_a_busy_board() {
    parsed_equals_export(&busy_board());
}

#[test]
fn export_of_an_empty_board_round_trips() {
    let s = store();
    parsed_equals_export(&s);
    let md = s.export_markdown("kiln").unwrap();
    assert!(md.starts_with("# Board: kiln"));
}

#[test]
fn export_then_import_into_a_fresh_database_gives_the_same_tasks() {
    let s = busy_board();
    let md = s.export_markdown("kiln").unwrap();
    let dir = TempDir::new("reimport");
    write_board(&dir.0, &md);
    let fresh = store();
    fresh.import_board_once("kiln", &dir.0).unwrap().unwrap();
    let mut a: Vec<Task> = tasks(&s).into_iter().map(|v| v.task).collect();
    let mut b: Vec<Task> = tasks(&fresh).into_iter().map(|v| v.task).collect();
    a.sort_by(|x, y| x.id.cmp(&y.id));
    b.sort_by(|x, y| x.id.cmp(&y.id));
    assert_eq!(a, b);
    assert_eq!(
        fresh.get_rules().unwrap().rules,
        s.get_rules().unwrap().rules
    );
}

#[test]
fn a_multi_line_spec_is_refused_so_the_export_stays_whole() {
    // The export writes `- spec:` on one line; a spec with line breaks would inject fields
    // or tasks. add and edit refuse it.
    let s = store();
    let e = s
        .add_task(AddTaskInput {
            title: "Multi".into(),
            spec: "first line\n- status: done\n## T9: Injected".into(),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(e, ToolError::BadTask(_)), "{e}");
    let id = add(&s, "A", &[]);
    let e = s
        .edit_task(EditTaskInput {
            id,
            spec: Some("a\nb".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(e, ToolError::BadTask(_)), "{e}");
    parsed_equals_export(&s);
}

#[test]
fn export_round_trips_a_file_pattern_with_a_comma_in_braces() {
    let s = store();
    s.add_task(AddTaskInput {
        title: "Braces".into(),
        files: vec!["src/{a,b}.rs".into()],
        ..Default::default()
    })
    .unwrap();
    let (board, _) = s.export_board("kiln").unwrap();
    let md = s.export_markdown("kiln").unwrap();
    let back = board::parse(&md).expect("the export parses");
    assert_eq!(
        back.tasks, board.tasks,
        "files were split at the comma:\n{md}"
    );
}

#[test]
fn an_intro_with_a_board_heading_is_refused_and_a_plain_one_round_trips() {
    let s = store();
    for bad in [
        "Intro.\n\n## Rules\n- not a rule",
        "Intro.\n## T9: Injected",
        "# Board: other",
    ] {
        let e = s
            .set_rules(SetRulesInput {
                rules: vec!["real rule".into()],
                intro: Some(bad.into()),
            })
            .unwrap_err();
        assert!(matches!(e, ToolError::BadTask(_)), "{bad}: {e}");
    }
    s.set_rules(SetRulesInput {
        rules: vec!["real rule".into()],
        intro: Some("Intro.\n\n### Notes\nfree text".into()),
    })
    .unwrap();
    let md = s.export_markdown("kiln").unwrap();
    let back = board::parse(&md).expect("parses");
    assert_eq!(back.rules, ["real rule"], "{md}");
}

#[test]
fn export_of_an_unknown_project_is_an_error_and_writes_nothing() {
    let s = store();
    assert!(s.export_markdown("nope").is_err());
    assert!(s.export_board("nope").is_err());
}

#[test]
fn a_three_hundred_task_chain_is_refused_a_cycle_quickly() {
    // Cycle detection is iterative: a long chain must neither overflow the stack nor hang.
    let s = store();
    let mut prev: Option<String> = None;
    for i in 0..300 {
        let deps: Vec<&str> = prev.as_deref().into_iter().collect();
        prev = Some(add(&s, &format!("link {i}"), &deps));
    }
    let head = "T1".to_string();
    let tail = prev.unwrap();
    let e = s
        .edit_task(EditTaskInput {
            id: head,
            depends: Some(vec![tail]),
            ..Default::default()
        })
        .unwrap_err();
    assert!(bad(e).contains("cycle"));
}

// --- migration 0008 ------------------------------------------------------------------------

/// A database as v7 left it: migrations 1 to 7, with the v7 events and a task.
fn v7_database(events: &[(&str, Option<&str>, Option<&str>, Option<&str>, &str)]) -> Connection {
    let c = Connection::open_in_memory().unwrap();
    for sql in &db::MIGRATIONS[..7] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 7).unwrap();
    c.execute(
        "INSERT INTO projects (name, root, updated_at) VALUES ('kiln', '/k', ?1)",
        [TS],
    )
    .unwrap();
    c.execute(
        "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at)
         VALUES ('kiln', 'T1', 'Core', 'building', ?1, ?1)",
        [TS],
    )
    .unwrap();
    for (kind, task, branch, level, data) in events {
        let kind = *kind;
        c.execute(
            "INSERT INTO events (ts, project, kind, task, branch, level, data)
             VALUES (?1, 'kiln', ?2, ?3, ?4, ?5, ?6)",
            params![TS, kind, task, branch, level, data],
        )
        .unwrap();
    }
    c
}

const V7_KINDS: [&str; 20] = [
    "session.start",
    "session.end",
    "agent.start",
    "agent.stop",
    "task.claim",
    "task.release",
    "task.stage",
    "task.tick",
    "gate.run",
    "review.finding",
    "question.open",
    "question.answered",
    "needs-you",
    "tool.use",
    "merge.approved",
    "settings.changed",
    "action.delivered",
    "project.paused",
    "project.resumed",
    "start.requested",
];

fn all_rows(
    c: &Connection,
) -> Vec<(
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
)> {
    c.prepare("SELECT id, ts, project, kind, task, agent, level, session, branch, data FROM events ORDER BY id")
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn migration_0008_over_v7_keeps_event_ids_columns_and_the_counter() {
    let kinds: Vec<(&str, Option<&str>, Option<&str>, Option<&str>, &str)> = V7_KINDS
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let task = (*k != "settings.changed").then_some("T1");
            let branch = (i % 2 == 0).then_some("t1-core");
            let level = (i % 3 == 0).then_some("senior");
            (
                *k,
                task,
                branch,
                level,
                if i % 4 == 0 { "{}" } else { r#"{"n":1}"# },
            )
        })
        .collect();
    let mut c = v7_database(&kinds);
    // Delete the newest event: its id must not be handed out again.
    c.execute("DELETE FROM events WHERE id = 20", []).unwrap();
    let before = all_rows(&c);
    assert_eq!(before.len(), 19);
    db::migrate(&mut c).unwrap();
    assert_eq!(all_rows(&c), before, "the migration changed event rows");
    let v: i64 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert!(v >= 8, "0008 didn't run: schema {v}");
    c.execute(
        "INSERT INTO events (ts, project, kind) VALUES (?1, 'kiln', 'task.added')",
        [TS],
    )
    .unwrap();
    assert_eq!(c.last_insert_rowid(), 21, "the deleted id 20 was reused");
}

#[test]
fn migration_0008_accepts_the_four_new_kinds_and_refuses_others() {
    let mut c = v7_database(&[]);
    db::migrate(&mut c).unwrap();
    for k in ["task.added", "task.edited", "task.removed", "rules.changed"] {
        c.execute(
            "INSERT INTO events (ts, project, kind) VALUES (?1, 'kiln', ?2)",
            params![TS, k],
        )
        .unwrap_or_else(|e| panic!("{k}: {e}"));
    }
    assert!(
        c.execute(
            "INSERT INTO events (ts, project, kind) VALUES (?1, 'kiln', 'task.bogus')",
            [TS],
        )
        .is_err()
    );
}

#[test]
fn migration_0008_keeps_the_v7_tasks_and_creates_an_empty_boards_table() {
    let mut c = v7_database(&[("task.stage", Some("T1"), None, None, "{}")]);
    let task_before: (String, String) = c
        .query_row("SELECT title, stage FROM tasks WHERE id = 'T1'", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    db::migrate(&mut c).unwrap();
    let task_after: (String, String) = c
        .query_row("SELECT title, stage FROM tasks WHERE id = 'T1'", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(task_before, task_after);
    let n: i64 = c
        .query_row("SELECT COUNT(*) FROM boards", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn migration_0008_runs_twice_without_changing_anything() {
    let mut c = v7_database(&[("gate.run", Some("T1"), None, None, "{}")]);
    db::migrate(&mut c).unwrap();
    let once = all_rows(&c);
    db::migrate(&mut c).unwrap();
    assert_eq!(all_rows(&c), once);
}

#[test]
fn a_store_reads_upgraded_events_and_every_known_kind_survives_the_read() {
    let c = {
        let mut c = v7_database(&[
            (
                "task.stage",
                Some("T1"),
                None,
                None,
                r#"{"from":"planned","to":"building"}"#,
            ),
            ("start.requested", Some("T1"), None, None, "{}"),
        ]);
        db::migrate(&mut c).unwrap();
        c
    };
    let s = SqliteStore::new(c).with_project("kiln");
    let evs = s.events_after("kiln", 0, 100).unwrap();
    assert_eq!(evs.len(), 2, "an upgraded event was skipped");
    assert_eq!(evs[0].id, Some(1));
    assert_eq!(evs[1].kind, EventKind::StartRequested);
    // The new kinds the store writes read back too.
    s.register_project("kiln", "/k", "").unwrap();
    add(&s, "New", &[]);
    assert!(
        s.events_after("kiln", 0, 100)
            .unwrap()
            .iter()
            .any(|e| e.kind == EventKind::TaskAdded)
    );
}

#[test]
fn the_check_list_in_the_schema_matches_every_event_kind() {
    let c = db::open_in_memory().unwrap();
    for k in EventKind::ALL {
        c.execute(
            "INSERT INTO events (ts, project, kind) VALUES (?1, 'kiln', ?2)",
            params![TS, k.as_str()],
        )
        .unwrap_or_else(|e| panic!("{}: {e}", k.as_str()));
    }
    assert!(EventKind::ALL.len() >= 24, "0008's kinds are gone");
}

// --- the MCP process and a bad file ---------------------------------------------------------

fn spare_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn a_bad_board_file_does_not_stop_mcp_and_is_reported_and_kept() {
    let project = TempDir::new("mcp-bad");
    let db_dir = TempDir::new("mcp-bad-db");
    let db = db_dir.0.join("hive.db");
    std::fs::write(project.0.join("hive.toml"), "[project]\nname = \"kiln\"\n").unwrap();
    let file = write_board(
        &project.0,
        "# Board: kiln\n\n## T1: A\n- status: sleeping\n",
    );

    let mut child = support::hived()
        .arg("--mcp")
        .current_dir(&project.0)
        .env("HIVE_DB", &db)
        .env("HIVE_PORT", spare_port().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |id: u64, method: &str, params: Value| -> Value {
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        )
        .unwrap();
        loop {
            let mut line = String::new();
            assert!(out.read_line(&mut line).unwrap() > 0, "hived hung up");
            let m: Value = serde_json::from_str(&line).unwrap();
            if m["id"] == json!(id) {
                return m["result"].clone();
            }
        }
    };
    ask(
        0,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "t24-edges", "version": "0"}}),
    );
    let r = ask(
        1,
        "tools/call",
        json!({"name": "list_tasks", "arguments": {}}),
    );
    assert_ne!(r["isError"], json!(true), "{r}");
    drop(stdin);
    assert!(child.wait().unwrap().success());
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    assert!(err.contains("not importing"), "stderr: {err}");
    assert!(file.exists(), "the bad file was renamed");
}

#[test]
fn the_export_command_prints_the_board_and_fails_for_an_unknown_project() {
    let project = TempDir::new("cli-export");
    let db_dir = TempDir::new("cli-export-db");
    let db = db_dir.0.join("hive.db");
    let md = {
        let s = file_store(&db, project.0.to_str().unwrap());
        fill_busy(&s);
        add(&s, "Printed", &[]);
        s.export_markdown("kiln").unwrap()
    };
    let run = |args: &[&str]| {
        support::hived()
            .args(args)
            .current_dir(&project.0)
            .env("HIVE_DB", &db)
            .env("HIVE_PORT", spare_port().to_string())
            .output()
            .unwrap()
    };
    let ok = run(&["export", "kiln"]);
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&ok.stdout), md);

    let unknown = run(&["export", "nope"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(!unknown.stderr.is_empty());
    assert!(unknown.stdout.is_empty());

    assert!(!run(&["export"]).status.success());
    assert!(!run(&["export", "kiln", "extra"]).status.success());
    // Export writes no file in the project.
    assert!(!project.0.join(".hive").exists());
}

// --- rules and tasks over concurrent connections -------------------------------------------

#[test]
fn concurrent_set_rules_leave_one_whole_set_behind() {
    let dir = TempDir::new("rules-race");
    let db = dir.0.join("hive.db");
    let a = file_store(&db, "/src/kiln");
    let b = file_store(&db, "/src/kiln");
    let set_a: Vec<String> = (0..50).map(|i| format!("a{i}")).collect();
    let set_b: Vec<String> = (0..50).map(|i| format!("b{i}")).collect();
    std::thread::scope(|sc| {
        sc.spawn(|| {
            for _ in 0..20 {
                a.set_rules(SetRulesInput {
                    rules: set_a.clone(),
                    intro: None,
                })
                .unwrap();
            }
        });
        sc.spawn(|| {
            for _ in 0..20 {
                b.set_rules(SetRulesInput {
                    rules: set_b.clone(),
                    intro: None,
                })
                .unwrap();
            }
        });
    });
    let got = a.get_rules().unwrap().rules;
    assert!(
        got == set_a || got == set_b,
        "rules are a mix of both sets: {got:?}"
    );
}
