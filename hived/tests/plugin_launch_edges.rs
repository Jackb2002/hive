//! Edge cases for the plugin's git-alias launch command (`.claude-plugin/plugin.json`): a caller's
//! GIT_DIR, a bare repository, a submodule, a broken `.git`, a repository git calls unsafe,
//! `HIVED` with spaces or pointing at nothing, stdin closing at once and exit codes. The helpers
//! follow `plugin_launch.rs`. Every run has its own database and port.

mod support;

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = if cfg!(windows) { "hived.exe" } else { "hived" };

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "hived-launch-edge-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// PATH without any folder holding a hived, and on Windows without Git's Unix tools.
fn path_dirs() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|d| !d.join(EXE).is_file())
        .filter(|d| {
            let inner = ["mingw64/bin", "ucrt64/bin", "clangarm64/bin"];
            !cfg!(windows) || !(d.join("sh.exe").is_file() || inner.iter().any(|i| d.ends_with(i)))
        })
        .collect()
}

fn server() -> (String, Vec<String>) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.claude-plugin/plugin.json");
    let plugin: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let hive = &plugin["mcpServers"]["hive"];
    let args: Vec<String> = hive["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    (hive["command"].as_str().unwrap().to_string(), args)
}

/// The launch command in `cwd`, with `dirs` as PATH. Resolves `git` from `dirs` itself.
fn launch(cwd: &Path, dirs: &[PathBuf], tmp: &Path) -> Command {
    support::die_with_the_tests();
    let (program, args) = server();
    let exe = if cfg!(windows) {
        format!("{program}.exe")
    } else {
        program
    };
    let found = dirs
        .iter()
        .map(|d| d.join(&exe))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no {exe} on PATH"));
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut cmd = Command::new(found);
    cmd.args(args)
        .current_dir(cwd)
        .env("PATH", std::env::join_paths(dirs).unwrap())
        .env("HIVE_DB", tmp.join("hive.db"))
        .env("HIVE_PORT", port.to_string())
        .env_remove("HIVED")
        .env_remove("CLAUDE_PLUGIN_ROOT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_PREFIX")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    cmd
}

fn named(cwd: &Path, tmp: &Path) -> Command {
    let mut cmd = launch(cwd, &path_dirs(), tmp);
    cmd.env("HIVED", env!("CARGO_BIN_EXE_hived"));
    cmd
}

/// Starts the server, asks for the roundup, closes stdin and waits. Returns the project name
/// hived logged (the stderr line naming it).
fn talk(mut cmd: Command, tmp: &Path) -> String {
    static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let run = RUNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let err_file = tmp.join(format!("stderr-{}-{run}.log", std::process::id()));
    let mut child = cmd
        .stderr(std::fs::File::create(&err_file).unwrap())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let stderr = || std::fs::read_to_string(&err_file).unwrap_or_default();
    let mut send = |msg: Value| {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    };
    let mut reply = |id: u64| -> Value {
        loop {
            let mut line = String::new();
            assert!(
                stdout.read_line(&mut line).unwrap() > 0,
                "no answer {id}: {}",
                stderr()
            );
            let m: Value = serde_json::from_str(&line)
                .unwrap_or_else(|e| panic!("stdout line is not JSON ({e}): {line:?}"));
            if m["id"] == json!(id) {
                return m;
            }
        }
    };
    send(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "t", "version": "0"}}}),
    );
    assert_eq!(reply(1)["result"]["serverInfo"]["name"], "hive");
    send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "roundup", "arguments": {}}}));
    let answer = reply(2);
    assert_ne!(answer["result"]["isError"], json!(true), "{answer}");

    drop(stdin);
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            support::kill(child.id());
            panic!("still running 20 s after stdin closed: {}", stderr());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let said = stderr();
    said.split("project `")
        .nth(1)
        .and_then(|s| s.split('`').next())
        .unwrap_or_else(|| panic!("hived named no project: {said}"))
        .to_string()
}

fn project(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("hive.toml"),
        format!("[project]\nname = \"{name}\"\n"),
    )
    .unwrap();
}

/// git with a clean environment (no caller GIT_DIR), committing as a test user.
fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "protocol.file.allow=always"])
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

/// A repository at `dir` holding `hive.toml` named `name`, with one commit.
fn repo_with_project(dir: &Path, name: &str) {
    project(dir, name);
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-qm", "x"]);
}

#[test]
fn caller_git_dir_and_work_tree_do_not_move_the_project() {
    // The session starts in `alpha`; the caller's shell points git at `beta`.
    let tmp = TempDir::new("gitdir");
    let alpha = tmp.0.join("alpha");
    let beta = tmp.0.join("beta");
    repo_with_project(&alpha, "alpha");
    repo_with_project(&beta, "beta");
    let mut cmd = named(&alpha, &tmp.0);
    cmd.env("GIT_DIR", beta.join(".git"))
        .env("GIT_WORK_TREE", &beta);
    // Expected: the folder the session started in. (The caller's GIT_DIR is a question for the
    // person; a failure here means the server follows GIT_DIR, not its cwd.)
    assert_eq!(talk(cmd, &tmp.0), "alpha");
}

#[test]
fn caller_git_dir_outside_any_repo_still_starts() {
    let tmp = TempDir::new("gitdir-bad");
    let dir = tmp.0.join("loose");
    project(&dir, "loose");
    let mut cmd = named(&dir, &tmp.0);
    cmd.env("GIT_DIR", tmp.0.join("does-not-exist.git"));
    assert_eq!(talk(cmd, &tmp.0), "loose");
}

#[test]
fn stale_git_prefix_from_the_caller_is_ignored_outside_git() {
    let tmp = TempDir::new("prefix");
    let dir = tmp.0.join("loose");
    project(&dir, "loose");
    let mut cmd = named(&dir, &tmp.0);
    cmd.env("GIT_PREFIX", "no/such/folder/");
    assert_eq!(talk(cmd, &tmp.0), "loose");
}

#[test]
fn bare_repository_worktree_finds_its_project() {
    let tmp = TempDir::new("bare");
    let seed = tmp.0.join("seed");
    repo_with_project(&seed, "from-bare");
    let bare = tmp.0.join("origin.git");
    git(&tmp.0, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    git(
        &seed,
        &[
            "push",
            "-q",
            bare.to_str().unwrap(),
            "HEAD:refs/heads/master",
        ],
    );
    let wt = tmp.0.join("clone");
    git(
        &tmp.0,
        &["clone", "-q", bare.to_str().unwrap(), wt.to_str().unwrap()],
    );
    assert!(wt.join("hive.toml").is_file(), "the clone has no hive.toml");
    assert_eq!(talk(named(&wt, &tmp.0), &tmp.0), "from-bare");
}

#[test]
fn bare_repository_folder_as_cwd_with_its_own_hive_toml() {
    // Starts inside the bare repository itself: git runs the alias there, not at a top level.
    let tmp = TempDir::new("bare-cwd");
    let bare = tmp.0.join("only.git");
    git(&tmp.0, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    project(&bare, "bare-cwd");
    assert_eq!(talk(named(&bare, &tmp.0), &tmp.0), "bare-cwd");
}

#[test]
fn submodule_binds_to_the_submodule_project() {
    let tmp = TempDir::new("submodule");
    let lib = tmp.0.join("lib");
    repo_with_project(&lib, "lib-project");
    let top = tmp.0.join("top");
    repo_with_project(&top, "top-project");
    git(
        &top,
        &[
            "submodule",
            "add",
            "-q",
            lib.to_str().unwrap(),
            "vendor/lib",
        ],
    );
    git(&top, &["commit", "-qam", "sub"]);
    let sub = top.join("vendor/lib");
    assert_eq!(talk(named(&top, &tmp.0), &tmp.0), "top-project");
    assert_eq!(talk(named(&sub, &tmp.0), &tmp.0), "lib-project");
    let deep = sub.join("inner");
    project(&deep, "deep-in-sub");
    assert_eq!(talk(named(&deep, &tmp.0), &tmp.0), "deep-in-sub");
}

/// Finding: git stops before it runs the alias when `.git` is a file pointing nowhere (a task
/// worktree whose main repository moved or was deleted), so the server never starts.
#[test]
fn a_broken_dot_git_file_still_starts_the_server() {
    let tmp = TempDir::new("broken-git");
    let dir = tmp.0.join("broken");
    project(&dir, "broken-proj");
    std::fs::write(dir.join(".git"), "gitdir: nowhere/at/all\n").unwrap();
    assert_eq!(talk(named(&dir, &tmp.0), &tmp.0), "broken-proj");
}

#[test]
fn an_empty_dot_git_folder_still_starts_the_server() {
    let tmp = TempDir::new("empty-git");
    let dir = tmp.0.join("empty");
    project(&dir, "empty-proj");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    assert_eq!(talk(named(&dir, &tmp.0), &tmp.0), "empty-proj");
}

#[test]
fn a_repository_git_calls_unsafe_still_starts_the_server() {
    // git's own test switch: makes every repository look owned by someone else.
    let tmp = TempDir::new("unsafe");
    let dir = tmp.0.join("not-mine");
    repo_with_project(&dir, "not-mine-proj");
    let mut cmd = named(&dir, &tmp.0);
    cmd.env("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1");
    assert_eq!(talk(cmd, &tmp.0), "not-mine-proj");
}

#[test]
fn hived_with_spaces_and_quotes_in_its_path_is_used() {
    let tmp = TempDir::new("hived-spaces");
    let dir = tmp.0.join("p");
    project(&dir, "spaced-hived");
    let bin = tmp.0.join("it's a $HOME & dir");
    std::fs::create_dir_all(&bin).unwrap();
    let copy = bin.join(EXE);
    std::fs::copy(env!("CARGO_BIN_EXE_hived"), &copy).unwrap();
    let mut cmd = launch(&dir, &path_dirs(), &tmp.0);
    cmd.env("HIVED", &copy);
    assert_eq!(talk(cmd, &tmp.0), "spaced-hived");
}

#[test]
fn hived_pointing_at_nothing_falls_back_to_the_next_one() {
    let tmp = TempDir::new("hived-missing");
    let dir = tmp.0.join("p");
    project(&dir, "fallback");
    let mut cmd = launch(&dir, &path_dirs(), &tmp.0);
    cmd.env("HIVED", tmp.0.join("nowhere").join(EXE));
    cmd.env("CLAUDE_PLUGIN_ROOT", &tmp.0);
    // Nothing on PATH and no plugin copy: the same message as with no HIVED at all.
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("hived not found"));

    // With a real hived on PATH the missing HIVED is skipped.
    let bin = tmp.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_hived"), bin.join(EXE)).unwrap();
    let mut dirs = vec![bin];
    dirs.extend(path_dirs());
    let mut cmd = launch(&dir, &dirs, &tmp.0);
    cmd.env("HIVED", tmp.0.join("nowhere").join(EXE));
    assert_eq!(talk(cmd, &tmp.0), "fallback");
}

#[test]
fn hived_that_is_a_folder_is_not_run() {
    let tmp = TempDir::new("hived-dir");
    let dir = tmp.0.join("p");
    project(&dir, "dir-hived");
    let fake = tmp.0.join("fake").join(EXE);
    std::fs::create_dir_all(&fake).unwrap();
    let mut cmd = launch(&dir, &path_dirs(), &tmp.0);
    cmd.env("HIVED", &fake);
    let out = cmd.output().unwrap();
    assert!(!out.status.success(), "a folder was run as hived");
}

/// A clean end of input before the handshake: hived (rmcp) reports the closed connection and
/// exits 1. Recorded as observed: the point is that it doesn't hang.
#[test]
fn stdin_closing_before_initialize_exits_without_hanging() {
    let tmp = TempDir::new("eof");
    let dir = tmp.0.join("p");
    project(&dir, "eof-proj");
    let mut cmd = named(&dir, &tmp.0);
    cmd.stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    drop(child.stdin.take());
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() > Duration::from_secs(20) {
            support::kill(child.id());
            panic!("did not exit 20 s after stdin closed");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    assert_eq!(status.code(), Some(1), "exit {status:?}: {err}");
    assert!(err.contains("connection closed"), "{err}");
}

#[test]
fn unopenable_database_exits_non_zero_through_git() {
    // HIVE_DB names a folder: hived can't open it, and git must pass that failure on.
    let tmp = TempDir::new("exit-code");
    let dir = tmp.0.join("p");
    project(&dir, "exit-proj");
    let mut cmd = named(&dir, &tmp.0);
    cmd.env("HIVE_DB", &tmp.0);
    let mut child = cmd.stderr(Stdio::piped()).spawn().unwrap();
    drop(child.stdin.take());
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() > Duration::from_secs(20) {
            support::kill(child.id());
            panic!("hung on an unopenable database");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!status.success(), "exit 0 for a database that can't open");
}

#[test]
fn folder_and_file_names_with_shell_characters_bind_correctly() {
    let tmp = TempDir::new("odd-names");
    let top = tmp.0.join("it's a $x & y;z %PATH%");
    repo_with_project(&top, "odd-top");
    let inner = top.join("sub 'q' $(echo no)");
    project(&inner, "odd-inner");
    assert_eq!(talk(named(&top, &tmp.0), &tmp.0), "odd-top");
    assert_eq!(talk(named(&inner, &tmp.0), &tmp.0), "odd-inner");
}

#[test]
fn several_launches_at_once_each_bind_their_own_project() {
    let tmp = TempDir::new("parallel");
    let mut handles = Vec::new();
    for i in 0..4 {
        let dir = tmp.0.join(format!("p{i}"));
        repo_with_project(&dir, &format!("par-{i}"));
        let root = tmp.0.clone();
        handles.push(std::thread::spawn(move || talk(named(&dir, &root), &root)));
    }
    let mut names: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    names.sort();
    assert_eq!(names, vec!["par-0", "par-1", "par-2", "par-3"]);
}
