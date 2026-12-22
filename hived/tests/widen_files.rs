//! T22: `widen_files` (docs/hived-contract.md#asking-for-more-files): grants, refusals and the
//! question they leave, who may ask, what is recorded and what the project route shows.
//! Projects are temp git repos with a real `hive.toml`, databases are in the same temp folder
//! and servers bind port 0: nothing touches `~/.hive`.

use hived::board;
use hived::event::{Event, EventKind};
use hived::http::{self, Store};
use hived::model::{Level, QuestionStatus, Stage};
use hived::store::SqliteStore;
use hived::tools::{
    ClaimTaskInput, EditTaskInput, HiveTools, ListTasksInput, MoveTaskInput, Overlap, ToolError,
    WidenInput, Widened,
};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";

const BOARD: &str = "\
# Board: kiln

## T1: Core
- status: planned
- files: core/**

## T2: Ui
- status: planned
- files: ui/**

## T3: Waits for T1
- status: planned
- depends: T1
- files: after/**

## T4: Manifest
- status: planned
- files: app/**

## T5: Idle
- status: planned
- files: idle/**
";

const REFUSE: &str = "[project]\nname = \"kiln\"\nserial_files = \"Cargo.lock\"\n";

fn rebase() -> String {
    format!("{REFUSE}\n[organiser]\noverlap = \"rebase\"\n")
}

struct Project {
    dir: PathBuf,
    org: Arc<SqliteStore>,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn project(tag: &str, toml: &str) -> Project {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hived-widen-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let root = dir.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    let init = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["init", "-q"])
        .status()
        .unwrap();
    assert!(init.success());
    std::fs::write(root.join("hive.toml"), toml).unwrap();
    let org = SqliteStore::open(&dir.join("hive.db"))
        .unwrap()
        .with_project("kiln")
        .with_session("s-org");
    org.register_project("kiln", &root.to_string_lossy(), toml)
        .unwrap();
    org.import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    Project {
        dir,
        org: Arc::new(org),
    }
}

impl Project {
    fn session(&self, session: &str) -> SqliteStore {
        SqliteStore::open(&self.dir.join("hive.db"))
            .unwrap()
            .with_project("kiln")
            .with_session(session)
    }

    /// A child session `s-<id>` holding `id`.
    fn claim(&self, id: &str) -> SqliteStore {
        let s = self.session(&format!("s-{id}"));
        s.claim_task(ClaimTaskInput {
            id: id.into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: format!("wt/{id}"),
        })
        .unwrap();
        s
    }

    fn files(&self, id: &str) -> Vec<String> {
        self.org
            .list_tasks(ListTasksInput::default())
            .unwrap()
            .into_iter()
            .find(|v| v.task.id == id)
            .unwrap()
            .task
            .files
    }

    fn events(&self, kind: EventKind) -> Vec<Event> {
        self.org
            .events_after("kiln", 0, 10_000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == kind)
            .collect()
    }
}

fn input(id: &str, globs: &[&str], why: &str) -> WidenInput {
    WidenInput {
        id: id.into(),
        globs: strings(globs),
        why: why.into(),
    }
}

fn widen(s: &SqliteStore, id: &str, globs: &[&str]) -> Widened {
    s.widen_files(input(id, globs, "the test lives there"))
        .unwrap()
}

fn strings(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

fn overlap(task: &str, files: &[&str]) -> Overlap {
    Overlap {
        task: task.into(),
        files: strings(files),
    }
}

#[test]
fn a_grant_adds_the_globs_and_records_why_without_moving_the_task() {
    let p = project("grant", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");

    let w = widen(&t1, "T1", &["docs/a.md", "core/x.rs", "docs/a.md"]);
    assert!(w.granted);
    // `core/**` already covers core/x.rs, and a repeat is added once.
    assert_eq!(w.added, strings(&["docs/a.md"]));
    assert!(w.refused.is_none() && w.question.is_none() && w.overlaps.is_empty());
    assert_eq!(p.files("T1"), strings(&["core/**", "docs/a.md"]));
    assert_eq!(w.task.view.task.files, p.files("T1"));
    assert_eq!(w.task.view.task.stage, Stage::Building);
    assert_eq!(w.task.view.claim.as_ref().unwrap().branch, "wt/T1");

    let events = p.events(EventKind::TaskFiles);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].task.as_deref(), Some("T1"));
    assert_eq!(events[0].session.as_deref(), Some("s-T1"));
    assert_eq!(
        events[0].data,
        json!({"added": ["docs/a.md"], "why": "the test lives there"})
    );
    assert_eq!(w.task.widened.len(), 1);
    assert_eq!(w.task.widened[0].files, strings(&["docs/a.md"]));
    assert_eq!(w.task.widened[0].why, "the test lives there");
    let all = HiveTools::widened(&*p.org).unwrap();
    assert_eq!(all.keys().collect::<Vec<_>>(), ["T1"]);
}

#[test]
fn globs_already_covered_are_granted_with_nothing_added() {
    let p = project("covered", REFUSE);
    let t1 = p.claim("T1");
    let w = widen(&t1, "T1", &["core/deep/x.rs"]);
    assert!(w.granted && w.added.is_empty());
    assert!(p.events(EventKind::TaskFiles).is_empty());
    assert_eq!(p.files("T1"), strings(&["core/**"]));
}

#[test]
fn a_dependency_does_not_stop_a_grant() {
    let p = project("depends", REFUSE);
    let t1 = p.claim("T1");
    // T3 depends on T1 and can't be claimed, so it holds nothing against it.
    assert!(widen(&t1, "T1", &["after/x.rs"]).granted);
}

#[test]
fn an_overlap_is_refused_and_asked_of_the_organiser_once() {
    let p = project("overlap", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");

    // All or nothing: the free glob is refused with the taken one.
    let w = widen(&t1, "T1", &["docs/a.md", "ui/panel.ts"]);
    assert!(!w.granted && w.added.is_empty());
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    assert_eq!(w.overlaps, [overlap("T2", &["ui/**"])]);
    let refused = w.refused.as_deref().unwrap();
    assert!(refused.contains("T2"), "{refused}");
    let q = w.question.unwrap();
    assert_eq!(q.task.as_deref(), Some("T1"));
    assert_eq!(q.status, QuestionStatus::Open);
    for part in [
        "T1",
        "`docs/a.md`",
        "`ui/panel.ts`",
        "the test lives there",
        refused,
    ] {
        assert!(q.text.contains(part), "{part} not in {}", q.text);
    }
    assert_eq!(
        q.context.as_deref(),
        Some("- Yes: add to T1's files\n- No: T1 goes without")
    );
    assert_eq!(p.events(EventKind::QuestionOpen).len(), 1);
    assert!(p.events(EventKind::TaskFiles).is_empty());
    assert!(p.events(EventKind::NeedsYou).is_empty());
    assert_eq!(w.task.view.task.stage, Stage::Building);

    let again = widen(&t1, "T1", &["ui/panel.ts", "docs/a.md"]);
    assert_eq!(again.question.unwrap().id, q.id);
    assert_eq!(p.events(EventKind::QuestionOpen).len(), 1);
    // Another request is another question.
    let other = widen(&t1, "T1", &["ui/other.ts"]);
    assert_ne!(other.question.unwrap().id, q.id);
}

#[test]
fn the_persons_answer_reaches_the_session_that_asked() {
    let p = project("answer", REFUSE);
    let t1 = p.claim("T1");
    p.claim("T2");
    let q = widen(&t1, "T1", &["ui/a.ts"]).question.unwrap();

    p.org
        .act_answer("kiln", &q.id, "yes, after T2".into())
        .unwrap();
    let deliveries = p.org.deliveries("kiln").unwrap().unwrap();
    let d = deliveries
        .iter()
        .find(|d| d.kind == EventKind::QuestionAnswered)
        .unwrap();
    assert_eq!(d.to.session.as_deref(), Some("s-T1"));
    assert!(d.text.contains("yes, after T2"), "{}", d.text);
}

#[test]
fn once_the_other_task_is_out_of_the_way_the_same_request_is_granted() {
    let p = project("later", REFUSE);
    let t1 = p.claim("T1");
    let t2 = p.claim("T2");
    assert!(!widen(&t1, "T1", &["ui/a.ts"]).granted);
    let to = |to| {
        t2.move_task(MoveTaskInput {
            id: "T2".into(),
            to,
            reason: None,
        })
        .unwrap();
    };
    to(Stage::Verifying);
    assert!(!widen(&t1, "T1", &["ui/a.ts"]).granted);
    to(Stage::Review);
    to(Stage::Done);
    assert!(widen(&t1, "T1", &["ui/a.ts"]).granted);
}

#[test]
fn rebase_grants_an_overlap_with_a_warning_about_the_new_globs_only() {
    let p = project("rebase", &rebase());
    let t1 = p.claim("T1");
    p.claim("T2");
    p.claim("T4");
    assert!(widen(&t1, "T1", &["app/main.rs"]).granted);
    let w = widen(&t1, "T1", &["ui/a.ts"]);
    assert!(w.granted);
    assert_eq!(w.overlaps, [overlap("T2", &["ui/**"])]);
}

#[test]
fn serial_files_are_refused_under_either_setting() {
    for (tag, toml) in [("serial", REFUSE.to_string()), ("serial-r", rebase())] {
        let p = project(tag, &toml);
        let t1 = p.claim("T1");
        let t2 = p.claim("T2");
        assert!(widen(&t2, "T2", &["Cargo.lock"]).granted);
        let w = widen(&t1, "T1", &["Cargo.lock"]);
        assert!(!w.granted);
        assert_eq!(w.overlaps, [overlap("T2", &["Cargo.lock"])]);
        assert!(w.question.is_some());
        assert_eq!(p.files("T1"), strings(&["core/**"]));
    }
}

#[test]
fn hives_own_rules_and_gate_scripts_are_never_granted() {
    let p = project("own", &rebase());
    let t1 = p.claim("T1");
    for glob in [
        "hive.toml",
        ".claude/settings.json",
        ".claude/settings.local.json",
        "hooks/hooks.json",
        "hooks",
        "scripts/gate.sh",
        "scripts/pause.sh",
        "scripts/lib.sh",
        "scripts/**",
        "**",
        "*.toml",
        "docs/../hive.toml",
        "core/../x.rs",
        "{docs/a,scripts/gate.sh}",
    ] {
        let w = widen(&t1, "T1", &["docs/ok.md", glob]);
        assert!(!w.granted, "{glob} was granted");
        assert!(w.overlaps.is_empty(), "{glob}");
        let refused = w.refused.unwrap();
        assert!(refused.contains("hive's own rules"), "{refused}");
        assert!(w.question.is_some(), "{glob}");
    }
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    for glob in ["scripts/event.sh", "docs/hooks/a.md", "hived/src/gate.rs"] {
        assert!(widen(&t1, "T1", &[glob]).granted, "{glob} was refused");
    }
}

#[test]
fn only_the_session_holding_the_claim_may_ask() {
    let p = project("who", REFUSE);
    let e = p
        .org
        .widen_files(input("T5", &["x"], "because"))
        .unwrap_err();
    assert!(matches!(e, ToolError::NotClaimed { .. }), "{e}");
    let e = p
        .org
        .widen_files(input("T99", &["x"], "because"))
        .unwrap_err();
    assert!(matches!(e, ToolError::UnknownTask(_)), "{e}");

    p.claim("T1");
    let unknown = SqliteStore::open(&p.dir.join("hive.db"))
        .unwrap()
        .with_project("kiln")
        .with_session_from(None);
    for s in [&p.session("s-other"), &unknown] {
        let e = s.widen_files(input("T1", &["x"], "because")).unwrap_err();
        assert!(matches!(e, ToolError::BadTask(_)), "{e}");
    }
    assert!(p.events(EventKind::TaskFiles).is_empty());
    assert!(p.events(EventKind::QuestionOpen).is_empty());
}

#[test]
fn bad_globs_and_why_change_nothing() {
    let p = project("bad", REFUSE);
    let t1 = p.claim("T1");
    for (globs, why) in [
        (&[][..], "why"),
        (&["  "][..], "why"),
        (&["a,b"][..], "why"),
        (&["{a"][..], "why"),
        (&["a\nb"][..], "why"),
        (&["x"][..], " "),
        (&["x"][..], "two\nlines"),
    ] {
        let e = t1.widen_files(input("T1", globs, why)).unwrap_err();
        assert!(matches!(e, ToolError::BadTask(_)), "{globs:?} {why:?}: {e}");
    }
    assert_eq!(p.files("T1"), strings(&["core/**"]));
    assert!(p.events(EventKind::TaskFiles).is_empty());
}

#[test]
fn a_glob_taken_out_of_files_leaves_widened_and_posted_events_never_count() {
    let p = project("taken-out", REFUSE);
    let t1 = p.claim("T1");
    widen(&t1, "T1", &["docs/a.md", "docs/b.md"]);
    p.org
        .edit_task(EditTaskInput {
            id: "T1".into(),
            files: Some(strings(&["core/**", "docs/b.md", "fake.rs"])),
            ..Default::default()
        })
        .unwrap();
    let mut posted: Event = serde_json::from_value(json!({
        "ts": "2026-12-22T10:00:00Z", "project": "kiln", "kind": "task.files", "task": "T1",
        "data": {"added": ["fake.rs"], "why": "not hived's"}
    }))
    .unwrap();
    hived::store::mark_unverified(&mut posted);
    assert_eq!(posted.data["unverified"], json!(true));
    p.org.append_event(&posted).unwrap();

    let widened = HiveTools::widened(&*p.org).unwrap();
    assert_eq!(widened["T1"].len(), 1);
    assert_eq!(widened["T1"][0].files, strings(&["docs/b.md"]));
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

#[tokio::test]
async fn the_project_route_shows_grants_and_ignores_posted_ones() {
    let p = project("route", REFUSE);
    let t1 = p.claim("T1");
    widen(&t1, "T1", &["docs/a.md"]);
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, p.org.clone(), TOKEN.into()));

    let body = json!({
        "ts": "2026-12-22T10:00:00Z", "project": "kiln", "kind": "task.files", "task": "T2",
        "data": {"added": ["ui/**"], "why": "posted"}
    });
    assert_eq!(
        send(addr, "POST", "/events", &body.to_string()).await.0,
        202
    );

    let (status, state) = send(addr, "GET", "/api/projects/kiln", "").await;
    assert_eq!(status, 200);
    let tasks = state["tasks"].as_array().unwrap();
    let t = |id: &str| tasks.iter().find(|t| t["id"] == id).unwrap();
    assert_eq!(t("T1")["files"], json!(["core/**", "docs/a.md"]));
    assert_eq!(t("T1")["widened"][0]["files"], json!(["docs/a.md"]));
    assert_eq!(t("T1")["widened"][0]["why"], "the test lives there");
    assert!(t("T1")["widened"][0]["ts"].is_string());
    assert!(t("T2").get("widened").is_none());
}

#[test]
fn migration_0011_keeps_events_ids_and_the_counter_and_takes_the_new_kind() {
    let mut c = rusqlite::Connection::open_in_memory().unwrap();
    for sql in &hived::db::MIGRATIONS[..10] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 10).unwrap();
    let add = |c: &rusqlite::Connection, kind: &str| {
        c.execute(
            "INSERT INTO events (ts, project, kind, task) VALUES ('t', 'kiln', ?1, 'T1')",
            [kind],
        )
    };
    add(&c, "task.stage").unwrap();
    add(&c, "task.tick").unwrap();
    assert!(add(&c, "task.files").is_err());
    c.execute("DELETE FROM events WHERE id = 2", []).unwrap();
    hived::db::migrate(&mut c).unwrap();
    add(&c, "task.files").unwrap();
    // AUTOINCREMENT: the deleted id 2 is not reused.
    assert_eq!(c.last_insert_rowid(), 3);
    let indexes: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index'
               AND name IN ('events_by_project', 'events_by_task')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(indexes, 2);
}
