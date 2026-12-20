//! `http::Store` on `SqliteStore`: projects, project state, events in and out, agent tracking.

use hived::board;
use hived::event::{Event, EventKind, NeedsYouReason};
use hived::http::Store;
use hived::model::{Level, Stage};
use hived::store::SqliteStore;
use hived::tools::{AskInput, ClaimTaskInput, HiveTools};

const BOARD: &str = "\
# Board: kiln

## T1: Core
- status: planned
- files: core/**

## T2: Docs
- status: planned
- files: docs/**
";

fn store() -> SqliteStore {
    let s = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s1");
    s.register_project("kiln", "/src/kiln", "").unwrap();
    s.import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    s
}

fn event(json: &str) -> Event {
    serde_json::from_str(json).unwrap()
}

#[test]
fn projects_summarise_each_registered_project() {
    let s = store();
    s.register_project("aardvark", "/src/a", "").unwrap();
    s.claim_task(ClaimTaskInput {
        id: "T1".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "wt/t1".into(),
    })
    .unwrap();
    s.ask(AskInput {
        question: "Which licence?".into(),
        task: None,
        about: None,
        context: None,
    })
    .unwrap();
    let ps = s.projects().unwrap();
    assert_eq!(
        ps.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["aardvark", "kiln"]
    );
    let a = &ps[0];
    assert_eq!((a.agents_active, a.needs_you), (0, 0));
    assert_eq!(a.counts.len(), Stage::ALL.len());
    let k = &ps[1];
    assert_eq!(k.root, "/src/kiln");
    assert_eq!(k.agents_active, 1);
    assert_eq!(k.needs_you, 1);
    assert_eq!(
        (k.counts[&Stage::Building], k.counts[&Stage::Planned]),
        (1, 1)
    );
}

#[test]
fn project_state_has_everything_the_dashboard_draws() {
    let s = store();
    assert!(s.project("nope").unwrap().is_none());
    s.claim_task(ClaimTaskInput {
        id: "T1".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "wt/t1".into(),
    })
    .unwrap();
    s.ask(AskInput {
        question: "Which tray icon size?".into(),
        task: Some("T1".into()),
        about: None,
        context: None,
    })
    .unwrap();
    let p = s.project("kiln").unwrap().unwrap();
    assert_eq!((p.name.as_str(), p.root.as_str()), ("kiln", "/src/kiln"));
    assert_eq!(p.tasks.len(), 2);
    assert_eq!(p.agents.len(), 1);
    let a = &p.agents[0];
    assert_eq!(
        (
            a.role.as_str(),
            a.task.as_deref(),
            a.branch.as_deref(),
            a.session.as_deref()
        ),
        ("implementer", Some("T1"), Some("wt/t1"), Some("s1"))
    );
    assert_eq!(p.open_questions.len(), 1);
    assert_eq!(p.needs_you.len(), 1);
    let n = &p.needs_you[0];
    assert_eq!(n.reason, NeedsYouReason::Answer);
    assert_eq!(
        (n.task.as_deref(), n.question.as_deref()),
        (Some("T1"), Some("Q1"))
    );
    // claim, stage, question.open, stage, needs-you: oldest first, with ids.
    let kinds: Vec<_> = p.events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::TaskClaim,
            EventKind::TaskStage,
            EventKind::QuestionOpen,
            EventKind::TaskStage,
            EventKind::NeedsYou
        ]
    );
    assert!(p.events.windows(2).all(|w| w[0].id < w[1].id));
}

#[test]
fn project_state_keeps_the_latest_100_events() {
    let s = store();
    for i in 0..130 {
        let e = event(&format!(
            r#"{{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"tool.use","data":{{"tool":"t{i}"}}}}"#
        ));
        s.append_event(&e).unwrap();
    }
    let p = s.project("kiln").unwrap().unwrap();
    assert_eq!(p.events.len(), 100);
    assert_eq!(p.events[0].data["tool"], "t30");
    assert_eq!(p.events[99].data["tool"], "t129");
}

#[test]
fn append_event_validates_and_numbers_events() {
    let s = store();
    let ok = event(
        r#"{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"gate.run","task":"T1","data":{"result":"pass","attempt":1,"max":3,"seconds":4.5}}"#,
    );
    let a = s.append_event(&ok).unwrap();
    let b = s.append_event(&ok).unwrap();
    assert!(b > a);
    let bad = event(r#"{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"gate.run"}"#);
    assert!(s.append_event(&bad).is_err());
    // Unregistered projects are accepted: hooks may send before hived knows the project.
    let early = event(r#"{"ts":"2026-12-21T10:42:07Z","project":"later","kind":"session.start"}"#);
    s.append_event(&early).unwrap();
    assert_eq!(s.events_after("later", 0, 10).unwrap().len(), 1);
    let back = &s.events_after("kiln", 0, 10).unwrap()[0];
    assert_eq!(back.id, Some(a));
    assert_eq!(back.task.as_deref(), Some("T1"));
    assert_eq!(back.data["seconds"], 4.5);
}

#[test]
fn events_after_pages_from_a_cursor() {
    let s = store();
    let ids: Vec<i64> = (0..5)
        .map(|i| {
            s.append_event(&event(&format!(
                r#"{{"ts":"2026-12-21T10:42:0{i}Z","project":"kiln","kind":"session.end","session":"s{i}"}}"#
            )))
            .unwrap()
        })
        .collect();
    let page = s.events_after("kiln", ids[1], 2).unwrap();
    assert_eq!(
        page.iter().map(|e| e.id.unwrap()).collect::<Vec<_>>(),
        [ids[2], ids[3]]
    );
    assert!(s.events_after("kiln", ids[4], 10).unwrap().is_empty());
    assert!(s.events_after("other", 0, 10).unwrap().is_empty());
}

#[test]
fn agent_events_keep_the_agents_list() {
    let s = store();
    let send = |kind: &str, session: &str, data: &str| {
        s.append_event(&event(&format!(
            r#"{{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"{kind}","level":"senior","session":"{session}","data":{data}}}"#
        )))
        .unwrap();
    };
    let running = |s: &SqliteStore| -> Vec<(String, Option<String>)> {
        s.project("kiln")
            .unwrap()
            .unwrap()
            .agents
            .into_iter()
            .map(|a| (a.role, a.session))
            .collect()
    };
    send(
        "agent.start",
        "a",
        r#"{"role":"implementer","model":"sonnet","id":"x1"}"#,
    );
    send("agent.start", "a", r#"{"role":"reviewer"}"#);
    send("agent.start", "b", r#"{"role":"implementer"}"#);
    assert_eq!(running(&s).len(), 3);
    send("agent.stop", "a", r#"{"role":"implementer","id":"x1"}"#);
    assert_eq!(
        running(&s),
        [
            ("reviewer".to_string(), Some("a".to_string())),
            ("implementer".to_string(), Some("b".to_string()))
        ]
    );
    send("session.end", "b", "{}");
    assert_eq!(running(&s).len(), 1);
    let p = s.project("kiln").unwrap().unwrap();
    assert_eq!(p.agents[0].level, Level::Senior);
}

#[test]
fn a_claim_reuses_the_sessions_running_agent() {
    let s = store();
    s.append_event(&event(
        r#"{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"agent.start","level":"senior","session":"s1","data":{"role":"implementer","model":"sonnet"}}"#,
    ))
    .unwrap();
    s.claim_task(ClaimTaskInput {
        id: "T1".into(),
        agent: "implementer".into(),
        level: Level::Senior,
        branch: "wt/t1".into(),
    })
    .unwrap();
    let p = s.project("kiln").unwrap().unwrap();
    assert_eq!(p.agents.len(), 1);
    assert_eq!(p.agents[0].model.as_deref(), Some("sonnet"));
    assert_eq!(p.agents[0].task.as_deref(), Some("T1"));
}
