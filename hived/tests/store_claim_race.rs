//! Atomic claims: many claimers at once, each with its own connection to one database file
//! (as separate `hived --mcp` processes would be), and exactly one wins.

use hived::board;
use hived::model::{Level, Stage};
use hived::store::SqliteStore;
use hived::tools::{ClaimTaskInput, HiveTools, ListTasksInput, TaskView, ToolError, ToolResult};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

const CLAIMERS: usize = 12;

struct TempDb(PathBuf);

impl TempDb {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "hived-store-race-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = TempDb(dir);
        let s = db.open("setup");
        s.register_project("kiln", "/k", "").unwrap();
        let b = board::parse(
            "# Board: kiln\n\n\
             ## T1: Contested\n- status: planned\n- files: a/**\n\n\
             ## T2: Shares files with T3\n- status: planned\n- files: shared/**\n\n\
             ## T3: Shares files with T2\n- status: planned\n- files: shared/x.rs\n",
        )
        .unwrap();
        s.import_board("kiln", &b).unwrap();
        db
    }

    fn open(&self, session: &str) -> SqliteStore {
        SqliteStore::open(&self.0.join("hive.db"))
            .unwrap()
            .with_project("kiln")
            .with_session(session)
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn claim(s: &SqliteStore, id: &str, i: usize) -> ToolResult<TaskView> {
    s.claim_task(ClaimTaskInput {
        id: id.into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: format!("wt/claimer-{i}"),
    })
}

/// Runs `CLAIMERS` threads, each with its own store, released together by a barrier.
fn race(
    db: &TempDb,
    pick: impl Fn(usize) -> &'static str + Sync,
) -> Vec<(usize, ToolResult<TaskView>)> {
    let barrier = Barrier::new(CLAIMERS);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..CLAIMERS)
            .map(|i| {
                let (barrier, pick) = (&barrier, &pick);
                scope.spawn(move || {
                    let s = db.open(&format!("s{i}"));
                    barrier.wait();
                    (i, claim(&s, pick(i), i))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    })
}

#[test]
fn exactly_one_of_many_claimers_wins() {
    let db = TempDb::new();
    let results = race(&db, |_| "T1");
    let winners: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).collect();
    assert_eq!(winners.len(), 1, "{results:?}");
    let winner = winners[0].0;
    for (i, r) in &results {
        if *i != winner {
            match r {
                Err(ToolError::AlreadyClaimed { branch, .. }) => {
                    assert_eq!(branch, &format!("wt/claimer-{winner}"))
                }
                other => panic!("claimer {i}: {other:?}"),
            }
        }
    }
    let s = db.open("check");
    let t1 = &s.list_tasks(ListTasksInput::default()).unwrap()[0];
    assert_eq!(t1.task.stage, Stage::Building);
    assert_eq!(
        t1.claim.as_ref().unwrap().branch,
        format!("wt/claimer-{winner}")
    );
    // One claim, one task.claim event.
    let claims = hived::http::Store::events_after(&s, "kiln", 0, 1000)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == hived::event::EventKind::TaskClaim)
        .count();
    assert_eq!(claims, 1);
}

#[test]
fn overlapping_tasks_claimed_at_once_only_one_starts() {
    let db = TempDb::new();
    let results = race(&db, |i| if i % 2 == 0 { "T2" } else { "T3" });
    let winners: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).collect();
    assert_eq!(winners.len(), 1, "{results:?}");
    for (_, r) in &results {
        assert!(
            matches!(
                r,
                Ok(_) | Err(ToolError::AlreadyClaimed { .. } | ToolError::FilesOverlap { .. })
            ),
            "{r:?}"
        );
    }
}

#[test]
fn threads_sharing_one_store_also_get_one_winner() {
    let db = TempDb::new();
    let s = Arc::new(db.open("shared"));
    let barrier = Arc::new(Barrier::new(CLAIMERS));
    let handles: Vec<_> = (0..CLAIMERS)
        .map(|i| {
            let (s, barrier) = (s.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                claim(&s, "T1", i).is_ok()
            })
        })
        .collect();
    let wins = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|w| *w)
        .count();
    assert_eq!(wins, 1);
}
