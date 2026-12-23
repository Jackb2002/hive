//! End to end: several real `hived --mcp` processes, one temporary database, one spare port.
//! They all start in the same project, the first one serves the web server, and all race to
//! claim the same ready tasks. No task may be claimed twice, and every claim must show up as
//! events through the HTTP API and the live stream.
//! Nothing touches `~/.hive/hive.db` or port 7473: `HIVE_DB` and `HIVE_PORT` point elsewhere.

mod support;

use hived::mcp::project::real_path;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::{Arc, Barrier, mpsc};
use std::time::{Duration, Instant};

const CLAIMERS: usize = 8;
const TASKS: usize = 6;
const PROJECT: &str = "e2e";

fn board() -> String {
    let mut b = format!("# Board: {PROJECT}\n");
    for i in 1..=TASKS {
        b += &format!("\n## T{i}: Task {i}\n- status: planned\n- files: part{i}/**\n");
    }
    // Waits on T1, so it is never ready during the race.
    b += "\n## T99: Later\n- status: planned\n- depends: T1\n- files: later/**\n";
    b
}

/// One `hived --mcp`, spoken to over its stdin/stdout as an MCP client.
struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn start(project: &Path, db: &Path, port: u16) -> Mcp {
        let mut child = support::hived()
            .arg("--mcp")
            .current_dir(project)
            .env("HIVE_DB", db)
            .env("HIVE_PORT", port.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start hived --mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut mcp = Mcp {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let init = mcp.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "e2e", "version": "0"}
            }),
        );
        assert_eq!(init["serverInfo"]["name"], "hive", "{init}");
        mcp.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        mcp
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// Sends a request and returns its `result`, skipping anything else the server sends.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line).unwrap();
            assert!(
                n > 0,
                "hived --mcp closed stdout while waiting for {method}"
            );
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == json!(id) {
                assert!(msg.get("error").is_none(), "{method}: {msg}");
                return msg["result"].clone();
            }
        }
    }

    /// Calls a tool: `Ok(answer JSON)` or `Err(error text)`.
    fn call(&mut self, tool: &str, args: Value) -> Result<Value, String> {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}));
        let text = r["content"][0]["text"].as_str().unwrap().to_string();
        if r["isError"] == json!(true) {
            Err(text)
        } else {
            Ok(serde_json::from_str(&text).unwrap())
        }
    }

    /// Hangs up (the server exits when stdin closes) and returns what it said on stderr.
    fn finish(self) -> String {
        let Mcp {
            mut child, stdin, ..
        } = self;
        drop(stdin);
        let deadline = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                child.kill().unwrap();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut err = String::new();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .unwrap();
        child.wait().unwrap();
        err
    }
}

fn spare_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// An HTTP/1.0 GET, so the answer is the plain body up to the close (no chunking).
fn get(port: u16, path: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(s, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    let status = answer[9..12].parse().unwrap();
    let body = answer.split_once("\r\n\r\n").unwrap().1.to_string();
    (status, body)
}

fn get_json(port: u16, path: &str) -> Value {
    let (status, body) = get(port, path);
    assert_eq!(status, 200, "GET {path}: {body}");
    serde_json::from_str(&body).unwrap()
}

/// Waits until the web server answers for the project.
fn wait_for_web(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if TcpStream::connect(("127.0.0.1", port)).is_ok()
            && get(port, &format!("/api/projects/{PROJECT}")).0 == 200
        {
            return;
        }
        assert!(Instant::now() < deadline, "no web server on port {port}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Opens the project's live stream (starting after the newest event) and sends each event it
/// carries down the channel.
fn watch_stream(port: u16) -> mpsc::Receiver<Value> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "GET /api/projects/{PROJECT}/stream HTTP/1.0\r\nHost: localhost\r\nAccept: text/event-stream\r\n\r\n"
    )
    .unwrap();
    let mut reader = BufReader::new(s);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    assert!(status.contains(" 200 "), "stream: {status}");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in reader.lines() {
            let Ok(line) = line else { return };
            if let Some(data) = line.strip_prefix("data: ")
                && let Ok(event) = serde_json::from_str::<Value>(data)
                && tx.send(event).is_err()
            {
                return;
            }
        }
    });
    rx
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
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn parallel_claimers_never_claim_a_task_twice() {
    let tmp = TempDir::new("e2e");
    let project = tmp.0.join("project");
    std::fs::create_dir_all(project.join(".hive")).unwrap();
    std::fs::write(
        project.join("hive.toml"),
        format!("[project]\nname = \"{PROJECT}\"\n"),
    )
    .unwrap();
    std::fs::write(project.join(".hive/board.md"), board()).unwrap();
    // An event a hook wrote while hived was down: imported once at startup.
    std::fs::write(
        project.join(".hive/events.jsonl"),
        format!(
            "{}\n",
            json!({"ts": "2026-12-20T09:00:00Z", "project": PROJECT, "kind": "session.start",
                   "session": "old", "data": {"source": "startup"}})
        ),
    )
    .unwrap();
    let db = tmp.0.join("hive.db");
    let port = spare_port();

    // Start the claimers one after another, so the first is the one that gets the port.
    let mut first = Mcp::start(&project, &db, port);
    wait_for_web(port);
    let mut others: Vec<Mcp> = (1..CLAIMERS)
        .map(|_| Mcp::start(&project, &db, port))
        .collect();

    // The board came in from .hive/board.md once, not once per process.
    let tasks = first.call("list_tasks", json!({})).unwrap();
    assert_eq!(tasks.as_array().unwrap().len(), TASKS + 1, "{tasks}");
    let ready: Vec<String> = first
        .call("next_ready", json!({}))
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ready.len(), TASKS, "{ready:?}");

    let stream = watch_stream(port);

    // Every claimer tries every ready task, all at once, each starting at a different one.
    let barrier = Arc::new(Barrier::new(CLAIMERS));
    let mut handles = Vec::new();
    others.insert(0, first);
    for (n, mut mcp) in others.into_iter().enumerate() {
        let barrier = barrier.clone();
        let ready = ready.clone();
        handles.push(std::thread::spawn(move || {
            let branch = format!("wt/claimer-{n}");
            let mut won = Vec::new();
            barrier.wait();
            for k in 0..ready.len() {
                let id = &ready[(n + k) % ready.len()];
                let args =
                    json!({"id": id, "agent": "implementer", "level": "junior", "branch": branch});
                match mcp.call("claim_task", args) {
                    Ok(task) => {
                        assert_eq!(task["stage"], "building", "{task}");
                        assert_eq!(task["claim"]["branch"], json!(branch), "{task}");
                        won.push(id.clone());
                    }
                    Err(e) => assert!(
                        e.contains("already claimed") || e.contains("is not ready"),
                        "{id}: unexpected error `{e}`"
                    ),
                }
            }
            (branch, won, mcp)
        }));
    }
    let mut winner: BTreeMap<String, String> = BTreeMap::new();
    let mut claimers = Vec::new();
    for h in handles {
        let (branch, won, mcp) = h.join().unwrap();
        for id in won {
            if let Some(other) = winner.insert(id.clone(), branch.clone()) {
                panic!("{id} claimed twice: by {other} and {branch}");
            }
        }
        claimers.push(mcp);
    }
    assert_eq!(
        winner.keys().cloned().collect::<BTreeSet<_>>(),
        ready.iter().cloned().collect::<BTreeSet<_>>(),
        "every ready task claimed exactly once"
    );

    // Nothing is left to claim, and every process sees the same board.
    for mcp in &mut claimers {
        assert_eq!(mcp.call("next_ready", json!({})).unwrap(), json!([]));
    }

    // The HTTP API: tasks in building with the winning branch, one task.claim per task.
    let state = get_json(port, &format!("/api/projects/{PROJECT}"));
    assert_eq!(
        state["root"],
        json!(real_path(&project).unwrap().to_string_lossy()),
        "root recorded"
    );
    for t in state["tasks"].as_array().unwrap() {
        let id = t["id"].as_str().unwrap();
        if let Some(branch) = winner.get(id) {
            assert_eq!(t["stage"], "building", "{t}");
            assert_eq!(t["claim"]["branch"], json!(branch), "{t}");
        } else {
            assert_eq!(t["stage"], "planned", "{t}");
        }
    }
    let claims_in = |events: &[Value]| -> BTreeMap<String, String> {
        let mut seen = BTreeMap::new();
        for e in events.iter().filter(|e| e["kind"] == "task.claim") {
            let id = e["task"].as_str().unwrap().to_string();
            let branch = e["branch"].as_str().unwrap_or("").to_string();
            assert!(
                seen.insert(id.clone(), branch).is_none(),
                "two claims of {id}"
            );
        }
        seen
    };
    let events = state["events"].as_array().unwrap();
    assert_eq!(claims_in(events), winner, "task.claim events from the API");
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "session.start" && e["session"] == "old")
            .count(),
        1,
        "events.jsonl imported once"
    );
    let summary = get_json(port, "/api/projects");
    assert_eq!(summary[0]["counts"]["building"], json!(TASKS), "{summary}");

    // The live stream, opened before the race, carried every claim as it happened.
    let mut streamed = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while streamed
        .iter()
        .filter(|e: &&Value| e["kind"] == "task.claim")
        .count()
        < TASKS
    {
        let left = deadline.saturating_duration_since(Instant::now());
        match stream.recv_timeout(left) {
            Ok(e) => streamed.push(e),
            Err(_) => panic!("stream gave {streamed:?}"),
        }
    }
    assert_eq!(
        claims_in(&streamed),
        winner,
        "task.claim events from the stream"
    );

    // Exactly one process served the web server. The first, which serves it, hangs up last:
    // once it's gone, another one still running takes the port, as it should.
    let logs: Vec<String> = claimers.into_iter().rev().map(Mcp::finish).collect();
    let serving = logs.iter().filter(|l| l.contains("dashboard on")).count();
    assert_eq!(serving, 1, "{logs:#?}");
}

#[test]
fn web_server_moves_to_another_session_when_its_one_ends() {
    let tmp = TempDir::new("e2e-handover");
    let project = tmp.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("hive.toml"),
        format!("[project]\nname = \"{PROJECT}\"\n"),
    )
    .unwrap();
    let db = tmp.0.join("hive.db");
    let port = spare_port();

    let first = Mcp::start(&project, &db, port);
    wait_for_web(port);
    let mut second = Mcp::start(&project, &db, port);
    let log = first.finish();
    assert!(log.contains("dashboard on"), "{log}");

    // The second session takes the port over within its retry interval.
    std::thread::sleep(Duration::from_millis(200));
    wait_for_web(port);
    assert_eq!(second.call("list_tasks", json!({})).unwrap(), json!([]));
    assert!(second.finish().contains("dashboard on"));
}
