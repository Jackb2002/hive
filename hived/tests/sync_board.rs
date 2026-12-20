//! Board sync rounds (`SqliteStore::sync_board`) between a database file and a board file in a
//! temporary folder.

use hived::board;
use hived::model::{Level, Stage};
use hived::store::{SqliteStore, SyncReport};
use hived::tools::{ClaimTaskInput, HiveTools, ListTasksInput, MoveTaskInput, TaskView};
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
            "hived-sync-board-{}-{}",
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

    fn read(&self) -> String {
        std::fs::read_to_string(self.board()).unwrap()
    }

    fn write(&self, text: &str) {
        std::fs::write(self.board(), text).unwrap();
    }

    fn sync(&self, s: &SqliteStore) -> SyncReport {
        s.sync_board("kiln", &self.board()).unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const BOARD: &str = "\
# Board: kiln

## Rules
- Only T3 may change `Cargo.toml`.

## T1: Core
- status: done
- depends: none
- owner: none
- files: crates/core/**
- spec: docs/core.md
- done-when:
  - [x] compiles

## T2: App shell
- status: planned
- depends: T1
- owner: none
- files: crates/app/**
- spec: docs/app.md
- done-when:
  - [ ] window opens
  - [ ] Manual check: the menu lists the tool

## Notes
Kept by hand; hived doesn't read this.
";

fn tasks(s: &SqliteStore) -> Vec<TaskView> {
    s.list_tasks(ListTasksInput::default()).unwrap()
}

fn mv(s: &SqliteStore, id: &str, to: Stage) {
    s.move_task(MoveTaskInput {
        id: id.into(),
        to,
        reason: None,
    })
    .unwrap();
}

fn claim(s: &SqliteStore, id: &str) {
    s.claim_task(ClaimTaskInput {
        id: id.into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: format!("wt/{id}"),
    })
    .unwrap();
}

#[test]
fn first_sync_imports_and_leaves_a_canonical_file_alone() {
    let p = Project::new(BOARD);
    let s = p.store();
    let r = p.sync(&s);
    assert!(r.imported);
    assert_eq!(r.added, ["T1", "T2"]);
    assert!(!r.written, "the file already reads as hived's board");
    assert_eq!(tasks(&s).len(), 2);
    assert_eq!(tasks(&s)[0].task.stage, Stage::Done);

    let mtime = std::fs::metadata(p.board()).unwrap().modified().unwrap();
    for _ in 0..3 {
        assert!(p.sync(&s).is_empty(), "nothing changed, nothing to do");
    }
    assert_eq!(p.read(), BOARD);
    assert_eq!(
        std::fs::metadata(p.board()).unwrap().modified().unwrap(),
        mtime,
        "an unchanged board is never rewritten"
    );
}

#[test]
fn a_task_added_to_the_file_appears_in_list_tasks() {
    let p = Project::new(BOARD);
    let s = p.store();
    p.sync(&s);
    p.write(&format!(
        "{BOARD}\n## T3: Process monitor\n- status: planned\n- depends: T1\n- owner: none\n\
         - files: crates/procmon/**\n- spec: docs/procmon.md\n- done-when:\n  - [ ] lists processes\n"
    ));
    let r = p.sync(&s);
    assert!(!r.imported);
    assert_eq!(r.added, ["T3"]);
    let t = tasks(&s);
    assert_eq!(t.len(), 3);
    assert_eq!(t[2].task.title, "Process monitor");
    assert_eq!(t[2].task.stage, Stage::Planned);
    assert!(t[2].ready, "T1 is done and nothing overlaps");
    // Already in canonical form (the Notes section stays after T2, where it is): not rewritten.
    assert!(!r.written);
    let text = p.read();
    assert!(text.find("## Notes").unwrap() < text.find("## T3").unwrap());
    assert!(p.sync(&s).is_empty());

    // Written in a looser form, it is merged and then rewritten canonically.
    p.write(&format!(
        "{BOARD}\n## T4: Settings\n- status: backlog\n- spec: docs/settings.md\n"
    ));
    let r = p.sync(&s);
    assert_eq!((r.added, r.written), (vec!["T4".to_string()], true));
    assert_eq!(tasks(&s)[3].task.stage, Stage::Backlog);
    assert!(
        p.read()
            .contains("## T4: Settings\n- status: backlog\n- depends: none\n")
    );
    assert!(
        p.read().contains("## T3: Process monitor"),
        "T3 kept though the edit lacked it"
    );
}

#[test]
fn move_task_and_claims_show_up_in_the_file() {
    let p = Project::new(BOARD);
    let s = p.store();
    p.sync(&s);
    s.claim_task(ClaimTaskInput {
        id: "T2".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "wt/app-shell".into(),
    })
    .unwrap();
    mv(&s, "T2", Stage::Verifying);
    let r = p.sync(&s);
    assert!(r.written && r.added.is_empty() && r.updated.is_empty());
    let text = p.read();
    let b = board::parse(&text).unwrap();
    assert_eq!(b.tasks[1].stage, Stage::Verifying);
    assert_eq!(b.tasks[1].owner.as_deref(), Some("wt/app-shell"));
    assert_eq!(b.rules, ["Only T3 may change `Cargo.toml`."]);
    assert!(text.ends_with("## Notes\nKept by hand; hived doesn't read this.\n"));
    assert!(p.sync(&s).is_empty());
}

#[test]
fn the_file_owns_definitions_and_hived_owns_state() {
    let p = Project::new(BOARD);
    let s = p.store();
    p.sync(&s);
    claim(&s, "T2");
    // Someone edits the old text: retitles T2, changes its files, and sets its status back.
    p.write(
        &BOARD
            .replace("## T2: App shell", "## T2: App window")
            .replace("crates/app/**", "crates/app/**, assets/**"),
    );
    let r = p.sync(&s);
    assert_eq!(r.updated, ["T2"]);
    assert!(r.written, "the stage is hived's, so the file is corrected");
    let t2 = &tasks(&s)[1].task;
    assert_eq!(t2.title, "App window");
    assert_eq!(t2.files, ["crates/app/**", "assets/**"]);
    assert_eq!(t2.stage, Stage::Building);
    let b = board::parse(&p.read()).unwrap();
    assert_eq!(
        (b.tasks[1].title.as_str(), b.tasks[1].stage),
        ("App window", Stage::Building)
    );
}

#[test]
fn a_tick_in_the_file_sticks() {
    let p = Project::new(BOARD);
    let s = p.store();
    p.sync(&s);
    p.write(&BOARD.replace(
        "  - [ ] Manual check: the menu lists the tool",
        "  - [x] Manual check: the menu lists the tool",
    ));
    assert_eq!(p.sync(&s).updated, ["T2"]);
    let t2 = &tasks(&s)[1].task;
    assert!(t2.done_when[1].done && !t2.done_when[0].done);
    assert_eq!(t2.manual_open(), 0);

    // A later write-back from hived keeps it ticked.
    claim(&s, "T2");
    assert!(p.sync(&s).written);
    let b = board::parse(&p.read()).unwrap();
    assert!(b.tasks[1].done_when[1].done);

    // An edit that loses the tick (an old copy pasted back) doesn't undo it: ticks are OR-ed.
    p.write(&BOARD.replace("## T2: App shell", "## T2: App shell window"));
    p.sync(&s);
    assert!(tasks(&s)[1].task.done_when[1].done);
    assert!(board::parse(&p.read()).unwrap().tasks[1].done_when[1].done);
}

#[test]
fn tasks_missing_from_the_file_are_kept_and_written_back() {
    let p = Project::new(BOARD);
    let s = p.store();
    p.sync(&s);
    let without_t2 = &BOARD[..BOARD.find("## T2").unwrap()];
    p.write(without_t2);
    let r = p.sync(&s);
    assert_eq!(r.missing, ["T2"]);
    assert_eq!(tasks(&s).len(), 2, "never deleted");
    assert!(r.written);
    assert_eq!(board::parse(&p.read()).unwrap().tasks.len(), 2);
}

#[test]
fn a_broken_file_is_skipped_until_it_parses() {
    let p = Project::new(BOARD);
    let s = p.store();
    p.sync(&s);
    let broken = BOARD.replace("- status: planned", "- status: doing");
    p.write(&broken);
    let r = p.sync(&s);
    assert!(r.error.as_deref().unwrap().contains("doing"), "{r:?}");
    assert!(!r.written);
    // hived changes meanwhile don't overwrite the person's half-done edit.
    claim(&s, "T2");
    assert!(p.sync(&s).error.is_some());
    assert_eq!(p.read(), broken);
    assert_eq!(tasks(&s)[1].task.stage, Stage::Building);

    // Fixed: merged, and hived's stage written back.
    p.write(&BOARD.replace("## T2: App shell", "## T2: App shell (fixed)"));
    let r = p.sync(&s);
    assert_eq!(
        (r.error, r.updated, r.written),
        (None, vec!["T2".to_string()], true)
    );
    let b = board::parse(&p.read()).unwrap();
    assert_eq!(b.tasks[1].stage, Stage::Building);
    assert_eq!(b.tasks[1].title, "App shell (fixed)");
}

#[test]
fn a_broken_file_on_first_sync_imports_nothing() {
    let p = Project::new("# Board: kiln\n## T1: a\n- status: doing\n");
    let s = p.store();
    assert!(p.sync(&s).error.is_some());
    assert!(tasks(&s).is_empty());
}

#[test]
fn no_file_means_nothing_to_do() {
    let p = Project::new(BOARD);
    let s = p.store();
    p.sync(&s);
    std::fs::remove_file(p.board()).unwrap();
    claim(&s, "T2");
    assert!(p.sync(&s).is_empty());
    assert!(!p.board().exists(), "hived doesn't create a board file");
}

#[test]
fn a_resync_never_undoes_a_claim() {
    // F5: a second import used to end claims made after the first.
    let p = Project::new(BOARD);
    let (a, b) = (p.store(), p.store());
    p.sync(&a);
    a.claim_task(ClaimTaskInput {
        id: "T2".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "wt/app-shell".into(),
    })
    .unwrap();
    // Another process's first round, on the original file: the board says `owner: none`.
    p.write(BOARD);
    b.sync_board("kiln", &p.board()).unwrap();
    let t2 = &tasks(&a)[1];
    assert_eq!(t2.task.stage, Stage::Building);
    assert_eq!(t2.claim.as_ref().unwrap().branch, "wt/app-shell");
}

#[test]
fn an_unregistered_project_is_an_error() {
    let p = Project::new(BOARD);
    let s = p.store();
    assert!(s.sync_board("other", &p.board()).is_err());
}
