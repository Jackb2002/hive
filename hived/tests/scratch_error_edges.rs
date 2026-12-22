//! Edge cases for "a scratch project on the live database says it is a scratch project, not that
//! there is no hive.toml": all nine tools, the live database named in other spellings, a live
//! database held by another writer, concurrent sessions, huge and bad input, and OS errors.
//! Every spawned hived gets a temp HOME, a spare HIVE_PORT and a cleared environment (PATH and
//! TMPDIR kept), so the real `~/.hive` and port 7473 are never used.

mod support;

use hived::http::ActionError;
use hived::mcp::Unavailable;
use hived::mcp::project::is_scratch;
use hived::tools::{
    AnswerInput, AskInput, ClaimTaskInput, HiveTools, ListTasksInput, MoveTaskInput, TaskIdInput,
    TickInput, ToolError,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, ExitStatus, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

const SCRATCH: &str =
    "this is a scratch project, so hive is off; set HIVE_DB to use a test database";

/// The nine tools, with arguments that are valid for each.
fn nine_calls() -> Vec<(&'static str, Value)> {
    vec![
        ("list_tasks", json!({})),
        ("next_ready", json!({})),
        (
            "claim_task",
            json!({"id": "T1", "agent": "implementer", "level": "senior", "branch": "b"}),
        ),
        ("move_task", json!({"id": "T1", "to": "done"})),
        ("release_task", json!({"id": "T1"})),
        ("tick", json!({"id": "T1", "item": 1})),
        ("ask", json!({"question": "why?"})),
        ("answer", json!({"id": "Q1", "text": "because"})),
        ("roundup", json!({})),
    ]
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("hived-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Put back any permission a test took away, so the folder can be removed.
        #[cfg(unix)]
        restore_tree(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn restore_tree(dir: &Path) {
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.path().is_dir() && !e.path().is_symlink() {
                restore_tree(&e.path());
            }
        }
    }
}

fn spare_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A scratch project (under the temp folder, as every TempDir is) with a hive.toml named `name`.
fn scratch_project(root: &Path, name: &str) -> PathBuf {
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("hive.toml"),
        format!("[project]\nname = \"{name}\"\n"),
    )
    .unwrap();
    project
}

/// One running `hived --mcp`. Its stderr goes to a file, so a test can read what it said.
struct Session {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    stderr_path: PathBuf,
    done: Sender<()>,
}

impl Session {
    /// Starts hived and does the MCP handshake.
    fn start(dir: &Path, home: &Path, db: Option<&Path>, stderr_path: &Path) -> Session {
        let mut s = Session::spawn(dir, home, db, stderr_path);
        s.send(
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "t", "version": "0"}}}),
        );
        let init = s.reply(1);
        assert!(init.get("error").is_none(), "{init}");
        s.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        s
    }

    /// Starts hived without a handshake.
    fn spawn(dir: &Path, home: &Path, db: Option<&Path>, stderr_path: &Path) -> Session {
        let err = std::fs::File::create(stderr_path).unwrap();
        let mut cmd = support::hived();
        support::clear_env(&mut cmd);
        cmd.arg("--mcp")
            .current_dir(dir)
            .env("HOME", home)
            .env("HIVE_PORT", spare_port().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(err));
        if let Some(db) = db {
            cmd.env("HIVE_DB", db);
        }
        let mut child = cmd.spawn().expect("start hived --mcp");
        // Watchdog: if hived is still running after 90 s, kill it so a read cannot hang the run.
        let (done, finished) = channel::<()>();
        let pid = child.id();
        std::thread::spawn(move || {
            if let Err(RecvTimeoutError::Timeout) = finished.recv_timeout(Duration::from_secs(90)) {
                support::kill(pid);
            }
        });
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Session {
            child,
            stdin,
            stdout,
            next_id: 2,
            stderr_path: stderr_path.to_path_buf(),
            done,
        }
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn send_raw(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// The reply with this id. Lines that are not JSON are skipped.
    fn reply(&mut self, id: u64) -> Value {
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line).unwrap();
            assert!(
                n > 0,
                "hived closed stdout before answering {id}; stderr: {}",
                self.stderr()
            );
            let Ok(m) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if m["id"] == json!(id) {
                return m;
            }
        }
    }

    /// The whole JSON-RPC reply to a tools/call.
    fn call_raw(&mut self, name: &str, args: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": args}}));
        self.reply(id)
    }

    /// (isError, text) of a tools/call. A JSON-RPC error has no result, so it reads as (false, "").
    fn call(&mut self, name: &str, args: Value) -> (bool, String) {
        let m = self.call_raw(name, args);
        let result = &m["result"];
        (
            result["isError"].as_bool().unwrap_or(false),
            result["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        )
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(&self.stderr_path).unwrap_or_default()
    }

    /// Kills hived and returns what it wrote to stderr.
    fn finish(&mut self) -> String {
        let _ = self.done.send(());
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stderr()
    }

    /// Waits up to `limit` for hived to exit on its own.
    fn wait_exit(&mut self, limit: Duration) -> Option<ExitStatus> {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                let _ = self.done.send(());
                return Some(status);
            }
            if start.elapsed() > limit {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn assert_scratch(is_error: bool, text: &str) {
    assert!(is_error, "expected an error, got: {text}");
    assert_eq!(text, SCRATCH);
    assert!(!text.contains("hive.toml"), "{text}");
}

// ---- Pure checks: no process, no files ----

#[test]
fn scratch_error_text_is_the_done_when_wording() {
    assert_eq!(ToolError::ScratchProject.to_string(), SCRATCH);
    assert!(!ToolError::ScratchProject.to_string().contains("hive.toml"));
}

/// Each of the nine HiveTools methods on the scratch stand-in returns ScratchProject.
#[test]
fn every_one_of_the_nine_tools_returns_the_scratch_error() {
    let t = Unavailable::scratch_project();
    let lt: ListTasksInput = serde_json::from_value(json!({})).unwrap();
    let claim: ClaimTaskInput = serde_json::from_value(
        json!({"id": "T1", "agent": "implementer", "level": "senior", "branch": "b"}),
    )
    .unwrap();
    let mv: MoveTaskInput = serde_json::from_value(json!({"id": "T1", "to": "done"})).unwrap();
    let id: TaskIdInput = serde_json::from_value(json!({"id": "T1"})).unwrap();
    let tick: TickInput = serde_json::from_value(json!({"id": "T1", "item": 1})).unwrap();
    let ask: AskInput = serde_json::from_value(json!({"question": "why?"})).unwrap();
    let answer: AnswerInput = serde_json::from_value(json!({"id": "Q1", "text": "x"})).unwrap();

    assert!(matches!(t.list_tasks(lt), Err(ToolError::ScratchProject)));
    assert!(matches!(t.next_ready(), Err(ToolError::ScratchProject)));
    assert!(matches!(
        t.claim_task(claim),
        Err(ToolError::ScratchProject)
    ));
    assert!(matches!(t.move_task(mv), Err(ToolError::ScratchProject)));
    assert!(matches!(t.release_task(id), Err(ToolError::ScratchProject)));
    assert!(matches!(t.tick(tick), Err(ToolError::ScratchProject)));
    assert!(matches!(t.ask(ask), Err(ToolError::ScratchProject)));
    assert!(matches!(t.answer(answer), Err(ToolError::ScratchProject)));
    assert!(matches!(t.roundup(), Err(ToolError::ScratchProject)));
}

/// The HTTP side maps the scratch error to 404, the same as the other "no project" errors.
#[test]
fn scratch_error_maps_to_404_over_http() {
    let e = ActionError::from(ToolError::ScratchProject);
    assert_eq!(e.status(), axum::http::StatusCode::NOT_FOUND);
    assert_eq!(e.to_string(), SCRATCH);
}

/// The scratchpad rule: any path component named `scratchpad`, wherever it sits.
/// These paths do not exist, so is_scratch uses them as written.
#[test]
fn scratchpad_component_is_scratch_wherever_it_sits() {
    assert!(is_scratch(Path::new(
        "/Users/nobody-here/work/scratchpad/proj"
    )));
    assert!(is_scratch(Path::new("/Users/nobody-here/work/scratchpad")));
    assert!(is_scratch(Path::new("/scratchpad/proj")));
    assert!(is_scratch(Path::new(
        "/Users/nobody-here/proj/scratchpad/a/b/c"
    )));
}

#[test]
fn lookalikes_of_scratch_folders_are_not_scratch() {
    // Component boundaries matter: a name that only contains the word is not a scratch folder.
    assert!(!is_scratch(Path::new(
        "/Users/nobody-here/work/scratchpad-notes/proj"
    )));
    assert!(!is_scratch(Path::new(
        "/Users/nobody-here/work/myscratchpad/proj"
    )));
    assert!(!is_scratch(Path::new("/Users/nobody-here/work/proj")));
    assert!(!is_scratch(Path::new("/tmpfoo/proj")));
    assert!(!is_scratch(Path::new("/var/tmpx/proj")));
    assert!(!is_scratch(Path::new("/")));
    assert!(!is_scratch(Path::new("")));
}

#[test]
fn temp_folders_are_scratch() {
    assert!(is_scratch(Path::new("/tmp/proj")));
    assert!(is_scratch(Path::new("/private/tmp/proj")));
    assert!(is_scratch(Path::new("/var/folders/ab/cd/T/proj")));
    assert!(is_scratch(Path::new("/private/var/folders/ab/cd/T/proj")));
}

/// The Windows temp folder (`%TEMP%`), in either slash, and a scratchpad written with `\`.
#[cfg(windows)]
#[test]
fn windows_temp_folders_are_scratch() {
    let tmp = TempDir::new("win-temp");
    let project = tmp.0.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    assert!(is_scratch(&project));
    let text = project.to_str().unwrap();
    assert!(is_scratch(Path::new(&text.replace('\\', "/"))));
    assert!(is_scratch(Path::new(&text.to_uppercase())));
    assert!(is_scratch(Path::new(r"D:\nobody-here\scratchpad\proj")));
    assert!(!is_scratch(Path::new(
        r"D:\nobody-here\scratchpad-notes\proj"
    )));
}

// ---- Spawned hived: the live database ----

/// HIVE_DB unset: all nine tools answer the scratch error, and no ~/.hive is created.
#[test]
fn all_nine_tools_say_scratch_on_the_live_db() {
    let tmp = TempDir::new("nine");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "nine");

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let answers: Vec<(bool, String)> = nine_calls()
        .into_iter()
        .map(|(name, args)| s.call(name, args))
        .collect();
    let err = s.finish();

    assert_eq!(answers.len(), 9);
    for (i, (is_error, text)) in answers.iter().enumerate() {
        assert!(*is_error, "tool #{i} did not error: {text}");
        assert_eq!(text, SCRATCH, "tool #{i}");
    }
    assert!(err.contains("is a scratch project"), "{err}");
    assert!(
        !home.join(".hive").exists(),
        "the live db folder was created"
    );
}

/// HIVE_DB set to the live file itself: the same answer as leaving it unset.
#[test]
fn hive_db_naming_the_live_file_says_scratch() {
    let tmp = TempDir::new("explicit-live");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "explicitlive");
    let live = home.join(".hive/hive.db");

    let mut s = Session::start(&project, &home, Some(&live), &tmp.0.join("err.log"));
    let (is_error, text) = s.call("list_tasks", json!({}));
    s.finish();
    assert_scratch(is_error, &text);
    assert!(
        !home.join(".hive").exists(),
        "the live db folder was created"
    );
}

/// HOME is a symlink to the real temp home, and HIVE_DB names the real path: still the live file.
#[test]
fn live_db_named_through_a_symlinked_home_says_scratch() {
    let tmp = TempDir::new("symlink-home");
    let real_home = tmp.0.join("real-home");
    std::fs::create_dir_all(real_home.join(".hive")).unwrap();
    let link_home = tmp.0.join("link-home");
    support::link_dir(&real_home, &link_home);
    let project = scratch_project(&tmp.0, "symlinkhome");
    let live_real = real_home.join(".hive/hive.db");

    let mut s = Session::start(
        &project,
        &link_home,
        Some(&live_real),
        &tmp.0.join("err.log"),
    );
    let (is_error, text) = s.call("roundup", json!({}));
    s.finish();
    let made = live_real.exists();
    support::unlink_dir(&link_home);
    assert_scratch(is_error, &text);
    assert!(!made, "the live db file was created");
}

/// A live database that another process holds an exclusive lock on does not change the answer:
/// hived never opens it in scratch mode, so it says scratch, not "database is locked".
#[test]
fn a_locked_live_db_still_gets_the_scratch_answer() {
    let tmp = TempDir::new("locked-live");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(home.join(".hive")).unwrap();
    let live = home.join(".hive/hive.db");
    let holder = Connection::open(&live).unwrap();
    holder.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    let project = scratch_project(&tmp.0, "locked");

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let (is_error, text) = s.call("claim_task", nine_calls()[2].1.clone());
    s.finish();
    drop(holder);
    assert_scratch(is_error, &text);
}

/// A project under a folder named `scratchpad` (the session scratchpad shape) gets the same answer.
#[test]
fn scratchpad_path_project_says_scratch() {
    let tmp = TempDir::new("scratchpad-path");
    let root = tmp.0.join("s/123/scratchpad/work");
    std::fs::create_dir_all(&root).unwrap();
    let project = scratch_project(&root, "padproj");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let (is_error, text) = s.call("next_ready", json!({}));
    s.finish();
    assert_scratch(is_error, &text);
}

// ---- Spawned hived: HIVE_DB elsewhere ----

/// HIVE_DB names another file: the project registers there and every tool answers normally,
/// with no scratch message.
#[test]
fn hive_db_elsewhere_registers_and_answers_normally() {
    let tmp = TempDir::new("elsewhere");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "elsewhere");
    let db = tmp.0.join("other/test.db");

    let mut s = Session::start(&project, &home, Some(&db), &tmp.0.join("err.log"));
    let (e, t) = s.call("list_tasks", json!({}));
    assert!(!e, "{t}");
    assert!(!t.contains("scratch"), "{t}");
    let (e, t) = s.call("roundup", json!({}));
    assert!(!e, "{t}");
    let (e, t) = s.call("ask", json!({"question": "is this normal?"}));
    assert!(!e, "{t}");
    let q: Value = serde_json::from_str(&t).unwrap_or_else(|_| panic!("ask answered {t}"));
    let qid = q["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no id in {t}"))
        .to_string();
    let (e, t) = s.call("answer", json!({"id": qid, "text": "yes"}));
    assert!(!e, "{t}");
    let err = s.finish();

    assert!(!err.contains("is a scratch project"), "{err}");
    assert!(
        !home.join(".hive").exists(),
        "the live db folder was created"
    );
    let conn = Connection::open(&db).unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM projects WHERE name = 'elsewhere'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1, "the project did not register in the test database");
}

/// A relative HIVE_DB is resolved from the project folder, and works as usual.
#[test]
fn relative_hive_db_resolves_from_the_project() {
    let tmp = TempDir::new("relative");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "relative");

    let mut s = Session::start(
        &project,
        &home,
        Some(Path::new("rel/test.db")),
        &tmp.0.join("e.log"),
    );
    let (e, t) = s.call("roundup", json!({}));
    s.finish();
    assert!(!e, "{t}");
    assert!(
        project.join("rel/test.db").is_file(),
        "no db at project/rel/test.db"
    );
    assert!(!home.join(".hive").exists());
}

/// HIVE_DB set but empty. It is not the live file, so it is not refused; it opens SQLite's
/// anonymous database. This only checks that the live database is left alone and tools answer.
#[test]
fn empty_hive_db_is_not_the_live_db() {
    let tmp = TempDir::new("empty-db");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "emptydb");

    let mut s = Session::start(&project, &home, Some(Path::new("")), &tmp.0.join("e.log"));
    let (e, t) = s.call("list_tasks", json!({}));
    s.finish();
    assert!(!e, "{t}");
    assert!(
        !home.join(".hive").exists(),
        "the live db folder was created"
    );
}

/// HIVE_DB points at a folder, so the database cannot be opened: hived exits with an error
/// instead of hanging.
#[test]
fn unopenable_hive_db_exits_with_an_error_instead_of_hanging() {
    let tmp = TempDir::new("unopenable");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "unopenable");
    let folder = tmp.0.join("a-folder");
    std::fs::create_dir_all(&folder).unwrap();

    let mut s = Session::spawn(&project, &home, Some(&folder), &tmp.0.join("err.log"));
    let status = s
        .wait_exit(Duration::from_secs(60))
        .expect("hived still running after 60 s");
    let err = s.finish();
    assert!(!status.success(), "hived exited cleanly: {err}");
    assert!(!err.is_empty(), "no error on stderr");
}

// Windows has no read-only folders (the attribute doesn't stop writes), so there is no Windows
// version of this one.
/// HIVE_DB is in a read-only folder: the database cannot be created, so hived exits with an
/// error. (As root this would succeed, and the test would then fail.)
#[cfg(unix)]
#[test]
fn read_only_hive_db_folder_exits_with_an_error() {
    let tmp = TempDir::new("readonly");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "readonly");
    let ro = tmp.0.join("ro");
    std::fs::create_dir_all(&ro).unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o500)).unwrap();

    let mut s = Session::spawn(
        &project,
        &home,
        Some(&ro.join("test.db")),
        &tmp.0.join("err.log"),
    );
    let status = s.wait_exit(Duration::from_secs(60));
    let err = s.finish();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o700)).unwrap();
    let status = status.expect("hived still running after 60 s");
    assert!(!status.success(), "hived opened a read-only db: {err}");
}

// ---- Concurrency ----

/// Four sessions in four scratch projects start at once on one live path: each says scratch,
/// and none creates the live database.
#[test]
fn four_sessions_at_once_all_say_scratch_and_none_creates_the_live_db() {
    let tmp = TempDir::new("concurrent");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let projects: Vec<PathBuf> = (0..4)
        .map(|i| {
            let root = tmp.0.join(format!("p{i}"));
            scratch_project(&root, &format!("conc{i}"))
        })
        .collect();

    let results: Vec<(bool, String)> = std::thread::scope(|scope| {
        let handles: Vec<_> = projects
            .iter()
            .enumerate()
            .map(|(i, project)| {
                let home = home.clone();
                let err = tmp.0.join(format!("err{i}.log"));
                scope.spawn(move || {
                    let mut s = Session::start(project, &home, None, &err);
                    let out: Vec<(bool, String)> =
                        (0..5).map(|_| s.call("roundup", json!({}))).collect();
                    s.finish();
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    assert_eq!(results.len(), 20);
    for (is_error, text) in &results {
        assert_scratch(*is_error, text);
    }
    assert!(
        !home.join(".hive").exists(),
        "the live db folder was created"
    );
}

// ---- Huge and bad input ----

#[test]
fn two_megabyte_argument_still_gets_the_scratch_error() {
    let tmp = TempDir::new("huge-arg");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "huge");
    let big = "T".repeat(2_000_000);

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let (is_error, text) = s.call(
        "claim_task",
        json!({"id": big, "agent": "implementer", "level": "senior", "branch": "b"}),
    );
    s.finish();
    assert_scratch(is_error, &text);
}

#[test]
fn a_huge_hive_toml_still_says_scratch() {
    let tmp = TempDir::new("huge-toml");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let filler = "x".repeat(1_000_000);
    std::fs::write(
        project.join("hive.toml"),
        format!("[project]\nname = \"huge\"\n# {filler}\n"),
    )
    .unwrap();

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let (is_error, text) = s.call("list_tasks", json!({}));
    s.finish();
    assert_scratch(is_error, &text);
}

#[test]
fn three_hundred_calls_in_one_session_all_say_scratch() {
    let tmp = TempDir::new("many-calls");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "many");

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let calls = nine_calls();
    for i in 0..300 {
        let (name, args) = &calls[i % calls.len()];
        let (is_error, text) = s.call(name, args.clone());
        assert_scratch(is_error, &text);
    }
    s.finish();
    assert!(
        !home.join(".hive").exists(),
        "the live db folder was created"
    );
}

/// A line of garbage before the calls: the next tool call still gets the scratch answer.
#[test]
fn garbage_line_before_a_call_does_not_change_the_answer() {
    let tmp = TempDir::new("garbage");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "garbage");

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    s.send_raw("this is not json {{{");
    let (is_error, text) = s.call("list_tasks", json!({}));
    s.finish();
    assert_scratch(is_error, &text);
}

/// Missing required arguments fail before the tool runs. That is a JSON-RPC error or a tool error,
/// never a successful answer.
#[test]
fn missing_arguments_never_look_like_success() {
    let tmp = TempDir::new("missing-args");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "missing");

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let m = s.call_raw("claim_task", json!({}));
    s.finish();
    let is_error = m["result"]["isError"].as_bool().unwrap_or(false);
    assert!(
        m.get("error").is_some() || is_error,
        "a call with no arguments succeeded: {m}"
    );
}

#[test]
fn wrong_argument_type_never_looks_like_success() {
    let tmp = TempDir::new("wrong-type");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "wrongtype");

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let m = s.call_raw("list_tasks", json!({"stage": 5}));
    s.finish();
    let is_error = m["result"]["isError"].as_bool().unwrap_or(false);
    assert!(
        m.get("error").is_some() || is_error,
        "a stage of 5 was accepted: {m}"
    );
}

// ---- OS-level and project-file edges ----

/// A folder named `hive.toml` is not a project file. The answer is the ordinary no-project one.
#[test]
fn a_directory_named_hive_toml_is_not_a_project() {
    let tmp = TempDir::new("dir-toml");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("project");
    std::fs::create_dir_all(project.join("hive.toml")).unwrap();

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let (is_error, text) = s.call("list_tasks", json!({}));
    s.finish();
    assert!(is_error, "{text}");
    assert!(text.contains("no hive project here"), "{text}");
}

/// No hive.toml anywhere above a scratch folder: the no-project answer, not the scratch one.
#[test]
fn no_hive_toml_in_a_scratch_folder_says_no_project() {
    let tmp = TempDir::new("none-here");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("empty");
    std::fs::create_dir_all(&project).unwrap();

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let (is_error, text) = s.call("roundup", json!({}));
    s.finish();
    assert!(is_error, "{text}");
    assert!(text.contains("no hive project here"), "{text}");
    assert!(!text.contains(SCRATCH), "{text}");
}

/// A scratch project whose hive.toml cannot be read. The scratch check only runs once the
/// project is found, so this may still say "no hive project" (see the report). The expected
/// answer here is the scratch one.
#[test]
fn unreadable_hive_toml_in_a_scratch_project_says_scratch() {
    let tmp = TempDir::new("unreadable");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = scratch_project(&tmp.0, "unreadable");
    let toml = project.join("hive.toml");
    #[cfg(unix)]
    std::fs::set_permissions(&toml, std::fs::Permissions::from_mode(0o000)).unwrap();
    // On Windows: held open by this test and shared with nobody, so hived can't read it.
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        let mut open = std::fs::OpenOptions::new();
        open.read(true).share_mode(0).open(&toml).unwrap()
    };

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let (is_error, text) = s.call("list_tasks", json!({}));
    s.finish();
    #[cfg(unix)]
    std::fs::set_permissions(&toml, std::fs::Permissions::from_mode(0o600)).unwrap();
    #[cfg(windows)]
    drop(held);
    assert_scratch(is_error, &text);
}

/// A scratch project whose hive.toml has no `name`. Same expectation as above: the scratch answer.
#[test]
fn nameless_hive_toml_in_a_scratch_project_says_scratch() {
    let tmp = TempDir::new("nameless");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("hive.toml"),
        "[project]\ntitle = \"no name\"\n",
    )
    .unwrap();

    let mut s = Session::start(&project, &home, None, &tmp.0.join("err.log"));
    let (is_error, text) = s.call("list_tasks", json!({}));
    s.finish();
    assert_scratch(is_error, &text);
}
