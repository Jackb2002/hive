//! A session in a task worktree syncs the main checkout's board file, not its own copy.

use hived::board;
use hived::mcp::project;
use hived::model::Stage;
use hived::store::SqliteStore;
use hived::tools::{HiveTools, ListTasksInput};
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("hived-sync-wt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        // Compare canonical paths: on macOS the temp dir is behind a symlink.
        TempDir(p.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=hived test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

const BOARD: &str = "\
# Board: demo

## T1: First
- status: planned
- depends: none
- owner: none
- files: a/**
- spec: s
- done-when:
  - [ ] works
";

/// A repository at `tmp/main` with the project in `sub` (`sub` empty: at the top), committed,
/// and a task worktree at `tmp/wt`.
fn repo(tmp: &Path, sub: &str) -> (PathBuf, PathBuf) {
    let main = tmp.join("main");
    let proj = main.join(sub);
    std::fs::create_dir_all(proj.join(".hive")).unwrap();
    std::fs::write(proj.join("hive.toml"), "[project]\nname = \"demo\"\n").unwrap();
    std::fs::write(proj.join(".hive/board.md"), BOARD).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "init"]);
    git(&main, &["worktree", "add", "-q", "-b", "wt/task", "../wt"]);
    (proj, tmp.join("wt").join(sub))
}

#[test]
fn a_worktree_session_finds_the_main_checkout() {
    let tmp = TempDir::new("top");
    let (main, wt) = repo(&tmp.0, "");
    let p = project::find(&wt.join(".hive")).unwrap();
    assert_eq!(p.name, "demo");
    assert_eq!(p.dir, wt);
    assert_eq!(p.root, main);
    // From the main checkout itself, root is where it is.
    assert_eq!(project::find(&main).unwrap().root, main);
}

#[test]
fn a_project_below_the_repository_top_maps_to_the_same_folder() {
    let tmp = TempDir::new("sub");
    let (main, wt) = repo(&tmp.0, "tools/proj");
    assert_eq!(project::find(&wt).unwrap().root, main);
    assert_eq!(project::main_checkout(&wt), main);
}

#[test]
fn a_worktree_session_syncs_the_main_checkouts_board() {
    let tmp = TempDir::new("sync");
    let (main, wt) = repo(&tmp.0, "");
    let p = project::find(&wt).unwrap();
    let s = SqliteStore::open(&tmp.0.join("hive.db"))
        .unwrap()
        .with_project("demo");
    s.register_project(&p.name, &p.root.to_string_lossy(), &p.config)
        .unwrap();
    let board = p.root.join(".hive/board.md");
    s.sync_board("demo", &board).unwrap();

    // The organiser adds a task in the main checkout; the worktree's copy is stale.
    std::fs::write(
        main.join(".hive/board.md"),
        format!("{BOARD}\n## T2: Second\n- status: planned\n- spec: s\n"),
    )
    .unwrap();
    assert_eq!(s.sync_board("demo", &board).unwrap().added, ["T2"]);
    let tasks = s.list_tasks(ListTasksInput::default()).unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[1].task.stage, Stage::Planned);
    assert_eq!(
        std::fs::read_to_string(wt.join(".hive/board.md")).unwrap(),
        BOARD
    );
    assert_eq!(
        board::parse(&std::fs::read_to_string(&board).unwrap())
            .unwrap()
            .tasks
            .len(),
        2
    );
}

#[test]
fn the_mirror_pauses_while_the_main_checkout_is_on_a_task_branch() {
    let tmp = TempDir::new("branch");
    let (main, wt) = repo(&tmp.0, "");
    assert_eq!(project::off_default_branch(&main.join(".hive")), None);
    // A task worktree being on its own branch doesn't matter: only the main checkout is synced.
    assert_eq!(
        project::off_default_branch(&wt),
        Some("wt/task".to_string())
    );
    git(&main, &["switch", "-q", "-c", "t3-hotkeys"]);
    assert_eq!(
        project::off_default_branch(&main.join(".hive")),
        Some("t3-hotkeys".to_string())
    );
    let outside = TempDir::new("nogit");
    assert_eq!(project::off_default_branch(&outside.0), None);
}
