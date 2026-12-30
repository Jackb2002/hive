//! Edge tests for T19 (the dashboard port handed to the newest hived, and `hived upgrade`), on
//! top of tests/upgrade_handover.rs. Real hived processes on a scratch database and a spare
//! port, made "older" and "newer" with `HIVED_TEST_BUILT`; fake holders stand in for whatever
//! else might hold the port. HOME, HIVE_DB and HIVE_PORT are always temp values, so ~/.hive and
//! port 7473 are never touched.

mod support;

use hived::db;
use hived::upgrade::{Build, check_migrations_on_copy};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const OLD: u64 = 1_000;
const MID: u64 = 1_500;
const NEW: u64 = 2_000;
const PROJECT: &str = "upgrade-edges";

fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

struct Scratch {
    dir: PathBuf,
    port: u16,
}

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "hived-t19-edges-{tag}-{}-{}",
            std::process::id(),
            nanos()
        ));
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("project")).unwrap();
        std::fs::write(
            dir.join("project").join("hive.toml"),
            format!("[project]\nname = \"{PROJECT}\"\n"),
        )
        .unwrap();
        Scratch {
            dir,
            port: support::spare_port(),
        }
    }

    fn db(&self) -> PathBuf {
        self.dir.join("hive.db")
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn cmd(&self, built: u64) -> Command {
        let mut c = support::hived();
        c.env("HOME", self.dir.join("home"))
            .env("HIVE_DB", self.db())
            .env("HIVE_PORT", self.port.to_string())
            .env("HIVED_TEST_BUILT", built.to_string())
            .env_remove("HIVED_ASSETS");
        c
    }

    /// `hived` (or `hived upgrade`) in the background, stderr to a log file.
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

    /// `hived` that must finish on its own, within 30 s.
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

    fn token(&self) -> String {
        std::fs::read_to_string(self.dir.join("token"))
            .unwrap()
            .trim()
            .to_string()
    }

    /// `GET /api/build` of whatever serves the port, if anything does.
    fn serving(&self) -> Option<Value> {
        let (status, body) = raw(
            self.port,
            Some(&self.host()),
            "GET",
            "/api/build",
            None,
            b"",
        )
        .ok()?;
        if status != 200 {
            return None;
        }
        serde_json::from_str(&body).ok()
    }

    fn served_built(&self) -> Option<u64> {
        self.serving()?["built"].as_u64()
    }

    fn wait_serving(&self, built: u64, within: Duration, what: &str) {
        let deadline = Instant::now() + within;
        loop {
            let now = self.served_built();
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

    /// `POST /api/handover` with the given token and raw body.
    fn handover(&self, token: Option<&str>, body: &[u8]) -> (u16, String) {
        raw(
            self.port,
            Some(&self.host()),
            "POST",
            "/api/handover",
            token,
            body,
        )
        .unwrap()
    }

    fn user_version(&self) -> i64 {
        let c = rusqlite::Connection::open(self.db()).unwrap();
        c.pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap()
    }

    fn set_user_version(&self, v: i64) {
        let c = rusqlite::Connection::open(self.db()).unwrap();
        c.pragma_update(None, "user_version", v).unwrap();
    }

    /// Files in the scratch folder left by an upgrade check.
    fn leftovers(&self) -> Vec<String> {
        std::fs::read_dir(&self.dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains("upgrade-check"))
            .collect()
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

fn is_running(child: &mut Child) -> bool {
    child.try_wait().unwrap().is_none()
}

/// One HTTP/1.1 request, tolerant of early server closes (a `413` can arrive before the body
/// is sent). `host: None` sends no Host header. Returns status 0 when no status line came back.
fn raw(
    port: u16,
    host: Option<&str>,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &[u8],
) -> std::io::Result<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(8)))?;
    let mut head = format!("{method} {path} HTTP/1.1\r\n");
    if let Some(h) = host {
        head += &format!("Host: {h}\r\n");
    }
    head += &format!(
        "Connection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(t) = token {
        head += &format!("X-Hive-Token: {t}\r\n");
    }
    head += "\r\n";
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|x| x.1.to_string())
        .unwrap_or_default();
    Ok((status, body))
}

fn build_json(built: u64, schema: u64) -> Vec<u8> {
    json!({"version": "9.9.9", "commit": "other", "built": built, "schema": schema})
        .to_string()
        .into_bytes()
}

/// Reads one request off `s`, body included; its method and path.
fn read_request(s: &mut TcpStream) -> Option<(String, String)> {
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match s.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return None,
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut parts = head.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let len: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    let _ = s.read_exact(&mut body);
    Some((method, path))
}

fn reply(s: &mut TcpStream, status: u16, text: &str) {
    let resp = format!(
        "HTTP/1.1 {status} Fake\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = s.write_all(resp.as_bytes());
}

/// The next connection to `listener`, or `None` once `deadline` has passed.
fn accept_by(listener: &TcpListener, deadline: Instant) -> Option<TcpStream> {
    listener.set_nonblocking(true).unwrap();
    loop {
        match listener.accept() {
            Ok((s, _)) => {
                s.set_nonblocking(false).unwrap();
                return Some(s);
            }
            Err(_) if Instant::now() >= deadline => return None,
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Fake whatever holds the port. `answer(method, path)` gives `(status, body)`, status 0 to
/// close the connection without a word, or `None` to hold it open without one.
fn fake_holder(
    answer: impl Fn(&str, &str) -> Option<(u16, String)> + Send + Sync + 'static,
) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { continue };
            let answer = answer.clone();
            std::thread::spawn(move || {
                let Some((method, path)) = read_request(&mut s) else {
                    return;
                };
                match answer(&method, &path) {
                    None => std::thread::sleep(Duration::from_secs(60)),
                    Some((0, _)) => {}
                    Some((status, text)) => reply(&mut s, status, &text),
                }
            });
        }
    });
    port
}

fn old_build_json() -> String {
    json!({"version": "0.1.0", "commit": "fake", "built": OLD, "schema": 1,
           "started": "2026-12-21T10:00:00Z", "pid": 1})
    .to_string()
}

/// Removes the leftovers of a unit-test folder, restoring write access first.
struct UnitDir(PathBuf);

impl Drop for UnitDir {
    fn drop(&mut self) {
        #[cfg(unix)]
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn unit_dir(tag: &str) -> (UnitDir, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "hived-t19-edges-unit-{tag}-{}-{}",
        std::process::id(),
        nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    (UnitDir(dir.clone()), dir.join("hive.db"))
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

// ---------------------------------------------------------------------------------------------
// POST /api/handover: bad bodies, host and token guard, equal and newer builds.
// ---------------------------------------------------------------------------------------------

#[test]
fn handover_refuses_a_body_that_is_not_a_build() {
    let s = Scratch::new("body");
    let _old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "the old one serves");
    let token = s.token();

    let bad: Vec<&[u8]> = vec![
        b"not json",
        b"",
        b"   ",
        b"{}",
        b"[]",
        b"null",
        b"{\"version\":",
        br#"{"version":"9.9.9","commit":"x","built":"2000","schema":9}"#,
        br#"{"version":"9.9.9","commit":"x","built":-5,"schema":9}"#,
        br#"{"version":"9.9.9","commit":"x","built":2000}"#,
        &[0xff, 0xfe, 0x00],
    ];
    for body in bad {
        let (status, answer) = s.handover(Some(&token), body);
        assert_eq!(
            status,
            400,
            "body {:?} answered {status}: {answer}",
            String::from_utf8_lossy(body)
        );
    }
    assert_eq!(s.served_built(), Some(OLD), "{}", s.logs());
}

#[test]
fn handover_is_guarded_by_host_and_token_before_it_reads_anything() {
    let s = Scratch::new("guard");
    let mut old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "the old one serves");
    let token = s.token();
    let newer = build_json(NEW, 999);

    // Wrong or missing Host: 421, whatever the token says.
    let port = s.port;
    for host in [
        Some(format!("evil.example:{port}")),
        Some(format!("127.0.0.1.evil.example:{port}")),
        Some(format!("127.0.0.1:{}", port.wrapping_add(1))),
        Some("[::1]:".to_string() + &port.to_string()),
        Some(String::new()),
        None,
    ] {
        let (status, body) = raw(
            port,
            host.as_deref(),
            "POST",
            "/api/handover",
            Some(&token),
            &newer,
        )
        .unwrap();
        assert_eq!(status, 421, "Host {host:?} answered {status}: {body}");
    }
    assert_eq!(
        s.served_built(),
        Some(OLD),
        "a refused Host changed nothing"
    );

    // Right Host, wrong tokens: 401, and the token is compared exactly.
    let upper = token.to_ascii_uppercase();
    let zeros = "0".repeat(64);
    let short = token[..63].to_string();
    let bads: Vec<Option<&str>> = vec![
        None,
        Some(""),
        Some(upper.as_str()),
        Some(zeros.as_str()),
        Some(short.as_str()),
    ];
    for bad in bads {
        let (status, body) = s.handover(bad, &newer);
        assert_eq!(status, 401, "token {bad:?} answered {status}: {body}");
    }
    assert_eq!(s.served_built(), Some(OLD));

    // `localhost` is allowed too: the same request with the right token hands over.
    let (status, body) = raw(
        port,
        Some(&format!("localhost:{port}")),
        "POST",
        "/api/handover",
        Some(&token),
        &newer,
    )
    .unwrap();
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"handed_over\":true"), "{body}");
    assert!(
        wait_exit(&mut old.0, Duration::from_secs(10)).is_some_and(|s| s.success()),
        "the plain hived that handed over exits: {}",
        s.logs()
    );
    assert_eq!(
        s.serving(),
        None,
        "nothing serves the port once it has been handed over"
    );
}

#[test]
fn handover_compares_schema_before_build_time_and_refuses_the_same_build() {
    let s = Scratch::new("order");
    let mut new = Killed(s.spawn(NEW, &[], "new.log"));
    s.wait_serving(NEW, Duration::from_secs(10), "the newer one serves");
    let token = s.token();
    let me = s.serving().unwrap();

    // Exactly this build: equal, so 409.
    let (status, body) = s.handover(Some(&token), me.to_string().as_bytes());
    assert_eq!(status, 409, "{body}");

    // Same build time, older schema: not newer, 409.
    let (status, body) = s.handover(Some(&token), &build_json(NEW, 1));
    assert_eq!(status, 409, "{body}");

    // Equal schema and build time, other commit and pid: still not newer.
    let mut twin = me.clone();
    twin["commit"] = json!("someone-else");
    twin["pid"] = json!(4242);
    twin["started"] = json!("2030-01-01T00:00:00Z");
    let (status, body) = s.handover(Some(&token), twin.to_string().as_bytes());
    assert_eq!(
        status, 409,
        "commit, pid and start time don't count: {body}"
    );
    assert_eq!(s.served_built(), Some(NEW));

    // An older build time but a higher schema is newer: schema decides first.
    let (status, body) = s.handover(Some(&token), &build_json(OLD, 999));
    assert_eq!(status, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["handed_over"], json!(true));
    assert_eq!(
        v["from"]["built"],
        json!(NEW),
        "the answer names the holder that gave way"
    );
    assert!(
        wait_exit(&mut new.0, Duration::from_secs(10)).is_some_and(|s| s.success()),
        "{}",
        s.logs()
    );
}

#[test]
fn handover_with_an_oversized_body_is_refused_and_the_holder_keeps_serving() {
    let s = Scratch::new("huge");
    let _old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "the old one serves");
    let token = s.token();

    let mut body =
        b"{\"version\":\"9.9.9\",\"commit\":\"x\",\"built\":2000,\"schema\":999,\"pad\":\""
            .to_vec();
    body.resize(3 * 1024 * 1024, b'a');
    body.extend_from_slice(b"\"}");
    let (status, answer) = s.handover(Some(&token), &body);
    assert_eq!(status, 413, "a 3 MB body answered {status}: {answer}");
    assert_eq!(s.served_built(), Some(OLD), "{}", s.logs());
}

#[test]
fn the_build_and_handover_routes_only_take_their_own_methods() {
    let s = Scratch::new("methods");
    let _old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "the old one serves");
    let token = s.token();
    let host = s.host();

    let (status, _) = raw(
        s.port,
        Some(&host),
        "POST",
        "/api/build",
        Some(&token),
        b"{}",
    )
    .unwrap();
    assert_eq!(status, 405, "POST /api/build");
    let (status, _) = raw(
        s.port,
        Some(&host),
        "GET",
        "/api/handover",
        Some(&token),
        b"",
    )
    .unwrap();
    assert_eq!(status, 405, "GET /api/handover");
    assert_eq!(s.served_built(), Some(OLD));
}

// ---------------------------------------------------------------------------------------------
// Several hived builds on one port.
// ---------------------------------------------------------------------------------------------

#[test]
fn three_hived_one_after_another_converge_on_the_newest() {
    let s = Scratch::new("three-seq");
    let mut old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "the old one serves");

    let mut mid = Killed(s.spawn(MID, &[], "mid.log"));
    s.wait_serving(MID, Duration::from_secs(15), "the middle one takes over");
    assert!(
        wait_exit(&mut old.0, Duration::from_secs(10)).is_some_and(|s| s.success()),
        "the old one exits after handing over: {}",
        s.logs()
    );

    let mut new = Killed(s.spawn(NEW, &[], "new.log"));
    s.wait_serving(NEW, Duration::from_secs(15), "the newest takes over");
    assert!(
        wait_exit(&mut mid.0, Duration::from_secs(10)).is_some_and(|s| s.success()),
        "the middle one exits after handing over: {}",
        s.logs()
    );
    assert!(is_running(&mut new.0), "{}", s.logs());

    // The served build is the newest process, and it says when it started.
    let me = s.serving().unwrap();
    assert_eq!(me["pid"], json!(new.0.id()), "{me}");

    // Latecomers, older or the same as the holder, are refused and change nothing.
    for built in [OLD, MID, NEW] {
        let out = s.run(built, &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "built {built}: {err}");
        assert!(
            err.contains("as new as this one or newer"),
            "built {built}: {err}"
        );
    }
    assert_eq!(s.served_built(), Some(NEW));
}

#[test]
fn three_hived_started_at_once_settle_on_the_newest() {
    let s = Scratch::new("three-race");
    let mut old = Killed(s.spawn(OLD, &[], "old.log"));
    let mut mid = Killed(s.spawn(MID, &[], "mid.log"));
    let mut new = Killed(s.spawn(NEW, &[], "new.log"));
    s.wait_serving(NEW, Duration::from_secs(40), "the newest ends up serving");

    let deadline = Instant::now() + Duration::from_secs(40);
    while is_running(&mut old.0) || is_running(&mut mid.0) {
        assert!(
            Instant::now() < deadline,
            "the older two should have exited by now. Logs:\n{}",
            s.logs()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(is_running(&mut new.0), "{}", s.logs());
    assert_eq!(s.served_built(), Some(NEW));
}

#[test]
fn two_newest_racing_for_a_port_held_by_an_old_one_leave_one_server() {
    let s = Scratch::new("two-new");
    let _old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "the old one serves");

    let mut a = Killed(s.spawn(NEW, &[], "a.log"));
    let mut b = Killed(s.spawn(NEW, &[], "b.log"));
    s.wait_serving(NEW, Duration::from_secs(20), "one of the two serves");

    // The loser gives up after its bind window (10 s); the winner keeps running.
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let (ra, rb) = (is_running(&mut a.0), is_running(&mut b.0));
        if ra != rb {
            let pid = s.serving().unwrap()["pid"].clone();
            let winner = if ra { a.0.id() } else { b.0.id() };
            assert_eq!(pid, json!(winner), "the survivor is the one serving");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "both or neither survived: {ra} {rb}\n{}",
            s.logs()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(s.served_built(), Some(NEW));
}

// ---------------------------------------------------------------------------------------------
// Holders that can't or won't hand over.
// ---------------------------------------------------------------------------------------------

#[test]
fn a_silent_holder_is_refused_within_the_ask_timeout() {
    let mut s = Scratch::new("silent");
    s.port = fake_holder(|_, _| None);
    let started = Instant::now();
    let out = s.run(NEW, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("can't hand over"), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn a_holder_answering_non_json_to_build_is_refused() {
    let mut s = Scratch::new("garbage-build");
    s.port = fake_holder(|_, _| Some((200, "hello, I am not hived".to_string())));
    let out = s.run(NEW, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("can't hand over"), "{err}");
}

#[test]
fn a_holder_answering_404_to_build_is_refused() {
    let mut s = Scratch::new("not-hived");
    s.port = fake_holder(|_, _| Some((404, "{\"error\":\"nope\"}".to_string())));
    let out = s.run(NEW, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("can't hand over"), "{err}");
}

#[test]
fn an_older_holder_that_refuses_the_handover_says_why() {
    let mut s = Scratch::new("refuses");
    s.port = fake_holder(|method, path| match (method, path) {
        ("GET", "/api/build") => Some((200, old_build_json())),
        ("POST", "/api/handover") => Some((500, "{\"error\":\"boom\"}".to_string())),
        _ => Some((404, String::new())),
    });
    let out = s.run(NEW, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("wouldn't hand over (500)"), "{err}");
    assert!(err.contains("boom"), "{err}");
}

#[test]
fn a_holder_that_agrees_but_never_lets_go_is_given_up_on() {
    let mut s = Scratch::new("never-frees");
    s.port = fake_holder(|method, path| match (method, path) {
        ("GET", "/api/build") => Some((200, old_build_json())),
        ("POST", "/api/handover") => Some((200, "{\"handed_over\":true}".to_string())),
        _ => Some((404, String::new())),
    });
    let started = Instant::now();
    let out = s.run(NEW, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("still taken"), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(25),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn a_holder_that_always_drops_the_ask_is_given_up_on_with_the_reason() {
    let mut s = Scratch::new("drops");
    s.port = fake_holder(|method, path| match (method, path) {
        ("GET", "/api/build") => Some((200, old_build_json())),
        ("POST", "/api/handover") => Some((0, String::new())),
        _ => Some((404, String::new())),
    });
    let started = Instant::now();
    let out = s.run(NEW, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("dropped the request to hand over"), "{err}");
    assert!(!err.contains("agreed"), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(25),
        "took {:?}",
        started.elapsed()
    );
}

/// The holder is already handing over to a middle build when the newest asks it: the ask is
/// closed unanswered. The newest must look again and take the port from the middle one.
#[test]
fn a_dropped_ask_is_followed_by_asking_whoever_holds_the_port_next() {
    let s = Scratch::new("dropped-then-mid");
    drop(db::open(&s.db()).unwrap());
    let holder = TcpListener::bind(("127.0.0.1", s.port)).unwrap();
    let mut new = Killed(s.spawn(NEW, &[], "new.log"));

    // Requests until the newest asks for the port; that connection is left open for now.
    let start = Instant::now() + Duration::from_secs(30);
    let asking = loop {
        let Some(mut conn) = accept_by(&holder, start) else {
            panic!("the newest never asked for the port. Logs:\n{}", s.logs());
        };
        match read_request(&mut conn) {
            Some((method, _)) if method == "POST" => break conn,
            Some(_) => reply(&mut conn, 200, &old_build_json()),
            None => {}
        }
    };
    // Closes the ask once the middle one serves, or by itself well inside the 3 s the newest
    // waits for an answer. Whichever comes first, the newest has to end up serving.
    let held_until = Instant::now() + Duration::from_millis(1500);
    let (mid_serves, served) = std::sync::mpsc::channel::<()>();
    let closer = std::thread::spawn(move || {
        let _ = served.recv_timeout(held_until.saturating_duration_since(Instant::now()));
        drop(asking);
    });

    // The middle one sees an old holder too; the port is free by the time it binds.
    let _mid = Killed(s.spawn(MID, &[], "mid.log"));
    if let Some(mut conn) = accept_by(&holder, held_until)
        && read_request(&mut conn).is_some()
    {
        reply(&mut conn, 200, &old_build_json());
    }
    drop(holder);
    while Instant::now() < held_until && s.served_built() != Some(MID) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = mid_serves.send(());
    closer.join().unwrap();

    s.wait_serving(NEW, Duration::from_secs(20), "the newest ends up serving");
    assert!(is_running(&mut new.0), "{}", s.logs());
}

// ---------------------------------------------------------------------------------------------
// `hived upgrade`.
// ---------------------------------------------------------------------------------------------

#[test]
fn upgrade_with_no_database_yet_makes_one_at_the_build_schema() {
    let s = Scratch::new("no-db");
    assert!(!s.db().exists());
    let mut up = Killed(s.spawn(NEW, &["upgrade"], "upgrade.log"));
    s.wait_serving(
        NEW,
        Duration::from_secs(15),
        "upgrade serves a fresh database",
    );

    assert!(s.db().is_file(), "the database was created");
    let schema = s.serving().unwrap()["schema"].as_u64().unwrap();
    assert_eq!(s.user_version(), schema as i64);
    assert!(
        s.leftovers().is_empty(),
        "no copy left: {:?}",
        s.leftovers()
    );
    assert!(is_running(&mut up.0));
    // Finding probe: a brand-new database has every migration to run, not none.
    let log = s.log("upgrade.log");
    assert!(
        !log.contains("no migrations pending"),
        "a brand-new database reported no migrations pending: {log}"
    );
}

#[test]
fn upgrade_refuses_a_newer_schema_and_leaves_the_file_bytes_alone() {
    let s = Scratch::new("newer-schema");
    drop(db::open(&s.db()).unwrap());
    s.set_user_version(99);
    let before = std::fs::read(s.db()).unwrap();

    let out = s.run(NEW, &["upgrade"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("newer than this build's"), "{err}");
    assert!(err.contains("refusing to upgrade"), "{err}");
    assert!(err.contains("Nothing changed"), "{err}");
    assert_eq!(s.served_built(), None, "no port was taken");
    assert_eq!(
        std::fs::read(s.db()).unwrap(),
        before,
        "the database file is byte-identical"
    );
    assert_eq!(s.user_version(), 99);
    assert!(s.leftovers().is_empty(), "{:?}", s.leftovers());
}

#[test]
fn upgrade_refuses_a_newer_schema_while_an_older_hived_keeps_serving() {
    let s = Scratch::new("newer-serving");
    let _old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "the old one serves");
    s.set_user_version(99);

    let out = s.run(NEW, &["upgrade"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("newer than this build's"), "{err}");
    assert_eq!(
        s.served_built(),
        Some(OLD),
        "the serving hived stays: {}",
        s.logs()
    );
    assert!(s.leftovers().is_empty(), "{:?}", s.leftovers());
}

#[test]
fn upgrade_names_the_failing_migration_and_leaves_no_copy() {
    let s = Scratch::new("migration-1");
    drop(db::open(&s.db()).unwrap());
    // Schema 0 with migration 1's tables already there: migration 1 fails on the copy.
    s.set_user_version(0);

    let out = s.run(NEW, &["upgrade"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("refusing to upgrade"), "{err}");
    assert!(err.contains("migration 1"), "{err}");
    assert_eq!(s.user_version(), 0, "the database itself wasn't migrated");
    assert!(s.leftovers().is_empty(), "{:?}", s.leftovers());
    assert!(s.db().is_file(), "the database is still there");
}

#[test]
fn upgrade_with_a_bad_argument_or_port_changes_nothing() {
    let s = Scratch::new("bad-args");

    let out = s.run(NEW, &["upgrade", "now"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("unknown argument"), "{err}");

    for port in ["abc", "65536", "-1"] {
        let out = s
            .cmd(NEW)
            .env("HIVE_PORT", port)
            .arg("upgrade")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "HIVE_PORT={port}: {err}");
        assert!(err.contains("not a port number"), "HIVE_PORT={port}: {err}");
    }
    assert!(!s.db().exists(), "a bad port doesn't create the database");
}

#[cfg(unix)]
#[test]
fn upgrade_is_refused_when_the_copy_cannot_be_made() {
    let s = Scratch::new("no-copy-dir");
    drop(db::open(&s.db()).unwrap());
    let before = std::fs::read(s.db()).unwrap();
    std::fs::set_permissions(&s.dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let out = s.run(NEW, &["upgrade"]);
    let _ = std::fs::set_permissions(&s.dir, std::fs::Permissions::from_mode(0o755));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("refusing to upgrade"), "{err}");
    assert_eq!(std::fs::read(s.db()).unwrap(), before);
}

// ---------------------------------------------------------------------------------------------
// The build as the routes show it.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_build_route_and_dashboard_assets_show_the_serving_build() {
    let s = Scratch::new("footer");
    let mut old = Killed(s.spawn(OLD, &[], "old.log"));
    s.wait_serving(OLD, Duration::from_secs(10), "serves");

    let b = s.serving().unwrap();
    assert_eq!(b["version"], json!(env!("CARGO_PKG_VERSION")));
    assert_eq!(b["built"], json!(OLD));
    assert_eq!(b["schema"], json!(db::MIGRATIONS.len()));
    assert_eq!(b["pid"], json!(old.0.id()));
    let started = b["started"].as_str().unwrap();
    let shape = started.len() == 20
        && started.as_bytes()[4] == b'-'
        && started.as_bytes()[7] == b'-'
        && started.as_bytes()[10] == b'T'
        && started.as_bytes()[13] == b':'
        && started.as_bytes()[16] == b':'
        && started.ends_with('Z');
    assert!(shape, "started is YYYY-MM-DDTHH:MM:SSZ, got {started}");
    let again = s.serving().unwrap();
    assert_eq!(
        again["started"], b["started"],
        "the start time is fixed per process"
    );

    let (status, js) = raw(
        s.port,
        Some(&s.host()),
        "GET",
        "/assets/dashboard.js",
        None,
        b"",
    )
    .unwrap();
    assert_eq!(status, 200);
    assert!(
        js.contains("/api/build") && js.contains("build-foot"),
        "footer code is served"
    );
    let (status, css) = raw(
        s.port,
        Some(&s.host()),
        "GET",
        "/assets/dashboard.css",
        None,
        b"",
    )
    .unwrap();
    assert_eq!(status, 200);
    assert!(css.contains("build-foot"), "footer style is served");

    let _ = old.0.kill();
}

// ---------------------------------------------------------------------------------------------
// Build comparisons and JSON (the lib crate, as the routes use it).
// ---------------------------------------------------------------------------------------------

fn build(schema: usize, built: u64) -> Build {
    Build {
        version: "0.1.0".into(),
        commit: "abc".into(),
        built,
        schema,
        started: String::new(),
        pid: 1,
    }
}

#[test]
fn newer_is_a_strict_order_over_a_grid_of_builds() {
    let grid: Vec<Build> = [0usize, 1, 8, 9]
        .iter()
        .flat_map(|&schema| [0u64, 1, OLD, NEW].map(move |built| build(schema, built)))
        .collect();
    for a in &grid {
        assert!(!a.newer_than(a), "{a:?} is not newer than itself");
        for b in &grid {
            assert!(
                !(a.newer_than(b) && b.newer_than(a)),
                "{a:?} and {b:?} are each newer than the other"
            );
            if a != b && a.schema == b.schema && a.built == b.built {
                assert!(!a.newer_than(b) && !b.newer_than(a));
            }
        }
    }
    // Commit, start time and pid never decide it.
    let mut x = build(8, NEW);
    let y = build(8, NEW);
    x.commit = "zzz-dirty".into();
    x.started = "2031-01-01T00:00:00Z".into();
    x.pid = 99_999;
    assert!(!x.newer_than(&y) && !y.newer_than(&x));
}

#[test]
fn a_build_json_without_the_optional_fields_still_reads() {
    let b: Build = serde_json::from_str(
        r#"{"version":"0.1.0","commit":"abc","built":1000,"schema":8,"extra":"ignored"}"#,
    )
    .unwrap();
    assert_eq!(b.started, "");
    assert_eq!(b.pid, 0);
    assert!(b.newer_than(&build(7, 9_999)));
    assert!(b.describe().contains("0.1.0"), "{}", b.describe());
    assert!(
        build(0, 0).describe().contains("1970-01-01T00:00:00Z"),
        "{}",
        build(0, 0).describe()
    );
}

#[test]
fn a_build_json_with_a_wrong_type_is_rejected() {
    for bad in [
        r#"{"version":"0.1.0","commit":"abc","built":"1000","schema":8}"#,
        r#"{"version":"0.1.0","commit":"abc","built":1000,"schema":-1}"#,
        r#"{"version":null,"commit":"abc","built":1000,"schema":8}"#,
        r#"{"version":"0.1.0","commit":"abc","built":1000}"#,
    ] {
        assert!(
            serde_json::from_str::<Build>(bad).is_err(),
            "accepted {bad}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// check_migrations_on_copy, directly.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_check_on_a_missing_database_does_nothing() {
    let (_guard, path) = unit_dir("missing");
    let c = check_migrations_on_copy(&path).unwrap();
    assert_eq!((c.from, c.to), (0, 0));
    assert!(
        files_in(path.parent().unwrap()).is_empty(),
        "no file was created"
    );
}

#[test]
fn the_check_on_a_zero_byte_file_runs_every_migration_on_the_copy() {
    let (guard, path) = unit_dir("zero-byte");
    std::fs::write(&path, b"").unwrap();
    let c = check_migrations_on_copy(&path).unwrap();
    assert_eq!((c.from, c.to), (0, db::MIGRATIONS.len()));
    assert_eq!(
        std::fs::read(&path).unwrap().len(),
        0,
        "the file itself is untouched"
    );
    assert_eq!(files_in(&guard.0), vec!["hive.db".to_string()]);
}

#[test]
fn the_check_on_an_up_to_date_database_is_a_no_op() {
    let (guard, path) = unit_dir("current");
    drop(db::open(&path).unwrap());
    let c = check_migrations_on_copy(&path).unwrap();
    assert_eq!(c.from, c.to);
    assert_eq!(c.to, db::MIGRATIONS.len());
    assert!(
        files_in(&guard.0)
            .iter()
            .all(|n| !n.contains("upgrade-check")),
        "{:?}",
        files_in(&guard.0)
    );
}

#[test]
fn the_check_refuses_a_newer_schema_and_reads_only() {
    let (guard, path) = unit_dir("newer");
    drop(db::open(&path).unwrap());
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.pragma_update(None, "user_version", 500).unwrap();
    }
    let err = check_migrations_on_copy(&path).unwrap_err();
    assert!(
        format!("{err:#}").contains("newer than this build's"),
        "{err:#}"
    );
    let c = rusqlite::Connection::open(&path).unwrap();
    let v: i64 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, 500);
    drop(c);
    assert!(
        files_in(&guard.0)
            .iter()
            .all(|n| !n.contains("upgrade-check"))
    );
}

#[test]
fn a_writer_in_the_middle_of_a_transaction_does_not_block_the_check() {
    let (_guard, path) = unit_dir("writer");
    let writer = db::open(&path).unwrap();
    writer
        .execute_batch("BEGIN IMMEDIATE; CREATE TABLE edge_lock (x INTEGER); INSERT INTO edge_lock VALUES (1);")
        .unwrap();
    let result = check_migrations_on_copy(&path);
    writer.execute_batch("ROLLBACK").unwrap();
    let c = result.expect("the check reads a snapshot; a live writer must not fail it");
    assert_eq!(c.from, c.to);
}

#[cfg(unix)]
#[test]
fn the_check_fails_cleanly_when_the_copy_cannot_be_written() {
    let (guard, path) = unit_dir("unwritable");
    drop(db::open(&path).unwrap());
    let before = std::fs::read(&path).unwrap();
    std::fs::set_permissions(&guard.0, std::fs::Permissions::from_mode(0o555)).unwrap();
    let result = check_migrations_on_copy(&path);
    let _ = std::fs::set_permissions(&guard.0, std::fs::Permissions::from_mode(0o700));
    assert!(
        result.is_err(),
        "a copy that can't be written is an error, not a pass"
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "the database is untouched"
    );
}

#[test]
fn the_check_does_not_delete_a_file_it_did_not_make() {
    // The copy's name carries this process's id; a file already there must be an error, and it
    // must survive: the check should only remove the copy it made.
    let (guard, path) = unit_dir("foreign");
    drop(db::open(&path).unwrap());
    let foreign = guard
        .0
        .join(format!(".hive.db.upgrade-check.{}", std::process::id()));
    std::fs::write(&foreign, b"someone else's file").unwrap();
    let result = check_migrations_on_copy(&path);
    assert!(
        result.is_err(),
        "the copy can't be written over an existing file"
    );
    assert!(
        foreign.exists(),
        "the check deleted a file it did not make (cleanup on the error path)"
    );
}

/// `support::spare_port`: no port twice, and each one's neighbour stays taken, which is what
/// keeps other test processes off it.
#[test]
fn a_spare_port_is_handed_out_once_and_stays_reserved() {
    let ports: Vec<u16> = (0..8)
        .map(|_| std::thread::spawn(|| (0..25).map(|_| support::spare_port()).collect::<Vec<_>>()))
        .collect::<Vec<_>>()
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    let mut once = ports.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), 200, "a port was handed out twice: {ports:?}");
    for port in ports {
        assert!(
            TcpListener::bind(("127.0.0.1", port + 1)).is_err(),
            "{port} isn't reserved"
        );
    }
}
