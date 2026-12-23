//! Settings over HTTP (`GET`/`PUT /api/projects/{p}/settings`, `GET /api/presets`), the
//! `hive.toml` editor keeping comments, order and unknown keys, and the token file.
//! Each test uses its own temp folder; nothing touches `~/.hive` or port 7473.

use hived::http;
use hived::settings;
use hived::store::SqliteStore;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "abad1deaabad1deaabad1deaabad1deaabad1deaabad1deaabad1deaabad1dea";

const HIVE_TOML: &str = r#"# hive config for kiln. Format: docs/config.md.
[project]
name = "kiln"
spec = "PLAN.md"   # entry point
serial_files = "Cargo.toml, Cargo.lock"
custom_thing = "kept"

# Checks run by the gates.
[checks]
on_edit = "cargo fmt --all"
on_stop = "cargo test"
max_stop_retries = 3

[roles]                       # v0.7
enabled = "developer, tester"
"#;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "hived-settings-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Server {
    addr: SocketAddr,
    root: PathBuf,
}

impl Server {
    fn toml(&self) -> String {
        std::fs::read_to_string(self.root.join("hive.toml")).unwrap()
    }
}

async fn start(tag: &str, toml: Option<&str>) -> Server {
    let root = temp_dir(tag);
    if let Some(t) = toml {
        std::fs::write(root.join("hive.toml"), t).unwrap();
    }
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .register_project("kiln", &root.to_string_lossy(), "")
        .unwrap();
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, Arc::new(store), TOKEN.into()));
    Server { addr, root }
}

struct Reply {
    status: u16,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
}

async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &str,
) -> Reply {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let token = token.map_or(String::new(), |t| format!("X-Hive-Token: {t}\r\n"));
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n{token}\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    Reply {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        body: body.to_string(),
    }
}

async fn get_settings(addr: SocketAddr) -> Value {
    let r = send(addr, "GET", "/api/projects/kiln/settings", None, "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

async fn put(addr: SocketAddr, values: Value, etag: &Value) -> Reply {
    let body = json!({"values": values, "etag": etag}).to_string();
    send(
        addr,
        "PUT",
        "/api/projects/kiln/settings",
        Some(TOKEN),
        &body,
    )
    .await
}

async fn events(addr: SocketAddr) -> Vec<Value> {
    let r = send(
        addr,
        "GET",
        "/api/projects/kiln/events?kind=settings.changed",
        None,
        "",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json().as_array().unwrap().clone()
}

#[tokio::test]
async fn get_reads_the_file_and_its_values() {
    let s = start("get", Some(HIVE_TOML)).await;
    let got = get_settings(s.addr).await;
    assert_eq!(got["toml"], HIVE_TOML);
    assert_eq!(got["values"]["checks.on_stop"], "cargo test");
    assert_eq!(got["values"]["checks.max_stop_retries"], "3");
    assert_eq!(got["values"]["project.spec"], "PLAN.md");
    assert_eq!(got["values"]["project.custom_thing"], "kept");
    assert_eq!(got["values"]["roles.enabled"], "developer, tester");
    assert_eq!(got["etag"], settings::etag(HIVE_TOML));

    let r = send(s.addr, "GET", "/api/projects/nope/settings", None, "").await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(r.json(), json!({"error": "no project nope"}));
}

#[tokio::test]
async fn round_trip_keeps_comments_order_and_unknown_keys() {
    let s = start("roundtrip", Some(HIVE_TOML)).await;
    let before = get_settings(s.addr).await;
    let r = put(
        s.addr,
        json!({
            "checks.on_stop": "cargo clippy -- -D warnings && cargo test",
            "checks.max_stop_retries": 5,
            "project.spec": "docs/SPEC.md",
            "roles.tester": "junior",
            "organiser.max_children": "3",
            "workflow.needs_you": "every-merge",
        }),
        &before["etag"],
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let expected = r#"# hive config for kiln. Format: docs/config.md.
[project]
name = "kiln"
spec = "docs/SPEC.md"   # entry point
serial_files = "Cargo.toml, Cargo.lock"
custom_thing = "kept"

# Checks run by the gates.
[checks]
on_edit = "cargo fmt --all"
on_stop = "cargo clippy -- -D warnings && cargo test"
max_stop_retries = 5

[roles]                       # v0.7
enabled = "developer, tester"
tester = "junior"

[organiser]
max_children = 3

[workflow]
needs_you = "every-merge"
"#;
    assert_eq!(s.toml(), expected);
    let after = r.json();
    assert_eq!(after["toml"], expected);
    assert_eq!(after["etag"], settings::etag(expected));
    assert_eq!(after["values"]["checks.max_stop_retries"], "5");
    assert_eq!(after["values"]["workflow.needs_you"], "every-merge");
    assert_eq!(get_settings(s.addr).await, after);

    let evs = events(s.addr).await;
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0]["agent"], "you");
    assert!(evs[0].get("task").is_none());
    assert_eq!(
        evs[0]["data"]["keys"],
        json!([
            "checks.max_stop_retries",
            "checks.on_stop",
            "organiser.max_children",
            "project.spec",
            "roles.tester",
            "workflow.needs_you"
        ])
    );

    // The same values again: nothing changes, no event.
    let r = put(
        s.addr,
        json!({"checks.max_stop_retries": "5"}),
        &after["etag"],
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(s.toml(), expected);
    assert_eq!(events(s.addr).await.len(), 1);

    // The editor quotes what needs it, and the gate scripts' kind of line stays readable.
    let r = put(
        s.addr,
        json!({"checks.on_edit": "echo \"hi\""}),
        &after["etag"],
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        s.toml().contains("on_edit = \"echo \\\"hi\\\"\"\n"),
        "{}",
        s.toml()
    );
    assert_eq!(r.json()["values"]["checks.on_edit"], "echo \"hi\"");
}

#[tokio::test]
async fn etag_conflict() {
    let s = start("conflict", Some(HIVE_TOML)).await;
    let read = get_settings(s.addr).await;
    // Someone edits the file by hand after the read.
    let edited = HIVE_TOML.replace("cargo test", "cargo nextest run");
    std::fs::write(s.root.join("hive.toml"), &edited).unwrap();
    let r = put(s.addr, json!({"checks.on_edit": "x"}), &read["etag"]).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(
        r.json()["error"].as_str().unwrap().contains("changed"),
        "{}",
        r.body
    );
    assert_eq!(s.toml(), edited, "the hand edit stays");
    assert!(events(s.addr).await.is_empty());
    // With the new etag it goes through.
    let fresh = get_settings(s.addr).await;
    let r = put(s.addr, json!({"checks.on_edit": "x"}), &fresh["etag"]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(s.toml().contains("cargo nextest run"));
}

#[tokio::test]
async fn put_errors() {
    let s = start("errors", Some(HIVE_TOML)).await;
    let etag = get_settings(s.addr).await["etag"].clone();
    for (values, what) in [
        (json!({"nosection": "x"}), "section.key"),
        (json!({"checks.on stop": "x"}), "section.key"),
        (json!({"checks.on_stop": "a\nb"}), "one line"),
        (json!({"checks.on_stop": true}), "string or a number"),
        (json!({"checks.on_stop": null}), "string or a number"),
    ] {
        let r = put(s.addr, values.clone(), &etag).await;
        assert_eq!(r.status, 400, "{values}: {}", r.body);
        assert!(
            r.json()["error"].as_str().unwrap().contains(what),
            "{}",
            r.body
        );
    }
    let r = send(
        s.addr,
        "PUT",
        "/api/projects/kiln/settings",
        Some(TOKEN),
        r#"{"values":{}}"#,
    )
    .await;
    assert_eq!(r.status, 400, "missing etag: {}", r.body);
    let r = send(
        s.addr,
        "PUT",
        "/api/projects/kiln/settings",
        None,
        r#"{"values":{},"etag":""}"#,
    )
    .await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = send(
        s.addr,
        "PUT",
        "/api/projects/nope/settings",
        Some(TOKEN),
        &json!({"values": {}, "etag": etag}).to_string(),
    )
    .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(s.toml(), HIVE_TOML);
}

#[tokio::test]
async fn missing_file_reads_empty_and_put_creates_it() {
    let s = start("missing", None).await;
    let got = get_settings(s.addr).await;
    assert_eq!(got["toml"], "");
    assert_eq!(got["values"], json!({}));
    let r = put(
        s.addr,
        json!({"project.name": "kiln", "checks.max_stop_retries": 2}),
        &got["etag"],
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        s.toml(),
        "[checks]\nmax_stop_retries = 2\n\n[project]\nname = \"kiln\"\n"
    );
}

#[tokio::test]
async fn presets_route() {
    let s = start("presets", None).await;
    let r = send(s.addr, "GET", "/api/presets", None, "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let ps = r.json();
    let names: Vec<&str> = ps
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["prototype", "careful", "ui-heavy", "autonomous"]);
    for p in ps.as_array().unwrap() {
        assert!(!p["title"].as_str().unwrap().is_empty(), "{p}");
        assert!(!p["summary"].as_str().unwrap().is_empty(), "{p}");
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../templates/presets")
            .join(format!("{}.toml", p["name"].as_str().unwrap()));
        assert_eq!(p["toml"], std::fs::read_to_string(file).unwrap());
    }
    assert_eq!(ps[0]["title"], "Quick prototype");
    assert_eq!(ps[2]["title"], "UI-heavy");
    assert_eq!(ps[3]["title"], "Autonomous");
}

/// A preset applied through the editor: each of its values set on top of a project's file.
#[test]
fn preset_values_apply_cleanly() {
    let careful = settings::presets()
        .into_iter()
        .find(|p| p.name == "careful")
        .unwrap();
    let wanted: BTreeMap<String, String> = settings::values(&careful.toml)
        .into_iter()
        .filter(|(k, _)| !k.starts_with("project."))
        .collect();
    let out = settings::set_values(HIVE_TOML, &wanted).unwrap();
    let got = settings::values(&out);
    for (k, v) in &wanted {
        assert_eq!(got.get(k), Some(v), "{k}");
    }
    assert_eq!(got["project.custom_thing"], "kept");
    assert!(out.starts_with("# hive config for kiln."));
}

// ---------- the token file ----------

#[cfg(unix)]
#[test]
fn token_file_is_made_once_with_mode_0600() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("token");
    let path = dir.join("sub").join("token");
    let t = http::load_or_create_token(&path).unwrap();
    assert_eq!(t.len(), 64);
    assert!(t.bytes().all(|b| b.is_ascii_hexdigit()));
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(http::load_or_create_token(&path).unwrap(), t, "stable");
    // Not left behind: only the token in the folder.
    let files: Vec<_> = std::fs::read_dir(dir.join("sub")).unwrap().collect();
    assert_eq!(files.len(), 1);

    // A bad file is replaced; a loose mode is tightened.
    std::fs::write(&path, "nope").unwrap();
    let t2 = http::load_or_create_token(&path).unwrap();
    assert_ne!(t2, t);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(http::load_or_create_token(&path).unwrap(), t2);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn token_lives_next_to_hive_db() {
    // Only reads the environment of this process; cargo runs this file's tests in one
    // process, and no test here sets HIVE_DB, so this checks the rule on its own value.
    let p = http::token_path().unwrap();
    match std::env::var_os("HIVE_DB") {
        Some(db) => assert_eq!(p, Path::new(&db).parent().unwrap().join("token")),
        None => assert!(p.ends_with(".hive/token"), "{}", p.display()),
    }
}

#[test]
fn concurrent_starts_agree_on_one_token() {
    let dir = temp_dir("race");
    let path = dir.join("token");
    let tokens: Vec<String> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|_| s.spawn(|| http::load_or_create_token(&path).unwrap()))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(tokens.windows(2).all(|w| w[0] == w[1]), "{tokens:?}");
}
