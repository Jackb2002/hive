//! T21 edges: what conveyor mode must refuse or record when the input is hostile, the files
//! are broken, people act in another order, calls race, or a second project is involved. It
//! checks the documented contract (docs/hived-contract.md#conveyor-risk-and-decisions and
//! docs/components/organiser.md#conveyor-mode) against what the store, HTTP and MCP do.
//!
//! Helpers are copied from conveyor.rs (each test file is its own crate). Projects are temp git
//! repos with a real `hive.toml`, databases live in the same temp folder, HTTP servers bind
//! port 0, MCP processes get `HIVE_DB` and a spare `HIVE_PORT`. Nothing touches ~/.hive.

mod support;

use hived::db;
use hived::event::{Event, EventKind};
use hived::http::{self, ActionError, Delivery, Store};
use hived::model::{Level, Risk, Stage};
use hived::store::SqliteStore;
use hived::tools::{
    AddTaskInput, AnswerInput, AskInput, ClaimTaskInput, DecideAction, DecideInput, Decision,
    EditTaskInput, HiveTools, MoveTaskInput, TaskIdInput, TickInput, ToolError,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";

/// Conveyor on, merges don't ask.
const ON: &str = "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"on\"\n\n\
                  [workflow]\nneeds_you = \"failures\"\n";
/// Conveyor on, merges ask (no `needs_you`).
const ASKS: &str = "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"on\"\n";
const OFF: &str = "[project]\nname = \"kiln\"\n";

/// The event kinds of schema 8, as migration 0008 allows them.
const OLD_KINDS: [&str; 24] = [
    "session.start",
    "session.end",
    "agent.start",
    "agent.stop",
    "task.claim",
    "task.release",
    "task.stage",
    "task.tick",
    "gate.run",
    "review.finding",
    "question.open",
    "question.answered",
    "needs-you",
    "tool.use",
    "merge.approved",
    "settings.changed",
    "action.delivered",
    "project.paused",
    "project.resumed",
    "start.requested",
    "task.added",
    "task.edited",
    "task.removed",
    "rules.changed",
];

struct Project {
    dir: PathBuf,
    root: PathBuf,
    /// The organiser's session, in the main checkout.
    org: Arc<SqliteStore>,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hived-conveyor-edges-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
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

fn project(tag: &str, toml: &str) -> Project {
    let dir = temp(tag);
    let root = dir.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    std::fs::write(root.join("hive.toml"), toml).unwrap();
    let org = SqliteStore::open(&dir.join("hive.db"))
        .unwrap()
        .with_project("kiln")
        .with_session("s-org");
    org.register_project("kiln", &root.to_string_lossy(), toml)
        .unwrap();
    Project {
        dir,
        root,
        org: Arc::new(org),
    }
}

/// A second git project in the same database, as `other`.
fn second_project(p: &Project) -> SqliteStore {
    let root2 = p.dir.join("repo2");
    std::fs::create_dir_all(&root2).unwrap();
    git(&root2, &["init", "-q"]);
    std::fs::write(root2.join("hive.toml"), ON).unwrap();
    p.org
        .register_project("other", &root2.to_string_lossy(), ON)
        .unwrap();
    SqliteStore::open(&p.db())
        .unwrap()
        .with_project("other")
        .with_session("s-other")
}

impl Project {
    fn db(&self) -> PathBuf {
        self.dir.join("hive.db")
    }

    fn session(&self, session: &str) -> SqliteStore {
        SqliteStore::open(&self.db())
            .unwrap()
            .with_project("kiln")
            .with_session(session)
    }

    fn set(&self, toml: &str) {
        std::fs::write(self.root.join("hive.toml"), toml).unwrap();
    }

    /// Adds a task as the person, with one plain and one manual item (item 2).
    fn add(&self, risk: Option<Risk>) -> String {
        let n = self.org.list_tasks(Default::default()).unwrap().len();
        self.org
            .act_add_task(
                "kiln",
                AddTaskInput {
                    title: format!("task {n}"),
                    files: vec![format!("f{n}/**")],
                    done_when: vec!["tests pass".into(), "Manual check: look".into()],
                    risk,
                    ..Default::default()
                },
            )
            .unwrap()
            .task
            .id
    }

    fn low(&self) -> String {
        self.add(Some(Risk::Low))
    }

    fn claim(&self, id: &str) -> SqliteStore {
        let child = self.session(&format!("s-{id}"));
        child
            .claim_task(ClaimTaskInput {
                id: id.into(),
                agent: "implementer".into(),
                level: Level::Senior,
                branch: format!("wt/{id}"),
            })
            .unwrap();
        child
    }

    /// Claimed, built and in needs-you for `reason`.
    fn needs(&self, id: &str, reason: &str) -> SqliteStore {
        let child = self.claim(id);
        for (to, why) in [(Stage::Verifying, None), (Stage::NeedsYou, Some(reason))] {
            child
                .move_task(MoveTaskInput {
                    id: id.into(),
                    to,
                    reason: why.map(String::from),
                })
                .unwrap();
        }
        child
    }

    fn task(&self, id: &str) -> hived::tools::TaskView {
        self.org
            .list_tasks(Default::default())
            .unwrap()
            .into_iter()
            .find(|v| v.task.id == id)
            .unwrap()
    }

    fn risk(&self, id: &str) -> Option<Risk> {
        HiveTools::risks(&*self.org)
            .unwrap()
            .get(id)
            .and_then(|r| r.risk)
    }

    fn events(&self, kind: EventKind) -> Vec<Event> {
        self.org
            .events_after("kiln", 0, 10_000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == kind)
            .collect()
    }

    fn with_organiser(&self) -> Vec<String> {
        self.org.conveyor("kiln").unwrap().with_organiser
    }

    fn listed(&self) -> Vec<Decision> {
        self.org.conveyor("kiln").unwrap().decisions
    }

    /// Every delivery the project has pending.
    fn deliveries(&self) -> Vec<Delivery> {
        self.org.deliveries("kiln").unwrap().unwrap()
    }

    /// The pending deliveries of `kind`.
    fn pending(&self, kind: EventKind) -> Vec<Delivery> {
        self.deliveries()
            .into_iter()
            .filter(|d| d.kind == kind)
            .collect()
    }

    fn send_back(&self, d: &Decision) -> Result<Decision, ActionError> {
        self.org
            .act_return_decision("kiln", d.event, Some("not like that".into()))
    }

    /// The question's status and answer, read from the table.
    fn question(&self, id: &str) -> (String, Option<String>) {
        let c = rusqlite::Connection::open(self.db()).unwrap();
        c.query_row(
            "SELECT status, answer FROM questions WHERE project = 'kiln' AND id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    }
}

/// Sets the person's risk for a task (the dashboard's Edit task, Risk).
fn person_risk(p: &Project, id: &str, risk: Option<Risk>) {
    let input = EditTaskInput {
        id: id.into(),
        ..Default::default()
    };
    p.org
        .act_edit_task_risk("kiln", input, Some(risk), None)
        .unwrap();
}

fn input(action: DecideAction, task: Option<&str>) -> DecideInput {
    DecideInput {
        action,
        reason: "the spec says so".into(),
        task: task.map(String::from),
        question: None,
        item: None,
        text: None,
        risk: None,
        asks: None,
    }
}

fn why(r: Result<Decision, ToolError>) -> String {
    match r {
        Ok(d) => panic!("not refused: {d:?}"),
        Err(e) => e.to_string(),
    }
}

fn ask(s: &SqliteStore, task: Option<&str>) -> String {
    s.ask(AskInput {
        question: "Which crate?".into(),
        task: task.map(String::from),
        about: None,
        context: None,
    })
    .unwrap()
    .id
}

fn answer(s: &SqliteStore, q: &str, text: &str) -> Result<Decision, ToolError> {
    s.decide(DecideInput {
        question: Some(q.into()),
        text: Some(text.into()),
        ..input(DecideAction::Answer, None)
    })
}

fn tick(s: &SqliteStore, task: &str, item: u32) -> Result<Decision, ToolError> {
    s.decide(DecideInput {
        item: Some(item),
        ..input(DecideAction::Tick, Some(task))
    })
}

fn settle(s: &SqliteStore, task: Option<&str>) -> Result<Decision, ToolError> {
    s.decide(DecideInput {
        text: Some("use the small one".into()),
        ..input(DecideAction::Settle, task)
    })
}

fn start(s: &SqliteStore, task: &str) -> Result<Decision, ToolError> {
    s.decide(input(DecideAction::Start, Some(task)))
}

fn merge(s: &SqliteStore, task: &str) -> Result<Decision, ToolError> {
    s.decide(input(DecideAction::Merge, Some(task)))
}

/// Runs `n` closures at once, each on its own connection to the project's database file.
fn race<T: Send + 'static>(
    p: &Project,
    n: usize,
    f: impl Fn(&SqliteStore) -> T + Send + Sync + 'static,
) -> Vec<T> {
    let f = Arc::new(f);
    let handles: Vec<_> = (0..n)
        .map(|i| {
            let (f, db) = (f.clone(), p.db());
            std::thread::spawn(move || {
                let s = SqliteStore::open(&db)
                    .unwrap()
                    .with_project("kiln")
                    .with_session(format!("racer-{i}"));
                f(&s)
            })
        })
        .collect();
    handles.into_iter().map(|h| h.join().unwrap()).collect()
}

// --- hive.toml: values and broken files ------------------------------------------------------

#[test]
fn only_the_exact_value_on_turns_conveyor_on_and_the_route_agrees_with_decide() {
    let p = project("values", OFF);
    let id = p.low();
    let cases: &[(&str, bool)] = &[
        (
            "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"on\"\n",
            true,
        ),
        (
            "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"on\" # a note\n",
            true,
        ),
        (
            "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = 'on'\n",
            true,
        ),
        ("\u{feff}[organiser]\nconveyor = \"on\"\n", true),
        (
            "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"ON\"\n",
            false,
        ),
        (
            "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"on \"\n",
            false,
        ),
        (
            "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \" on\"\n",
            false,
        ),
        (
            "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = true\n",
            false,
        ),
        (
            "[project]\nname = \"kiln\"\n\n[organiser]\n# conveyor = \"on\"\n",
            false,
        ),
        ("conveyor = \"on\"\n[project]\nname = \"kiln\"\n", false),
        (
            "[project]\nname = \"kiln\"\n\n[workflow]\nconveyor = \"on\"\n",
            false,
        ),
        (
            "[project]\nname = \"kiln\"\n\n[organiser.extra]\nconveyor = \"on\"\n",
            false,
        ),
    ];
    for (toml, want) in cases {
        p.set(toml);
        let on = p.org.conveyor("kiln").unwrap().on;
        let decided = settle(&p.org, Some(&id)).is_ok();
        assert_eq!((on, decided), (*want, *want), "{toml:?}");
    }
}

#[test]
fn a_broken_or_unreadable_hive_toml_is_off_everywhere_and_comes_back_when_fixed() {
    let p = project("broken", ON);
    let id = p.low();
    let broken: [(&str, Vec<u8>); 4] = [
        (
            "unclosed header",
            b"[organiser\nconveyor = \"on\"\n".to_vec(),
        ),
        ("not utf-8", vec![0xff, 0xfe, b'[', 0x80, b'\n']),
        ("empty", Vec::new()),
        (
            "nul bytes",
            b"\0\0\0[organiser]\nconveyor = \"on\"\0".to_vec(),
        ),
    ];
    for (what, bytes) in broken {
        std::fs::write(p.root.join("hive.toml"), &bytes).unwrap();
        assert!(!p.org.conveyor("kiln").unwrap().on, "{what}");
        let e = why(settle(&p.org, Some(&id)));
        assert!(e.contains("conveyor isn't on"), "{what}: {e}");
    }
    // A directory where the file should be: an error reading it, not a crash.
    std::fs::remove_file(p.root.join("hive.toml")).unwrap();
    std::fs::create_dir(p.root.join("hive.toml")).unwrap();
    assert!(!p.org.conveyor("kiln").unwrap().on);
    assert!(why(settle(&p.org, Some(&id))).contains("conveyor isn't on"));
    std::fs::remove_dir(p.root.join("hive.toml")).unwrap();
    p.set(ON);
    assert!(p.org.conveyor("kiln").unwrap().on);
    settle(&p.org, Some(&id)).unwrap();
}

#[test]
fn a_missing_hive_toml_keeps_listed_decisions_and_their_send_back_working() {
    let p = project("missing", ON);
    let id = p.low();
    let d = settle(&p.org, Some(&id)).unwrap();
    std::fs::remove_file(p.root.join("hive.toml")).unwrap();
    let c = p.org.conveyor("kiln").unwrap();
    assert!(!c.on);
    assert_eq!(c.decisions.len(), 1);
    assert!(!c.decisions[0].returned);
    let back = p.send_back(&d).unwrap();
    assert!(back.returned);
    assert_eq!(p.risk(&id), Some(Risk::High));
    assert!(p.listed()[0].returned);
}

#[test]
fn a_pause_marker_that_is_garbage_or_a_directory_still_stops_a_merge() {
    let p = project("marker", ON);
    let id = p.low();
    p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    let marker = hived::pause::common_dir(&p.root)
        .unwrap()
        .join(hived::pause::MARKER);
    std::fs::write(&marker, b"not json at all").unwrap();
    assert!(why(merge(&p.org, &id)).contains("paused"));
    std::fs::remove_file(&marker).unwrap();
    std::fs::create_dir(&marker).unwrap();
    assert!(why(merge(&p.org, &id)).contains("paused"));
    std::fs::remove_dir(&marker).unwrap();
    merge(&p.org, &id).unwrap();
}

#[test]
fn a_project_whose_root_is_gone_refuses_quietly() {
    let p = project("gone", ON);
    let id = p.low();
    std::fs::remove_dir_all(&p.root).unwrap();
    let e = why(start(&p.org, &id));
    assert!(e.contains("conveyor isn't on"), "{e}");
    assert!(p.org.conveyor("kiln").is_ok());
}

/// A project whose stored root is a linked worktree: the route reads that worktree's copy of
/// hive.toml (`conveyor_of` joins the stored root), while decide reads the main checkout's
/// (`settings::file` goes through `main_checkout`). The docs say the main checkout's file,
/// never a task worktree's copy. Hardening: the normal path stores the main checkout
/// (`mcp/project.rs` `main_checkout`), so this needs a worktree root registered directly.
// --- decide: hostile reason and text ---------------------------------------------------------

#[test]
fn a_reason_with_a_newline_or_carriage_return_is_refused() {
    let p = project("newline", ON);
    let id = p.low();
    // The reason is trimmed first, so only a break inside the line counts.
    for reason in ["a\nb", "a\rb", "a\r\nb", "a\n\nb"] {
        let e = why(p.org.decide(DecideInput {
            reason: reason.into(),
            text: Some("x".into()),
            ..input(DecideAction::Settle, Some(&id))
        }));
        assert!(e.contains("one line"), "{reason:?}: {e}");
    }
    assert!(p.events(EventKind::OrganiserDecided).is_empty());
}

#[test]
fn a_reason_with_unicode_line_separators_is_refused_as_not_one_line() {
    // The doc says "one line". U+2028, U+2029 and U+0085 end a line in many renderers, and
    // vertical tab and form feed are line breaks in some tools.
    let p = project("separators", ON);
    let id = p.low();
    for reason in [
        "a\u{2028}b",
        "a\u{2029}b",
        "a\u{0085}b",
        "a\u{000B}b",
        "a\u{000C}b",
    ] {
        let e = why(p.org.decide(DecideInput {
            reason: reason.into(),
            text: Some("x".into()),
            ..input(DecideAction::Settle, Some(&id))
        }));
        assert!(e.contains("one line"), "{reason:?}: {e}");
    }
}

#[test]
fn reason_and_text_come_back_unchanged_with_unicode_nul_quotes_and_bidi_controls() {
    let p = project("unicode", ON);
    let id = p.low();
    let reason = "café 👍 \"quoted\" back\\slash \u{202e}rtl\u{202c} \u{0301}";
    let text = "line one\nline two\ttab \0 nul 日本語 🧪";
    let d = p
        .org
        .decide(DecideInput {
            reason: reason.into(),
            text: Some(text.into()),
            ..input(DecideAction::Settle, Some(&id))
        })
        .unwrap();
    assert_eq!(d.reason, reason.trim());
    let listed = p.listed();
    assert_eq!(listed[0].reason, reason.trim());
    assert_eq!(listed[0].text.as_deref(), Some(text.trim()));
    let e = p.events(EventKind::OrganiserDecided).pop().unwrap();
    assert_eq!(e.data["reason"], json!(reason.trim()));
    assert_eq!(e.data["text"], json!(text.trim()));
}

#[test]
fn text_must_have_visible_content_for_answer_and_settle() {
    let p = project("blank", ON);
    let id = p.low();
    let q = ask(&p.org, None);
    for blank in ["", "   ", "\n\t \r\n"] {
        let e = why(p.org.decide(DecideInput {
            question: Some(q.clone()),
            text: Some(blank.into()),
            ..input(DecideAction::Answer, None)
        }));
        assert!(e.contains("needs `text`"), "answer {blank:?}: {e}");
        let e = why(p.org.decide(DecideInput {
            text: Some(blank.into()),
            ..input(DecideAction::Settle, Some(&id))
        }));
        assert!(e.contains("needs `text`"), "settle {blank:?}: {e}");
    }
    assert!(p.with_organiser().contains(&q));
}

#[test]
fn a_very_long_text_and_reason_are_stored_and_listed_whole() {
    let p = project("long", ON);
    let id = p.low();
    let text = "x".repeat(1_000_000);
    let reason = "r".repeat(100_000);
    let started = std::time::Instant::now();
    p.org
        .decide(DecideInput {
            reason: reason.clone(),
            text: Some(text.clone()),
            ..input(DecideAction::Settle, Some(&id))
        })
        .unwrap();
    let listed = p.listed();
    assert_eq!(listed[0].text.as_ref().map(String::len), Some(text.len()));
    assert_eq!(listed[0].reason.len(), reason.len());
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

#[test]
fn padded_task_ids_are_trimmed_by_settle_as_they_are_by_start_and_merge() {
    // start trims its `task` (required()), settle doesn't look at the trimmed id.
    let p = project("pad-settle", ON);
    let id = p.low();
    let padded = format!("  {id}  ");
    start(&p.org, &padded).unwrap();
    settle(&p.org, Some(&padded)).unwrap();
}

#[test]
fn padded_question_ids_are_trimmed_by_pass_as_they_are_by_answer() {
    let p = project("pad-pass", ON);
    let q = ask(&p.org, None);
    answer(&p.org, &format!(" {q} "), "serde").unwrap();
    let q2 = ask(&p.org, None);
    p.org
        .decide(DecideInput {
            question: Some(format!(" {q2} ")),
            ..input(DecideAction::Pass, None)
        })
        .unwrap();
}

// --- decide: start and merge gates ------------------------------------------------------------

#[test]
fn a_second_start_of_the_same_task_is_refused() {
    // Start only records. A task that is still planned and ready can't be started twice: the
    // second would tell the organiser to start a child for it again.
    let p = project("twice", ON);
    let id = p.low();
    start(&p.org, &id).unwrap();
    let e = why(start(&p.org, &id));
    assert!(!e.is_empty());
    assert_eq!(p.events(EventKind::OrganiserDecided).len(), 1);
}

#[test]
fn concurrent_starts_of_one_task_record_at_most_one() {
    let p = project("race-start", ON);
    let id = p.low();
    let results = race(&p, 8, {
        let id = id.clone();
        move |s| start(s, &id).is_ok()
    });
    let ok = results.iter().filter(|ok| **ok).count();
    assert!(ok <= 1, "{ok} of 8 starts were recorded");
}

#[test]
fn a_start_is_refused_for_a_task_whose_files_are_in_use() {
    let p = project("in-use", ON);
    let busy = p
        .org
        .act_add_task(
            "kiln",
            AddTaskInput {
                title: "busy".into(),
                files: vec!["src/**".into()],
                done_when: vec!["tests pass".into()],
                risk: Some(Risk::Low),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    p.claim(&busy);
    let clash = p
        .org
        .act_add_task(
            "kiln",
            AddTaskInput {
                title: "clash".into(),
                files: vec!["src/lib.rs".into()],
                done_when: vec!["tests pass".into()],
                risk: Some(Risk::Low),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    let e = why(start(&p.org, &clash));
    assert!(e.contains("isn't ready"), "{e}");
}

#[test]
fn merge_skips_the_prompt_only_for_exactly_failures_or_manual_checks() {
    let cases: &[(&str, bool)] = &[
        ("failures", true),
        ("manual-checks", true),
        ("every-merge", false),
        ("Failures", false),
        ("failures ", false),
        ("", false),
        ("none", false),
    ];
    for (value, merges_ok) in cases {
        let p = project("needs-you", OFF);
        p.set(&format!(
            "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"on\"\n\n\
             [workflow]\nneeds_you = \"{value}\"\n"
        ));
        let id = p.low();
        p.needs(&id, "merge");
        tick(&p.org, &id, 2).unwrap();
        let r = merge(&p.org, &id);
        assert_eq!(
            r.is_ok(),
            *merges_ok,
            "needs_you = {value:?}: {:?}",
            r.err()
        );
    }
    // Unset is the default, and it asks.
    let p = project("needs-unset", ASKS);
    let id = p.low();
    p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    assert!(why(merge(&p.org, &id)).contains("asks the person"));
}

#[test]
fn a_pause_between_start_and_merge_stops_the_merge_and_resume_lets_it_through() {
    let p = project("pause-gap", ON);
    let (first, second) = (p.low(), p.low());
    start(&p.org, &first).unwrap();
    p.needs(&first, "merge");
    tick(&p.org, &first, 2).unwrap();
    hived::pause::pause(&p.root, "dashboard").unwrap();
    assert!(why(merge(&p.org, &first)).contains("paused"));
    assert!(why(start(&p.org, &second)).contains("paused"));
    // Answering goes on while paused.
    let q = ask(&p.org, Some(&first));
    answer(&p.org, &q, "serde").unwrap();
    hived::pause::resume(&p.root).unwrap();
    merge(&p.org, &first).unwrap();
    start(&p.org, &second).unwrap();
}

#[test]
fn a_risk_raised_or_cleared_between_calls_gates_the_next_merge() {
    let p = project("risk-gap", ON);
    let id = p.low();
    p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    person_risk(&p, &id, Some(Risk::High));
    assert!(why(merge(&p.org, &id)).contains("high risk"));
    person_risk(&p, &id, None);
    assert!(why(merge(&p.org, &id)).contains("no risk level"));
    person_risk(&p, &id, Some(Risk::Low));
    merge(&p.org, &id).unwrap();
}

#[test]
fn merge_waits_for_a_manual_check_and_an_open_question_on_the_task() {
    let p = project("merge-wait", ON);
    let id = p.low();
    let child = p.needs(&id, "merge");
    assert!(why(merge(&p.org, &id)).contains("unticked manual check"));
    tick(&p.org, &id, 2).unwrap();
    let q = ask(&child, Some(&id));
    assert!(why(merge(&p.org, &id)).contains("open question"));
    answer(&p.org, &q, "serde").unwrap();
    merge(&p.org, &id).unwrap();
}

// --- decide: tick ----------------------------------------------------------------------------

#[test]
fn tick_item_numbers_outside_the_list_are_unknown_items_not_panics() {
    let p = project("items", ON);
    let id = p.low();
    for n in [0u32, 3, 99, u32::MAX] {
        let e = why(tick(&p.org, &id, n));
        assert!(e.contains("item"), "{n}: {e}");
    }
    let empty = p
        .org
        .act_add_task(
            "kiln",
            AddTaskInput {
                title: "no items".into(),
                risk: Some(Risk::Low),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    assert!(why(tick(&p.org, &empty, 1)).contains("item"));
}

#[test]
fn tick_refuses_a_plain_item_then_an_already_ticked_one_and_checks_risk_first() {
    let p = project("tick-refuse", ON);
    let id = p.low();
    let e = why(tick(&p.org, &id, 1));
    assert!(e.contains("isn't a manual check"), "{e}");
    tick(&p.org, &id, 2).unwrap();
    let e = why(tick(&p.org, &id, 2));
    assert!(e.contains("already ticked"), "{e}");
    let high = p.add(Some(Risk::High));
    let e = why(tick(&p.org, &high, 99));
    assert!(
        e.contains("high risk"),
        "risk is checked before the item: {e}"
    );
}

#[test]
fn concurrent_ticks_of_one_item_record_exactly_one() {
    let p = project("race-tick", ON);
    let id = p.low();
    let results = race(&p, 8, {
        let id = id.clone();
        move |s| tick(s, &id, 2).is_ok()
    });
    assert_eq!(results.iter().filter(|ok| **ok).count(), 1, "{results:?}");
    assert_eq!(p.events(EventKind::TaskTick).len(), 1);
    assert!(p.task(&id).task.done_when[1].done);
}

// --- decide: answers -------------------------------------------------------------------------

#[test]
fn an_answered_question_is_not_answered_again_by_either_side() {
    let p = project("answered", ON);
    let q = ask(&p.org, None);
    answer(&p.org, &q, "serde").unwrap();
    let e = why(answer(&p.org, &q, "other"));
    assert!(e.contains("answered"), "{e}");
    assert_eq!(p.question(&q).1.as_deref(), Some("serde"));

    let q2 = ask(&p.org, None);
    p.org
        .answer(AnswerInput {
            id: q2.clone(),
            text: "by the person".into(),
        })
        .unwrap();
    let e = why(answer(&p.org, &q2, "organiser"));
    assert!(e.contains("answered"), "{e}");
    assert_eq!(p.question(&q2).1.as_deref(), Some("by the person"));
    assert_eq!(p.listed().len(), 1);
}

#[test]
fn an_answer_naming_another_task_or_a_high_task_is_refused() {
    let p = project("answer-task", ON);
    let (low, high) = (p.low(), p.add(Some(Risk::High)));
    let q = ask(&p.org, Some(&low));
    let e = why(p.org.decide(DecideInput {
        question: Some(q.clone()),
        task: Some(high.clone()),
        text: Some("x".into()),
        ..input(DecideAction::Answer, None)
    }));
    assert!(e.contains("isn't a question on"), "{e}");
    let qh = ask(&p.org, Some(&high));
    let e = why(answer(&p.org, &qh, "x"));
    assert!(e.contains("high risk"), "{e}");
    answer(&p.org, &q, "x").unwrap();
}

#[test]
fn a_question_on_no_task_is_answered_then_handed_back_to_the_person() {
    let p = project("no-task", ON);
    let q = ask(&p.org, None);
    assert!(p.with_organiser().contains(&q));
    let d = answer(&p.org, &q, "serde").unwrap();
    assert_eq!(d.task, None);
    assert!(!p.with_organiser().contains(&q));
    let back = p.send_back(&d).unwrap();
    assert!(back.returned);
    assert_eq!(p.question(&q).0, "open");
    assert!(
        !p.with_organiser().contains(&q),
        "a handed-back question stays the person's"
    );
}

#[test]
fn a_sent_back_answer_on_a_question_with_no_task_is_not_answered_again_by_the_organiser() {
    let p = project("reanswer", ON);
    let q = ask(&p.org, None);
    let d = answer(&p.org, &q, "serde").unwrap();
    p.send_back(&d).unwrap();
    // The question is open again for the person: the organiser's own call can't reopen it.
    let e = why(answer(&p.org, &q, "serde again"));
    assert!(
        e.contains("sent back") || e.contains("the person"),
        "a sent-back answer was answered again at once: {e}"
    );
}

#[test]
fn concurrent_answers_of_one_question_record_exactly_one() {
    let p = project("race-answer", ON);
    let q = ask(&p.org, None);
    let results = race(&p, 8, {
        let q = q.clone();
        move |s| answer(s, &q, "serde").is_ok()
    });
    assert_eq!(results.iter().filter(|ok| **ok).count(), 1, "{results:?}");
    assert_eq!(p.listed().len(), 1);
}

// --- decide: pass and settle -----------------------------------------------------------------

#[test]
fn a_passed_merge_is_the_persons_and_decide_refuses_it_after() {
    let p = project("pass-merge", ON);
    let id = p.low();
    p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    p.org.decide(input(DecideAction::Pass, Some(&id))).unwrap();
    assert!(!p.with_organiser().contains(&id));
    let r = merge(&p.org, &id);
    assert!(
        r.is_err(),
        "a passed merge was merged by the organiser: {r:?}"
    );
}

#[test]
fn a_passed_question_is_the_persons_and_decide_refuses_an_answer_after() {
    let p = project("pass-q", ON);
    let q = ask(&p.org, None);
    p.org
        .decide(DecideInput {
            question: Some(q.clone()),
            ..input(DecideAction::Pass, None)
        })
        .unwrap();
    assert!(!p.with_organiser().contains(&q));
    let r = answer(&p.org, &q, "serde");
    assert!(
        r.is_err(),
        "a passed question was answered by the organiser: {r:?}"
    );
}

#[test]
fn a_settled_item_stays_the_organisers_until_the_task_moves() {
    // Leaving the list means it is the person's: a settled item isn't.
    let p = project("settled", ON);
    let id = p.low();
    p.needs(&id, "decision: which crate");
    assert!(p.with_organiser().contains(&id));
    settle(&p.org, Some(&id)).unwrap();
    assert!(
        p.with_organiser().contains(&id),
        "a settled item was handed to the person"
    );
}

// --- send back: lifecycle --------------------------------------------------------------------

#[test]
fn a_send_back_after_the_child_claimed_reaches_only_the_organiser_once() {
    let p = project("claimed", ON);
    let id = p.low();
    let d = start(&p.org, &id).unwrap();
    let _child = p.claim(&id);
    p.send_back(&d).unwrap();
    let back = p.pending(EventKind::DecisionReturned);
    assert_eq!(back.len(), 1, "{back:?}");
    assert!(back[0].to.organiser && back[0].to.session.is_none());
    let child_session = format!("s-{id}");
    assert!(
        p.deliveries()
            .iter()
            .all(|x| x.to.session.as_deref() != Some(child_session.as_str())),
        "the child was sent the organiser's send-back"
    );
}

#[test]
fn a_send_back_after_the_task_was_released_still_reaches_only_the_organiser() {
    let p = project("released", ON);
    let id = p.low();
    let d = start(&p.org, &id).unwrap();
    let child = p.claim(&id);
    child.release_task(TaskIdInput { id: id.clone() }).unwrap();
    p.send_back(&d).unwrap();
    let back = p.pending(EventKind::DecisionReturned);
    assert_eq!(back.len(), 1, "{back:?}");
    assert!(back[0].to.organiser && back[0].to.session.is_none());
    assert_eq!(p.risk(&id), Some(Risk::High));
}

#[test]
fn a_send_back_on_a_removed_task_records_and_changes_no_other_task() {
    let p = project("removed", ON);
    let (gone, keep) = (p.low(), p.low());
    let d = start(&p.org, &gone).unwrap();
    // The person set its risk, so only they can remove it.
    p.org.act_remove_task("kiln", &gone).unwrap();
    let back = p.send_back(&d).unwrap();
    assert!(back.returned);
    assert_eq!(p.risk(&keep), Some(Risk::Low));
    assert_eq!(p.events(EventKind::DecisionReturned).len(), 1);
}

#[test]
fn a_send_back_of_a_tick_unticks_the_item_once_the_task_is_blocked_and_then_refuses_a_retick() {
    let p = project("reopened", ON);
    let id = p.low();
    let d = tick(&p.org, &id, 2).unwrap();
    p.org
        .move_task(MoveTaskInput {
            id: id.clone(),
            to: Stage::Blocked,
            reason: Some("waits".into()),
        })
        .unwrap();
    p.send_back(&d).unwrap();
    assert!(
        !p.task(&id).task.done_when[1].done,
        "a blocked task's tick is undone"
    );
    let e = why(tick(&p.org, &id, 2));
    assert!(e.contains("always asks"), "{e}");
}

#[test]
fn a_sent_back_merge_is_high_and_a_later_merge_is_refused() {
    let p = project("merge-back", ON);
    let id = p.low();
    p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    let d = merge(&p.org, &id).unwrap();
    p.send_back(&d).unwrap();
    assert_eq!(p.risk(&id), Some(Risk::High));
    assert!(why(merge(&p.org, &id)).contains("always asks"));
    assert!(!p.with_organiser().contains(&id));
}

#[test]
fn concurrent_send_backs_of_one_decision_record_exactly_one() {
    let p = project("race-back", ON);
    let id = p.low();
    let d = start(&p.org, &id).unwrap();
    let event = d.event;
    let results = race(&p, 8, move |s| {
        s.act_return_decision("kiln", event, Some("again".into()))
            .map(|d| d.returned)
            .map_err(|e| format!("{e:?}"))
    });
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert_eq!(p.events(EventKind::DecisionReturned).len(), 1);
    assert_eq!(p.pending(EventKind::DecisionReturned).len(), 1);
}

#[test]
fn a_send_back_of_another_projects_decision_or_a_non_decision_is_not_found() {
    let p = project("cross", ON);
    let other = second_project(&p);
    let mine = p.low();
    let theirs = other
        .act_add_task(
            "other",
            AddTaskInput {
                title: "theirs".into(),
                files: vec!["b/**".into()],
                done_when: vec!["tests pass".into()],
                risk: Some(Risk::Low),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    let d_mine = start(&p.org, &mine).unwrap();
    let d_theirs = other
        .decide(input(DecideAction::Start, Some(&theirs)))
        .unwrap();
    assert!(matches!(
        p.org.act_return_decision("other", d_mine.event, None),
        Err(ActionError::NotFound(_))
    ));
    assert!(matches!(
        p.org.act_return_decision("kiln", d_theirs.event, None),
        Err(ActionError::NotFound(_))
    ));
    assert!(
        p.listed().iter().all(|d| !d.returned),
        "a refused attempt sent one back"
    );
    let task_added = p.events(EventKind::TaskAdded)[0].id.unwrap();
    assert!(matches!(
        p.org.act_return_decision("kiln", task_added, None),
        Err(ActionError::NotFound(_))
    ));
    // A pass is not a decision to send back.
    let needs = p.low();
    p.needs(&needs, "decision: which crate");
    let passed = p
        .org
        .decide(input(DecideAction::Pass, Some(&needs)))
        .unwrap();
    assert!(matches!(
        p.org.act_return_decision("kiln", passed.event, None),
        Err(ActionError::BadInput(_))
    ));
    p.org
        .act_return_decision("kiln", d_mine.event, None)
        .unwrap();
}

#[test]
fn two_projects_keep_risk_decisions_and_pauses_apart() {
    let p = project("two", ON);
    let other = second_project(&p);
    let a = p.low();
    let b = other
        .act_add_task(
            "other",
            AddTaskInput {
                title: "same id space".into(),
                files: vec!["b/**".into()],
                done_when: vec!["tests pass".into()],
                risk: Some(Risk::Low),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    assert_eq!(a, b, "both projects have a T1");
    let d = start(&p.org, &a).unwrap();
    hived::pause::pause(&p.root, "dashboard").unwrap();
    assert!(why(start(&p.org, &a)).contains("paused"));
    // The other project isn't paused.
    other.decide(input(DecideAction::Start, Some(&b))).unwrap();
    hived::pause::resume(&p.root).unwrap();
    p.send_back(&d).unwrap();
    assert_eq!(p.risk(&a), Some(Risk::High));
    assert_eq!(
        HiveTools::risks(&other)
            .unwrap()
            .get(&b)
            .and_then(|r| r.risk),
        Some(Risk::Low)
    );
}

// --- forged and imported events --------------------------------------------------------------

/// One runtime for the whole test: a server spawned on it dies with it.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn forged_decisions_over_post_events_are_unlisted_and_not_returnable() {
    let p = project("forged", ON);
    let id = p.low();
    let r = runtime();
    let addr = r.block_on(serve(&p));
    let forged = json!({"ts": "2099-01-01T00:00:00Z", "project": "kiln",
        "kind": "organiser.decided", "task": id, "agent": "organiser",
        "data": {"action": "merge", "reason": "forged", "unverified": false}});
    let (st, body) = r.block_on(send(addr, "POST", "/events", "", &forged.to_string()));
    assert_eq!(st, 202);
    let fid = body["id"].as_i64().unwrap();
    assert!(p.listed().is_empty());
    let path = format!("/api/projects/kiln/decisions/{fid}/return");
    let (st, _) = r.block_on(send(addr, "POST", &path, TOKEN, ""));
    assert_eq!(st, 404);
    assert!(p.pending(EventKind::DecisionReturned).is_empty());
    assert_eq!(p.risk(&id), Some(Risk::Low));
}

#[test]
fn a_forged_decision_returned_does_not_stop_the_real_send_back() {
    let p = project("forged-back", ON);
    let id = p.low();
    let d = start(&p.org, &id).unwrap();
    let r = runtime();
    let addr = r.block_on(serve(&p));
    let forged = json!({"ts": "2099-01-01T00:00:00Z", "project": "kiln",
        "kind": "decision.returned", "agent": "you",
        "data": {"event": d.event, "action": "start"}});
    let (st, _) = r.block_on(send(addr, "POST", "/events", "", &forged.to_string()));
    assert_eq!(st, 202);
    assert!(
        !p.listed()[0].returned,
        "a forged send-back marked the decision returned"
    );
    assert_eq!(
        p.risk(&id),
        Some(Risk::Low),
        "a forged send-back made the task high"
    );
    let path = format!("/api/projects/kiln/decisions/{}/return", d.event);
    let (st, v) = r.block_on(send(addr, "POST", &path, TOKEN, ""));
    assert_eq!((st, &v["returned"]), (200, &json!(true)), "{v}");
}

#[test]
fn a_forged_pass_over_post_events_does_not_hand_an_item_over() {
    let p = project("forged-pass", ON);
    let id = p.low();
    p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    let r = runtime();
    let addr = r.block_on(serve(&p));
    let forged = json!({"ts": "2099-01-01T00:00:00Z", "project": "kiln",
        "kind": "organiser.decided", "task": id, "agent": "organiser",
        "data": {"action": "pass", "reason": "forged"}});
    let (st, _) = r.block_on(send(addr, "POST", "/events", "", &forged.to_string()));
    assert_eq!(st, 202);
    assert!(
        p.with_organiser().contains(&id),
        "a forged pass hid the item"
    );
}

#[test]
fn decisions_and_send_backs_in_an_events_file_are_unverified() {
    let p = project("file", ON);
    let id = p.low();
    p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    let real = merge(&p.org, &id).unwrap();
    let file = p.dir.join("events.jsonl");
    let lines = [
        json!({"ts": "2099-01-01T00:00:00Z", "project": "kiln", "kind": "organiser.decided",
               "task": id, "agent": "organiser", "data": {"action": "merge", "reason": "file"}}),
        json!({"ts": "2099-01-01T00:00:01Z", "project": "kiln", "kind": "decision.returned",
               "agent": "you", "data": {"event": real.event, "action": "start"}}),
        json!({"ts": "2099-01-01T00:00:02Z", "project": "kiln", "kind": "organiser.decided",
               "task": id, "agent": "organiser", "data": {"action": "pass", "reason": "file"}}),
    ];
    let mut text = String::new();
    for l in &lines {
        text.push_str(&l.to_string());
        text.push('\n');
    }
    std::fs::write(&file, text).unwrap();
    let report = p.org.import_events_file(&file).unwrap();
    assert_eq!(report.imported, 3, "{report:?}");
    // The organiser's own tick and merge are listed; the file's two decisions aren't.
    let listed = p.listed();
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert!(listed.iter().all(|d| d.action != DecideAction::Pass));
    assert!(listed.iter().any(|d| d.event == real.event));
    assert!(
        !p.listed()[0].returned,
        "a file's send-back marked the decision returned"
    );
    assert_eq!(p.risk(&id), Some(Risk::Low));
    assert!(
        p.with_organiser().contains(&id),
        "a file's pass hid the item"
    );
    p.send_back(&real).unwrap();
    assert_eq!(p.risk(&id), Some(Risk::High));
}

// --- with_organiser and the route ------------------------------------------------------------

#[test]
fn with_organiser_lists_a_task_and_its_question_without_repeats_until_passed() {
    let p = project("counts", ON);
    let id = p.low();
    let child = p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    let q = ask(&child, Some(&id));
    let list = p.with_organiser();
    let mut dedup = list.clone();
    dedup.sort();
    dedup.dedup();
    assert_eq!(list.len(), dedup.len(), "repeats: {list:?}");
    assert!(list.contains(&q), "{list:?}");
    answer(&p.org, &q, "serde").unwrap();
    assert!(
        p.with_organiser().contains(&id),
        "the merge is still the organiser's"
    );
    p.org.decide(input(DecideAction::Pass, Some(&id))).unwrap();
    assert!(!p.with_organiser().contains(&id));
}

#[test]
fn with_organiser_leaves_out_high_unset_permission_and_asked_merges() {
    let p = project("leave-out", ON);
    let low_perm = p.low();
    p.needs(&low_perm, "permission: the gh login");
    let high = p.add(Some(Risk::High));
    let q_high = ask(&p.org, Some(&high));
    let none = p.add(None);
    p.needs(&none, "merge");
    let low_merge = p.low();
    p.needs(&low_merge, "merge");
    let list = p.with_organiser();
    assert!(
        !list.contains(&low_perm),
        "a permission is never the organiser's: {list:?}"
    );
    assert!(!list.contains(&high) && !list.contains(&q_high), "{list:?}");
    assert!(!list.contains(&none), "{list:?}");
    assert!(list.contains(&low_merge), "{list:?}");
    p.set(ASKS);
    assert!(
        !p.with_organiser().contains(&low_merge),
        "an asked merge is the person's"
    );
}

#[test]
fn conveyor_off_refuses_every_action_and_records_nothing() {
    let p = project("off-all", OFF);
    let (t, q) = (p.low(), ask(&p.org, None));
    p.needs(&t, "merge");
    for action in DecideAction::ALL {
        let r = p.org.decide(DecideInput {
            question: Some(q.clone()),
            item: Some(2),
            text: Some("x".into()),
            ..input(action, Some(&t))
        });
        assert!(why(r).contains("conveyor isn't on"), "{action:?}");
    }
    assert!(p.events(EventKind::OrganiserDecided).is_empty());
    assert!(!p.task(&t).task.done_when[1].done);
    assert_eq!(p.question(&q).0, "open");
    assert_eq!(p.risk(&t), Some(Risk::Low));
    let c = p.org.conveyor("kiln").unwrap();
    assert!(!c.on && c.decisions.is_empty() && c.with_organiser.is_empty());
}

#[test]
fn with_conveyor_off_the_route_has_no_conveyor_key_and_no_organiser_items() {
    let p = project("off-route", OFF);
    let t = p.low();
    p.needs(&t, "merge");
    let c = p.org.conveyor("kiln").unwrap();
    assert!(!c.on);
    assert!(c.with_organiser.is_empty());
    let r = runtime();
    let addr = r.block_on(serve(&p));
    let (st, v) = r.block_on(send(addr, "GET", "/api/projects/kiln", TOKEN, ""));
    assert_eq!(st, 200);
    assert!(v.get("conveyor").is_none(), "{v}");
    assert_eq!(v["tasks"][0]["risk"], "low");
}

#[test]
fn the_route_bounds_decisions_at_thirty_and_a_large_board_answers_promptly() {
    // Plain low-risk tasks: each store call runs git (Policy::at, pause::read), so a board of
    // claimed tasks would make this test take minutes on Windows.
    let p = project("big", ON);
    let ids: Vec<String> = (0..120).map(|_| p.low()).collect();
    let started = std::time::Instant::now();
    for id in ids.iter().take(35) {
        settle(&p.org, Some(id)).unwrap();
    }
    let settled = started.elapsed();
    let route = std::time::Instant::now();
    let c = p.org.conveyor("kiln").unwrap();
    eprintln!(
        "big: 35 settles {settled:?}, route read {:?}",
        route.elapsed()
    );
    assert_eq!(c.decisions.len(), 30);
    assert!(
        started.elapsed().as_secs() < 30,
        "decide x40 and the route took {:?}",
        started.elapsed()
    );
}

// --- HTTP ------------------------------------------------------------------------------------

async fn serve(p: &Project) -> SocketAddr {
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, p.org.clone(), TOKEN.into()));
    addr
}

async fn send(addr: SocketAddr, method: &str, path: &str, token: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\
         X-Hive-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

#[test]
fn the_send_back_route_turns_bad_ids_and_bodies_into_client_errors() {
    let p = project("route-bad", ON);
    let id = p.low();
    start(&p.org, &id).unwrap();
    let r = runtime();
    let addr = r.block_on(serve(&p));
    for event in ["abc", "-1", "0", "1.5", "99999999999999999999999999"] {
        let path = format!("/api/projects/kiln/decisions/{event}/return");
        let (st, _) = r.block_on(send(addr, "POST", &path, TOKEN, ""));
        assert!((400..500).contains(&st), "{event}: {st}");
    }
    let path = format!(
        "/api/projects/kiln/decisions/{}/return",
        p.listed()[0].event
    );
    for body in ["not json", "{\"note\": 5}", "[1,2]"] {
        let (st, _) = r.block_on(send(addr, "POST", &path, TOKEN, body));
        assert!((400..500).contains(&st), "{body}: {st}");
    }
    assert!(
        p.listed().iter().all(|d| !d.returned),
        "a bad body sent a decision back"
    );
}

#[test]
fn concurrent_http_send_backs_give_one_200_and_the_rest_409() {
    let p = project("http-race", ON);
    let id = p.low();
    let d = start(&p.org, &id).unwrap();
    let r = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let addr = r.block_on(serve(&p));
    let path = format!("/api/projects/kiln/decisions/{}/return", d.event);
    let codes: Vec<u16> = r.block_on(async {
        let mut tasks = vec![];
        for _ in 0..8 {
            let path = path.clone();
            tasks.push(tokio::spawn(async move {
                send(addr, "POST", &path, TOKEN, "").await.0
            }));
        }
        let mut out = vec![];
        for t in tasks {
            out.push(t.await.unwrap());
        }
        out
    });
    assert_eq!(codes.iter().filter(|c| **c == 200).count(), 1, "{codes:?}");
    assert!(codes.iter().all(|c| *c == 200 || *c == 409), "{codes:?}");
    assert_eq!(p.pending(EventKind::DecisionReturned).len(), 1);
}

// --- MCP -------------------------------------------------------------------------------------

/// Runs `hived --mcp` in `dir` and makes `calls`; returns each JSON-RPC response as it came.
fn mcp_raw(p: &Project, dir: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let port = support::spare_port();
    let mut child = support::hived()
        .arg("--mcp")
        .current_dir(dir)
        .env("HIVE_DB", p.db())
        .env("HIVE_PORT", port.to_string())
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut request = |id: usize, method: &str, params: Value| -> Value {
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
                return msg;
            }
        }
    };
    request(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "t", "version": "0"}}),
    );
    let out = calls
        .iter()
        .enumerate()
        .map(|(i, (tool, args))| {
            request(
                i + 2,
                "tools/call",
                json!({"name": tool, "arguments": args}),
            )
        })
        .collect();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    out
}

#[test]
fn mcp_decide_with_bad_input_is_an_error_and_the_server_keeps_going() {
    let p = project("mcp-bad", ON);
    let id = p.low();
    let out = mcp_raw(
        &p,
        &p.root,
        &[
            (
                "decide",
                json!({"action": "bogus", "reason": "r", "text": "t"}),
            ),
            ("decide", json!({"action": "settle", "text": "t"})),
            (
                "decide",
                json!({"action": "tick", "reason": "r", "task": id, "item": -1}),
            ),
            (
                "decide",
                json!({"action": "settle", "reason": "r\nx", "text": "t"}),
            ),
            (
                "decide",
                json!({"action": "settle", "reason": "r", "text": "t"}),
            ),
            ("list_tasks", json!({})),
        ],
    );
    for (i, msg) in out[..3].iter().enumerate() {
        let refused = msg.get("error").is_some() || msg["result"]["isError"] == json!(true);
        assert!(refused, "call {i} was not refused: {msg}");
    }
    let text = out[3]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("one line"), "{}", out[3]);
    let recorded: Value = serde_json::from_str(
        out[4]["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("null"),
    )
    .unwrap_or(Value::Null);
    assert_eq!(recorded["action"], "settle", "{}", out[4]);
    assert!(
        out[5]["result"].is_object(),
        "the server stopped answering: {out:?}"
    );
    assert_eq!(p.events(EventKind::OrganiserDecided).len(), 1);
}

// --- migration 0009 --------------------------------------------------------------------------

/// A database file at schema 8, with rows of every old kind, as hived left it.
fn schema_8(dir: &Path) -> PathBuf {
    let path = dir.join("v8.db");
    let c = rusqlite::Connection::open(&path).unwrap();
    c.pragma_update(None, "foreign_keys", "ON").unwrap();
    for sql in &db::MIGRATIONS[..8] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 8).unwrap();
    let ts = "2026-12-21T10:00:00Z";
    c.execute(
        "INSERT INTO projects (name, root, updated_at) VALUES ('kiln', '/k', ?1)",
        [ts],
    )
    .unwrap();
    for id in ["T1", "T2", "T3"] {
        c.execute(
            "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at)
             VALUES ('kiln', ?1, 'Core', 'planned', ?2, ?2)",
            [id, ts],
        )
        .unwrap();
    }
    for (i, kind) in OLD_KINDS.iter().enumerate() {
        c.execute(
            "INSERT INTO events (ts, project, kind, task, data) VALUES (?1, 'kiln', ?2, 'T1', ?3)",
            rusqlite::params![ts, kind, format!("{{\"n\":{i}}}")],
        )
        .unwrap();
    }
    // The last id is deleted: the counter, not the max, decides the next id.
    c.execute("DELETE FROM events WHERE id = 24", []).unwrap();
    path
}

/// Event rows, table names, and index names of a database.
type Snapshot = (
    Vec<(i64, String, Option<String>, String)>,
    Vec<String>,
    Vec<String>,
);

fn names(c: &rusqlite::Connection, sql: &str) -> Vec<String> {
    c.prepare(sql)
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn snapshot(c: &rusqlite::Connection) -> Snapshot {
    let events = c
        .prepare("SELECT id, kind, task, data FROM events ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let tables = names(
        c,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
         AND name NOT IN ('events', 'records', 'record_imports', 'record_deletions') ORDER BY name",
    );
    let indexes = names(
        c,
        "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name NOT IN ('records', 'record_imports', 'record_deletions')
         ORDER BY name",
    );
    (events, tables, indexes)
}

#[test]
fn migration_0009_on_a_file_at_schema_8_keeps_rows_indexes_tables_and_the_counter() {
    let dir = temp("mig-file");
    let path = schema_8(&dir);
    let c = rusqlite::Connection::open(&path).unwrap();
    let before = snapshot(&c);
    let seq_before: i64 = c
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'events'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(c);

    drop(SqliteStore::open(&path).unwrap());

    let c = rusqlite::Connection::open(&path).unwrap();
    let after = snapshot(&c);
    assert_eq!(before.0, after.0, "event rows changed");
    assert_eq!(before.1, after.1, "tables changed");
    assert_eq!(before.2, after.2, "indexes changed");
    assert!(after.2.contains(&"events_by_project".to_string()));
    assert!(after.2.contains(&"events_by_task".to_string()));
    let v: i64 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v as usize, db::MIGRATIONS.len());
    let risk: Option<String> = c
        .query_row("SELECT risk FROM tasks WHERE id = 'T1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(risk, None);
    let integrity: String = c
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let fk_problems: i64 = c
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_problems, 0);
    c.execute(
        "INSERT INTO events (ts, project, kind) VALUES ('2026-12-22T00:00:00Z', 'kiln', 'task.added')",
        [],
    )
    .unwrap();
    let next: i64 = c
        .query_row("SELECT MAX(id) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(next, seq_before + 1, "the id counter went back");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migration_0009_runs_once_and_decisions_survive_a_reopen() {
    let p = project("reopen", ON);
    let id = p.low();
    let d = settle(&p.org, Some(&id)).unwrap();
    let again = SqliteStore::open(&p.db()).unwrap().with_project("kiln");
    let listed = again.conveyor("kiln").unwrap().decisions;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].event, d.event);
    let c = rusqlite::Connection::open(p.db()).unwrap();
    let v: i64 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v as usize, db::MIGRATIONS.len());
}

#[test]
fn old_event_kinds_still_insert_after_migration_and_unknown_kinds_do_not() {
    let dir = temp("mig-kinds");
    let path = schema_8(&dir);
    drop(SqliteStore::open(&path).unwrap());
    let c = rusqlite::Connection::open(&path).unwrap();
    for kind in OLD_KINDS
        .iter()
        .chain(["organiser.decided", "decision.returned"].iter())
    {
        c.execute(
            "INSERT INTO events (ts, project, kind) VALUES ('2026-12-22T00:00:00Z', 'kiln', ?1)",
            [kind],
        )
        .unwrap_or_else(|e| panic!("{kind}: {e}"));
    }
    let bogus = c.execute(
        "INSERT INTO events (ts, project, kind) VALUES ('2026-12-22T00:00:00Z', 'kiln', 'bogus.kind')",
        [],
    );
    assert!(bogus.is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_migrated_database_has_the_same_event_indexes_as_a_fresh_one() {
    let dir = temp("mig-fresh");
    let path = schema_8(&dir);
    drop(SqliteStore::open(&path).unwrap());
    let fresh = dir.join("fresh.db");
    drop(SqliteStore::open(&fresh).unwrap());
    let q =
        "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'events' ORDER BY name";
    let migrated = names(&rusqlite::Connection::open(&path).unwrap(), q);
    let new = names(&rusqlite::Connection::open(&fresh).unwrap(), q);
    assert_eq!(migrated, new);
    let _ = std::fs::remove_dir_all(&dir);
}

// --- conveyor off: nothing changes ------------------------------------------------------------

#[test]
fn an_off_project_keeps_its_risk_and_refuses_a_merge_it_would_otherwise_run() {
    let p = project("off-risk", OFF);
    let id = p.low();
    p.needs(&id, "merge");
    assert!(why(merge(&p.org, &id)).contains("conveyor isn't on"));
    assert_eq!(p.risk(&id), Some(Risk::Low));
    let r = runtime();
    let addr = r.block_on(serve(&p));
    let (_, v) = r.block_on(send(addr, "GET", "/api/projects/kiln", TOKEN, ""));
    assert_eq!(v["tasks"][0]["risk"], "low");
    assert!(v.get("conveyor").is_none());
}

#[test]
fn passing_a_question_on_a_task_leaves_the_tasks_merge_with_the_organiser() {
    // The pass is about the question. The task's merge is still low risk and still the
    // organiser's, unless the pass covers the whole task.
    let p = project("pass-one", ON);
    let id = p.low();
    let child = p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    let q = ask(&child, Some(&id));
    p.org
        .decide(DecideInput {
            question: Some(q.clone()),
            ..input(DecideAction::Pass, None)
        })
        .unwrap();
    assert!(!p.with_organiser().contains(&q));
    // Once the person has answered, the merge is the organiser's again.
    p.org.act_answer("kiln", &q, "x".into()).unwrap();
    assert!(
        p.with_organiser().contains(&id),
        "passing a question hid the task's merge: {:?}",
        p.with_organiser()
    );
}

// --- review findings -------------------------------------------------------------------------

/// Posts as a hook or a child would: no token, and any name it likes.
fn posted(p: &Project, kind: &str, task: &str, agent: Option<&str>, data: Value) {
    let mut e: Event = serde_json::from_value(json!({
        "ts": "2099-01-01T00:00:00Z", "project": "kiln", "kind": kind, "task": task,
        "agent": agent, "data": data,
    }))
    .unwrap();
    hived::store::mark_unverified(&mut e);
    p.org.append_event(&e).unwrap();
}

#[test]
fn a_posted_approval_approves_nothing() {
    let p = project("forged-approval", ON);
    let id = p.add(Some(Risk::High));
    p.needs(&id, "merge");
    for agent in [None, Some("you"), Some("implementer")] {
        posted(&p, "merge.approved", &id, agent, json!({}));
        assert!(!p.task(&id).approved, "{agent:?}");
    }
    p.org.act_approve("kiln", &id, None).unwrap();
    assert!(p.task(&id).approved);
}

#[test]
fn a_posted_needs_you_or_tick_never_makes_a_task_mergeable() {
    let p = project("forged-merge", ON);
    let id = p.low();
    p.needs(&id, "gate-exhausted");
    tick(&p.org, &id, 2).unwrap();
    posted(&p, "needs-you", &id, None, json!({"reason": "merge"}));
    assert!(why(merge(&p.org, &id)).contains("isn't in needs-you to be merged"));

    let id = p.low();
    let child = p.needs(&id, "merge");
    child
        .tick(TickInput {
            id: id.clone(),
            item: 2,
            done: true,
        })
        .unwrap();
    let tick = json!({"item": 2, "text": "Manual check: look", "done": true, "by": "organiser"});
    posted(&p, "task.tick", &id, Some("organiser"), tick);
    assert!(why(merge(&p.org, &id)).contains("no one but a child has ticked"));
}

#[test]
fn a_question_on_no_task_from_a_high_risk_tasks_child_is_the_persons() {
    let p = project("loose-high", ON);
    let (high, low) = (p.add(Some(Risk::High)), p.low());
    let theirs = ask(&p.claim(&high), None);
    let mine = ask(&p.claim(&low), None);
    assert!(why(answer(&p.org, &theirs, "x")).contains("is the person's"));
    assert_eq!(p.with_organiser(), std::slice::from_ref(&mine));
    answer(&p.org, &mine, "x").unwrap();
}

#[test]
fn the_projects_list_counts_only_what_needs_the_person() {
    let p = project("counts", ON);
    let (low, high) = (p.low(), p.add(Some(Risk::High)));
    p.needs(&low, "decision: a");
    p.needs(&high, "decision: b");
    let count = || p.org.projects().unwrap()[0].needs_you;
    assert_eq!(count(), 1);
    p.set(OFF);
    assert_eq!(count(), 2);
}

#[test]
fn a_task_released_after_its_start_can_be_started_again() {
    let p = project("restart", ON);
    let id = p.low();
    start(&p.org, &id).unwrap();
    p.claim(&id)
        .release_task(TaskIdInput { id: id.clone() })
        .unwrap();
    start(&p.org, &id).unwrap();
}

#[test]
fn what_a_child_that_never_claimed_asks_or_ticks_is_not_the_organisers_to_rest_on() {
    let p = project("unclaimed-child", ON);
    let child = p.session("s-new-id").with_worktree(true);
    let q = ask(&child, None);
    assert!(why(answer(&p.org, &q, "x")).contains("is the person's"));
    assert!(p.with_organiser().is_empty());

    let id = p.low();
    p.needs(&id, "merge");
    let mark = |s: &SqliteStore| {
        s.tick(TickInput {
            id: id.clone(),
            item: 2,
            done: true,
        })
        .unwrap();
    };
    mark(&child);
    assert!(why(merge(&p.org, &id)).contains("no one but a child has ticked"));
    // The person said yes in the organiser's chat.
    mark(&p.org);
    merge(&p.org, &id).unwrap();
}

#[test]
fn an_open_question_alone_is_left_out_of_the_projects_count() {
    let p = project("count-question", ON);
    ask(&p.org, None);
    assert_eq!(p.org.projects().unwrap()[0].needs_you, 0);
}

#[test]
fn a_line_stored_before_its_kind_was_marked_is_not_imported_again() {
    let p = project("old-lines", ON);
    let id = p.add(Some(Risk::High));
    p.needs(&id, "merge");
    let old: Event = serde_json::from_value(json!({
        "ts": "2026-01-01T00:00:00Z", "project": "kiln", "kind": "needs-you", "task": id,
        "data": {"reason": "gate-exhausted"},
    }))
    .unwrap();
    p.org.append_event(&old).unwrap();
    let approval = json!({
        "ts": "2099-01-01T00:00:00Z", "project": "kiln", "kind": "merge.approved", "task": id,
        "agent": "you", "data": {},
    });
    let file = p.dir.join("events.jsonl");
    let lines = format!("{}\n{approval}\n", serde_json::to_string(&old).unwrap());
    std::fs::write(&file, lines).unwrap();
    let r = p.org.import_events_file(&file).unwrap();
    assert_eq!((r.imported, r.duplicates), (1, 1));
    let r = p.org.import_events_file(&file).unwrap();
    assert_eq!((r.imported, r.duplicates), (0, 2));
    assert!(!p.task(&id).approved, "a file approved a merge");
}
