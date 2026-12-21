//! Board import/export and `events.jsonl` import, through files in a temporary folder.

use hived::board;
use hived::http::Store;
use hived::model::{Level, Stage};
use hived::store::{EventImport, SqliteStore};
use hived::tools::{ClaimTaskInput, HiveTools, ListTasksInput, MoveTaskInput, ToolError};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A fresh folder under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "hived-store-import-{}-{}",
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

const BOARD: &str = "\
# Board: kiln

## Rules
- Only T4 may change `Cargo.toml` or `Cargo.lock`.

## T1: Define the tool trait
- status: done
- depends: none
- owner: none
- files: crates/kiln-core/**
- spec: docs/specs/core.md#tool-trait
- done-when:
  - [x] `Tool` trait compiles with the methods in the spec

## T2: App shell
- status: needs-you
- depends: T1
- owner: wt/app-shell
- files: crates/kiln-app/**, assets/icons/*.png
- spec: docs/specs/app.md
- done-when:
  - [x] window opens in the test harness
  - [ ] Manual check: the app's menu lists the dummy tool

## T3: Process monitor
- status: planned
- depends: T1, T2
- owner: none
- files: crates/kiln-procmon/**
- spec: docs/specs/procmon.md
- done-when:
  - [ ] lists processes in a unit test

## T4: Blocked thing
- status: blocked
- depends: none
- owner: none
- files: Cargo.toml
- spec: none
- done-when:
";

fn store() -> SqliteStore {
    let s = SqliteStore::open_in_memory().unwrap().with_project("kiln");
    s.register_project("kiln", "/src/kiln", "").unwrap();
    s
}

#[test]
fn board_round_trips_through_the_one_time_import_and_the_export() {
    let dir = TempDir::new();
    let path = dir.0.join(".hive/board.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, BOARD).unwrap();

    let s = store();
    let r = s.import_board_once("kiln", &dir.0).unwrap().unwrap();
    assert_eq!(r.added, ["T1", "T2", "T3", "T4"]);
    assert!(r.rules);
    let (exported, rules) = s.export_board("kiln").unwrap();
    let original = board::parse(BOARD).unwrap();
    assert_eq!(exported.tasks, original.tasks);
    assert_eq!(rules.rules, original.rules, "the rules are held now");
    // The export reads like the file did, byte for byte.
    assert_eq!(s.export_markdown("kiln").unwrap(), BOARD);
    assert_eq!(
        board::parse(&s.export_markdown("kiln").unwrap()).unwrap(),
        original
    );
}

#[test]
fn export_follows_hived_changes() {
    let s = store();
    s.import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    s.move_task(MoveTaskInput {
        id: "T2".into(),
        to: Stage::Done,
        reason: None,
    })
    .unwrap();
    s.claim_task(ClaimTaskInput {
        id: "T3".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "wt/procmon".into(),
    })
    .unwrap();
    let b = board::parse(&s.export_markdown("kiln").unwrap()).unwrap();
    assert_eq!(b.project, "kiln");
    assert!(b.rules.is_empty(), "import_board doesn't take rules");
    assert_eq!(
        (b.tasks[1].stage, b.tasks[1].owner.as_deref()),
        (Stage::Done, None)
    );
    assert_eq!(
        (b.tasks[2].stage, b.tasks[2].owner.as_deref()),
        (Stage::Building, Some("wt/procmon"))
    );
}

#[test]
fn an_imported_owner_holds_the_claim() {
    let s = store();
    s.import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    let t2 = &s
        .list_tasks(ListTasksInput {
            stage: Some(Stage::NeedsYou),
        })
        .unwrap()[0];
    let c = t2.claim.as_ref().unwrap();
    assert_eq!(
        (c.agent.as_str(), c.branch.as_str()),
        ("imported", "wt/app-shell")
    );
    // Imported claims are not running agents.
    assert!(s.project("kiln").unwrap().unwrap().agents.is_empty());
    // The task can't be claimed out from under its owner after a round trip back to planned.
    s.move_task(MoveTaskInput {
        id: "T2".into(),
        to: Stage::Building,
        reason: None,
    })
    .unwrap();
    s.move_task(MoveTaskInput {
        id: "T2".into(),
        to: Stage::Planned,
        reason: None,
    })
    .unwrap();
    assert!(
        s.list_tasks(ListTasksInput::default()).unwrap()[1]
            .claim
            .is_none(),
        "building → planned releases"
    );
}

#[test]
fn reimport_updates_fields_and_keeps_stage_since() {
    let s = store();
    let mut b = board::parse(BOARD).unwrap();
    s.import_board("kiln", &b).unwrap();
    let before = s.list_tasks(ListTasksInput::default()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    b.tasks[2].title = "Process monitor (renamed)".into();
    b.tasks[1].owner = None;
    b.tasks.remove(0); // missing tasks are kept
    s.import_board("kiln", &b).unwrap();
    let after = s.list_tasks(ListTasksInput::default()).unwrap();
    assert_eq!(after.len(), 4);
    assert_eq!(after[2].task.title, "Process monitor (renamed)");
    assert_eq!(after[2].stage_since, before[2].stage_since);
    assert!(after[1].claim.is_none(), "owner none ends the claim");
    // An imported block has no known origin: it may only go back to planned.
    assert!(matches!(
        s.move_task(MoveTaskInput {
            id: "T4".into(),
            to: Stage::Review,
            reason: None
        }),
        Err(ToolError::BadMove { .. })
    ));
    s.move_task(MoveTaskInput {
        id: "T4".into(),
        to: Stage::Planned,
        reason: None,
    })
    .unwrap();
}

#[test]
fn import_needs_a_registered_project_and_a_valid_board() {
    let dir = TempDir::new();
    let s = SqliteStore::open_in_memory().unwrap();
    let b = board::parse(BOARD).unwrap();
    assert!(s.import_board("kiln", &b).is_err());
    assert!(s.export_board("kiln").is_err());
    s.register_project("kiln", "/k", "").unwrap();
    std::fs::create_dir_all(dir.0.join(".hive")).unwrap();
    let bad = dir.0.join(".hive/board.md");
    std::fs::write(&bad, "# Board: kiln\n## T1: a\n- status: doing\n").unwrap();
    let e = s.import_board_once("kiln", &dir.0).unwrap_err();
    assert!(format!("{e:#}").contains("line 3"), "{e:#}");
    assert!(
        bad.exists(),
        "a board that doesn't parse is left where it is"
    );
    let empty = TempDir::new();
    assert!(s.import_board_once("kiln", &empty.0).unwrap().is_none());
}

#[test]
fn events_jsonl_imports_once_and_reports_bad_lines() {
    let dir = TempDir::new();
    let path = dir.0.join("events.jsonl");
    let lines = [
        r#"{"ts":"2026-12-20T15:37:58Z","project":"kiln","kind":"session.start","session":"s1","data":{"source":"startup","model":"claude-opus-5-5"}}"#,
        r#"{"ts":"2026-12-20T15:37:59Z","project":"kiln","kind":"agent.start","task":"T3","agent":"implementer","level":"senior","session":"s1","branch":"t3","data":{"role":"implementer","model":"sonnet","id":"a1"}}"#,
        "",
        "not json",
        r#"{"ts":"2026-12-20T15:38:00Z","project":"kiln","kind":"task.stage","data":{"from":"building","to":"review"}}"#,
        r#"{"ts":"2026-12-20T15:38:01Z","project":"kiln","kind":"gate.run","session":"s1","branch":"main","data":{"result":"pass","attempt":1,"max":3,"seconds":12}}"#,
    ];
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let s = store();
    let r = s.import_events_file(&path).unwrap();
    assert_eq!((r.imported, r.duplicates), (3, 0));
    assert_eq!(r.rejected.len(), 2);
    assert!(r.rejected[0].starts_with("line 4:"), "{:?}", r.rejected);
    assert!(r.rejected[1].starts_with("line 5:"), "{:?}", r.rejected);

    let again = s.import_events_file(&path).unwrap();
    assert_eq!(
        again,
        EventImport {
            imported: 0,
            duplicates: 3,
            rejected: again.rejected.clone()
        }
    );
    let stored = s.events_after("kiln", 0, 100).unwrap();
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[0].data["source"], "startup");
    // History only: an old agent.start doesn't make a running agent.
    assert!(s.project("kiln").unwrap().unwrap().agents.is_empty());
    assert!(path.exists(), "the file is left alone");
}

/// A hook gave up on hived (slow) and wrote the event to the file, but hived stored it anyway:
/// the import must not store it twice, whatever the field or key order in the line.
#[test]
fn events_jsonl_skips_events_hived_already_accepted() {
    let dir = TempDir::new();
    let path = dir.0.join("events.jsonl");
    let posted = r#"{"ts":"2026-12-20T15:38:01Z","project":"kiln","kind":"gate.run","task":"T3","session":"s1","branch":"t3","data":{"result":"fail","attempt":2,"max":3,"seconds":7}}"#;
    let s = store();
    s.append_event(&serde_json::from_str(posted).unwrap())
        .unwrap();
    // The same event as the file fallback wrote it: other field and key order.
    let same = r#"{"kind":"gate.run","project":"kiln","ts":"2026-12-20T15:38:01Z","branch":"t3","session":"s1","task":"T3","data":{"seconds":7,"max":3,"attempt":2,"result":"fail"}}"#;
    // A different event in the same second (next attempt) is kept.
    let next = r#"{"ts":"2026-12-20T15:38:01Z","project":"kiln","kind":"gate.run","task":"T3","session":"s1","branch":"t3","data":{"result":"fail","attempt":3,"max":3,"seconds":7}}"#;
    std::fs::write(&path, format!("{same}\n{next}\n")).unwrap();
    let r = s.import_events_file(&path).unwrap();
    assert_eq!((r.imported, r.duplicates), (1, 1), "{r:?}");
    assert!(r.rejected.is_empty());
    let attempts: Vec<_> = s
        .events_after("kiln", 0, 10)
        .unwrap()
        .into_iter()
        .map(|e| e.data["attempt"].clone())
        .collect();
    assert_eq!(attempts, [2, 3]);
}
