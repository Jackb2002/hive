//! In a scratch project on the live database, hive's tools say why hive is off ("this is a
//! scratch project ... set HIVE_DB ..."), not that there is no hive.toml. A folder with no
//! hive.toml still gets the "no hive.toml" answer.
//! Nothing touches the real `~/.hive` or port 7473: HOME, HIVE_DB and HIVE_PORT are all test ones.

use hived::mcp::Unavailable;
use hived::tools::{HiveTools, ListTasksInput, ToolError};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const SCRATCH: &str =
    "this is a scratch project, so hive is off; set HIVE_DB to use a test database";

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
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn spare_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Starts `hived --mcp` in `dir` with `HOME=home` and `HIVE_DB=db`, calls each tool in `calls`,
/// then kills it. Returns each call's (isError, text).
fn call_tools(dir: &Path, home: &Path, db: &Path, calls: &[(&str, Value)]) -> Vec<(bool, String)> {
    let mut child: Child = Command::new(env!("CARGO_BIN_EXE_hived"))
        .arg("--mcp")
        .current_dir(dir)
        .env("HOME", home)
        .env("HIVE_DB", db)
        .env("HIVE_PORT", spare_port().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start hived --mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut send = |msg: Value| {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    };
    let mut wait_for = |id: u64| -> Value {
        loop {
            let mut line = String::new();
            assert!(
                stdout.read_line(&mut line).unwrap() > 0,
                "hived closed stdout"
            );
            let m: Value = serde_json::from_str(&line).unwrap();
            if m["id"] == json!(id) {
                return m;
            }
        }
    };
    send(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params":
        {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}),
    );
    let init = wait_for(1);
    assert!(init.get("error").is_none(), "{init}");
    send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let mut answers = Vec::new();
    for (i, (name, args)) in calls.iter().enumerate() {
        let id = 2 + i as u64;
        send(json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": args}}));
        let m = wait_for(id);
        let result = &m["result"];
        answers.push((
            result["isError"].as_bool().unwrap_or(false),
            result["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        ));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    answers
}

#[test]
fn the_scratch_error_names_the_way_out() {
    assert_eq!(ToolError::ScratchProject.to_string(), SCRATCH);
    let tools = Unavailable::scratch_project();
    assert!(matches!(tools.roundup(), Err(ToolError::ScratchProject)));
    assert!(matches!(
        tools.list_tasks(ListTasksInput::default()),
        Err(ToolError::ScratchProject)
    ));
}

#[test]
fn scratch_project_on_the_live_db_says_scratch_not_no_hive_toml() {
    let tmp = TempDir::new("scratch-error");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("hive.toml"),
        "[project]\nname = \"scratcherror\"\n",
    )
    .unwrap();
    // HIVE_DB names HOME's live database, so hived treats it as the live one.
    let live = home.join(".hive/hive.db");

    let answers = call_tools(
        &project,
        &home,
        &live,
        &[
            ("list_tasks", json!({})),
            ("roundup", json!({})),
            (
                "claim_task",
                json!({"id": "T1", "agent": "implementer", "level": "senior", "branch": "b"}),
            ),
        ],
    );
    for (is_error, text) in answers {
        assert!(is_error, "{text}");
        assert_eq!(text, SCRATCH);
        assert!(!text.contains("hive.toml"), "{text}");
    }
    assert!(
        !home.join(".hive").exists(),
        "the live db folder was created"
    );
}

#[test]
fn no_hive_toml_still_says_no_hive_toml() {
    let tmp = TempDir::new("scratch-error-none");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let empty = tmp.0.join("empty");
    std::fs::create_dir_all(&empty).unwrap();

    let answers = call_tools(
        &empty,
        &home,
        &home.join(".hive/hive.db"),
        &[("list_tasks", json!({}))],
    );
    let (is_error, text) = &answers[0];
    assert!(is_error, "{text}");
    assert_eq!(text, &ToolError::NoProject.to_string());
}
