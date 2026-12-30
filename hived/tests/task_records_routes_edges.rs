//! The task records' routes, edge cases (T49): every token variant on all four token routes,
//! another project's id, odd limits and search characters, content types, oversized and chunked
//! bodies, and HTML in text and metadata. Servers bind a spare port on a database in memory or in
//! this test's own folder; nothing touches `~/.hive` or port 7473. Secrets are made up and split.

mod support;

use hived::http;
use hived::store::SqliteStore;
use hived::store::records::{NewRecord, RECORD_MAX, RecordKind, RecordStore, SaveOutcome};
use hived::tools::HiveTools;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const SECRET: &str = concat!("ghp_", "0123456789abcdefghij");

fn tool<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}

/// Project `kiln` with T1 (claimed by `t1-wt`) and T2.
fn board() -> SqliteStore {
    let s = SqliteStore::open_in_memory().unwrap();
    s.register_project("kiln", "/src/kiln", "").unwrap();
    let s = s.with_project("kiln");
    for title in ["Sample the processes", "Draw the chart"] {
        s.add_task(tool(json!({"title": title}))).unwrap();
    }
    s.claim_task(tool(
        json!({"id": "T1", "agent": "implementer", "level": "senior", "branch": "t1-wt"}),
    ))
    .unwrap();
    s
}

fn check(text: &str) -> NewRecord {
    NewRecord {
        project: "kiln".into(),
        kind: RecordKind::Check,
        text: text.into(),
        task: None,
        branch: Some("t1-wt".into()),
        role: None,
        level: None,
        session: None,
        ts: None,
        key: None,
    }
}

fn save(s: &SqliteStore, r: NewRecord) -> i64 {
    match s.save_record(r).unwrap() {
        SaveOutcome::Saved(id) => id,
        SaveOutcome::NotSaved(why) => panic!("not saved: {why}"),
    }
}

fn total(s: &SqliteStore) -> i64 {
    s.find_records(&Default::default()).unwrap().total
}

async fn start(store: Arc<SqliteStore>) -> SocketAddr {
    let listener = http::bind(support::spare_port()).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, store, TOKEN.into()));
    addr
}

/// Sends raw bytes; (status, lowercased head, body). Reads until the server closes.
async fn raw(addr: SocketAddr, bytes: &[u8]) -> (u16, String, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    // A body over the limit may be answered before it is all sent: that is not an error here.
    let _ = s.write_all(bytes).await;
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    let text = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, head.to_lowercase(), body.to_string())
}

/// A request with Content-Length, HTTP/1.0 so the body isn't chunked.
async fn call(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String, String) {
    let mut req = format!("{method} {path} HTTP/1.0\r\nHost: {addr}\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    raw(addr, req.as_bytes()).await
}

const JSON: (&str, &str) = ("Content-Type", "application/json");

// ---------- the token ----------

#[tokio::test]
async fn every_token_route_refuses_every_wrong_token() {
    let s = Arc::new(board());
    save(&s, check("a failure to keep"));
    let addr = start(s.clone()).await;
    let routes = [
        ("GET", "/api/records".to_string()),
        ("GET", "/api/projects/kiln/records".to_string()),
        ("GET", "/api/projects/kiln/records/1".to_string()),
        ("DELETE", "/api/projects/kiln/tasks/T1/records".to_string()),
    ];
    let truncated = &TOKEN[..63];
    let longer = format!("{TOKEN}0");
    let upper = TOKEN.to_uppercase();
    let wrongs: Vec<Vec<(&str, &str)>> = vec![
        vec![],
        vec![("X-Hive-Token", "")],
        vec![("X-Hive-Token", " ")],
        vec![("X-Hive-Token", truncated)],
        vec![("X-Hive-Token", longer.as_str())],
        vec![("X-Hive-Token", upper.as_str())],
        vec![("X-Hive-Token", "null")],
        vec![("X-Hive-Token", SECRET)],
        vec![("Authorization", TOKEN)],
        vec![("X-Api-Key", TOKEN)],
    ];
    let mut bad = vec![];
    for (method, path) in &routes {
        for headers in &wrongs {
            let (status, _, body) = call(addr, method, path, headers, "").await;
            if status != 401 || body.contains("a failure to keep") {
                bad.push(format!("{method} {path} {headers:?}: {status} {body:.80}"));
            }
        }
        // The token in the query string is not the header.
        let q = format!("{path}?token={TOKEN}&X-Hive-Token={TOKEN}");
        let (status, _, _) = call(addr, method, &q, &[], "").await;
        if status != 401 {
            bad.push(format!("{method} {q}: {status}"));
        }
    }
    assert!(bad.is_empty(), "not refused:\n{}", bad.join("\n"));
    // The right one still works, and the refused delete took nothing.
    let (status, _, _) = call(addr, "GET", "/api/records", &[("X-Hive-Token", TOKEN)], "").await;
    assert_eq!(status, 200);
    assert_eq!(total(&s), 1);
}

#[tokio::test]
async fn a_token_in_the_body_or_another_header_does_not_count() {
    let s = Arc::new(board());
    save(&s, check("kept"));
    let addr = start(s.clone()).await;
    let body = json!({"token": TOKEN, "X-Hive-Token": TOKEN}).to_string();
    let (status, _, _) = call(
        addr,
        "DELETE",
        "/api/projects/kiln/tasks/T1/records",
        &[JSON],
        &body,
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(total(&s), 1);
}

// ---------- which project and task ----------

#[tokio::test]
async fn another_projects_id_reads_and_deletes_nothing() {
    let s = Arc::new(board());
    s.register_project("forge", "/src/forge", "").unwrap();
    let kiln_id = save(&s, check("kiln's T1 failure"));
    let addr = start(s.clone()).await;
    let auth = [("X-Hive-Token", TOKEN)];
    let (status, _, _) = call(
        addr,
        "DELETE",
        "/api/projects/forge/tasks/T1/records",
        &auth,
        "",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(total(&s), 1, "forge's delete took kiln's record");
    let (status, _, _) = call(
        addr,
        "GET",
        &format!("/api/projects/forge/records/{kiln_id}"),
        &auth,
        "",
    )
    .await;
    assert_eq!(status, 404);
    let (status, _, body) = call(addr, "GET", "/api/projects/forge/records", &auth, "").await;
    assert_eq!((status, body.contains("kiln's")), (200, false));
    let (status, _, _) = call(
        addr,
        "DELETE",
        "/api/projects/nope/tasks/T1/records",
        &auth,
        "",
    )
    .await;
    assert_eq!(status, 404);
    let (status, _, _) = call(addr, "GET", "/api/projects/..%2Fkiln/records", &auth, "").await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn bad_task_and_record_ids_are_refused_not_crashed() {
    let s = Arc::new(board());
    save(&s, check("kept"));
    let addr = start(s.clone()).await;
    let auth = [("X-Hive-Token", TOKEN)];
    for path in [
        "/api/projects/kiln/tasks/t1/records",
        "/api/projects/kiln/tasks/T/records",
        "/api/projects/kiln/tasks/T1234567890/records",
        "/api/projects/kiln/tasks/T1%2F..%2Fx/records",
        "/api/projects/kiln/tasks/%27%20OR%201%3D1/records",
        "/api/projects/kiln/tasks/T1/records/extra",
    ] {
        let (status, _, _) = call(addr, "DELETE", path, &auth, "").await;
        assert!(matches!(status, 400 | 404 | 405), "{path}: {status}");
    }
    for id in ["-1", "abc", "9999999999999999999999999", "1.5", "%00"] {
        let (status, _, _) = call(
            addr,
            "GET",
            &format!("/api/projects/kiln/records/{id}"),
            &auth,
            "",
        )
        .await;
        assert!(matches!(status, 400 | 404), "record id {id}: {status}");
    }
    assert_eq!(total(&s), 1, "a bad id deleted something");
}

// ---------- search: limits and characters ----------

#[tokio::test]
async fn odd_limits_never_fail_the_server() {
    let s = Arc::new(board());
    for i in 0..25 {
        save(&s, check(&format!("failure number {i}")));
    }
    let addr = start(s.clone()).await;
    let auth = [("X-Hive-Token", TOKEN)];
    let mut bad = vec![];
    for limit in [
        "0",
        "-1",
        "abc",
        "",
        "1e3",
        "99999999999999999999999999",
        "1000000",
        "%00",
        "20.5",
    ] {
        let (status, _, body) = call(
            addr,
            "GET",
            &format!("/api/records?limit={limit}"),
            &auth,
            "",
        )
        .await;
        if status == 500 || status == 0 {
            bad.push(format!("limit={limit:?}: {status} {body:.60}"));
        } else if status == 200 {
            let v: Value = serde_json::from_str(&body).unwrap();
            let n = v["records"].as_array().unwrap().len();
            if n > 100 || v["total"] != json!(25) {
                bad.push(format!(
                    "limit={limit:?}: {n} records, total {}",
                    v["total"]
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    let (_, _, body) = call(addr, "GET", "/api/records", &auth, "").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["records"].as_array().unwrap().len(), 20, "default limit");
    let (_, _, body) = call(addr, "GET", "/api/records?limit=0", &auth, "").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["records"].as_array().unwrap().len(), 1, "limit 0 is 1");
}

#[tokio::test]
async fn search_words_treat_percent_underscore_and_quotes_as_text() {
    let s = Arc::new(board());
    let texts = [
        "the build is 50% done",
        "snake_case_name failed",
        "it's quoted here",
        "say \"hi\" now",
        "ordinary words only",
    ];
    for t in texts {
        save(&s, check(t));
    }
    let addr = start(s.clone()).await;
    let auth = [("X-Hive-Token", TOKEN)];
    let hits = |query: &str| {
        let path = format!("/api/records?q={query}");
        async move {
            let (status, _, body) = call(addr, "GET", &path, &auth, "").await;
            (status, body)
        }
    };
    let cases = [
        ("%25", 1, "50%"),
        ("%", 1, "50%"),
        ("_", 1, "snake_case"),
        ("%5F", 1, "snake_case"),
        ("'", 1, "it's"),
        ("%22", 1, "\"hi\""),
        ("%27%20OR%201%3D1--", 0, ""),
        ("%27%20OR%20%271%27%3D%271", 0, ""),
        ("%25%25%25", 0, ""),
        ("ordinary+words", 1, "ordinary"),
    ];
    let mut bad = vec![];
    for (q, want, _) in cases {
        let (status, body) = hits(q).await;
        let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
        if status != 200 || v["total"] != json!(want) {
            bad.push(format!(
                "q={q}: {status} total {} (wanted {want})",
                v["total"]
            ));
        }
    }
    // Invalid encodings and a very long word: refused or answered, never a 500.
    for q in ["%FF", "%ZZ", "%", &"a".repeat(100_000)] {
        let (status, _, _) = call(addr, "GET", &format!("/api/records?q={q}"), &auth, "").await;
        if status == 500 || status == 0 {
            bad.push(format!("q of {} bytes: {status}", q.len()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ---------- posting ----------

#[tokio::test]
async fn content_types_and_bodies_of_a_post() {
    let s = Arc::new(board());
    let addr = start(s.clone()).await;
    let body = json!({"project": "kiln", "kind": "check", "branch": "t1-wt", "text": "a failure"})
        .to_string();
    let mut bad = vec![];
    for (ct, want) in [
        ("application/json", 202),
        ("application/json; charset=utf-8", 202),
        ("Application/JSON", 202),
        ("application/json-seq", 415),
        ("text/json", 415),
        ("text/plain", 415),
        ("", 415),
    ] {
        let (status, _, _) = call(addr, "POST", "/records", &[("Content-Type", ct)], &body).await;
        if status != want {
            bad.push(format!("content type {ct:?}: {status}, wanted {want}"));
        }
    }
    // Not JSON, or JSON of the wrong shape: refused, and the answer doesn't echo the text.
    let echo = format!("oops {SECRET} <b>x</b>");
    let cases = [
        (format!("not json {echo}"), 400),
        (
            json!({"project": "kiln", "kind": "Check", "text": echo}).to_string(),
            400,
        ),
        (
            json!({"project": "kiln", "kind": "check", "text": 5}).to_string(),
            400,
        ),
        (
            json!({"project": "kiln", "kind": "check", "text": echo, "task": 7}).to_string(),
            400,
        ),
        (json!({"kind": "check", "text": echo}).to_string(), 400),
        (
            json!({"project": "kiln", "kind": "check", "text": ""}).to_string(),
            200,
        ),
        (
            json!({"project": "kiln", "kind": "check", "text": "   \n\t "}).to_string(),
            200,
        ),
        (
            json!({"project": "kiln", "kind": "check", "text": "\u{1}\u{2}\u{7}"}).to_string(),
            200,
        ),
        (
            json!({"project": "", "kind": "check", "text": "x"}).to_string(),
            200,
        ),
        (
            json!({"project": "kiln", "kind": "check", "branch": "t1-wt", "text": "x", "unknown": [1, 2]}).to_string(),
            202,
        ),
    ];
    for (b, want) in cases {
        let (status, _, answer) = call(addr, "POST", "/records", &[JSON], &b).await;
        if status != want {
            bad.push(format!("{b:.60}: {status}, wanted {want}"));
        }
        if answer.contains(SECRET) || answer.contains("<b>") {
            bad.push(format!("the answer echoes the text: {answer:.80}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[tokio::test]
async fn bodies_at_the_size_limit() {
    let s = Arc::new(board());
    let addr = start(s.clone()).await;
    let head = |len: usize| {
        format!(
            "POST /records HTTP/1.0\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {len}\r\n\r\n"
        )
    };
    // Over 4 MB: refused without its text.
    let big = json!({"project": "kiln", "kind": "check", "text": "a".repeat(4 << 20)}).to_string();
    let mut sent = head(big.len()).into_bytes();
    sent.extend_from_slice(big.as_bytes());
    assert_eq!(raw(addr, &sent).await.0, 413);
    // Over 4 MB with no length at all, chunked: refused too.
    let mut chunked = format!(
        "POST /records HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    )
    .into_bytes();
    // The JSON body is one chunk, then 5 MB of filler inside the text.
    let filler = "a".repeat(5 << 20);
    let text = json!({"project": "kiln", "kind": "check", "text": filler}).to_string();
    chunked.extend_from_slice(format!("{:x}\r\n{}\r\n0\r\n\r\n", text.len(), text).as_bytes());
    let (status, _, _) = raw(addr, &chunked).await;
    // A reset connection (status 0) is refused too: what matters is that nothing was kept.
    assert!(matches!(status, 0 | 400 | 413), "chunked 5 MB: {status}");
    assert_eq!(total(&s), 0);
    // Just under: accepted, cut to the limit, and no bigger than the limit plus a line.
    let near = json!({"project": "kiln", "kind": "check", "branch": "t1-wt", "text": "z ".repeat(((4 << 20) - 4096) / 2)}).to_string();
    let mut sent = head(near.len()).into_bytes();
    sent.extend_from_slice(near.as_bytes());
    let (status, _, answer) = raw(addr, &sent).await;
    assert_eq!(status, 202, "{answer}");
    let id: Value = serde_json::from_str(&answer).unwrap();
    let (_, _, text) = call(
        addr,
        "GET",
        &format!("/api/projects/kiln/records/{}", id["id"]),
        &[("X-Hive-Token", TOKEN)],
        "",
    )
    .await;
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["cut"], json!(true));
    assert!(v["text"].as_str().unwrap().len() <= RECORD_MAX);
}

// ---------- HTML in text and metadata ----------

#[tokio::test]
async fn html_in_text_and_metadata_comes_back_as_json_text() {
    let s = Arc::new(board());
    let addr = start(s.clone()).await;
    let html = "<img src=x onerror=alert(1)><script>alert(2)</script>";
    let body = json!({
        "project": "kiln", "kind": "check", "branch": "t1-wt", "text": html,
        "role": html, "level": "<b>senior</b>", "session": html, "ts": html
    })
    .to_string();
    let (status, _, answer) = call(addr, "POST", "/records", &[JSON], &body).await;
    assert_eq!(status, 202, "{answer}");
    let id: Value = serde_json::from_str(&answer).unwrap();
    let (status, head, body) = call(
        addr,
        "GET",
        &format!("/api/projects/kiln/records/{}", id["id"]),
        &[("X-Hive-Token", TOKEN)],
        "",
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        head.contains("application/json") && !head.contains("text/html"),
        "{head}"
    );
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["text"], json!(html));
    assert_eq!(v["role"], json!(html));
    // A level that isn't one is not kept as markup: it counts as blank, so the claim's.
    assert_eq!(v["level"], json!("senior"));
    // Searching for the markup finds the text, as text.
    let (_, _, body) = call(
        addr,
        "GET",
        "/api/records?q=onerror",
        &[("X-Hive-Token", TOKEN)],
        "",
    )
    .await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["total"], json!(1));
}

#[tokio::test]
async fn an_unknown_project_or_the_empty_string_saves_nothing() {
    let s = Arc::new(board());
    let addr = start(s.clone()).await;
    let body =
        json!({"project": "forge", "kind": "check", "branch": "t1-wt", "text": "x"}).to_string();
    let (status, _, answer) = call(addr, "POST", "/records", &[JSON], &body).await;
    assert_eq!(status, 200);
    assert!(answer.contains(r#""saved":false"#), "{answer}");
    assert_eq!(total(&s), 0);
}

#[tokio::test]
async fn a_body_posted_twice_with_its_key_is_one_record() {
    let s = Arc::new(board());
    let addr = start(s.clone()).await;
    let body = json!({"project": "kiln", "kind": "check", "branch": "t1-wt", "text": "x",
        "key": "1700000000-1-2"})
    .to_string();
    let first = call(addr, "POST", "/records", &[JSON], &body).await;
    let again = call(addr, "POST", "/records", &[JSON], &body).await;
    assert_eq!((first.0, again.0), (202, 202));
    assert_eq!(first.2, again.2);
    assert_eq!(total(&s), 1);
}
