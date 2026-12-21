//! `hived --mcp` in a scratch project (under the temp folder) leaves the live database alone:
//! no project row, no imported events. With `HIVE_DB` pointing at another file it registers as before.
//! Nothing touches the real `~/.hive` or port 7473: HOME, HIVE_DB and HIVE_PORT are all test ones.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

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

const EVENT: &str = r#"{"ts":"2026-12-20T15:37:58Z","project":"scratchtest","kind":"session.start","session":"s1","data":{"source":"startup","model":"m"}}"#;

fn spare_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn make_project(root: &Path) -> PathBuf {
    let project = root.join("project");
    std::fs::create_dir_all(project.join(".hive")).unwrap();
    std::fs::write(
        project.join("hive.toml"),
        "[project]\nname = \"scratchtest\"\n",
    )
    .unwrap();
    std::fs::write(project.join(".hive/events.jsonl"), format!("{EVENT}\n")).unwrap();
    project
}

/// Starts `hived --mcp` in `project`, talks MCP until a tool call answers, then kills it.
/// Returns the tool's answer text and what hived said on stderr.
fn run(project: &Path, home: &Path, db: &Path) -> (String, String) {
    let mut child: Child = Command::new(env!("CARGO_BIN_EXE_hived"))
        .arg("--mcp")
        .current_dir(project)
        .env("HOME", home)
        .env("HIVE_DB", db)
        .env("HIVE_PORT", spare_port().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start hived --mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut request = |id: u64, method: &str, params: Value| -> Value {
        let mut msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if id == 0 {
            msg = json!({"jsonrpc": "2.0", "method": method});
        }
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        if id == 0 {
            return Value::Null;
        }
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
    let init = request(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}),
    );
    assert!(init.get("error").is_none(), "{init}");
    request(0, "notifications/initialized", Value::Null);
    let answer = request(
        2,
        "tools/call",
        json!({"name": "list_tasks", "arguments": {}}),
    );
    let text = answer.to_string();
    child.kill().unwrap();
    child.wait().unwrap();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    (text, err)
}

fn count(db: &Path, table: &str) -> i64 {
    let conn = Connection::open(db).unwrap();
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn scratch_project_is_not_registered_in_the_live_db() {
    let tmp = TempDir::new("scratch-live");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = make_project(&tmp.0);
    let db = home.join(".hive/hive.db");

    let (answer, err) = run(&project, &home, &db);
    assert!(err.contains("is a scratch project"), "{err}");
    assert!(err.contains("Set HIVE_DB"), "{err}");
    assert!(
        answer.contains("hive.toml")
            || answer.contains("hive project")
            || answer.contains("isError"),
        "{answer}"
    );
    if db.exists() {
        assert_eq!(count(&db, "projects"), 0);
        assert_eq!(count(&db, "events"), 0);
    }
    assert!(
        !home.join(".hive").exists(),
        "the live db folder was created"
    );
}

#[test]
fn scratch_project_registers_when_hive_db_is_another_file() {
    let tmp = TempDir::new("scratch-other");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = make_project(&tmp.0);
    let db = tmp.0.join("other.db");

    let (_, err) = run(&project, &home, &db);
    assert!(!err.contains("is a scratch project"), "{err}");
    assert_eq!(count(&db, "projects"), 1);
    assert_eq!(count(&db, "events"), 1);
}
