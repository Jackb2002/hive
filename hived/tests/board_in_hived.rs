//! T24: the board lives in hived. Adding, editing and removing tasks, the rules, the one-time
//! import of `.hive/board.md`, and `hived export`, on scratch databases in temp folders:
//! nothing touches `~/.hive` or port 7473.

use hived::board;
use hived::event::EventKind;
use hived::http::Store;
use hived::model::{Level, Role, Stage};
use hived::store::SqliteStore;
use hived::tools::{
    AddTaskInput, ClaimTaskInput, EditTaskInput, HiveTools, ListTasksInput, MoveTaskInput,
    SetRulesInput, TaskIdInput, TickInput, ToolError,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(what: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "hived-board-in-hived-{what}-{}-{}",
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
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn store() -> SqliteStore {
    let s = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s1");
    s.register_project("kiln", "/src/kiln", "").unwrap();
    s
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

/// `(kind, task, data)` of every event of the project, oldest first.
fn events(s: &SqliteStore) -> Vec<(EventKind, Option<String>, Value)> {
    s.project("kiln")
        .unwrap()
        .unwrap()
        .events
        .into_iter()
        .map(|e| (e.kind, e.task, e.data))
        .collect()
}

fn bad(e: ToolError) -> String {
    match e {
        ToolError::BadTask(m) => m,
        other => panic!("not BadTask: {other}"),
    }
}

// --- add_task ---------------------------------------------------------------------------

#[test]
fn add_task_gives_the_next_id_and_records_task_added() {
    let s = store();
    assert_eq!(add(&s, "Core", &[]), "T1");
    assert_eq!(add(&s, "App", &["T1"]), "T2");
    let v = &s.list_tasks(ListTasksInput::default()).unwrap()[1];
    assert_eq!(v.task.stage, Stage::Planned);
    assert_eq!(v.task.depends, ["T1"]);
    assert!(v.task.done_when[1].manual && !v.task.done_when[1].done);
    assert!(!v.ready, "waits on T1");
    let ev = events(&s);
    assert_eq!(ev.len(), 2);
    assert_eq!(
        ev[1],
        (
            EventKind::TaskAdded,
            Some("T2".into()),
            json!({"title": "App"})
        )
    );
}

#[test]
fn add_task_takes_backlog_and_spec_and_a_role() {
    let s = store();
    let v = s
        .add_task(AddTaskInput {
            title: "Plan it".into(),
            stage: Some(Stage::Spec),
            role: Some(Role::Product),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        (v.task.stage, v.task.role),
        (Stage::Spec, Some(Role::Product))
    );
    let e = s
        .add_task(AddTaskInput {
            title: "Too far".into(),
            stage: Some(Stage::Building),
            ..Default::default()
        })
        .unwrap_err();
    assert!(bad(e).contains("backlog, spec or planned"));
}

#[test]
fn add_task_refuses_bad_input_and_changes_nothing() {
    let s = store();
    let try_add = |i: AddTaskInput| bad(s.add_task(i).unwrap_err());
    assert_eq!(try_add(AddTaskInput::default()), "a task needs a title");
    assert!(
        try_add(AddTaskInput {
            title: "two\nlines".into(),
            ..Default::default()
        })
        .contains("one line")
    );
    assert!(
        try_add(AddTaskInput {
            title: "x".into(),
            depends: vec!["T9".into()],
            ..Default::default()
        })
        .contains("T9, which isn't on the board")
    );
    assert!(
        try_add(AddTaskInput {
            title: "x".into(),
            done_when: vec!["a\nb".into()],
            ..Default::default()
        })
        .contains("one line")
    );
    assert!(s.list_tasks(ListTasksInput::default()).unwrap().is_empty());
    assert!(events(&s).is_empty());
}

// --- edit_task --------------------------------------------------------------------------

#[test]
fn edit_task_changes_only_what_is_given_and_keeps_ticks_by_text() {
    let s = store();
    add(&s, "Core", &[]);
    add(&s, "App", &[]);
    s.claim_task(ClaimTaskInput {
        id: "T2".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "t2-app".into(),
    })
    .unwrap();
    s.tick(TickInput {
        id: "T2".into(),
        item: 1,
        done: true,
    })
    .unwrap();
    // Its worker ticks by number, so a claimed task's old items stay where they are.
    let e = s
        .edit_task(EditTaskInput {
            id: "T2".into(),
            done_when: Some(vec!["Manual check: looks right".into(), "builds".into()]),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(e, ToolError::BadTask(_)), "{e}");
    let v = s
        .edit_task(EditTaskInput {
            id: "T2".into(),
            title: Some("App shell".into()),
            done_when: Some(vec![
                "builds".into(),
                "Manual check: looks right".into(),
                "tests pass".into(),
            ]),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(v.task.title, "App shell");
    assert_eq!(v.task.files, ["app/**"], "files untouched");
    let ticks: Vec<(&str, bool)> = v
        .task
        .done_when
        .iter()
        .map(|c| (c.text.as_str(), c.done))
        .collect();
    assert_eq!(
        ticks,
        [
            ("builds", true),
            ("Manual check: looks right", false),
            ("tests pass", false)
        ]
    );
    assert_eq!(v.task.stage, Stage::Building, "stage untouched");
    assert_eq!(
        v.claim.as_ref().unwrap().branch,
        "t2-app",
        "claim untouched"
    );
    let (kind, task, data) = events(&s).pop().unwrap();
    assert_eq!(kind, EventKind::TaskEdited);
    assert_eq!(task.as_deref(), Some("T2"));
    assert_eq!(data, json!({"fields": ["title", "done_when"]}));
}

#[test]
fn edit_task_with_nothing_new_sends_no_event() {
    let s = store();
    add(&s, "Core", &[]);
    let before = events(&s).len();
    s.edit_task(EditTaskInput {
        id: "T1".into(),
        title: Some("Core".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(events(&s).len(), before);
}

#[test]
fn edit_task_refuses_cycles_self_and_unknown_tasks() {
    let s = store();
    add(&s, "A", &[]);
    add(&s, "B", &["T1"]);
    add(&s, "C", &["T2"]);
    let edit = |id: &str, depends: &[&str]| {
        s.edit_task(EditTaskInput {
            id: id.into(),
            depends: Some(depends.iter().map(|d| d.to_string()).collect()),
            ..Default::default()
        })
    };
    assert!(bad(edit("T1", &["T3"]).unwrap_err()).contains("cycle"));
    assert!(bad(edit("T1", &["T1"]).unwrap_err()).contains("itself"));
    assert!(matches!(
        edit("T7", &[]).unwrap_err(),
        ToolError::UnknownTask(_)
    ));
    // A depends list with repeats and spaces is tidied.
    assert_eq!(
        edit("T3", &[" T1", "T2", "T1"]).unwrap().task.depends,
        ["T1", "T2"]
    );
}

// --- remove_task ------------------------------------------------------------------------

#[test]
fn remove_task_deletes_and_its_id_is_never_given_out_again() {
    let s = store();
    add(&s, "A", &[]);
    add(&s, "B", &[]);
    let gone = s.remove_task(TaskIdInput { id: "T2".into() }).unwrap();
    assert_eq!(gone.task.title, "B");
    assert_eq!(
        events(&s).pop().unwrap(),
        (
            EventKind::TaskRemoved,
            Some("T2".into()),
            json!({"title": "B"})
        )
    );
    assert_eq!(add(&s, "C", &[]), "T3", "T2 is not reused");
    let ids: Vec<String> = s
        .list_tasks(ListTasksInput::default())
        .unwrap()
        .into_iter()
        .map(|v| v.task.id)
        .collect();
    assert_eq!(ids, ["T1", "T3"]);
}

#[test]
fn remove_task_refuses_claimed_running_and_depended_on_tasks() {
    let s = store();
    add(&s, "A", &[]);
    add(&s, "B", &["T1"]);
    add(&s, "C", &[]);
    let why = |id: &str| match s.remove_task(TaskIdInput { id: id.into() }) {
        Err(ToolError::CantRemove { why, .. }) => why,
        other => panic!("{other:?}"),
    };
    assert_eq!(why("T1"), "T2 depend on it");
    s.claim_task(ClaimTaskInput {
        id: "T3".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "t3-c".into(),
    })
    .unwrap();
    assert_eq!(why("T3"), "it is claimed by t3-c");
    s.move_task(MoveTaskInput {
        id: "T3".into(),
        to: Stage::Verifying,
        reason: None,
    })
    .unwrap();
    assert_eq!(why("T3"), "it is claimed by t3-c");
    assert!(matches!(
        s.remove_task(TaskIdInput { id: "T9".into() }),
        Err(ToolError::UnknownTask(_))
    ));
    assert_eq!(s.list_tasks(ListTasksInput::default()).unwrap().len(), 3);
}

// --- rules ------------------------------------------------------------------------------

#[test]
fn rules_are_set_read_and_recorded() {
    let s = store();
    assert_eq!(s.get_rules().unwrap(), Default::default());
    let r = s
        .set_rules(SetRulesInput {
            rules: vec![
                " Only T4 changes Cargo.toml.".into(),
                "  ".into(),
                "Be kind.".into(),
            ],
            intro: Some("kiln, the app.\n\nMore.".into()),
        })
        .unwrap();
    assert_eq!(r.rules, ["Only T4 changes Cargo.toml.", "Be kind."]);
    assert_eq!(s.get_rules().unwrap(), r);
    let (kind, task, data) = events(&s).pop().unwrap();
    assert_eq!(
        (kind, task, data),
        (EventKind::RulesChanged, None, json!({"count": 2}))
    );
    // Without an intro, the intro stays.
    let r = s
        .set_rules(SetRulesInput {
            rules: vec![],
            intro: None,
        })
        .unwrap();
    assert_eq!(r.intro, "kiln, the app.\n\nMore.");
    assert!(r.rules.is_empty());
    assert_eq!(s.project("kiln").unwrap().unwrap().rules, r);
}

#[test]
fn actions_from_the_dashboard_name_you() {
    let s = store();
    let v = s
        .act_add_task(
            "kiln",
            AddTaskInput {
                title: "From the dashboard".into(),
                ..Default::default()
            },
        )
        .unwrap();
    s.act_set_rules(
        "kiln",
        SetRulesInput {
            rules: vec!["x".into()],
            intro: None,
        },
    )
    .unwrap();
    s.act_remove_task("kiln", &v.task.id).unwrap();
    let agents: Vec<Option<String>> = s
        .project("kiln")
        .unwrap()
        .unwrap()
        .events
        .into_iter()
        .map(|e| e.agent)
        .collect();
    assert_eq!(agents, vec![Some("you".to_string()); 3]);
    assert!(s.act_add_task("nope", AddTaskInput::default()).is_err());
}

// --- hooks: an event's task from its branch ----------------------------------------------

#[test]
fn an_event_with_a_branch_and_no_task_gets_the_claimed_task() {
    let s = store();
    add(&s, "A", &[]);
    s.claim_task(ClaimTaskInput {
        id: "T1".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "t1-a".into(),
    })
    .unwrap();
    let post = |branch: &str| {
        let e: hived::event::Event = serde_json::from_value(json!({
            "ts": "2026-12-21T10:42:07Z", "project": "kiln", "kind": "gate.run",
            "branch": branch,
            "data": {"result": "pass", "attempt": 1, "max": 3, "seconds": 1}
        }))
        .unwrap();
        s.append_event(&e).unwrap();
        s.project("kiln")
            .unwrap()
            .unwrap()
            .events
            .pop()
            .unwrap()
            .task
    };
    assert_eq!(post("t1-a").as_deref(), Some("T1"));
    assert_eq!(post("main"), None);
}

// --- the one-time import ----------------------------------------------------------------

const FILE: &str = "\
# Board: kiln

kiln, a desktop app.

## Rules
- Only T3 may change `Cargo.toml`.

## T1: Core
- status: planned
- depends: none
- owner: none
- files: core/**
- spec: docs/core.md
- done-when:
  - [ ] builds

## T2: App
- status: building
- depends: T1
- owner: t2-app
- files: app/**
- spec: docs/app.md
- done-when:
  - [x] window opens

## Notes
Keep these.
";

#[test]
fn the_import_runs_once_and_the_database_wins() {
    let dir = TempDir::new("import");
    std::fs::create_dir_all(dir.0.join(".hive")).unwrap();
    let file = dir.0.join(".hive/board.md");
    std::fs::write(&file, FILE).unwrap();
    let s = store();
    // hived already has T1, moved on and ticked: the file's stale copy must not win.
    s.import_board(
        "kiln",
        &board::parse(
            "# Board: kiln\n\n## T1: Core (hived's)\n- status: done\n- files: core/**\n- done-when:\n  - [x] builds\n",
        )
        .unwrap(),
    )
    .unwrap();
    let before = events(&s).len();

    let r = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert_eq!(r.added, ["T2"]);
    assert_eq!(r.kept, ["T1"]);
    assert!(r.rules);
    assert_eq!(
        r.renamed_to.as_deref(),
        Some(dir.0.join(".hive/board.md.imported").as_path())
    );
    assert!(!file.exists());
    assert_eq!(
        std::fs::read_to_string(dir.0.join(".hive/board.md.imported")).unwrap(),
        FILE
    );

    let tasks = s.list_tasks(ListTasksInput::default()).unwrap();
    assert_eq!(tasks[0].task.title, "Core (hived's)");
    assert_eq!(tasks[0].task.stage, Stage::Done);
    assert!(tasks[0].task.done_when[0].done);
    assert_eq!(tasks[1].task.stage, Stage::Building);
    assert_eq!(tasks[1].claim.as_ref().unwrap().branch, "t2-app");
    assert!(tasks[1].task.done_when[0].done);
    let rules = s.get_rules().unwrap();
    assert_eq!(rules.rules, ["Only T3 may change `Cargo.toml`."]);
    assert_eq!(rules.intro, "kiln, a desktop app.\n\n## Notes\nKeep these.");
    assert_eq!(events(&s).len(), before, "no events");
    // The next id comes after the file's.
    assert_eq!(add(&s, "Next", &[]), "T3");

    // Once: no file, nothing to do.
    assert!(s.import_board_once("kiln", &dir.0).unwrap().is_none());
    // A board file that turns up again is imported again, but hived's rules win, and the
    // rename picks a free name.
    std::fs::write(&file, FILE.replace("Only T3", "Only T9")).unwrap();
    let r = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert!(r.added.is_empty() && !r.rules);
    assert_eq!(
        s.get_rules().unwrap().rules,
        ["Only T3 may change `Cargo.toml`."]
    );
    assert!(dir.0.join(".hive/board.md.imported-2").exists());
}

// --- hived --mcp and hived export, end to end -------------------------------------------

fn spare_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Starts `hived --mcp` in `project`, makes the calls, hangs up; returns the answers' JSON
/// and stderr.
fn mcp_session(project: &Path, db: &Path, calls: &[(&str, Value)]) -> (Vec<Value>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_hived"))
        .arg("--mcp")
        .current_dir(project)
        .env("HIVE_DB", db)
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
               "clientInfo": {"name": "t24", "version": "0"}}),
    );
    let mut answers = vec![];
    for (i, (tool, args)) in calls.iter().enumerate() {
        let r = ask(
            i as u64 + 1,
            "tools/call",
            json!({"name": tool, "arguments": args}),
        );
        assert_ne!(r["isError"], json!(true), "{tool}: {r}");
        answers.push(serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap());
    }
    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    (answers, err)
}

#[test]
fn a_scratch_hived_imports_once_then_export_prints_the_board() {
    let project = TempDir::new("project");
    let db_dir = TempDir::new("db");
    let db = db_dir.0.join("hive.db");
    std::fs::write(project.0.join("hive.toml"), "[project]\nname = \"kiln\"\n").unwrap();
    std::fs::create_dir_all(project.0.join(".hive")).unwrap();
    std::fs::write(project.0.join(".hive/board.md"), FILE).unwrap();

    let (answers, err) = mcp_session(
        &project.0,
        &db,
        &[
            ("list_tasks", json!({})),
            ("get_rules", json!({})),
            (
                "add_task",
                json!({"title": "Export", "files": ["export/**"], "depends": ["T1"],
                       "done_when": ["prints"], "role": "writer"}),
            ),
            ("edit_task", json!({"id": "T3", "spec": "docs/export.md"})),
        ],
    );
    assert_eq!(answers[0].as_array().unwrap().len(), 2, "{err}");
    assert_eq!(answers[1]["rules"][0], "Only T3 may change `Cargo.toml`.");
    assert_eq!(answers[2]["id"], "T3");
    assert_eq!(answers[3]["spec"], "docs/export.md");
    assert!(err.contains("imported"), "{err}");
    assert!(!project.0.join(".hive/board.md").exists());
    assert!(project.0.join(".hive/board.md.imported").exists());

    // A second session finds nothing to import and the board where it was.
    let (answers, _) = mcp_session(&project.0, &db, &[("list_tasks", json!({}))]);
    assert_eq!(answers[0].as_array().unwrap().len(), 3);

    let before: Vec<_> = walk(&project.0);
    let out = Command::new(env!("CARGO_BIN_EXE_hived"))
        .args(["export", "kiln"])
        .current_dir(&project.0)
        .env("HIVE_DB", &db)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let b = board::parse(&text).unwrap();
    assert_eq!(b.rules, ["Only T3 may change `Cargo.toml`."]);
    let t3 = &b.tasks[2];
    assert_eq!(
        (t3.id.as_str(), t3.role, t3.spec.as_str()),
        ("T3", Some(Role::Writer), "docs/export.md")
    );
    assert_eq!(b.tasks[1].owner.as_deref(), Some("t2-app"));
    assert!(text.starts_with("# Board: kiln\n\nkiln, a desktop app."));
    assert_eq!(walk(&project.0), before, "export writes nothing");

    let out = Command::new(env!("CARGO_BIN_EXE_hived"))
        .args(["export", "nope"])
        .env("HIVE_DB", &db)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no project nope"));
}

/// Every file under `dir` with its size, sorted.
fn walk(dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push((p.clone(), e.metadata().unwrap().len()));
        }
    }
    out.sort();
    out
}

// --- review fixes ------------------------------------------------------------------------

fn claim(s: &SqliteStore, id: &str, branch: &str) -> String {
    s.claim_task(ClaimTaskInput {
        id: id.into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: branch.into(),
    })
    .unwrap()
    .claim
    .unwrap()
    .since
}

#[test]
fn editing_a_claimed_tasks_files_into_another_ones_is_refused() {
    let s = store();
    add(&s, "Core", &[]);
    add(&s, "App", &[]);
    claim(&s, "T1", "t1-core");
    claim(&s, "T2", "t2-app");
    let e = s
        .edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(vec!["app/main.rs".into()]),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(e, ToolError::FilesOverlap { .. }), "{e}");
    // A planned, unclaimed task may share files: claim_task checks then.
    add(&s, "Docs", &[]);
    s.edit_task(EditTaskInput {
        id: "T3".into(),
        files: Some(vec!["app/**".into()]),
        ..Default::default()
    })
    .unwrap();
}

#[test]
fn task_edited_is_not_credited_to_the_claims_agent() {
    let s = store();
    add(&s, "Core", &[]);
    claim(&s, "T1", "t1-core");
    s.edit_task(EditTaskInput {
        id: "T1".into(),
        title: Some("Core lib".into()),
        ..Default::default()
    })
    .unwrap();
    let e = s.project("kiln").unwrap().unwrap().events.pop().unwrap();
    assert_eq!(e.kind, EventKind::TaskEdited);
    assert_eq!(e.agent, None);
}

#[test]
fn repeated_done_when_texts_lend_each_tick_once() {
    let s = store();
    s.add_task(AddTaskInput {
        title: "Twice".into(),
        done_when: vec!["same".into(), "same".into()],
        ..Default::default()
    })
    .unwrap();
    claim(&s, "T1", "t1");
    s.tick(TickInput {
        id: "T1".into(),
        item: 1,
        done: true,
    })
    .unwrap();
    let v = s
        .edit_task(EditTaskInput {
            id: "T1".into(),
            done_when: Some(vec!["same".into(), "same".into(), "new".into()]),
            ..Default::default()
        })
        .unwrap();
    let ticks: Vec<bool> = v.task.done_when.iter().map(|c| c.done).collect();
    assert_eq!(ticks, [true, false, false]);
}

#[test]
fn a_file_that_comes_back_reports_the_removed_tasks_it_skipped() {
    let dir = TempDir::new("skipped");
    let hive = dir.0.join(".hive");
    std::fs::create_dir_all(&hive).unwrap();
    let text = "# Board: kiln\n\n## T1: A\n- status: planned\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n";
    std::fs::write(hive.join("board.md"), text).unwrap();
    let s = store();
    s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    s.remove_task(TaskIdInput { id: "T1".into() }).unwrap();
    std::fs::write(hive.join("board.md"), text).unwrap();
    let r = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert_eq!(r.skipped, ["T1"]);
    assert!(r.added.is_empty());
    assert!(s.list_tasks(ListTasksInput::default()).unwrap().is_empty());
    assert_eq!(r.renamed_to, Some(hive.join("board.md.imported-2")));
}

#[test]
fn an_events_file_line_with_only_a_branch_gets_the_task_claimed_then() {
    let dir = TempDir::new("events-file");
    let s = store();
    add(&s, "Core", &[]);
    let since = claim(&s, "T1", "t1-core");
    let line = json!({
        "ts": since, "project": "kiln", "kind": "task.stage", "branch": "t1-core",
        "data": {"from": "building", "to": "verifying"}
    });
    let before = json!({
        "ts": "2000-01-01T00:00:00Z", "project": "kiln", "kind": "gate.run", "branch": "t1-core",
        "data": {"result": "pass", "attempt": 1, "max": 3, "seconds": 1}
    });
    let file = dir.0.join("events.jsonl");
    std::fs::write(&file, format!("{line}\n{before}\n")).unwrap();
    let r = s.import_events_file(&file).unwrap();
    assert_eq!(r.imported, 2, "{:?}", r.rejected);
    let evs = events(&s);
    let n = evs.len();
    assert_eq!(evs[n - 2].1.as_deref(), Some("T1"), "claimed then");
    assert_eq!(evs[n - 1].1, None, "before the claim: no task");
}

#[test]
fn a_returning_file_whose_new_task_waits_on_a_removed_one_is_refused() {
    let dir = TempDir::new("skipped-dep");
    let hive = dir.0.join(".hive");
    std::fs::create_dir_all(&hive).unwrap();
    let one = "# Board: kiln\n\n## T1: A\n- status: planned\n- depends: none\n- owner: none\n- files: none\n- spec: \n- done-when:\n";
    std::fs::write(hive.join("board.md"), one).unwrap();
    let s = store();
    s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    s.remove_task(TaskIdInput { id: "T1".into() }).unwrap();
    let back = format!(
        "{one}\n## T2: B\n- status: planned\n- depends: T1\n- owner: none\n- files: none\n- spec: \n- done-when:\n"
    );
    std::fs::write(hive.join("board.md"), back).unwrap();
    assert!(s.import_board_once("kiln", &dir.0).is_err());
    assert!(hive.join("board.md").exists(), "left alone");
    assert!(s.list_tasks(ListTasksInput::default()).unwrap().is_empty());
}

#[test]
fn unbalanced_braces_in_files_are_refused() {
    let s = store();
    for f in ["src/{a", "src/a}", "}{"] {
        let e = s
            .add_task(AddTaskInput {
                title: "X".into(),
                files: vec![f.into(), "b".into()],
                ..Default::default()
            })
            .unwrap_err();
        assert!(matches!(e, ToolError::BadTask(_)), "{f}: {e}");
    }
}
