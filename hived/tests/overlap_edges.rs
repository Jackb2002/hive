//! T25 edge cases beyond `overlap.rs`: racing claims (threads, and two stores on one database),
//! tasks moved back into running stages, dependencies, what each read answers per stage, the
//! setting changed between calls, a failing hive.toml, and the JSON when nothing overlaps.
//! Projects are temp git repos, databases are in memory or in a temp folder, and nothing
//! touches `~/.hive`, port 7473 or the main checkout.

use hived::board;
use hived::http;
use hived::model::{Level, Stage};
use hived::store::SqliteStore;
use hived::tools::{
    AddTaskInput, ClaimTaskInput, EditTaskInput, HiveTools, ListTasksInput, Listed, MoveTaskInput,
    Overlap, TaskIdInput, TaskView, ToolError,
};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";

const BOARD: &str = "\
# Board: kiln

## T1: Core
- status: planned
- files: core/**

## T2: Overlaps T1
- status: planned
- files: core/api.rs

## T3: Free
- status: planned
- files: free/**

## T4: Lock
- status: planned
- files: Cargo.lock

## T5: Manifest
- status: planned
- files: app/Cargo.toml

## T6: Waits for T1
- status: planned
- depends: T1
- files: core/x.rs

## T7: Other
- status: planned
- files: other/**
";

/// One task in each stage, all on `core/…`, so every pair meets by files.
const STAGES: &str = "\
# Board: kiln

## T1: Building
- status: building
- files: core/**

## T2: Verifying
- status: verifying
- files: core/api.rs

## T3: In review
- status: review
- files: core/x.rs

## T4: Asked
- status: needs-you
- files: core/y.rs

## T5: Stuck
- status: blocked
- files: core/z.rs

## T6: Planned
- status: planned
- files: core/w.rs

## T7: Backlog
- status: backlog
- files: core/v.rs

## T8: Finished
- status: done
- files: core/**
";

const REFUSE: &str = "[project]\nname = \"kiln\"\nserial_files = \"app/Cargo.toml, Cargo.lock\"\n";

fn rebase() -> String {
    format!("{REFUSE}\n[organiser]\noverlap = \"rebase\"\n")
}

struct Project {
    dir: PathBuf,
    root: PathBuf,
    store: Arc<SqliteStore>,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("hived-edges-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn project_with(tag: &str, toml: Option<&str>, board_text: &str) -> Project {
    let dir = temp(tag);
    let root = dir.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    if let Some(t) = toml {
        std::fs::write(root.join("hive.toml"), t).unwrap();
    }
    let store = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s-test");
    store
        .register_project("kiln", &root.to_string_lossy(), toml.unwrap_or(""))
        .unwrap();
    store
        .import_board("kiln", &board::parse(board_text).unwrap())
        .unwrap();
    Project {
        dir,
        root,
        store: Arc::new(store),
    }
}

fn project(tag: &str, toml: Option<&str>) -> Project {
    project_with(tag, toml, BOARD)
}

fn claim_input(id: &str) -> ClaimTaskInput {
    ClaimTaskInput {
        id: id.into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: format!("wt/{id}"),
    }
}

impl Project {
    fn set(&self, toml: &str) {
        std::fs::write(self.root.join("hive.toml"), toml).unwrap();
    }

    fn claim(&self, id: &str) -> Result<TaskView, ToolError> {
        self.store.claim_task(claim_input(id))
    }

    fn mv(&self, id: &str, to: Stage) -> Result<TaskView, ToolError> {
        self.store.move_task(MoveTaskInput {
            id: id.into(),
            to,
            reason: None,
        })
    }

    fn edit(
        &self,
        id: &str,
        files: Option<&[&str]>,
        depends: Option<&[&str]>,
    ) -> Result<TaskView, ToolError> {
        self.store.edit_task(EditTaskInput {
            id: id.into(),
            title: None,
            spec: None,
            files: files.map(|f| f.iter().map(|s| s.to_string()).collect()),
            done_when: None,
            depends: depends.map(|d| d.iter().map(|s| s.to_string()).collect()),
            role: None,
        })
    }

    fn list(&self, stage: Option<Stage>) -> Vec<TaskView> {
        self.store.list_tasks(ListTasksInput { stage }).unwrap()
    }

    fn ready(&self) -> Vec<String> {
        self.store
            .next_ready()
            .unwrap()
            .into_iter()
            .map(|v| v.task.id)
            .collect()
    }

    /// `HiveTools::overlaps` (the same name is on `hived::http::Store` for the project route).
    fn overlaps(&self) -> hived::tools::Overlaps {
        HiveTools::overlaps(&*self.store).unwrap()
    }

    fn running(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .list(None)
            .into_iter()
            .filter(|v| {
                matches!(
                    v.task.stage,
                    Stage::Building | Stage::Verifying | Stage::Review
                )
            })
            .map(|v| v.task.id)
            .collect();
        ids.sort();
        ids
    }
}

fn overlap(task: &str, files: &[&str]) -> Overlap {
    Overlap {
        task: task.into(),
        files: files.iter().map(|f| f.to_string()).collect(),
    }
}

/// Every id in `ids` claimed by `per` threads at once. Returns the ids whose claim succeeded.
fn race(store: &SqliteStore, ids: &[&str], per: usize) -> Vec<String> {
    let barrier = Barrier::new(ids.len() * per);
    let wins = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for id in ids {
            for _ in 0..per {
                let (barrier, wins) = (&barrier, &wins);
                let id = *id;
                s.spawn(move || {
                    barrier.wait();
                    if HiveTools::claim_task(store, claim_input(id)).is_ok() {
                        wins.lock().unwrap().push(id.to_string());
                    }
                });
            }
        }
    });
    let mut wins = wins.into_inner().unwrap();
    wins.sort();
    wins
}

// ---- racing claims -------------------------------------------------------------------------

#[test]
fn racing_claims_on_overlapping_files_under_refuse_admit_one() {
    for round in 0..10 {
        let p = project(&format!("race-refuse-{round}"), Some(REFUSE));
        let wins = race(&p.store, &["T1", "T2"], 3);
        assert_eq!(wins.len(), 1, "round {round}: {wins:?}");
        assert_eq!(p.running().len(), 1);
    }
}

#[test]
fn racing_claims_on_overlapping_files_under_rebase_admit_both_once() {
    for round in 0..5 {
        let p = project(&format!("race-rebase-{round}"), Some(&rebase()));
        let wins = race(&p.store, &["T1", "T2"], 3);
        assert_eq!(wins, ["T1", "T2"], "round {round}");
        assert_eq!(p.running(), ["T1", "T2"]);
        let listed = p.overlaps();
        assert_eq!(listed["T1"], [overlap("T2", &["core/api.rs"])]);
        assert_eq!(listed["T2"], [overlap("T1", &["core/**"])]);
    }
}

#[test]
fn racing_claims_on_serial_files_admit_one_under_both_settings() {
    for (tag, toml) in [
        ("serial-refuse", REFUSE.to_string()),
        ("serial-rebase", rebase()),
    ] {
        for round in 0..10 {
            let p = project(&format!("{tag}-{round}"), Some(&toml));
            let wins = race(&p.store, &["T4", "T5"], 3);
            assert_eq!(wins.len(), 1, "{tag} round {round}: {wins:?}");
        }
    }
}

#[test]
fn two_stores_on_one_database_keep_serial_files_apart() {
    // An older hived still running beside the new one: two processes' stores on one file.
    for round in 0..5 {
        let dir = temp(&format!("two-stores-{round}"));
        let root = dir.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("hive.toml"), rebase()).unwrap();
        let db = dir.join("hive.db");
        {
            let s = SqliteStore::open(&db).unwrap().with_project("kiln");
            s.register_project("kiln", &root.to_string_lossy(), &rebase())
                .unwrap();
            s.import_board("kiln", &board::parse(BOARD).unwrap())
                .unwrap();
        }
        let a = SqliteStore::open(&db).unwrap().with_project("kiln");
        let b = SqliteStore::open(&db).unwrap().with_project("kiln");
        let barrier = Barrier::new(2);
        let (ra, rb) = std::thread::scope(|s| {
            let ha = s.spawn(|| {
                barrier.wait();
                HiveTools::claim_task(&a, claim_input("T4")).is_ok()
            });
            let hb = s.spawn(|| {
                barrier.wait();
                HiveTools::claim_task(&b, claim_input("T5")).is_ok()
            });
            (ha.join().unwrap(), hb.join().unwrap())
        });
        assert!(ra ^ rb, "round {round}: T4 {ra}, T5 {rb}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_setting_flipped_during_claims_never_admits_two_serial_tasks() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for round in 0..4 {
        let q = project(&format!("flip-{round}"), Some(REFUSE));
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            // Written the way hived saves settings: a temp file renamed over hive.toml, so a
            // reader sees either version whole.
            s.spawn(|| {
                let mut n = 0;
                while !stop.load(Ordering::Relaxed) {
                    let text = if n % 2 == 0 {
                        rebase()
                    } else {
                        REFUSE.to_string()
                    };
                    let tmp = q.root.join(".hive.toml.flip");
                    std::fs::write(&tmp, text).unwrap();
                    std::fs::rename(&tmp, q.root.join("hive.toml")).unwrap();
                    n += 1;
                    std::thread::sleep(Duration::from_micros(200));
                }
            });
            let wins = race(&q.store, &["T4", "T5"], 2);
            stop.store(true, Ordering::Relaxed);
            assert_eq!(wins.len(), 1, "round {round}: {wins:?}");
        });
    }
}

// ---- tasks moved back into a running stage --------------------------------------------------

#[test]
fn a_blocked_claimed_task_keeps_its_serial_files() {
    let p = project("back-blocked-serial", Some(&rebase()));
    p.claim("T5").unwrap();
    p.mv("T5", Stage::Blocked).unwrap();
    // Blocked, but still claimed: the partner may not start, so the two can never both run.
    let e = p.claim("T4").unwrap_err();
    assert!(matches!(e, ToolError::SerialFiles { .. }), "{e}");
    p.mv("T5", Stage::Building).unwrap();
    assert_eq!(p.running(), ["T5"]);
}

#[test]
fn a_blocked_task_back_to_building_still_joins_an_overlap_under_refuse() {
    // Pins behaviour from before T25, not a wish: plain file overlaps only count tasks in
    // building, verifying or review, so a blocked task's partner can start, and moving the
    // blocked one back isn't checked.
    let p = project("back-blocked-refuse", Some(REFUSE));
    p.claim("T2").unwrap();
    p.mv("T2", Stage::Blocked).unwrap();
    p.claim("T1").unwrap();
    p.mv("T2", Stage::Building).unwrap();
    assert_eq!(p.running(), ["T1", "T2"]);
}

#[test]
fn a_claimed_task_in_needs_you_keeps_its_serial_files() {
    let p = project("back-needs-serial", Some(&rebase()));
    p.claim("T5").unwrap();
    p.mv("T5", Stage::Verifying).unwrap();
    p.mv("T5", Stage::NeedsYou).unwrap();
    let e = p.claim("T4").unwrap_err();
    assert!(matches!(e, ToolError::SerialFiles { .. }), "{e}");
    // The send-back after a merge is never stranded.
    p.mv("T5", Stage::Building).unwrap();
    assert_eq!(p.running(), ["T5"]);
}

#[test]
fn a_task_still_in_review_keeps_its_place_and_a_partner_stays_refused() {
    let p = project("review-keeps", Some(&rebase()));
    p.claim("T5").unwrap();
    p.mv("T5", Stage::Verifying).unwrap();
    p.mv("T5", Stage::Review).unwrap();
    let e = p.claim("T4").unwrap_err();
    assert!(matches!(e, ToolError::SerialFiles { .. }), "{e}");
    p.mv("T5", Stage::Building).unwrap();
    assert_eq!(p.running(), ["T5"]);
}

#[test]
fn a_released_task_is_not_running_until_it_is_claimed_again() {
    let p = project("release-serial", Some(&rebase()));
    p.claim("T5").unwrap();
    p.store
        .release_task(TaskIdInput { id: "T5".into() })
        .unwrap();
    p.claim("T4").unwrap();
    // T5 is planned again: claiming it is refused beside T4, not silently allowed.
    assert!(matches!(p.claim("T5"), Err(ToolError::SerialFiles { .. })));
    assert_eq!(p.running(), ["T4"]);
}

// ---- dependencies -----------------------------------------------------------------------

#[test]
fn a_task_waiting_on_a_running_one_is_neither_ready_nor_listed() {
    let p = project("waits", Some(&rebase()));
    p.claim("T1").unwrap();
    assert!(!p.ready().contains(&"T6".to_string()));
    assert!(!p.overlaps().contains_key("T6"));
    assert!(matches!(p.claim("T6"), Err(ToolError::NotReady { .. })));
    // T1 done: T6 can start, with nothing running that it overlaps.
    p.mv("T1", Stage::Verifying).unwrap();
    p.mv("T1", Stage::Review).unwrap();
    p.mv("T1", Stage::Done).unwrap();
    assert!(p.ready().contains(&"T6".to_string()));
    p.claim("T6").unwrap();
    assert!(p.overlaps().is_empty());
}

#[test]
fn a_dependency_cycle_between_overlapping_tasks_is_refused() {
    let p = project("cycle", Some(&rebase()));
    p.edit("T2", None, Some(&["T1"])).unwrap();
    let r = p.edit("T1", None, Some(&["T2"]));
    assert!(r.is_err(), "T1 <-> T2 accepted: {r:?}");
    // And the board still reads.
    assert!(!p.list(None).is_empty());
}

#[test]
fn a_depends_edit_excuses_a_running_overlap_under_refuse() {
    // Pins behaviour from before T25, not a wish: tasks where one depends on the other don't
    // count as overlapping, so a `depends` edit excuses the pair, also under refuse.
    let p = project("excuse-refuse", Some(REFUSE));
    p.claim("T1").unwrap();
    p.claim("T3").unwrap();
    assert!(p.edit("T3", Some(&["core/api.rs"]), None).is_err());
    p.edit("T3", Some(&["core/api.rs"]), Some(&["T1"])).unwrap();
    assert_eq!(p.running(), ["T1", "T3"]);
}

#[test]
fn editing_a_running_task_into_a_serial_partner_is_refused_under_both_settings() {
    for (tag, toml) in [
        ("edit-serial-refuse", REFUSE.to_string()),
        ("edit-serial-rebase", rebase()),
    ] {
        let p = project(tag, Some(&toml));
        p.claim("T4").unwrap();
        p.claim("T3").unwrap();
        let e = p
            .edit("T3", Some(&["free/**", "app/Cargo.toml"]), None)
            .unwrap_err();
        assert!(matches!(e, ToolError::SerialFiles { .. }), "{tag}: {e}");
        assert_eq!(
            p.list(None)
                .iter()
                .find(|v| v.task.id == "T3")
                .unwrap()
                .task
                .files,
            ["free/**"]
        );
    }
}

// ---- what each read answers, per stage -------------------------------------------------

#[test]
fn under_rebase_each_read_answers_by_stage() {
    let p = project_with("stages-rebase", Some(&rebase()), STAGES);
    let listed = p.overlaps();
    assert_eq!(
        listed.keys().cloned().collect::<Vec<_>>(),
        ["T1", "T2", "T3", "T6"],
        "{listed:?}"
    );
    assert_eq!(
        listed["T1"],
        [
            overlap("T2", &["core/api.rs"]),
            overlap("T3", &["core/x.rs"])
        ]
    );
    assert_eq!(listed["T2"], [overlap("T1", &["core/**"])]);
    assert_eq!(listed["T3"], [overlap("T1", &["core/**"])]);
    // `core/w.rs` meets only the building task's `core/**`.
    assert_eq!(listed["T6"], [overlap("T1", &["core/**"])]);
    // Not running and not startable: nothing to warn about.
    for id in ["T4", "T5", "T7", "T8"] {
        assert!(!listed.contains_key(id), "{id}: {listed:?}");
    }
    assert_eq!(p.ready(), ["T6"]);
    let view = |id: &str| p.list(None).into_iter().find(|v| v.task.id == id).unwrap();
    assert!(view("T6").ready);
    assert!(!view("T1").ready && !view("T4").ready && !view("T7").ready);
    // The filtered read agrees with the unfiltered one.
    for stage in [
        Stage::Building,
        Stage::Verifying,
        Stage::Review,
        Stage::NeedsYou,
        Stage::Blocked,
        Stage::Planned,
        Stage::Backlog,
        Stage::Done,
    ] {
        let got = p.list(Some(stage));
        assert_eq!(got.len(), 1, "{stage:?}");
        assert_eq!(got[0].task.stage, stage);
        assert_eq!(got[0].ready, got[0].task.id == "T6");
    }
}

#[test]
fn under_refuse_no_read_lists_overlaps_and_planned_overlaps_are_not_ready() {
    let p = project_with("stages-refuse", Some(REFUSE), STAGES);
    assert!(p.overlaps().is_empty());
    assert!(p.ready().is_empty(), "{:?}", p.ready());
    assert!(p.list(None).iter().all(|v| !v.ready));
}

#[test]
fn list_tasks_and_the_route_agree_on_overlaps() {
    let p = project_with("agree", Some(&rebase()), STAGES);
    let mut overlaps = p.overlaps();
    let via_list: Vec<Listed> = p
        .list(None)
        .into_iter()
        .map(|v| Listed::new(v, &mut overlaps))
        .collect();
    let via_route = hived::http::Store::overlaps(&*p.store, "kiln").unwrap();
    for l in &via_list {
        let want = via_route.get(&l.view.task.id).cloned().unwrap_or_default();
        assert_eq!(l.overlaps, want, "{}", l.view.task.id);
    }
    assert!(
        overlaps.is_empty(),
        "every entry was consumed: {overlaps:?}"
    );
}

// ---- the setting, changed between calls ----------------------------------------------

#[test]
fn switching_back_to_refuse_leaves_the_running_pair_and_refuses_new_claims() {
    let p = project("switch-back", Some(&rebase()));
    p.claim("T1").unwrap();
    p.claim("T2").unwrap();
    p.set(REFUSE);
    // The running pair is not undone, and nothing is warned about any more.
    assert_eq!(p.running(), ["T1", "T2"]);
    assert!(p.overlaps().is_empty());
    // Disjoint from what runs: still allowed under refuse.
    p.claim("T7").unwrap();
    p.claim("T3").unwrap();
    p.store
        .release_task(TaskIdInput { id: "T2".into() })
        .unwrap();
    assert!(matches!(p.claim("T2"), Err(ToolError::FilesOverlap { .. })));
}

#[test]
fn a_hive_toml_that_cannot_be_read_fails_closed_to_refuse() {
    // Removed.
    let p = project("gone", Some(&rebase()));
    std::fs::remove_file(p.root.join("hive.toml")).unwrap();
    p.claim("T1").unwrap();
    assert!(p.claim("T2").is_err(), "removed file read as rebase");

    // A folder where the file should be.
    let p = project("dir", None);
    std::fs::create_dir(p.root.join("hive.toml")).unwrap();
    p.claim("T1").unwrap();
    assert!(p.claim("T2").is_err(), "folder read as rebase");

    // Bytes that aren't UTF-8, with the setting on a line of their own.
    let p = project("bad-utf8", None);
    let mut bytes = b"[organiser]\noverlap = \"rebase\"\n".to_vec();
    bytes.extend_from_slice(&[0xff, 0xfe, 0xfd]);
    std::fs::write(p.root.join("hive.toml"), bytes).unwrap();
    p.claim("T1").unwrap();
    assert!(p.claim("T2").is_err(), "non-UTF-8 file read as rebase");
}

#[test]
fn a_task_with_no_files_never_overlaps_under_either_setting() {
    for toml in [REFUSE.to_string(), rebase()] {
        let p = project("no-files", Some(&toml));
        p.claim("T1").unwrap();
        let v = p
            .store
            .add_task(AddTaskInput {
                title: "Nothing".into(),
                ..Default::default()
            })
            .unwrap();
        p.claim(&v.task.id).unwrap();
        assert!(!p.overlaps().contains_key(&v.task.id));
    }
}

// ---- JSON when nothing overlaps ---------------------------------------------------------

async fn serve(p: &Project) -> SocketAddr {
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, p.store.clone(), TOKEN.into()));
    addr
}

async fn get(addr: SocketAddr, path: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\nX-Hive-Token: {TOKEN}\r\n\r\n",
        addr.port()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn with_nothing_overlapping_the_json_has_no_overlaps_key_anywhere() {
    let p = project("json-none", Some(&rebase()));
    p.claim("T3").unwrap();
    p.claim("T4").unwrap();
    // Each answer, as the MCP tools and the route give it.
    let mut overlaps = p.overlaps();
    assert!(overlaps.is_empty());
    for v in p.list(None) {
        let listed = Listed::new(v.clone(), &mut overlaps);
        let plain = serde_json::to_value(&v).unwrap();
        assert_eq!(
            serde_json::to_value(&listed).unwrap(),
            plain,
            "{}",
            v.task.id
        );
    }
    let next: Vec<Listed> = p
        .store
        .next_ready()
        .unwrap()
        .into_iter()
        .map(|v| Listed::new(v, &mut Default::default()))
        .collect();
    assert!(!serde_json::to_string(&next).unwrap().contains("overlaps"));

    let addr = serve(&p).await;
    let (st, body) = get(addr, "/api/projects/kiln").await;
    assert_eq!(st, 200);
    assert!(!body.to_string().contains("\"overlaps\""), "{body}");
}

#[test]
fn a_listed_entry_with_overlaps_round_trips_and_an_empty_one_is_absent() {
    let p = project("json-round", Some(&rebase()));
    p.claim("T1").unwrap();
    let v = p.claim("T2").unwrap();
    let mut overlaps = p.overlaps();
    let listed = Listed::new(v, &mut overlaps);
    let json = serde_json::to_value(&listed).unwrap();
    assert_eq!(
        json["overlaps"],
        json!([{"task": "T1", "files": ["core/**"]}])
    );
    let back: Listed = serde_json::from_value(json).unwrap();
    assert_eq!(back.overlaps, [overlap("T1", &["core/**"])]);
    let t1 = p
        .list(None)
        .into_iter()
        .find(|v| v.task.id == "T1")
        .unwrap();
    let t1 = serde_json::to_value(Listed::new(t1, &mut overlaps)).unwrap();
    assert!(t1["overlaps"].as_array().unwrap().len() == 1, "{t1}");
}

// ---- odd input ----------------------------------------------------------------------------

#[test]
fn a_pattern_with_many_double_stars_is_answered_in_bounded_time() {
    // Two patterns that cannot share a path, each with 14 `**/` before its last segment.
    // Trying every split of those `**` took about 20 s, inside the store's write lock, before
    // the matcher remembered its answers. It should come in well under 5 s.
    let many = |tail: &str| format!("{}{tail}", "**/".repeat(14));
    let p = project("many-stars", Some(&rebase()));
    p.edit("T1", Some(&[many("a?").as_str()]), None).unwrap();
    p.edit("T3", Some(&[many("b?").as_str()]), None).unwrap();
    p.claim("T1").unwrap();
    let store = p.store.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let started = Instant::now();
        let r = HiveTools::claim_task(&*store, claim_input("T3")).is_ok();
        let _ = tx.send((r, started.elapsed()));
    });
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok((_, took)) => assert!(took < Duration::from_secs(5), "{took:?}"),
        Err(_) => panic!("the claim was still running after 5s"),
    }
}

#[test]
fn a_large_board_is_answered_promptly() {
    let mut board = String::from("# Board: kiln\n\n");
    for i in 1..=200 {
        board.push_str(&format!(
            "## T{i}: Task {i}\n- status: planned\n- files: dir{i}/**, shared/f{i}.rs\n\n"
        ));
    }
    let p = project_with("large", Some(&rebase()), &board);
    let start = Instant::now();
    p.claim("T1").unwrap();
    for i in 2..=60 {
        p.claim(&format!("T{i}")).unwrap();
    }
    let ready = p.ready();
    let overlaps = p.overlaps();
    // About 4 s in a debug build on a quiet PC; the room is for one running many tests at once.
    assert!(
        start.elapsed() < Duration::from_secs(60),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(p.running().len(), 60);
    assert!(ready.len() >= 140, "{}", ready.len());
    assert!(overlaps.is_empty(), "disjoint files overlap: {overlaps:?}");
}

#[test]
fn a_huge_serial_list_still_refuses_the_task_that_names_its_last_entry() {
    let entries: Vec<String> = (0..400).map(|i| format!("gen/f{i}.lock")).collect();
    let toml = format!(
        "[project]\nname = \"kiln\"\nserial_files = \"{}\"\n[organiser]\noverlap = \"rebase\"\n",
        entries.join(", ")
    );
    let p = project("huge-serial", Some(&toml));
    p.edit("T4", Some(&["gen/f399.lock"]), None).unwrap();
    p.edit("T5", Some(&["gen/f0.lock"]), None).unwrap();
    p.claim("T4").unwrap();
    let e = p.claim("T5").unwrap_err();
    assert!(
        matches!(&e, ToolError::SerialFiles { files, .. } if files.contains(&"gen/f0.lock".to_string())),
        "{e}"
    );
}

#[test]
fn an_overlap_setting_after_two_megabytes_of_comments_still_counts() {
    let mut toml = String::from("[project]\nname = \"kiln\"\n");
    for _ in 0..50_000 {
        toml.push_str("# padding padding padding padding padding padding\n");
    }
    toml.push_str("[organiser]\noverlap = \"rebase\"\n");
    assert!(toml.len() > 2_000_000);
    let p = project("big-toml", Some(&toml));
    p.claim("T1").unwrap();
    p.claim("T2").unwrap();
}

#[test]
fn an_empty_claim_or_edit_input_is_refused_not_panicked() {
    let p = project("empty-input", Some(&rebase()));
    assert!(matches!(p.claim(""), Err(ToolError::UnknownTask(_))));
    // An empty pattern is written down as given: no panic, whatever it answers.
    let _ = p.edit("T1", Some(&[""]), None);
    assert!(p.mv("T9", Stage::Building).is_err());
}

// ---- after review -------------------------------------------------------------------------

#[test]
fn a_waiting_serial_holder_blocks_every_route_until_done_or_released() {
    for toml in [REFUSE.to_string(), rebase()] {
        let p = project("holder", Some(&toml));
        p.claim("T5").unwrap();
        p.claim("T3").unwrap();
        p.mv("T5", Stage::Verifying).unwrap();
        p.mv("T5", Stage::NeedsYou).unwrap();
        // Readiness, claim and edit_task (the dashboard's start is in `overlap.rs`).
        assert!(!p.ready().contains(&"T4".to_string()), "{toml}");
        assert_eq!(
            p.claim("T4").unwrap_err().to_string(),
            "T4 touches serial files (app/Cargo.toml, Cargo.lock), and so does T5 \
             (claimed, waiting): they run one at a time, so T5 must be done or released first"
        );
        let e = p.edit("T3", Some(&["free/**", "Cargo.lock"]), None);
        assert!(matches!(e, Err(ToolError::SerialFiles { .. })), "{e:?}");
        // Plain files of a waiting task still don't count.
        p.mv("T5", Stage::Done).unwrap();
        assert!(p.ready().contains(&"T4".to_string()));
        p.claim("T4").unwrap();
    }
}

#[test]
fn releasing_a_waiting_serial_holder_frees_its_files() {
    let p = project("holder-release", Some(REFUSE));
    p.claim("T5").unwrap();
    p.mv("T5", Stage::Blocked).unwrap();
    assert!(p.claim("T4").is_err());
    p.store
        .release_task(TaskIdInput { id: "T5".into() })
        .unwrap();
    p.claim("T4").unwrap();
}

#[tokio::test]
async fn the_dashboards_start_names_a_waiting_serial_holder() {
    let p = project("holder-start", Some(REFUSE));
    p.claim("T5").unwrap();
    p.mv("T5", Stage::Blocked).unwrap();
    let addr = serve(&p).await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    let body = r#"{"to":"building"}"#;
    let req = format!(
        "POST /api/projects/kiln/tasks/T4/move HTTP/1.1\r\nHost: localhost:{}\r\n\
         Connection: close\r\nX-Hive-Token: {TOKEN}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    assert!(raw.starts_with("HTTP/1.1 409"), "{raw}");
    assert!(
        raw.contains("T5 is claimed and waiting: it must be done or released first."),
        "{raw}"
    );
}

#[test]
fn an_edit_that_narrows_is_allowed_after_the_setting_changes_and_one_that_widens_is_not() {
    let p = project("narrow", Some(&rebase()));
    p.claim("T1").unwrap();
    p.claim("T2").unwrap();
    p.set(REFUSE);
    // T1 (`core/**`) still meets T2 after narrowing to one folder, but reaches nothing new.
    p.edit("T1", Some(&["core/sub/**", "core/api.rs"]), None)
        .unwrap();
    p.edit("T1", Some(&["core/api.rs"]), None).unwrap();
    // Widening back, or a new pattern that meets T2, is refused.
    for files in [&["core/**"][..], &["core/api.rs", "core/*.rs"]] {
        let e = p.edit("T1", Some(files), None);
        assert!(
            matches!(e, Err(ToolError::FilesOverlap { .. })),
            "{files:?}: {e:?}"
        );
    }
    // Adding files away from T2 is fine.
    p.edit("T1", Some(&["core/api.rs", "docs/**"]), None)
        .unwrap();
}

#[test]
fn an_edit_may_keep_but_not_widen_a_serial_clash() {
    // Two serial tasks at work: possible once `serial_files` changes under them.
    let p = project("narrow-serial", Some(&rebase()));
    p.set("[project]\nname = \"kiln\"\n[organiser]\noverlap = \"rebase\"\n");
    p.claim("T4").unwrap();
    p.claim("T5").unwrap();
    p.set(&rebase());
    p.edit("T5", Some(&["app/Cargo.toml", "docs/**"]), None)
        .unwrap();
    let e = p.edit("T5", Some(&["app/**"]), None);
    assert!(matches!(e, Err(ToolError::SerialFiles { .. })), "{e:?}");
    p.edit("T5", Some(&["docs/**"]), None).unwrap();
}

#[test]
fn the_claims_own_answer_carries_the_warning() {
    let p = project("listed", Some(&rebase()));
    p.claim("T1").unwrap();
    let listed = p.store.claim_listed(claim_input("T2")).unwrap();
    assert_eq!(listed.view.task.stage, Stage::Building);
    assert_eq!(listed.overlaps, [overlap("T1", &["core/**"])]);
}

#[test]
fn a_planned_task_held_back_by_serial_files_is_not_listed_as_overlapping() {
    let p = project("held", Some(&rebase()));
    p.edit("T1", Some(&["core/**", "Cargo.lock"]), None)
        .unwrap();
    p.edit("T2", Some(&["core/api.rs", "app/Cargo.toml"]), None)
        .unwrap();
    p.claim("T1").unwrap();
    assert!(!p.ready().contains(&"T2".to_string()));
    assert!(!p.overlaps().contains_key("T2"), "{:?}", p.overlaps());
}

/// Reading `hive.toml` runs git, which must not happen under the store's lock: with a `git`
/// that can't answer quickly there is no portable way to hang it, so this checks what can be
/// seen from outside, that reads of one store from many threads while claims run all finish.
#[test]
fn reads_and_claims_from_many_threads_all_finish() {
    let p = project("concurrent", Some(&rebase()));
    p.claim("T1").unwrap();
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                for _ in 0..3 {
                    p.ready();
                    p.overlaps();
                    hived::http::Store::projects(&*p.store).unwrap();
                    hived::http::Store::project(&*p.store, "kiln").unwrap();
                }
            });
        }
        s.spawn(|| {
            p.claim("T2").unwrap();
            p.claim("T3").unwrap();
        });
    });
}
