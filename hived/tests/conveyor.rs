//! T21: conveyor mode. Who may set a task's risk, what `decide` refuses and records, sending a
//! decision back, and what the project route says about it. Projects are temp git repos with a
//! real `hive.toml`, databases are in the same temp folder, servers bind port 0 and any hived
//! process gets `HIVE_DB` there and a spare `HIVE_PORT`: nothing touches `~/.hive`.

mod support;

use hived::db;
use hived::event::{Event, EventKind};
use hived::http::{self, ActionError, Store};
use hived::model::{Level, QuestionStatus, Risk, Stage};
use hived::store::{SqliteStore, mark_unverified};
use hived::tools::{
    AddTaskInput, AnswerInput, AskInput, ClaimTaskInput, DecideAction, DecideInput, Decision,
    EditTaskInput, HiveTools, MoveTaskInput, ToolError,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";

/// Conveyor on, and merges don't ask.
const ON: &str = "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"on\"\n\n\
                  [workflow]\nneeds_you = \"failures\"\n";
/// Conveyor on, merges ask (no `needs_you`).
const ASKS: &str = "[project]\nname = \"kiln\"\n\n[organiser]\nconveyor = \"on\"\n";
const OFF: &str = "[project]\nname = \"kiln\"\n";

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
        "hived-conveyor-{tag}-{}-{}",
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

impl Project {
    fn session(&self, session: &str) -> SqliteStore {
        SqliteStore::open(&self.dir.join("hive.db"))
            .unwrap()
            .with_project("kiln")
            .with_session(session)
    }

    fn set(&self, toml: &str) {
        std::fs::write(self.root.join("hive.toml"), toml).unwrap();
    }

    /// Adds a task as the person, with one plain and one manual item.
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

    fn done(&self, id: &str) {
        self.org
            .move_task(MoveTaskInput {
                id: id.into(),
                to: Stage::Done,
                reason: None,
            })
            .unwrap();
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

    fn mine(&self) -> Vec<String> {
        self.org.conveyor("kiln").unwrap().with_organiser
    }

    fn listed(&self) -> Vec<Decision> {
        self.org.conveyor("kiln").unwrap().decisions
    }

    fn send_back(&self, d: &Decision) -> Result<Decision, ActionError> {
        self.org
            .act_return_decision("kiln", d.event, Some("not like that".into()))
    }

    /// The pending delivery of the send-back.
    fn delivered(&self) -> String {
        let all = self.org.deliveries("kiln").unwrap().unwrap();
        let back: Vec<_> = all
            .into_iter()
            .filter(|d| d.kind == EventKind::DecisionReturned)
            .collect();
        assert_eq!(back.len(), 1, "{back:?}");
        assert!(back[0].to.organiser && back[0].to.session.is_none());
        back[0].text.clone()
    }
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

fn answer(s: &SqliteStore, q: &str) -> Result<Decision, ToolError> {
    s.decide(DecideInput {
        question: Some(q.into()),
        text: Some("serde".into()),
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

fn set_risk(s: &SqliteStore, id: &str, risk: Option<Risk>) -> Result<(), String> {
    let edit = EditTaskInput {
        id: id.into(),
        ..Default::default()
    };
    // A session's new level needs a reason.
    s.edit_task_risk(edit, Some(risk), risk.map(|_| "why".into()))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

// --- risk ------------------------------------------------------------------------------------

#[test]
fn a_session_may_add_any_level_but_a_child_may_not_add_a_low_one() {
    let p = project("add", ON);
    let add = |s: &SqliteStore, risk| {
        s.add_task(AddTaskInput {
            title: "x".into(),
            risk,
            risk_reason: risk.map(|_| "why".into()),
            ..Default::default()
        })
    };
    let low = add(&p.org, Some(Risk::Low)).unwrap().task.id;
    assert_eq!(p.risk(&low), Some(Risk::Low));
    let none = add(&p.org, None).unwrap().task.id;
    assert_eq!(p.risk(&none), None);

    let id = p.low();
    let child = p.claim(&id);
    let e = add(&child, Some(Risk::Low)).unwrap_err().to_string();
    assert!(
        e.contains("can't add a low-risk or medium-risk task"),
        "{e}"
    );
    add(&child, Some(Risk::High)).unwrap();
    add(&child, None).unwrap();

    // A session in a linked worktree is a child before it claims anything.
    let unclaimed = p.session("s-wt-add").with_worktree(true);
    let e = add(&unclaimed, Some(Risk::Low)).unwrap_err().to_string();
    assert!(
        e.contains("can't add a low-risk or medium-risk task"),
        "{e}"
    );
    add(&unclaimed, None).unwrap();
}

#[test]
fn a_session_may_only_raise_risk_and_never_on_its_own_task() {
    let p = project("edit", ON);
    let (a, b) = (p.add(None), p.low());
    set_risk(&p.org, &a, None).unwrap(); // the value it has: no change
    set_risk(&p.org, &a, Some(Risk::Low)).unwrap(); // a first rating
    let e = set_risk(&p.org, &b, None).unwrap_err();
    assert!(e.contains("only the person can clear"), "{e}");
    set_risk(&p.org, &a, Some(Risk::High)).unwrap();
    assert_eq!(p.risk(&a), Some(Risk::High));
    let e = set_risk(&p.org, &a, Some(Risk::Low)).unwrap_err();
    assert!(
        e.contains("can't lower") && e.contains("`action: \"rate\"`"),
        "{e}"
    );

    let child = p.claim(&b);
    for risk in [Some(Risk::High), None] {
        let e = set_risk(&child, &b, risk).unwrap_err();
        assert!(e.contains("you hold the claim"), "{e}");
    }
    // The level it has, with no new reason: no change.
    let same = EditTaskInput {
        id: b.clone(),
        ..Default::default()
    };
    child
        .edit_task_risk(same, Some(Some(Risk::Low)), None)
        .unwrap();
    assert_eq!(p.risk(&b), Some(Risk::Low));
}

#[test]
fn the_person_may_set_any_level_and_the_event_lists_it() {
    let p = project("person", ON);
    let id = p.add(Some(Risk::High));
    let edit = |risk| {
        let input = EditTaskInput {
            id: id.clone(),
            ..Default::default()
        };
        p.org
            .act_edit_task_risk("kiln", input, Some(risk), None)
            .unwrap();
    };
    edit(Some(Risk::Low));
    assert_eq!(p.risk(&id), Some(Risk::Low));
    edit(None);
    assert_eq!(p.risk(&id), None);
    edit(None);
    let edits = p.events(EventKind::TaskEdited);
    assert_eq!(edits.len(), 2, "an unchanged level records nothing");
    assert_eq!(edits[0].data["fields"], json!(["risk"]));
    // Another field's edit leaves the level alone.
    edit(Some(Risk::Low));
    p.org
        .edit_task(EditTaskInput {
            id: id.clone(),
            title: Some("renamed".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(p.risk(&id), Some(Risk::Low));
}

// --- decide: what is refused whatever the action ---------------------------------------------

#[test]
fn decide_needs_conveyor_on_exactly() {
    let p = project("off", OFF);
    let id = p.low();
    for toml in [
        OFF.to_string(),
        format!("{OFF}[organiser]\nconveyor = \"off\"\n"),
        format!("{OFF}[organiser]\nconveyor = \"On\"\n"),
        format!("{OFF}[organiser]\nconveyor = \"yes\"\n"),
        format!("{OFF}[workflow]\nconveyor = \"on\"\n"),
    ] {
        p.set(&toml);
        let e = why(settle(&p.org, Some(&id)));
        assert!(e.contains("conveyor isn't on"), "{toml}: {e}");
        let c = p.org.conveyor("kiln").unwrap();
        assert!(!c.on && c.decisions.is_empty() && c.with_organiser.is_empty());
    }
    std::fs::remove_file(p.root.join("hive.toml")).unwrap();
    assert!(why(settle(&p.org, Some(&id))).contains("conveyor isn't on"));
    assert!(p.events(EventKind::OrganiserDecided).is_empty());
    p.set(ON);
    settle(&p.org, Some(&id)).unwrap();
}

#[test]
fn decide_needs_a_one_line_reason_and_the_organiser() {
    let p = project("who", ON);
    let id = p.low();
    for reason in ["", "  ", "two\nlines"] {
        let e = why(p.org.decide(DecideInput {
            reason: reason.into(),
            text: Some("x".into()),
            ..input(DecideAction::Settle, None)
        }));
        assert!(e.contains("one line"), "{reason:?}: {e}");
    }
    let in_worktree = p.session("s-wt").with_worktree(true);
    assert!(why(settle(&in_worktree, Some(&id))).contains("linked worktree"));
    let child = p.claim(&id);
    let other = p.low();
    assert!(why(settle(&child, Some(&other))).contains("holds a claimed task"));
    assert!(p.events(EventKind::OrganiserDecided).is_empty());
}

#[test]
fn a_task_without_a_low_level_is_the_persons() {
    let p = project("levels", ON);
    let (none, high) = (p.add(None), p.add(Some(Risk::High)));
    for (id, says) in [
        (&none, "has no risk level: rate it first (decide rate)"),
        (&high, "is high risk"),
    ] {
        let start = p.org.decide(input(DecideAction::Start, Some(id)));
        assert!(why(start).contains(says));
        assert!(why(settle(&p.org, Some(id))).contains(says));
        assert!(why(tick(&p.org, id, 2)).contains(says));
        let child = p.claim(id);
        let q = ask(&child, Some(id));
        assert!(why(answer(&p.org, &q)).contains(says));
    }
    let id = p.add(None);
    p.needs(&id, "merge");
    p.org
        .tick(hived::tools::TickInput {
            id: id.clone(),
            item: 2,
            done: true,
        })
        .unwrap();
    let merge = p.org.decide(input(DecideAction::Merge, Some(&id)));
    assert!(why(merge).contains("has no risk level"));
    assert!(p.events(EventKind::OrganiserDecided).is_empty());
}

// --- decide: each action ---------------------------------------------------------------------

#[test]
fn start_takes_a_ready_low_risk_task_and_only_records() {
    let p = project("start", ON);
    let (first, second) = (p.low(), p.low());
    p.org
        .edit_task(EditTaskInput {
            id: second.clone(),
            depends: Some(vec![first.clone()]),
            ..Default::default()
        })
        .unwrap();
    let start = |id: &str| p.org.decide(input(DecideAction::Start, Some(id)));
    assert!(why(start(&second)).contains("isn't ready"));
    assert!(why(p.org.decide(input(DecideAction::Start, None))).contains("needs `task`"));
    assert!(why(start("T99")).contains("no task T99"));

    hived::pause::pause(&p.root, "dashboard").unwrap();
    assert!(why(start(&first)).contains("paused"));
    // Pause stops starting and merging, not the rest.
    settle(&p.org, Some(&first)).unwrap();
    hived::pause::resume(&p.root).unwrap();

    let d = start(&first).unwrap();
    assert_eq!(d.action, DecideAction::Start);
    assert_eq!(d.task.as_deref(), Some(first.as_str()));
    assert_eq!(p.task(&first).task.stage, Stage::Planned);
    let e = p.events(EventKind::OrganiserDecided).pop().unwrap();
    assert_eq!(e.id, Some(d.event));
    assert_eq!(e.agent.as_deref(), Some("organiser"));
    assert_eq!(e.session.as_deref(), Some("s-org"));
    assert_eq!(
        e.data,
        json!({"action": "start", "reason": "the spec says so"})
    );

    p.claim(&first);
    assert!(why(start(&first)).contains("only a planned, ready task"));
}

#[test]
fn merge_takes_only_a_clean_low_risk_merge_that_needs_you_does_not_ask_for() {
    let p = project("merge", ON);
    let id = p.low();
    let merge = || p.org.decide(input(DecideAction::Merge, Some(&id)));
    assert!(why(merge()).contains("isn't in needs-you to be merged"));
    let child = p.needs(&id, "merge");
    assert!(why(merge()).contains("unticked manual check"));
    let mark = |s: &SqliteStore, done| {
        s.tick(hived::tools::TickInput {
            id: id.clone(),
            item: 2,
            done,
        })
        .unwrap();
    };
    // The child's own tick isn't somebody having looked.
    mark(&child, true);
    assert!(why(merge()).contains("no one but a child has ticked"));
    mark(&p.org, false);
    tick(&p.org, &id, 2).unwrap();
    let q = ask(&child, Some(&id));
    assert!(why(merge()).contains("open question"));
    p.org
        .answer(AnswerInput {
            id: q,
            text: "x".into(),
        })
        .unwrap();
    p.set(ASKS);
    assert!(why(merge()).contains("asks the person for every merge"));
    p.set(&ON.replace("failures", "manual-checks"));
    hived::pause::pause(&p.root, "dashboard").unwrap();
    assert!(why(merge()).contains("paused"));
    hived::pause::resume(&p.root).unwrap();
    merge().unwrap();
    assert_eq!(p.task(&id).task.stage, Stage::NeedsYou);

    let other = p.low();
    p.needs(&other, "decision: which way");
    let e = why(p.org.decide(input(DecideAction::Merge, Some(&other))));
    assert!(e.contains("isn't in needs-you to be merged"), "{e}");
}

#[test]
fn answer_answers_as_the_organiser() {
    let p = project("answer", ON);
    let id = p.low();
    let child = p.claim(&id);
    let q = ask(&child, Some(&id));
    let no_text = p.org.decide(DecideInput {
        question: Some(q.clone()),
        ..input(DecideAction::Answer, None)
    });
    assert!(why(no_text).contains("needs `text`"));
    assert!(why(answer(&p.org, "Q99")).contains("no question Q99"));
    let d = answer(&p.org, &q).unwrap();
    assert_eq!(d.task.as_deref(), Some(id.as_str()));
    assert_eq!(d.question.as_deref(), Some(q.as_str()));
    assert_eq!(d.text.as_deref(), Some("serde"));
    assert!(p.org.roundup().unwrap().open_questions.is_empty());
    let e = p.events(EventKind::QuestionAnswered).pop().unwrap();
    assert_eq!(e.agent.as_deref(), Some("organiser"));
    assert_eq!(e.data, json!({"id": q, "text": "serde"}));
    // Not the person's: nothing to deliver.
    assert!(p.org.deliveries("kiln").unwrap().unwrap().is_empty());
    assert!(why(answer(&p.org, &q)).contains("already answered"));
    // A question on no task needs no level.
    let loose = ask(&p.org, None);
    answer(&p.org, &loose).unwrap();
}

#[test]
fn tick_ticks_an_unticked_manual_item_as_checked_by_the_organiser() {
    let p = project("tick", ON);
    let id = p.low();
    assert!(why(tick(&p.org, &id, 1)).contains("isn't a manual check"));
    assert!(why(tick(&p.org, &id, 3)).contains("has no done-when item 3"));
    let d = tick(&p.org, &id, 2).unwrap();
    assert_eq!(d.item, Some(2));
    assert_eq!(d.text.as_deref(), Some("Manual check: look"));
    assert!(p.task(&id).task.done_when[1].done);
    let e = p.events(EventKind::TaskTick).pop().unwrap();
    assert_eq!(e.agent.as_deref(), Some("organiser"));
    assert_eq!(e.data["by"], "organiser");
    assert!(why(tick(&p.org, &id, 2)).contains("already ticked"));
}

#[test]
fn settle_records_any_other_call() {
    let p = project("settle", ON);
    let d = settle(&p.org, None).unwrap();
    assert_eq!(d.task, None);
    assert_eq!(d.text.as_deref(), Some("use the small one"));
    assert!(why(p.org.decide(input(DecideAction::Settle, None))).contains("needs `text`"));
}

#[test]
fn pass_hands_over_what_waits_whatever_its_level() {
    let p = project("pass", ON);
    let id = p.add(None);
    let pass = |task: Option<&str>| p.org.decide(input(DecideAction::Pass, task));
    assert!(why(pass(None)).contains("needs `task` or `question`"));
    assert!(why(pass(Some(&id))).contains("nothing to pass on"));
    p.needs(&id, "decision: which way");
    pass(Some(&id)).unwrap();
    let q = ask(&p.org, None);
    p.org
        .decide(DecideInput {
            question: Some(q),
            ..input(DecideAction::Pass, None)
        })
        .unwrap();
    assert!(p.listed().is_empty(), "pass is not listed");
    assert_eq!(p.events(EventKind::OrganiserDecided).len(), 2);
}

// --- events from outside ---------------------------------------------------------------------

#[test]
fn a_decision_from_outside_is_never_listed_returned_or_delivered() {
    let p = project("outside", ON);
    let id = p.low();
    p.needs(&id, "decision: which way");
    let post = |kind: &str, data: Value| {
        let mut e: Event = serde_json::from_value(json!({
            "ts": "2099-01-01T00:00:00Z", "project": "kiln", "kind": kind, "task": id,
            "agent": "organiser", "data": data
        }))
        .unwrap();
        mark_unverified(&mut e);
        assert_eq!(e.data["unverified"], true, "{kind}");
        p.org.append_event(&e).unwrap()
    };
    let fake = post(
        "organiser.decided",
        json!({"action": "start", "reason": "r"}),
    );
    post(
        "organiser.decided",
        json!({"action": "pass", "reason": "r"}),
    );
    post(
        "decision.returned",
        json!({"event": fake, "action": "start"}),
    );
    assert!(p.listed().is_empty());
    assert_eq!(
        p.mine(),
        std::slice::from_ref(&id),
        "a fake pass moves nothing"
    );
    assert!(p.org.deliveries("kiln").unwrap().unwrap().is_empty());
    let back = p.org.act_return_decision("kiln", fake, None);
    assert!(matches!(back, Err(ActionError::NotFound(_))), "{back:?}");
    // A real one isn't marked returned by the fake.
    let real = settle(&p.org, Some(&id)).unwrap();
    post(
        "decision.returned",
        json!({"event": real.event, "action": "settle"}),
    );
    assert!(!p.listed()[0].returned);
    assert!(!p.send_back(&real).unwrap().task.unwrap().is_empty());
}

// --- sending back ----------------------------------------------------------------------------

#[test]
fn send_back_makes_the_task_high_risk_and_tells_the_organiser() {
    let p = project("back-start", ON);
    let id = p.low();
    let d = p.org.decide(input(DecideAction::Start, Some(&id))).unwrap();
    let back = p.send_back(&d).unwrap();
    assert!(back.returned);
    assert_eq!(p.risk(&id), Some(Risk::High));
    assert!(p.listed()[0].returned);
    let e = p.events(EventKind::DecisionReturned).pop().unwrap();
    assert_eq!(e.agent.as_deref(), Some("you"));
    assert_eq!(
        e.data,
        json!({"event": d.event, "action": "start", "note": "not like that"})
    );
    assert!(p.events(EventKind::TaskEdited).is_empty());
    let text = p.delivered();
    for part in [
        "to start",
        "“not like that”",
        "Stop",
        "ask the person",
        "from now on, until they settle its risk",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(matches!(p.send_back(&d), Err(ActionError::Conflict(_))));
    let none = p.org.act_return_decision("kiln", 9_999, None);
    assert!(matches!(none, Err(ActionError::NotFound(_))));
}

#[test]
fn a_sent_back_merge_is_delivered_on_a_done_task() {
    let p = project("back-merge", ON);
    let id = p.low();
    p.needs(&id, "merge");
    tick(&p.org, &id, 2).unwrap();
    let d = p.org.decide(input(DecideAction::Merge, Some(&id))).unwrap();
    p.done(&id);
    p.send_back(&d).unwrap();
    let text = p.delivered();
    assert!(
        text.contains("never revert or reset it by yourself"),
        "{text}"
    );
    let pending = p.org.deliveries("kiln").unwrap().unwrap();
    p.org
        .act_deliver("kiln", pending[0].event, "s-org".into())
        .unwrap();
    assert!(p.org.deliveries("kiln").unwrap().unwrap().is_empty());
}

#[test]
fn a_sent_back_answer_reopens_the_question_for_the_person() {
    let p = project("back-answer", ON);
    let id = p.low();
    let child = p.claim(&id);
    let q = ask(&child, Some(&id));
    let d = answer(&p.org, &q).unwrap();
    p.send_back(&d).unwrap();
    let open = p.org.roundup().unwrap().open_questions;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].status, QuestionStatus::Open);
    assert_eq!(open[0].answer, None);
    assert!(p.mine().is_empty());
    assert!(p.delivered().contains("open again"));

    // The same for a question on no task, which stays low by nature.
    let loose = ask(&p.org, None);
    let d = answer(&p.org, &loose).unwrap();
    p.org.act_return_decision("kiln", d.event, None).unwrap();
    assert!(!p.mine().contains(&loose));
}

#[test]
fn a_sent_back_tick_is_unticked_unless_the_task_is_done() {
    let p = project("back-tick", ON);
    let (id, finished) = (p.low(), p.low());
    let d = tick(&p.org, &id, 2).unwrap();
    p.send_back(&d).unwrap();
    assert!(!p.task(&id).task.done_when[1].done);
    let e = p.events(EventKind::TaskTick).pop().unwrap();
    assert_eq!(e.data["done"], false);
    assert_eq!(e.agent, None);
    // The send-back is the only action.
    // Beside the tasks the person added, which wait to be worked out.
    let mut all = p.org.deliveries("kiln").unwrap().unwrap();
    all.retain(|d| d.kind != EventKind::TaskAdded);
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(p.delivered().contains("unticked and the person does it"));
    p.org
        .act_deliver("kiln", all[0].event, "s-org".into())
        .unwrap();

    let d = tick(&p.org, &finished, 2).unwrap();
    p.needs(&finished, "merge");
    p.done(&finished);
    p.send_back(&d).unwrap();
    assert!(p.task(&finished).task.done_when[1].done);
    assert!(p.delivered().contains("still on the board"));
}

#[test]
fn a_sent_back_settle_asks_for_an_undo_and_a_pass_cannot_go_back() {
    let p = project("back-settle", ON);
    let d = settle(&p.org, None).unwrap();
    p.send_back(&d).unwrap();
    assert!(p.delivered().contains("Undo it if it can be undone"));

    let id = p.low();
    p.needs(&id, "decision: which way");
    let pass = p.org.decide(input(DecideAction::Pass, Some(&id))).unwrap();
    assert!(matches!(p.send_back(&pass), Err(ActionError::BadInput(_))));
    assert_eq!(p.risk(&id), Some(Risk::Low));
}

// --- what the dashboard reads ----------------------------------------------------------------

#[test]
fn with_organiser_lists_what_it_has_yet_to_settle_or_pass_on() {
    let p = project("mine", ON);
    let (check, unsure, high, merge, permission) =
        (p.low(), p.low(), p.add(None), p.low(), p.low());
    let child = p.needs(&check, "manual-check");
    p.needs(&unsure, "gate-exhausted");
    p.needs(&high, "decision: x");
    p.needs(&merge, "merge");
    p.needs(&permission, "permission");
    let loose = ask(&p.org, None);
    let on_high = {
        let id = p.add(Some(Risk::High));
        ask(&p.org, Some(&id))
    };
    let mine = p.mine();
    for id in [&check, &unsure, &merge, &loose] {
        assert!(mine.contains(id), "{id} {mine:?}");
    }
    for id in [&high, &permission, &on_high] {
        assert!(!mine.contains(id), "{id} {mine:?}");
    }

    p.set(ASKS);
    assert!(!p.mine().contains(&merge), "merges ask the person");
    p.set(ON);

    // An approved merge is the person's say already.
    p.org.act_approve("kiln", &merge, None).unwrap();
    assert!(!p.mine().contains(&merge));

    p.org
        .decide(input(DecideAction::Pass, Some(&unsure)))
        .unwrap();
    assert!(!p.mine().contains(&unsure));
    assert!(p.mine().contains(&check));

    // A question on a task stands for the task's item, by the question's id.
    let q = ask(&child, Some(&check));
    assert!(p.mine().contains(&q) && !p.mine().contains(&check));
    p.org
        .decide(DecideInput {
            question: Some(q.clone()),
            ..input(DecideAction::Pass, None)
        })
        .unwrap();
    assert!(!p.mine().contains(&q) && !p.mine().contains(&check));
}

#[test]
fn a_plan_waiting_for_approval_is_the_persons() {
    let p = project("plan", &format!("{ON}approve_plans = \"yes\"\n"));
    let id = p
        .org
        .add_task(AddTaskInput {
            title: "planned in spec".into(),
            stage: Some(Stage::Spec),
            risk: Some(Risk::Low),
            risk_reason: Some("why".into()),
            ..Default::default()
        })
        .unwrap()
        .task
        .id;
    let state = p.org.project("kiln").unwrap().unwrap();
    assert_eq!(state.needs_you[0].task.as_deref(), Some(id.as_str()));
    assert!(p.mine().is_empty());
}

#[test]
fn decisions_are_the_newest_thirty() {
    let p = project("many", ON);
    for _ in 0..32 {
        settle(&p.org, None).unwrap();
    }
    let all = p.listed();
    assert_eq!(all.len(), 30);
    assert!(all[0].event > all[29].event);
}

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
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn the_routes_carry_risk_and_conveyor_and_take_send_backs() {
    let p = project("routes", OFF);
    let addr = serve(&p).await;
    let tasks = "/api/projects/kiln/tasks";
    // A start needs files and done-when items.
    let body = json!({
        "title": "a", "risk": "low", "files": ["a/**"], "done_when": ["tests pass"],
    })
    .to_string();
    let (st, v) = send(addr, "POST", tasks, TOKEN, &body).await;
    assert_eq!((st, &v["risk"]), (200, &json!("low")), "{v}");
    let (st, v) = send(addr, "POST", tasks, TOKEN, r#"{"title":"b"}"#).await;
    assert_eq!(st, 200);
    assert!(v.get("risk").is_none(), "{v}");
    let t2 = format!("{tasks}/T2");
    let (st, v) = send(addr, "PATCH", &t2, TOKEN, r#"{"risk":"high"}"#).await;
    assert_eq!((st, &v["risk"]), (200, &json!("high")), "{v}");
    let (_, v) = send(addr, "PATCH", &t2, TOKEN, r#"{"title":"c"}"#).await;
    assert_eq!(v["risk"], "high");
    let (_, v) = send(addr, "PATCH", &t2, TOKEN, r#"{"risk":null}"#).await;
    assert!(v.get("risk").is_none(), "{v}");

    let (_, v) = send(addr, "GET", "/api/projects/kiln", TOKEN, "").await;
    assert_eq!(v["tasks"][0]["risk"], "low");
    assert!(v["tasks"][1].get("risk").is_none());
    assert!(v.get("conveyor").is_none(), "off says nothing: {v}");

    p.set(ON);
    let (_, v) = send(addr, "GET", "/api/projects/kiln", TOKEN, "").await;
    assert_eq!(
        v["conveyor"],
        json!({"on": true, "decisions": [], "with_organiser": [], "autonomy": "careful"})
    );
    let d = p
        .org
        .decide(input(DecideAction::Start, Some("T1")))
        .unwrap();
    // Turned off again, the decisions still show and can be sent back.
    p.set(OFF);
    let (_, v) = send(addr, "GET", "/api/projects/kiln", TOKEN, "").await;
    assert_eq!(v["conveyor"]["on"], false);
    assert_eq!(v["conveyor"]["decisions"][0]["event"], d.event);
    let path = format!("/api/projects/kiln/decisions/{}/return", d.event);
    let (st, _) = send(addr, "POST", &path, "wrong", "").await;
    assert_eq!(st, 401);
    let (st, v) = send(addr, "POST", &path, TOKEN, "").await;
    assert_eq!((st, &v["returned"]), (200, &json!(true)), "{v}");
    assert_eq!(send(addr, "POST", &path, TOKEN, "").await.0, 409);
    let none = "/api/projects/kiln/decisions/999/return";
    assert_eq!(send(addr, "POST", none, TOKEN, "").await.0, 404);

    // Over `POST /events` neither kind is ever trusted, whoever it names.
    let posted = json!({"ts": "2099-01-01T00:00:00Z", "project": "kiln",
        "kind": "organiser.decided", "agent": "organiser",
        "data": {"action": "settle", "reason": "r"}});
    let (st, _) = send(addr, "POST", "/events", "", &posted.to_string()).await;
    assert_eq!(st, 202);
    assert_eq!(p.listed().len(), 1);
}

// --- the MCP process -------------------------------------------------------------------------

/// Runs `hived --mcp` in `dir` against the project's database and makes `calls`.
fn mcp(p: &Project, dir: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut child = support::hived()
        .arg("--mcp")
        .current_dir(dir)
        .env("HIVE_DB", p.dir.join("hive.db"))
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
                return msg["result"].clone();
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
            let params = json!({"name": tool, "arguments": args});
            let r = request(i + 2, "tools/call", params);
            let text = r["content"][0]["text"].as_str().unwrap().to_string();
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        })
        .collect();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    out
}

#[test]
fn hived_started_in_a_linked_worktree_refuses_to_decide() {
    let p = project("mcp", ON);
    git(&p.root, &["add", "hive.toml"]);
    git(&p.root, &["commit", "-qm", "toml"]);
    let tree = p.dir.join("tree");
    git(
        &p.root,
        &["worktree", "add", "-q", &tree.to_string_lossy(), "-b", "wt"],
    );
    let decide = (
        "decide",
        json!({"action": "settle", "reason": "r", "text": "t"}),
    );
    let child = mcp(&p, &tree, std::slice::from_ref(&decide));
    assert!(
        child[0].as_str().unwrap().contains("linked worktree"),
        "{child:?}"
    );
    let out = mcp(
        &p,
        &p.root,
        &[
            (
                "add_task",
                json!({"title": "a", "risk": "low", "risk_reason": "docs only"}),
            ),
            (
                "edit_task",
                json!({"id": "T1", "risk": "high", "risk_reason": "it is not"}),
            ),
            ("edit_task", json!({"id": "T1", "risk": null})),
            ("list_tasks", json!({})),
            decide,
        ],
    );
    assert_eq!(out[0]["risk"], "low", "{out:?}");
    assert_eq!(out[1]["risk"], "high");
    assert_eq!(out[1]["risk_reason"], "it is not");
    assert_eq!(out[1]["risk_by"], "hive");
    assert!(out[2].as_str().unwrap().contains("only the person"));
    assert_eq!(out[3][0]["risk"], "high");
    assert_eq!(out[4]["action"], "settle", "{out:?}");
    assert!(!hived::mcp::project::in_linked_worktree(&p.root));
    assert!(hived::mcp::project::in_linked_worktree(&tree));
}

// --- migration 0009 --------------------------------------------------------------------------

#[test]
fn migration_0009_keeps_rows_ids_and_the_counter() {
    let c = rusqlite::Connection::open_in_memory().unwrap();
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
    c.execute(
        "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at)
         VALUES ('kiln', 'T1', 'Core', 'planned', ?1, ?1)",
        [ts],
    )
    .unwrap();
    for kind in ["task.added", "gate.run", "rules.changed"] {
        c.execute(
            "INSERT INTO events (ts, project, kind, data) VALUES (?1, 'kiln', ?2, '{\"n\":1}')",
            [ts, kind],
        )
        .unwrap();
    }
    c.execute("DELETE FROM events WHERE id = 3", []).unwrap();
    let rows = |c: &rusqlite::Connection| -> Vec<(i64, String, String)> {
        c.prepare("SELECT id, kind, data FROM events ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let before = rows(&c);
    c.execute_batch(db::MIGRATIONS[8]).unwrap();
    assert_eq!(rows(&c), before);
    let risk: Option<String> = c
        .query_row("SELECT risk FROM tasks WHERE id = 'T1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(risk, None, "an existing task has no level");
    assert!(c.execute("UPDATE tasks SET risk = 'medium'", []).is_err());
    for kind in ["organiser.decided", "decision.returned"] {
        c.execute(
            "INSERT INTO events (ts, project, kind) VALUES (?1, 'kiln', ?2)",
            [ts, kind],
        )
        .unwrap();
    }
    assert_eq!(c.last_insert_rowid(), 5, "the deleted id was reused");
}
