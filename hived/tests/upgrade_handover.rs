//! T19: the dashboard port goes to the newest hived. Two (or three) real hived processes on one
//! scratch database and a spare port, made "older" and "newer" with `HIVED_TEST_BUILT`.
//! Nothing touches `~/.hive` or port 7473: HOME, HIVE_DB and HIVE_PORT are all test ones.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::time::{Duration, Instant};

const OLD: u64 = 1_000;
const NEW: u64 = 2_000;
const PROJECT: &str = "handover";

struct Scratch {
    dir: PathBuf,
    port: u16,
}

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "hived-t19-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("project")).unwrap();
        std::fs::write(
            dir.join("project").join("hive.toml"),
            format!("[project]\nname = \"{PROJECT}\"\n"),
        )
        .unwrap();
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        Scratch { dir, port }
    }

    fn db(&self) -> PathBuf {
        self.dir.join("hive.db")
    }

    fn cmd(&self, built: u64) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_hived"));
        c.env("HOME", self.dir.join("home"))
            .env("HIVE_DB", self.db())
            .env("HIVE_PORT", self.port.to_string())
            .env("HIVED_TEST_BUILT", built.to_string())
            .env_remove("HIVED_ASSETS");
        c
    }

    /// Plain `hived` (or `hived upgrade`) in the background, stderr to a file.
    fn spawn(&self, built: u64, args: &[&str], log: &str) -> Child {
        let err = std::fs::File::create(self.dir.join(log)).unwrap();
        self.cmd(built)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(err)
            .spawn()
            .unwrap()
    }

    fn run(&self, built: u64, args: &[&str]) -> Output {
        let mut child = self
            .cmd(built)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                child.kill().unwrap();
                panic!("hived {args:?} didn't finish in 30 s");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        child.wait_with_output().unwrap()
    }

    fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.dir.join("token"))
            .unwrap()
            .trim()
            .to_string()
    }

    /// The `built` of whatever serves the port, if anything answers.
    fn serving(&self) -> Option<u64> {
        let (status, body) = http(self.port, "GET", "/api/build", None, "").ok()?;
        if status != 200 {
            return None;
        }
        serde_json::from_str::<Value>(&body).ok()?["built"].as_u64()
    }

    fn wait_serving(&self, built: u64, within: Duration, what: &str) {
        let deadline = Instant::now() + within;
        loop {
            let now = self.serving();
            if now == Some(built) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: wanted build {built} serving, have {now:?}. Logs:\n{}",
                self.logs()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn logs(&self) -> String {
        let mut out = String::new();
        for e in std::fs::read_dir(&self.dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with(".log") {
                out += &format!("--- {name}\n{}\n", self.log(&name));
            }
        }
        out
    }

    fn user_version(&self) -> i64 {
        let c = rusqlite::Connection::open(self.db()).unwrap();
        c.pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Kills the process when the test ends, pass or fail.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn http(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &str,
) -> std::io::Result<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(t) = token {
        req += &format!("X-Hive-Token: {t}\r\n");
    }
    req += "\r\n";
    req += body;
    s.write_all(req.as_bytes())?;
    let mut raw = String::new();
    s.read_to_string(&mut raw)?;
    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = raw.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
    Ok((status, body.to_string()))
}

fn wait_exit(child: &mut Child, within: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + within;
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return Some(s);
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One `hived --mcp` in the scratch project, spoken to over stdio.
struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn start(s: &Scratch, built: u64, log: &str) -> Mcp {
        let err = std::fs::File::create(s.dir.join(log)).unwrap();
        let mut child = s
            .cmd(built)
            .arg("--mcp")
            .current_dir(s.dir.join("project"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(err)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut m = Mcp {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let init = m.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "t19", "version": "0"}}),
        );
        assert_eq!(init["serverInfo"]["name"], "hive", "{init}");
        m.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        m
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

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
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_newer_hived_takes_the_port_and_the_older_mcp_session_goes_on() {
    let s = Scratch::new("mcp");
    let mut old = Mcp::start(&s, OLD, "old.log");
    s.wait_serving(OLD, Duration::from_secs(10), "the first --mcp serves");

    // A live stream on the old one ends when it hands over, so the dashboard reconnects.
    let mut stream = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    stream
        .write_all(
            format!(
                "GET /api/projects/{PROJECT}/stream HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
                s.port
            )
            .as_bytes(),
        )
        .unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();

    let new = Killed(s.spawn(NEW, &[], "new.log"));
    s.wait_serving(NEW, Duration::from_secs(15), "the newer hived takes over");
    assert!(
        s.log("old.log").contains("the MCP session goes on"),
        "{}",
        s.logs()
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut buf = [0u8; 4096];
    let mut seen = Vec::new();
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break, // closed
            Ok(n) => {
                seen.extend_from_slice(&buf[..n]);
                // The chunked body's last chunk: the response ended.
                if seen.windows(5).any(|w| w == b"0\r\n\r\n") {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => panic!("reading the old hived's stream: {e}"),
        }
        assert!(
            Instant::now() < deadline,
            "the old hived's stream didn't end after the hand-over"
        );
    }

    // The older process keeps its MCP session...
    let r = old.request("tools/call", json!({"name": "list_tasks", "arguments": {}}));
    assert_ne!(r["isError"], json!(true), "{r}");
    assert!(old.child.try_wait().unwrap().is_none());

    // ...and doesn't grab the port back while the newer one runs: longer than its three tries
    // of 5 s that a free port would need.
    std::thread::sleep(Duration::from_secs(16));
    assert_eq!(s.serving(), Some(NEW), "{}", s.logs());

    // When the newer one goes, the older one serves again.
    drop(new);
    s.wait_serving(
        OLD,
        Duration::from_secs(40),
        "the older --mcp serves once the port stays free",
    );
}

#[test]
fn an_older_hived_leaves_a_newer_one_serving() {
    let s = Scratch::new("older");
    let _new = Killed(s.spawn(NEW, &[], "new.log"));
    s.wait_serving(NEW, Duration::from_secs(10), "the newer one serves");

    let out = s.run(OLD, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("as new as this one or newer"), "{err}");
    assert_eq!(s.serving(), Some(NEW));

    // Asking directly: no token is 401, an older build is 409; nothing changes.
    let old_build = json!({"version": "0.1.0", "commit": "x", "built": OLD, "schema": 999});
    let (status, _) = http(
        s.port,
        "POST",
        "/api/handover",
        None,
        &old_build.to_string(),
    )
    .unwrap();
    assert_eq!(status, 401);
    let (status, _) = http(
        s.port,
        "POST",
        "/api/handover",
        Some("not-the-token"),
        &old_build.to_string(),
    )
    .unwrap();
    assert_eq!(status, 401);
    let older = json!({"version": "0.1.0", "commit": "x", "built": OLD, "schema": 1});
    let (status, body) = http(
        s.port,
        "POST",
        "/api/handover",
        Some(&s.token()),
        &older.to_string(),
    )
    .unwrap();
    assert_eq!(status, 409, "{body}");
    assert_eq!(s.serving(), Some(NEW));
}

#[test]
fn the_build_route_shows_version_commit_and_start_time() {
    let s = Scratch::new("build");
    let _h = Killed(s.spawn(OLD, &[], "hived.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "serves");
    let (status, body) = http(s.port, "GET", "/api/build", None, "").unwrap();
    assert_eq!(status, 200);
    let b: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(b["version"], env!("CARGO_PKG_VERSION"));
    assert!(!b["commit"].as_str().unwrap().is_empty(), "{b}");
    assert!(b["started"].as_str().unwrap().ends_with('Z'), "{b}");
    assert!(b["schema"].as_u64().unwrap() >= 8, "{b}");
}

#[test]
fn upgrade_takes_over_after_the_migrations_pass_on_a_copy() {
    let s = Scratch::new("upgrade-ok");
    let mut old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "the old one serves");

    let _up = Killed(s.spawn(NEW, &["upgrade"], "upgrade.log"));
    s.wait_serving(NEW, Duration::from_secs(15), "hived upgrade takes over");
    let status = wait_exit(&mut old.0, Duration::from_secs(10))
        .expect("a plain hived exits once it hands over");
    assert!(status.success(), "{}", s.logs());
    assert!(
        s.log("upgrade.log").contains("no migrations pending"),
        "{}",
        s.logs()
    );

    // The same build again: nothing to do.
    let out = s.run(NEW, &["upgrade"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("already served by this build"), "{err}");
}

#[test]
fn a_failing_migration_leaves_the_old_hived_in_place() {
    let s = Scratch::new("upgrade-bad");
    let _old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "the old one serves");

    // Back to schema 7 with migration 8's tables still there: migration 8 now fails.
    {
        let c = rusqlite::Connection::open(s.db()).unwrap();
        c.pragma_update(None, "user_version", 7).unwrap();
    }

    let out = s.run(NEW, &["upgrade"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("refusing to upgrade"), "{err}");
    assert!(err.contains("migration 8"), "{err}");

    assert_eq!(s.serving(), Some(OLD), "the old hived still serves");
    assert_eq!(s.user_version(), 7, "the database itself wasn't migrated");
    let left: Vec<_> = std::fs::read_dir(&s.dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("upgrade-check"))
        .collect();
    assert!(left.is_empty(), "the copy was removed: {left:?}");
}
