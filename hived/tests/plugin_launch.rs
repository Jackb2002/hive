//! The command in `.claude-plugin/plugin.json` that starts hive's MCP server, run as Claude Code
//! runs it. It goes through a git alias, because `git` is on a normal Windows PATH and `sh` is
//! not: on Windows these tests drop every folder holding an `sh.exe` from PATH. Every run has its
//! own database and port.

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
        let dir =
            std::env::temp_dir().join(format!("hived-launch-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // hived can take a moment to let go of its files after it exits.
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// PATH as a system without Git's Unix tools has it: on Windows no folder with an `sh.exe` (nor
/// Git's own inner `bin` folders), and nowhere a `hived`.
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

/// The server's command and arguments from plugin.json.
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

/// The launch command in `cwd`, with `dirs` as PATH and no hived named by the environment.
fn launch(cwd: &Path, dirs: &[PathBuf], tmp: &Path) -> Command {
    support::die_with_the_tests();
    let (program, args) = server();
    // Resolved here: Windows would otherwise look through this process's own PATH.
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
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    cmd
}

/// Starts the server, asks it for the roundup, closes its stdin and waits for it to end.
/// Returns the name of the project it bound to.
fn talk(mut cmd: Command, tmp: &Path) -> String {
    let err_file = tmp.join("stderr.log");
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
            let m: Value = serde_json::from_str(&line).unwrap();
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

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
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

/// `launch` with `$HIVED` naming this run's hived.
fn named(cwd: &Path, tmp: &Path) -> Command {
    let mut cmd = launch(cwd, &path_dirs(), tmp);
    cmd.env("HIVED", env!("CARGO_BIN_EXE_hived"));
    cmd
}

#[test]
fn path_here_has_no_sh_on_windows() {
    if cfg!(windows) {
        assert!(path_dirs().iter().all(|d| !d.join("sh.exe").is_file()));
    }
}

/// Claude Code expands `${...}` in these arguments itself, before anything runs them.
#[test]
fn the_script_has_nothing_for_claude_code_to_expand() {
    assert!(server().1.iter().all(|a| !a.contains("${")));
}

#[test]
fn binds_to_the_folder_it_starts_in_inside_a_repository() {
    let tmp = TempDir::new("repo");
    let top = tmp.0.join("top");
    project(&top, "at-the-top");
    project(&top.join("deep/inner"), "inner");
    std::fs::create_dir_all(top.join("plain")).unwrap();
    git(&top, &["init", "-q"]);
    git(&top, &["add", "."]);
    git(&top, &["commit", "-qm", "x"]);

    assert_eq!(talk(named(&top, &tmp.0), &tmp.0), "at-the-top");
    assert_eq!(
        talk(named(&top.join("deep/inner"), &tmp.0), &tmp.0),
        "inner"
    );
    assert_eq!(
        talk(named(&top.join("plain"), &tmp.0), &tmp.0),
        "at-the-top"
    );

    // A worktree has its own copy, here with another name.
    let wt = tmp.0.join("wt");
    git(
        &top,
        &["worktree", "add", "-q", "-b", "task", wt.to_str().unwrap()],
    );
    project(&wt, "in-the-worktree");
    assert_eq!(talk(named(&wt, &tmp.0), &tmp.0), "in-the-worktree");
    assert_eq!(talk(named(&wt.join("deep/inner"), &tmp.0), &tmp.0), "inner");
}

#[test]
fn works_outside_git_and_from_a_path_with_spaces() {
    let tmp = TempDir::new("nogit");
    let dir = tmp.0.join("no git's here ü");
    project(&dir, "loose");
    assert_eq!(talk(named(&dir, &tmp.0), &tmp.0), "loose");
    git(&dir, &["init", "-q"]);
    project(&dir.join("a folder"), "spaced");
    assert_eq!(talk(named(&dir.join("a folder"), &tmp.0), &tmp.0), "spaced");
}

#[test]
fn finds_hived_on_path_then_in_the_plugin_folder() {
    let tmp = TempDir::new("find");
    let dir = tmp.0.join("p");
    project(&dir, "found");

    let bin = tmp.0.join("a bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_hived"), bin.join(EXE)).unwrap();
    let mut dirs = vec![bin];
    dirs.extend(path_dirs());
    assert_eq!(talk(launch(&dir, &dirs, &tmp.0), &tmp.0), "found");

    let plugin = tmp.0.join("the plugin");
    let release = plugin.join("hived/target/release");
    std::fs::create_dir_all(&release).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_hived"), release.join(EXE)).unwrap();
    let mut cmd = launch(&dir, &path_dirs(), &tmp.0);
    cmd.env("CLAUDE_PLUGIN_ROOT", &plugin);
    assert_eq!(talk(cmd, &tmp.0), "found");
}

#[test]
fn says_so_when_there_is_no_hived() {
    let tmp = TempDir::new("none");
    let out = launch(&tmp.0, &path_dirs(), &tmp.0).output().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("hived not found"), "{err}");
}
