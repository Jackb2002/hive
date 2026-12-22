//! T25: `[organiser] overlap = "rebase"` lets overlapping tasks run at once, with a warning;
//! `refuse` (the default) is as before; serial files run alone under either. Projects are temp
//! git repos, the database is in memory and servers bind port 0: nothing touches `~/.hive`.

mod support;

use hived::board;
use hived::http;
use hived::model::{Level, Stage};
use hived::store::SqliteStore;
use hived::tools::{
    ClaimTaskInput, EditTaskInput, HiveTools, Listed, MoveTaskInput, Overlap, TaskView, ToolError,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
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

## T4: Manifest
- status: planned
- files: app/Cargo.toml, app/**

## T5: Lock
- status: planned
- files: Cargo.lock

## T6: Everything
- status: planned
- files: **

## T7: Manifest again
- status: planned
- files: app/Cargo.toml

## T8: After T1
- status: planned
- depends: T1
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
    let dir = std::env::temp_dir().join(format!(
        "hived-overlap-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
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

/// A temp repo with `toml` as its `hive.toml` (none when `None`) and [`BOARD`] on the board.
fn project(tag: &str, toml: Option<&str>) -> Project {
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
        .import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    Project {
        dir,
        root,
        store: Arc::new(store),
    }
}

impl Project {
    fn set(&self, toml: &str) {
        std::fs::write(self.root.join("hive.toml"), toml).unwrap();
    }

    fn claim(&self, id: &str) -> Result<TaskView, ToolError> {
        self.store.claim_task(ClaimTaskInput {
            id: id.into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: format!("wt/{id}"),
        })
    }

    fn ready(&self) -> Vec<String> {
        self.store
            .next_ready()
            .unwrap()
            .into_iter()
            .map(|v| v.task.id)
            .collect()
    }

    fn edit_files(&self, id: &str, files: &[&str]) -> Result<TaskView, ToolError> {
        self.store.edit_task(EditTaskInput {
            id: id.into(),
            title: None,
            spec: None,
            files: Some(files.iter().map(|f| f.to_string()).collect()),
            done_when: None,
            depends: None,
            role: None,
        })
    }
}

fn overlap(task: &str, files: &[&str]) -> Overlap {
    Overlap {
        task: task.into(),
        files: files.iter().map(|f| f.to_string()).collect(),
    }
}

fn serial_refusal(e: ToolError) -> (Vec<String>, Vec<String>) {
    match e {
        ToolError::SerialFiles { with, files, .. } => (with, files),
        e => panic!("not a serial-files refusal: {e}"),
    }
}

#[test]
fn refuse_is_the_default_and_anything_but_rebase_means_it() {
    let others = [
        None,
        Some(REFUSE.to_string()),
        Some(format!("{REFUSE}[organiser]\noverlap = \"refuse\"\n")),
        Some(format!("{REFUSE}[organiser]\noverlap = \"Rebase\"\n")),
        Some(format!("{REFUSE}[organiser]\noverlap = \"yes\"\n")),
        Some(format!("{REFUSE}[workflow]\noverlap = \"rebase\"\n")),
    ];
    for toml in others {
        let p = project("refuse", toml.as_deref());
        p.claim("T1").unwrap();
        let e = p.claim("T2").unwrap_err();
        assert_eq!(
            e.to_string(),
            "T2 touches the same files as T1 in progress",
            "{toml:?}"
        );
        assert!(!p.ready().contains(&"T2".to_string()), "{toml:?}");
        assert!(p.store.overlaps().unwrap().is_empty(), "{toml:?}");
    }
}

#[test]
fn rebase_allows_the_claim_and_lists_the_tasks_and_files() {
    let p = project("rebase", Some(&rebase()));
    p.claim("T1").unwrap();
    assert!(p.ready().contains(&"T2".to_string()));
    let listed = p.store.overlaps().unwrap();
    assert_eq!(listed["T2"], [overlap("T1", &["core/**"])]);
    assert!(!listed.contains_key("T3"), "{listed:?}");
    // T8 depends on T1, so it isn't startable and its files don't count.
    assert!(!listed.contains_key("T8"), "{listed:?}");

    let v = p.claim("T2").unwrap();
    assert_eq!(v.task.stage, Stage::Building);
    let listed = p.store.overlaps().unwrap();
    assert_eq!(listed["T2"], [overlap("T1", &["core/**"])]);
    assert_eq!(listed["T1"], [overlap("T2", &["core/api.rs"])]);
}

#[test]
fn a_view_without_overlaps_serializes_as_before() {
    let p = project("wire", Some(&rebase()));
    let v = p.claim("T1").unwrap();
    let plain = serde_json::to_value(&v).unwrap();
    let listed = Listed::new(v, &mut Default::default());
    assert_eq!(serde_json::to_value(&listed).unwrap(), plain);
    // An older hived's answer, with no `overlaps`, still reads.
    let back: Listed = serde_json::from_value(plain).unwrap();
    assert!(back.overlaps.is_empty());
}

#[test]
fn serial_files_run_alone_under_both_settings() {
    for toml in [REFUSE.to_string(), rebase()] {
        // The same serial file: under refuse that is already a plain overlap.
        let p = project("serial-same", Some(&toml));
        p.claim("T4").unwrap();
        assert!(!p.ready().contains(&"T7".to_string()));
        let e = p.claim("T7").unwrap_err();
        if toml == REFUSE {
            assert_eq!(e.to_string(), "T7 touches the same files as T4 in progress");
        } else {
            assert_eq!(
                serial_refusal(e),
                (vec!["T4".into()], vec!["app/Cargo.toml".into()])
            );
        }

        // A different one each: no file in common, still refused, naming the task and files.
        assert!(!p.ready().contains(&"T5".to_string()), "{toml}");
        let e = p.claim("T5").unwrap_err();
        assert_eq!(
            e.to_string(),
            "T5 touches serial files (app/Cargo.toml, Cargo.lock), and so does T4 in progress: \
             they run one at a time"
        );
        // A task away from the serial files is fine.
        p.claim("T3").unwrap();
    }
}

#[test]
fn a_broad_glob_that_reaches_a_serial_file_counts() {
    let p = project("serial-broad", Some(&rebase()));
    p.claim("T5").unwrap();
    let (with, files) = serial_refusal(p.claim("T6").unwrap_err());
    assert_eq!(with, ["T5"]);
    assert_eq!(files, ["app/Cargo.toml", "Cargo.lock"]);

    // And the other way round: the broad one running blocks the lock file.
    let p = project("serial-broad-2", Some(&rebase()));
    p.claim("T6").unwrap();
    assert_eq!(serial_refusal(p.claim("T5").unwrap_err()).0, ["T6"]);
    // Overlapping it away from serial files would be fine, but T6 touches them all.
    p.claim("T3").unwrap();
}

#[test]
fn serial_entries_may_be_globs_with_braces() {
    let toml = "[project]\nname = \"kiln\"\nserial_files = \"**/{Cargo.toml,Cargo.lock}, x.json\"\n\
                [organiser]\noverlap = \"rebase\"\n";
    let p = project("serial-glob", Some(toml));
    p.claim("T7").unwrap();
    let (with, files) = serial_refusal(p.claim("T5").unwrap_err());
    assert_eq!(with, ["T7"]);
    assert_eq!(files, ["**/{Cargo.toml,Cargo.lock}"]);
}

#[test]
fn a_dependency_does_not_excuse_serial_files() {
    // T3 is at work, then edited to depend on the running T1 and to change the lock file: the
    // dependency doesn't make them run one after the other, so it is still refused.
    let p = project("serial-depends", Some(&rebase()));
    p.edit_files("T1", &["core/**", "app/Cargo.toml"]).unwrap();
    p.claim("T3").unwrap();
    p.claim("T1").unwrap();
    let e = p.store.edit_task(EditTaskInput {
        id: "T3".into(),
        title: None,
        spec: None,
        files: Some(vec!["Cargo.lock".into()]),
        done_when: None,
        depends: Some(vec!["T1".into()]),
        role: None,
    });
    assert_eq!(serial_refusal(e.unwrap_err()).0, ["T1"]);
}

#[test]
fn edit_task_follows_the_setting() {
    let p = project("edit", Some(REFUSE));
    p.claim("T1").unwrap();
    p.claim("T3").unwrap();
    let e = p.edit_files("T3", &["core/api.rs"]).unwrap_err();
    assert_eq!(e.to_string(), "T3 touches the same files as T1 in progress");
    p.set(&rebase());
    p.edit_files("T3", &["core/api.rs"]).unwrap();
    // Serial files are refused either way.
    p.edit_files("T1", &["core/**", "Cargo.lock"]).unwrap();
    let e = p.edit_files("T3", &["app/Cargo.toml"]).unwrap_err();
    assert_eq!(serial_refusal(e).0, ["T1"]);
    p.set(REFUSE);
    let e = p.edit_files("T3", &["app/Cargo.toml"]).unwrap_err();
    assert_eq!(serial_refusal(e).0, ["T1"]);
}

#[test]
fn the_setting_is_read_at_each_call() {
    let p = project("live", Some(REFUSE));
    p.claim("T1").unwrap();
    assert!(p.claim("T2").is_err());
    p.set(&rebase());
    p.claim("T2").unwrap();
}

#[test]
fn a_returned_view_is_ready_by_the_same_setting() {
    let p = project("released", Some(&rebase()));
    p.claim("T1").unwrap();
    p.claim("T2").unwrap();
    let v = p
        .store
        .release_task(hived::tools::TaskIdInput { id: "T2".into() })
        .unwrap();
    assert!(v.ready, "rebase: still ready beside T1");
    p.claim("T2").unwrap();
    let v = p
        .store
        .move_task(MoveTaskInput {
            id: "T2".into(),
            to: Stage::Planned,
            reason: None,
        })
        .unwrap();
    assert!(v.ready);
}

#[test]
fn the_main_checkouts_hive_toml_counts_not_a_worktrees() {
    for (main, copy, allowed) in [
        (REFUSE.to_string(), rebase(), false),
        (rebase(), REFUSE.to_string(), true),
    ] {
        let p = project("worktree", Some(&main));
        git(&p.root, &["add", "hive.toml"]);
        git(&p.root, &["commit", "-qm", "start"]);
        let tree = p.dir.join("child tree");
        git(
            &p.root,
            &["worktree", "add", "-q", "-b", "t2", &tree.to_string_lossy()],
        );
        std::fs::write(tree.join("hive.toml"), &copy).unwrap();
        // A hived run in the worktree registers its `hive.toml` text, and v1 its folder too.
        p.store
            .register_project("kiln", &tree.to_string_lossy(), &copy)
            .unwrap();
        p.claim("T1").unwrap();
        assert_eq!(p.claim("T2").is_ok(), allowed, "main: {main}");
    }
}

async fn serve(p: &Project) -> SocketAddr {
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, p.store.clone(), TOKEN.into()));
    addr
}

async fn send(addr: SocketAddr, method: &str, path: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\
         X-Hive-Token: {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn start_card(addr: SocketAddr, id: &str) -> (u16, Value) {
    let path = format!("/api/projects/kiln/tasks/{id}/move");
    send(addr, "POST", &path, &json!({"to": "building"}).to_string()).await
}

#[tokio::test]
async fn the_dashboards_start_follows_the_setting() {
    let p = project("start", Some(REFUSE));
    p.claim("T1").unwrap();
    p.claim("T4").unwrap();
    let addr = serve(&p).await;
    let (st, v) = start_card(addr, "T2").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(
        v["error"],
        "T2 can't start: it changes files T1 is using (core/**)."
    );
    let serial = "T5 can't start: it touches serial files (app/Cargo.toml, Cargo.lock), \
                  and so does T4. They run one at a time.";
    let (st, v) = start_card(addr, "T5").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(v["error"], serial);

    p.set(&rebase());
    let (st, v) = start_card(addr, "T5").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(v["error"], serial);
    let (st, v) = start_card(addr, "T2").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["requested"], true);
    assert_eq!(v["task"]["ready"], true);
}

#[tokio::test]
async fn the_project_route_carries_overlaps() {
    let p = project("route", Some(&rebase()));
    p.claim("T1").unwrap();
    p.claim("T2").unwrap();
    let addr = serve(&p).await;
    let (st, v) = send(addr, "GET", "/api/projects/kiln", "").await;
    assert_eq!(st, 200);
    let task = |id: &str| {
        v["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        task("T2")["overlaps"],
        json!([{"task": "T1", "files": ["core/**"]}])
    );
    assert!(task("T3").get("overlaps").is_none());
    p.set(REFUSE);
    let (_, v) = send(addr, "GET", "/api/projects/kiln", "").await;
    assert!(!v.to_string().contains("\"overlaps\""));
}

/// The claim result a session sees: a real `hived --mcp` with its own database and port.
#[test]
fn the_mcp_tools_answer_with_the_warning() {
    let p = project("mcp", None);
    let toml = rebase();
    p.set(&toml);
    let db = p.dir.join("hive.db");
    {
        let s = SqliteStore::open(&db).unwrap().with_project("kiln");
        s.register_project("kiln", &p.root.to_string_lossy(), &toml)
            .unwrap();
        s.import_board("kiln", &board::parse(BOARD).unwrap())
            .unwrap();
    }
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut child = support::hived()
        .arg("--mcp")
        .current_dir(&p.root)
        .env("HIVE_DB", &db)
        .env("HIVE_PORT", port.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |id: u64, method: &str, params: Value| -> Value {
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        )
        .unwrap();
        loop {
            let mut line = String::new();
            assert!(stdout.read_line(&mut line).unwrap() > 0, "{method}: closed");
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == json!(id) {
                return msg["result"].clone();
            }
        }
    };
    ask(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "t", "version": "0"}}),
    );
    let mut call = |id: u64, tool: &str, args: Value| -> Value {
        let r = ask(id, "tools/call", json!({"name": tool, "arguments": args}));
        let text = r["content"][0]["text"].as_str().unwrap().to_string();
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    };
    let claim = |id: &str| json!({"id": id, "agent": "implementer", "level": "senior", "branch": format!("wt/{id}")});
    let first = call(2, "claim_task", claim("T1"));
    assert!(first.get("overlaps").is_none(), "{first}");
    let warned = json!([{"task": "T1", "files": ["core/**"]}]);
    let ready = call(3, "next_ready", json!({}));
    let t2 = ready.as_array().unwrap().iter().find(|t| t["id"] == "T2");
    assert_eq!(t2.unwrap()["overlaps"], warned, "{ready}");
    let second = call(4, "claim_task", claim("T2"));
    assert_eq!(second["stage"], "building", "{second}");
    assert_eq!(second["overlaps"], warned);
    let all = call(5, "list_tasks", json!({"stage": "building"}));
    assert_eq!(all[1]["overlaps"], warned, "{all}");
    let serial = call(6, "claim_task", claim("T4"));
    assert_eq!(serial["stage"], "building", "{serial}");
    let refused = call(7, "claim_task", claim("T5"));
    assert_eq!(
        refused,
        "T5 touches serial files (app/Cargo.toml, Cargo.lock), and so does T4 in progress: \
         they run one at a time"
    );
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
}
