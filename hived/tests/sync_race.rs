//! Several syncers on one project at once (one per `hived` process, each with its own
//! connection), while tools change the board: the file never breaks, no change is lost, and
//! nobody rewrites a file that is already right.

use hived::board;
use hived::model::{Level, Stage};
use hived::store::SqliteStore;
use hived::tools::{ClaimTaskInput, HiveTools, ListTasksInput, MoveTaskInput};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

const SYNCERS: usize = 4;
const TASKS: usize = 8;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(dir: &std::path::Path) -> SqliteStore {
    SqliteStore::open(&dir.join("hive.db"))
        .unwrap()
        .with_project("kiln")
}

fn board_text() -> String {
    let mut b = String::from("# Board: kiln\n\n## Rules\n- keep it simple\n");
    for i in 1..=TASKS {
        let _ = write!(
            b,
            "\n## T{i}: Task {i}\n- status: planned\n- depends: none\n- owner: none\n\
             - files: t{i}/**\n- spec: s\n- done-when:\n  - [ ] item {i}\n"
        );
    }
    b
}

#[test]
fn concurrent_syncers_agree_and_lose_nothing() {
    let dir = std::env::temp_dir().join(format!("hived-sync-race-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".hive")).unwrap();
    let dir = TempDir(dir);
    let path = dir.0.join(".hive/board.md");
    std::fs::write(&path, board_text()).unwrap();
    open(&dir.0)
        .register_project("kiln", &dir.0.to_string_lossy(), "")
        .unwrap();

    let start = Arc::new(Barrier::new(SYNCERS + 1));
    let stop = Arc::new(AtomicBool::new(false));
    let imports = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(AtomicUsize::new(0));
    let syncers: Vec<_> = (0..SYNCERS)
        .map(|_| {
            let (d, p) = (dir.0.clone(), path.clone());
            let (start, stop) = (start.clone(), stop.clone());
            let (imports, writes) = (imports.clone(), writes.clone());
            std::thread::spawn(move || {
                let s = open(&d);
                start.wait();
                while !stop.load(Ordering::SeqCst) {
                    let r = s.sync_board("kiln", &p).unwrap();
                    assert_eq!(r.error, None, "the file never reads half-written");
                    imports.fetch_add(r.imported as usize, Ordering::SeqCst);
                    writes.fetch_add(r.written as usize, Ordering::SeqCst);
                }
            })
        })
        .collect();

    // The tools, in another process: claim each task and move it on, as soon as it exists.
    let tools = open(&dir.0);
    start.wait();
    let mut changes = 0;
    for i in 1..=TASKS {
        let id = format!("T{i}");
        loop {
            match tools.claim_task(ClaimTaskInput {
                id: id.clone(),
                agent: "implementer".into(),
                level: Level::Senior,
                branch: format!("wt/t{i}"),
            }) {
                Ok(_) => break,
                Err(_) => std::thread::yield_now(), // not imported yet
            }
        }
        tools
            .move_task(MoveTaskInput {
                id,
                to: Stage::Verifying,
                reason: None,
            })
            .unwrap();
        changes += 2;
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    stop.store(true, Ordering::SeqCst);
    for t in syncers {
        t.join().unwrap();
    }

    assert_eq!(imports.load(Ordering::SeqCst), 1, "imported exactly once");
    let writes = writes.load(Ordering::SeqCst);
    assert!(
        writes <= changes,
        "{writes} writes for {changes} changes: syncers fought over the file"
    );

    // The file holds every change, and every syncer agrees there is nothing left to do.
    let text = std::fs::read_to_string(&path).unwrap();
    let b = board::parse(&text).unwrap();
    assert_eq!(b.rules, ["keep it simple"]);
    assert_eq!(b.tasks.len(), TASKS);
    for (i, t) in b.tasks.iter().enumerate() {
        assert_eq!(t.stage, Stage::Verifying, "{}", t.id);
        assert_eq!(t.owner.as_deref(), Some(format!("wt/t{}", i + 1).as_str()));
    }
    for _ in 0..SYNCERS {
        assert!(open(&dir.0).sync_board("kiln", &path).unwrap().is_empty());
    }
    let listed = tools.list_tasks(ListTasksInput::default()).unwrap();
    assert!(listed.iter().all(|t| t.claim.is_some()), "no claim undone");
    assert!(
        std::fs::read_dir(dir.0.join(".hive")).unwrap().count() == 1,
        "no temporary files left behind"
    );
}

#[test]
fn a_file_edit_is_merged_once_however_many_syncers_see_it() {
    let dir = std::env::temp_dir().join(format!("hived-sync-race-edit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".hive")).unwrap();
    let dir = TempDir(dir);
    let path = dir.0.join(".hive/board.md");
    std::fs::write(&path, board_text()).unwrap();
    let s = open(&dir.0);
    s.register_project("kiln", &dir.0.to_string_lossy(), "")
        .unwrap();
    s.sync_board("kiln", &path).unwrap();

    std::fs::write(
        &path,
        format!(
            "{}\n## T99: Late addition\n- status: planned\n- spec: s\n",
            board_text()
        ),
    )
    .unwrap();
    let start = Arc::new(Barrier::new(SYNCERS));
    let added: Vec<Vec<String>> = (0..SYNCERS)
        .map(|_| {
            let (d, p, start) = (dir.0.clone(), path.clone(), start.clone());
            std::thread::spawn(move || {
                let s = open(&d);
                start.wait();
                s.sync_board("kiln", &p).unwrap().added
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect();
    assert_eq!(
        added.concat(),
        ["T99"],
        "one syncer merged it, the rest saw it done"
    );
    assert_eq!(
        s.list_tasks(ListTasksInput::default()).unwrap().len(),
        TASKS + 1
    );
}
