//! T37 edge cases the basic `autonomy.rs` tests don't reach: odd settings, hive.toml changed or
//! unreadable between calls, racing sessions, send-backs of old ratings, the person's floor,
//! every stage, files that reach hive's own rules, hostile text, forged events, a second project
//! in one database and migration 0010 from schema 9. Projects are temp git repos, databases are
//! in the same temp folder and servers bind port 0: nothing touches `~/.hive`.

use hived::db;
use hived::event::{Event, EventKind};
use hived::http::{self, ActionError, Store};
use hived::model::{AlwaysAsk, Level, Risk, Stage};
use hived::store::SqliteStore;
use hived::tools::{
    AddTaskInput, ClaimTaskInput, DecideAction, DecideInput, Decision, EditTaskInput, HiveTools,
    MoveTaskInput, RatedBy, Rating, TaskIdInput, TickInput, ToolError,
};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TOKEN: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";
const OFF: &str = "[project]\nname = \"kiln\"\n";
/// Every character hived counts as a line end (`BREAKS` in store/mod.rs).
const BREAKS: [char; 7] = [
    '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
];

/// Conveyor on, merges don't ask, with `autonomy` as written (`None`: unset).
fn on(autonomy: Option<&str>) -> String {
    let setting = autonomy
        .map(|a| format!("autonomy = \"{a}\"\n"))
        .unwrap_or_default();
    format!(
        "{OFF}\n[organiser]\nconveyor = \"on\"\n{setting}\n[workflow]\nneeds_you = \"failures\"\n"
    )
}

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
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("hived-edges-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A git repo at `dir/name` whose `hive.toml` is `toml`.
fn repo(dir: &Path, name: &str, toml: &str) -> PathBuf {
    let root = dir.join(name);
    std::fs::create_dir_all(&root).unwrap();
    let git = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["init", "-q"])
        .status();
    assert!(git.unwrap().success());
    std::fs::write(root.join("hive.toml"), toml).unwrap();
    root
}

fn open_as(path: &Path, project: &str, session: &str) -> SqliteStore {
    SqliteStore::open(path)
        .unwrap()
        .with_project(project)
        .with_session(session)
}

fn project(tag: &str, toml: &str) -> Project {
    let dir = temp(tag);
    let root = repo(&dir, "repo", toml);
    let org = open_as(&dir.join("hive.db"), "kiln", "s-org");
    org.register_project("kiln", &root.to_string_lossy(), toml)
        .unwrap();
    Project {
        dir,
        root,
        org: Arc::new(org),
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

fn why<T: std::fmt::Debug>(r: Result<T, ToolError>) -> String {
    match r {
        Ok(d) => panic!("not refused: {d:?}"),
        Err(e) => e.to_string(),
    }
}

fn start(s: &SqliteStore, id: &str) -> Result<Decision, ToolError> {
    s.decide(input(DecideAction::Start, Some(id)))
}

fn merge(s: &SqliteStore, id: &str) -> Result<Decision, ToolError> {
    s.decide(input(DecideAction::Merge, Some(id)))
}

fn rate(s: &SqliteStore, id: &str, risk: Risk) -> Result<Decision, ToolError> {
    s.decide(DecideInput {
        risk: Some(risk),
        ..input(DecideAction::Rate, Some(id))
    })
}

fn rate_asks(s: &SqliteStore, id: &str, asks: AlwaysAsk) -> Result<Decision, ToolError> {
    s.decide(DecideInput {
        asks: Some(asks),
        ..input(DecideAction::Rate, Some(id))
    })
}

fn task_input(title: &str, risk: Option<Risk>, reason: Option<&str>) -> AddTaskInput {
    AddTaskInput {
        title: title.into(),
        risk,
        risk_reason: reason.map(String::from),
        ..Default::default()
    }
}

/// Runs `f(i)` on `n` threads that start together; their answers in order.
fn race<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let barrier = Barrier::new(n);
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..n)
            .map(|i| {
                let (f, barrier) = (&f, &barrier);
                s.spawn(move || {
                    barrier.wait();
                    f(i)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    })
}

impl Project {
    fn path(&self) -> PathBuf {
        self.dir.join("hive.db")
    }

    fn set(&self, toml: &str) {
        std::fs::write(self.root.join("hive.toml"), toml).unwrap();
    }

    fn count(&self) -> usize {
        self.org.list_tasks(Default::default()).unwrap().len()
    }

    /// A task with a plain and a manual item, added by the organiser, rated if `risk` is given.
    fn add(&self, risk: Option<Risk>) -> String {
        let n = self.count();
        let input = AddTaskInput {
            files: vec![format!("f{n}/**")],
            done_when: vec!["tests pass".into(), "Manual check: look".into()],
            ..task_input(&format!("task {n}"), risk, risk.map(|_| "small change"))
        };
        self.org.add_task(input).unwrap().task.id
    }

    /// The person sets the level (no conveyor needed).
    fn person(&self, id: &str, risk: Option<Risk>) {
        let input = EditTaskInput {
            id: id.into(),
            ..Default::default()
        };
        self.org
            .act_edit_task_risk("kiln", input, Some(risk), None)
            .unwrap();
    }

    fn claim(&self, id: &str) -> SqliteStore {
        let child = open_as(&self.path(), "kiln", &format!("s-{id}"));
        let claim = ClaimTaskInput {
            id: id.into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: format!("wt/{id}"),
        };
        child.claim_task(claim).unwrap();
        child
    }

    fn to(&self, s: &SqliteStore, id: &str, to: Stage, reason: Option<&str>) {
        let input = MoveTaskInput {
            id: id.into(),
            to,
            reason: reason.map(String::from),
        };
        s.move_task(input).unwrap();
    }

    fn rating(&self, id: &str) -> Rating {
        HiveTools::risks(&*self.org)
            .unwrap()
            .remove(id)
            .unwrap_or_default()
    }

    /// The `organiser.decided` events of task `id`, oldest first.
    fn decided(&self, id: &str) -> Vec<Event> {
        let all = self.org.events_after("kiln", 0, 10_000).unwrap();
        let mine = |e: &&Event| e.kind == EventKind::OrganiserDecided;
        all.iter()
            .filter(mine)
            .filter(|e| e.task.as_deref() == Some(id))
            .cloned()
            .collect()
    }

    /// The tasks of the pending deliveries of added tasks.
    fn ideas(&self) -> Vec<String> {
        let all = self.org.deliveries("kiln").unwrap().unwrap();
        let added = all.into_iter().filter(|d| d.kind == EventKind::TaskAdded);
        added.map(|d| d.task.unwrap()).collect()
    }
}

// --- the setting as written and the file it is read from ---------------------------------------

#[test]
fn autonomy_spelled_oddly_reads_the_way_the_docs_say() {
    let head = "[organiser]\nconveyor = \"on\"\n";
    // (the line, what hive reads): `careful` for anything it doesn't know, exactly.
    let cases = [
        ("autonomy = \"Balanced\"\n", "careful"),
        ("autonomy = \" balanced\"\n", "careful"),
        ("autonomy = \"balanced \"\n", "careful"),
        ("autonomy = \"hands_off\"\n", "careful"),
        ("autonomy = \"\"\n", "careful"),
        ("autonomy = \"hands-off\n", "careful"),
        ("autonomy = 'balanced'\n", "balanced"),
        ("autonomy = \"hands-off\" # the loose one\n", "hands-off"),
        // Not promised: an unquoted value (not valid TOML) is taken as written.
        ("autonomy = balanced\n", "balanced"),
        // Not promised: a repeated key (not valid TOML) keeps the first.
        (
            "autonomy = \"hands-off\"\nautonomy = \"careful\"\n",
            "hands-off",
        ),
    ];
    for (line, want) in cases {
        let p = project("odd", &format!("{OFF}\n{head}{line}"));
        let got = p.org.conveyor("kiln").unwrap().autonomy.map(|a| a.as_str());
        assert_eq!(got, Some(want), "{line:?}");
    }
    // Under another section, or a section spelled oddly, it isn't the project's setting.
    let elsewhere = [
        "[workflow]\nautonomy = \"hands-off\"\n[organiser]\nconveyor = \"on\"\n",
        "[Organiser]\nconveyor = \"on\"\nautonomy = \"hands-off\"\n",
        "[organiser]\nconveyor = \"on\"\n[workflow]\nautonomy = \"hands-off\"\n",
        "autonomy = \"hands-off\"\n[organiser]\nconveyor = \"on\"\n",
        "[organiser]\nconveyor = \"on\"\norganiser.autonomy = \"hands-off\"\n",
    ];
    for toml in elsewhere {
        let p = project("section", &format!("{OFF}\n{toml}"));
        let c = p.org.conveyor("kiln").unwrap();
        // Off where the conveyor isn't under [organiser]; careful where it is.
        assert_eq!(
            c.autonomy.map_or("careful", |a| a.as_str()),
            "careful",
            "{toml}"
        );
    }
}

#[test]
fn a_hive_toml_changed_between_calls_is_read_on_each_call() {
    let p = project("toml-change", &on(None));
    let (a, b, c) = (
        p.add(Some(Risk::Medium)),
        p.add(Some(Risk::Medium)),
        p.add(Some(Risk::Low)),
    );
    assert!(why(start(&p.org, &a)).contains("autonomy is `careful`"));
    p.set(&on(Some("balanced")));
    start(&p.org, &a).unwrap();
    p.set(&on(Some("careful")));
    assert!(why(start(&p.org, &b)).contains("autonomy is `careful`"));
    p.set(OFF);
    assert!(why(start(&p.org, &c)).contains("conveyor isn't on"));
    p.set(&on(Some("hands-off")));
    start(&p.org, &b).unwrap();
    // `a` was started and nothing has answered it: starting it again is refused.
    assert!(why(start(&p.org, &a)).contains("already started"));
}

/// A `hive.toml` that is missing, a folder, or not text reads as conveyor off: nothing runs.
#[test]
fn an_unreadable_hive_toml_turns_conveyor_off_and_refuses_everything() {
    let p = project("unreadable", &on(Some("hands-off")));
    let id = p.add(Some(Risk::Low));
    start(&p.org, &id).unwrap();
    let path = p.root.join("hive.toml");
    for what in ["missing", "a folder", "not text"] {
        match what {
            "missing" => std::fs::remove_file(&path).unwrap(),
            "a folder" => {
                let _ = std::fs::remove_file(&path);
                std::fs::create_dir(&path).unwrap();
            }
            _ => {
                let _ = std::fs::remove_dir(&path);
                std::fs::write(&path, [0xff, 0xfe, 0x00, 0x81]).unwrap();
            }
        }
        assert!(!p.org.conveyor("kiln").unwrap().on, "{what}");
        let other = p.add(Some(Risk::Low));
        assert!(
            why(start(&p.org, &other)).contains("conveyor isn't on"),
            "{what}"
        );
    }
    p.set(&on(Some("hands-off")));
    assert!(why(start(&p.org, &id)).contains("already started"));
}

// --- ratings, stages and the person's floor ----------------------------------------------------

#[test]
fn a_rating_is_accepted_in_every_stage_but_done() {
    let p = project("stages", &on(None));
    let fresh = |stage: Option<Stage>, n: usize| {
        let input = AddTaskInput {
            stage,
            files: vec![format!("s{n}/**")],
            done_when: vec!["tests pass".into(), "Manual check: look".into()],
            ..task_input("staged", None, None)
        };
        p.org.add_task(input).unwrap().task.id
    };
    let (backlog, spec, planned) = (
        fresh(Some(Stage::Backlog), 0),
        fresh(Some(Stage::Spec), 1),
        fresh(None, 2),
    );
    let blocked = fresh(None, 3);
    p.to(&p.org, &blocked, Stage::Blocked, Some("later"));
    let (building, verifying, review) = (fresh(None, 4), fresh(None, 5), fresh(None, 6));
    p.claim(&building);
    let c = p.claim(&verifying);
    p.to(&c, &verifying, Stage::Verifying, None);
    let c = p.claim(&review);
    p.to(&c, &review, Stage::Verifying, None);
    p.to(&c, &review, Stage::Review, None);
    let waiting = fresh(None, 7);
    let c = p.claim(&waiting);
    p.to(&c, &waiting, Stage::Verifying, None);
    p.to(&c, &waiting, Stage::NeedsYou, Some("merge"));
    let done = p.add(None);
    let c = p.claim(&done);
    p.to(&c, &done, Stage::Verifying, None);
    p.to(&c, &done, Stage::NeedsYou, Some("merge"));
    p.org
        .tick(TickInput {
            id: done.clone(),
            item: 2,
            done: true,
        })
        .unwrap();
    p.to(&p.org, &done, Stage::Done, None);
    let open = [
        backlog, spec, planned, blocked, building, verifying, review, waiting,
    ];
    for id in &open {
        assert!(rate(&p.org, id, Risk::High).is_ok(), "{id}");
    }
    assert!(why(rate(&p.org, &done, Risk::Low)).contains("is done"));
}

/// The person's level is a floor through a raise, a send-back and a lower; clearing lifts it.
#[test]
fn the_persons_floor_holds_through_a_raise_a_send_back_and_a_lower() {
    let p = project("floor", &on(Some("hands-off")));
    let id = p.add(None);
    p.person(&id, Some(Risk::Medium));
    let up = rate(&p.org, &id, Risk::High).unwrap();
    assert_eq!((up.risk, up.was), (Some(Risk::High), Some(Risk::Medium)));
    assert_eq!(p.rating(&id).risk_by, Some(RatedBy::Hive));
    assert!(why(rate(&p.org, &id, Risk::Low)).contains("a session can't lower that"));
    rate(&p.org, &id, Risk::Medium).unwrap();
    assert_eq!(p.rating(&id).risk_by, Some(RatedBy::You));
    let back = rate(&p.org, &id, Risk::High).unwrap();
    p.org.act_return_decision("kiln", back.event, None).unwrap();
    let r = p.rating(&id);
    assert_eq!(
        (r.risk, r.asks),
        (Some(Risk::High), Some(AlwaysAsk::SentBack))
    );
    assert!(why(rate(&p.org, &id, Risk::High)).contains("already always asks"));
    // The person sets a lower level than hive's high: a session may go down to it, not below.
    p.person(&id, Some(Risk::Low));
    let r = p.rating(&id);
    assert_eq!(
        (r.risk, r.asks, r.risk_by),
        (Some(Risk::Low), None, Some(RatedBy::You))
    );
    rate(&p.org, &id, Risk::Medium).unwrap();
    rate(&p.org, &id, Risk::Low).unwrap();
    assert!(why(rate(&p.org, &id, Risk::Low)).contains("nothing to change"));
    // Cleared: no level and no floor, so a session may give one again.
    p.person(&id, None);
    assert_eq!(p.rating(&id), Rating::default());
    assert_eq!(rate(&p.org, &id, Risk::Low).unwrap().was, None);
    assert_eq!(p.rating(&id).risk_by, Some(RatedBy::Hive));
}

/// A send-back of an old rate, after newer ones: the task asks, the same decision can't be sent
/// back twice, and the person's words come out as one line.
#[test]
fn a_send_back_of_an_old_rate_after_newer_ones_is_one_line_and_once_only() {
    let p = project("old-rate", &on(None));
    let id = p.add(None);
    let old = rate(&p.org, &id, Risk::High).unwrap();
    let newer = rate(&p.org, &id, Risk::Medium).unwrap();
    assert_eq!(newer.was, Some(Risk::High));
    let note = "no,\nreconsider\r\nthis\u{2028}now";
    p.org
        .act_return_decision("kiln", old.event, Some(note.into()))
        .unwrap();
    let r = p.rating(&id);
    assert_eq!(
        (r.risk, r.asks),
        (Some(Risk::High), Some(AlwaysAsk::SentBack))
    );
    let said = r.risk_reason.unwrap();
    assert!(said.ends_with("no, reconsider this now"), "{said}");
    assert!(!said.contains(BREAKS), "{said:?}");
    let again = p.org.act_return_decision("kiln", old.event, None);
    assert!(
        matches!(&again, Err(e) if e.to_string().contains("already sent back")),
        "{again:?}"
    );
    p.org
        .act_return_decision("kiln", newer.event, None)
        .unwrap();
    assert!(why(rate(&p.org, &id, Risk::Low)).contains("already always asks"));
    let texts: Vec<String> = p
        .org
        .deliveries("kiln")
        .unwrap()
        .unwrap()
        .into_iter()
        .filter(|d| d.kind == EventKind::DecisionReturned)
        .map(|d| d.text)
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("to rate T1 high risk")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("to rate T1 medium risk")),
        "{texts:?}"
    );
}

// --- racing sessions ---------------------------------------------------------------------------

#[test]
fn two_organisers_starting_one_task_at_once_start_it_once() {
    let p = project("race-start", &on(None));
    let path = p.path();
    for _ in 0..5 {
        let id = p.add(Some(Risk::Low));
        let out = race(2, |i| {
            start(&open_as(&path, "kiln", &format!("s-org-{i}")), &id).is_ok()
        });
        assert_eq!(out.iter().filter(|ok| **ok).count(), 1, "{id}: {out:?}");
    }
}

#[test]
fn two_sessions_rating_at_once_leave_a_chain_of_levels_that_adds_up() {
    let p = project("race-rate", &on(Some("hands-off")));
    let path = p.path();
    for _ in 0..6 {
        let id = p.add(None);
        let out = race(2, |i| {
            let s = open_as(&path, "kiln", &format!("s-rate-{i}"));
            let level = if i == 0 { Risk::High } else { Risk::Medium };
            rate(&s, &id, level).map_err(|e| e.to_string())
        });
        assert!(out.iter().all(Result::is_ok), "{id}: {out:?}");
        let made = p.decided(&id);
        assert_eq!(made.len(), 2, "{id}");
        assert_eq!(made[0].data["was"], Value::Null, "{id}");
        assert_eq!(made[1].data["was"], made[0].data["risk"], "{id}");
        assert_eq!(
            p.rating(&id).risk.map(|r| r.as_str()),
            made[1].data["risk"].as_str()
        );
    }
}

#[test]
fn a_send_back_racing_a_rating_leaves_the_task_asking() {
    let p = project("race-back", &on(Some("hands-off")));
    let path = p.path();
    for _ in 0..6 {
        let id = p.add(None);
        let first = rate(&p.org, &id, Risk::High).unwrap();
        let out = race(2, |i| {
            if i == 0 {
                rate(&open_as(&path, "kiln", "s-a"), &id, Risk::Medium).is_ok()
            } else {
                let s = open_as(&path, "kiln", "s-b");
                s.act_return_decision("kiln", first.event, None).is_ok()
            }
        });
        assert!(out[1], "{id}: the send-back was refused");
        let r = p.rating(&id);
        assert_eq!(
            (r.risk, r.asks),
            (Some(Risk::High), Some(AlwaysAsk::SentBack)),
            "{id}"
        );
        let medium = p.decided(&id).iter().any(|e| e.data["risk"] == "medium");
        assert_eq!(medium, out[0], "{id}: the rating and its record disagree");
    }
}

// --- asks, merges, files and ids ---------------------------------------------------------------

#[test]
fn asks_set_between_start_and_merge_stop_the_merge_until_the_person_sets_a_level() {
    let p = project("mid-flight", &on(None));
    let t = p.add(Some(Risk::Low));
    start(&p.org, &t).unwrap();
    let child = p.claim(&t);
    p.to(&child, &t, Stage::Verifying, None);
    p.to(&child, &t, Stage::NeedsYou, Some("merge"));
    p.org
        .tick(TickInput {
            id: t.clone(),
            item: 2,
            done: true,
        })
        .unwrap();
    rate_asks(&p.org, &t, AlwaysAsk::Money).unwrap();
    assert!(why(merge(&p.org, &t)).contains("always asks"));
    p.person(&t, None);
    assert!(why(merge(&p.org, &t)).contains("no risk level"));
    p.person(&t, Some(Risk::Low));
    merge(&p.org, &t).unwrap();
}

#[test]
fn files_that_could_reach_hives_own_rules_always_ask() {
    let p = project("files", &on(None));
    let mut cases: Vec<(&str, bool)> = vec![
        ("hive.toml", true),
        ("./hive.toml", true),
        ("/hive.toml", true),
        ("**", true),
        ("*.toml", true),
        ("[h]ive.toml", true),
        ("{hive.toml,src/**}", true),
        ("**/hive.toml", true),
        (".claude/**", true),
        (".claude/*.json", true),
        (".claude", true),
        ("src/**", false),
        ("templates/hive.toml", false),
        ("src/.claude/settings.json", false),
        ("hive.toml.bak", false),
    ];
    if cfg!(windows) {
        // Windows ignores case and takes `\` as a separator.
        cases.extend([("HIVE.TOML", true), (".claude\\settings.json", true)]);
    }
    for (pattern, asks) in cases {
        let input = AddTaskInput {
            files: vec![pattern.into()],
            done_when: vec!["tests pass".into()],
            ..task_input(
                &format!("files {}", p.count()),
                Some(Risk::Low),
                Some("small"),
            )
        };
        let id = p.org.add_task(input).unwrap().task.id;
        match start(&p.org, &id) {
            Ok(_) => assert!(!asks, "{pattern:?} did not ask"),
            Err(e) => {
                assert!(asks, "{pattern:?} asked: {e}");
                assert!(
                    e.to_string().contains("hive's own rules"),
                    "{pattern:?}: {e}"
                );
            }
        }
    }
}

#[test]
fn removed_and_re_added_tasks_never_reuse_an_id_or_inherit_a_rating() {
    let p = project("re-add", &on(Some("hands-off")));
    let a = p.add(None);
    rate(&p.org, &a, Risk::High).unwrap();
    start(&p.org, &a).unwrap();
    p.org.remove_task(TaskIdInput { id: a.clone() }).unwrap();
    let b = p.add(None);
    assert_ne!(a, b);
    assert_eq!(p.rating(&b), Rating::default());
    assert!(why(start(&p.org, &a)).contains("no task"));
    let c = p.add(None);
    p.person(&c, Some(Risk::Medium));
    p.org.act_remove_task("kiln", &c).unwrap();
    let d = p.add(None);
    let num = |id: &str| id.trim_start_matches('T').parse::<u32>().unwrap();
    assert!(num(&d) > num(&c), "{c} then {d}");
    assert_eq!(p.rating(&d), Rating::default());
    assert_eq!(p.decided(&a).len(), 2);
    assert!(p.decided(&d).is_empty());
}

// --- text, bodies, ideas -----------------------------------------------------------------------

#[test]
fn hostile_titles_and_reasons_stay_one_line_in_the_prompt() {
    let p = project("hostile", &on(None));
    // Bidi overrides also get through: not promised, so not checked.
    let title = "Dark\u{0}w “quoted” <img src=x onerror=alert(1)> \u{202e}rtl";
    p.org
        .act_add_task("kiln", task_input(title, None, None))
        .unwrap();
    let all = p.org.deliveries("kiln").unwrap().unwrap();
    let text = &all[0].text;
    assert!(
        !text.chars().any(|c| c.is_control() || BREAKS.contains(&c)),
        "{text:?}"
    );
    assert_eq!(
        (text.matches('“').count(), text.matches('”').count()),
        (1, 1),
        "{text}"
    );
    let id = p.add(None);
    for sep in ['\u{2028}', '\u{85}', '\r', '\n'] {
        let reason = format!("two{sep}lines");
        let by_decide = DecideInput {
            reason: reason.clone(),
            ..input(DecideAction::Rate, Some(&id))
        };
        let r = p.org.decide(by_decide);
        assert!(
            matches!(r, Err(ToolError::NotDecided(_))),
            "{reason:?}: {r:?}"
        );
        let edit = EditTaskInput {
            id: id.clone(),
            ..Default::default()
        };
        let e = p
            .org
            .act_edit_task_risk("kiln", edit, Some(Some(Risk::Low)), Some(reason.clone()));
        assert!(e.is_err(), "{reason:?}");
    }
    assert_eq!(p.rating(&id), Rating::default());
}

/// Every character in hived's own list of line ends (`BREAKS`) is a break in a title too.
#[test]
fn a_title_with_a_unicode_line_separator_is_refused() {
    let p = project("title-sep", &on(None));
    for c in BREAKS {
        let r = p
            .org
            .add_task(task_input(&format!("one{c}two"), None, None));
        assert!(r.is_err(), "accepted: {:?}", r.map(|v| v.task.title));
    }
}

#[test]
fn an_idea_is_an_action_only_while_conveyor_is_on_and_once_taken() {
    let p = project("idea", OFF);
    p.org
        .act_add_task("kiln", task_input("idea", None, None))
        .unwrap();
    assert!(p.ideas().is_empty());
    p.set(&on(None));
    let event = p.org.deliveries("kiln").unwrap().unwrap()[0].event;
    p.set(OFF);
    assert!(p.org.act_deliver("kiln", event, "s-x".into()).is_err());
    p.set(&on(None));
    p.org.act_deliver("kiln", event, "s-x".into()).unwrap();
    let again = p.org.act_deliver("kiln", event, "s-y".into());
    assert!(matches!(again, Err(ActionError::Conflict(_))), "{again:?}");
    assert!(p.ideas().is_empty());
}

#[tokio::test]
async fn http_bodies_for_risk_are_refused_or_taken_and_never_a_server_error() {
    let p = project("bodies", OFF);
    let addr = serve(&p).await;
    let (tasks, t1) = ("/api/projects/kiln/tasks", "/api/projects/kiln/tasks/T1");
    assert_eq!(
        send(addr, "POST", tasks, r#"{"title":"base"}"#).await.0,
        200
    );
    let cases = [
        (
            "POST",
            tasks,
            r#"{"title":"a","risk":"critical","risk_reason":"x"}"#,
        ),
        ("POST", tasks, r#"{"title":"a","risk":3,"risk_reason":"x"}"#),
        ("POST", tasks, r#"{"title":"a","risk_reason":"alone"}"#),
        (
            "POST",
            tasks,
            r#"{"title":"a","risk":"high","risk_reason":"two\nlines"}"#,
        ),
        ("POST", tasks, r#"{"title":"a\nb"}"#),
        ("PATCH", t1, r#"{"risk_reason":"alone"}"#),
        ("PATCH", t1, r#"{"risk":"bogus"}"#),
        ("PATCH", t1, r#"{"risk":"high","risk_reason":"a\u2028b"}"#),
        ("PATCH", t1, "not json"),
        (
            "PATCH",
            "/api/projects/kiln/tasks/T9",
            r#"{"risk":"low","risk_reason":"x"}"#,
        ),
    ];
    for (method, path, body) in cases {
        let (st, v) = send(addr, method, path, body).await;
        assert!((400..500).contains(&st), "{method} {path} {body}: {st} {v}");
    }
    // `null` with no reason is no level; a level with no reason is the person's.
    assert_eq!(
        send(addr, "POST", tasks, r#"{"title":"c","risk":null}"#)
            .await
            .0,
        200
    );
    let (st, v) = send(addr, "PATCH", t1, r#"{"risk":"medium"}"#).await;
    assert_eq!((st, &v["risk_by"]), (200, &json!("you")));
    let (st, v) = send(addr, "PATCH", t1, r#"{"risk":null,"risk_reason":"why"}"#).await;
    assert_eq!(st, 200);
    assert!(
        v.get("risk").is_none() && v.get("risk_reason").is_none(),
        "{v}"
    );
}

// --- forged events -----------------------------------------------------------------------------

#[tokio::test]
async fn forged_events_of_each_kind_change_nothing_and_break_nothing() {
    let p = project("forged", &on(None));
    let addr = serve(&p).await;
    let t = p.add(None);
    let real = rate(&p.org, &t, Risk::Low).unwrap();
    let ev = |kind: &str, agent: Option<&str>, data: Value| {
        json!({"ts": "2026-12-22T10:00:00Z", "project": "kiln", "kind": kind,
               "task": t, "agent": agent, "data": data})
    };
    let posted = [
        ev(
            "organiser.decided",
            Some("organiser"),
            json!({"action": "rate", "reason": "x", "risk": "high"}),
        ),
        ev(
            "organiser.decided",
            Some("organiser"),
            json!({"action": "start", "reason": "x", "unverified": null}),
        ),
        ev(
            "organiser.decided",
            Some("organiser"),
            json!({"action": "rate", "reason": "x", "risk": "critical"}),
        ),
        ev(
            "decision.returned",
            Some("you"),
            json!({"event": real.event, "action": "rate"}),
        ),
        ev(
            "decision.returned",
            None,
            json!({"event": real.event, "action": "rate", "unverified": false}),
        ),
        ev(
            "task.tick",
            Some("organiser"),
            json!({"item": 2, "text": "Manual check: look", "done": true}),
        ),
        ev("merge.approved", Some("you"), json!({})),
        ev("needs-you", None, json!({"reason": "merge"})),
        ev("task.edited", None, json!({"fields": ["risk"]})),
        ev("task.edited", Some("you"), json!({"fields": ["risk"]})),
    ];
    for body in &posted {
        let (st, v) = send(addr, "POST", "/events", &body.to_string()).await;
        // A level that isn't one is refused by validate: that event isn't stored at all.
        let want = if body["data"]["risk"] == "critical" {
            400
        } else {
            202
        };
        assert_eq!(st, want, "{body}: {v}");
    }
    assert_eq!(
        (p.rating(&t).risk, p.rating(&t).asks),
        (Some(Risk::Low), None)
    );
    // The forged start (`unverified: null`) isn't a start: the real one goes through.
    start(&p.org, &t).unwrap();
    let c = p.org.conveyor("kiln").unwrap();
    assert!(c.decisions.iter().all(|d| !d.returned), "{:?}", c.decisions);
    let all = p.org.list_tasks(Default::default()).unwrap();
    let task = all.iter().find(|v| v.task.id == t).unwrap();
    assert!(!task.task.done_when[1].done, "a forged tick ticked it");
    assert_eq!(send(addr, "GET", "/api/projects/kiln", "").await.0, 200);
    assert_eq!(
        send(addr, "GET", "/api/projects/kiln/deliveries", "")
            .await
            .0,
        200
    );
}

// --- a second project, and migration -----------------------------------------------------------

#[test]
fn a_second_project_in_the_same_database_has_its_own_rules_and_ratings() {
    let p = project("two", &on(None));
    let lathe_toml = "[project]\nname = \"lathe\"\n\n[organiser]\nconveyor = \"on\"\n\
                      autonomy = \"hands-off\"\n\n[workflow]\nneeds_you = \"failures\"\n";
    let lathe_root = repo(&p.dir, "lathe", lathe_toml);
    p.org
        .register_project("lathe", &lathe_root.to_string_lossy(), lathe_toml)
        .unwrap();
    let lathe = open_as(&p.path(), "lathe", "s-lathe");
    let add = |files: &str, risk: Option<Risk>| AddTaskInput {
        files: vec![files.into()],
        done_when: vec!["tests pass".into()],
        ..task_input("lathe task", risk, risk.map(|_| "r"))
    };

    let k = p.add(None);
    rate_asks(&p.org, &k, AlwaysAsk::Money).unwrap();
    let l = lathe.add_task(add("lathe/**", None)).unwrap().task.id;
    assert_eq!(l, k, "each project numbers its own tasks");
    assert!(why(start(&lathe, &l)).contains("no risk level"));
    rate(&lathe, &l, Risk::High).unwrap();
    start(&lathe, &l).unwrap();
    // Kiln's task with the same id still asks about money: lathe's rating didn't reach it.
    assert!(why(start(&p.org, &k)).contains("always asks"));
    assert_eq!(
        (p.rating(&k).asks, p.rating(&k).risk),
        (Some(AlwaysAsk::Money), Some(Risk::High))
    );
    assert_eq!(p.org.conveyor("kiln").unwrap().decisions.len(), 1);
    assert_eq!(lathe.conveyor("lathe").unwrap().decisions.len(), 2);
    // A medium task is refused in kiln (careful) and fine in lathe (hands-off).
    let km = p.add(Some(Risk::Medium));
    assert!(why(start(&p.org, &km)).contains("autonomy is `careful`"));
    let lm = lathe
        .add_task(add("lathe2/**", Some(Risk::Medium)))
        .unwrap()
        .task
        .id;
    start(&lathe, &lm).unwrap();
    // Ideas stay with their project.
    lathe
        .act_add_task("lathe", task_input("lathe idea", None, None))
        .unwrap();
    p.org
        .act_add_task("kiln", task_input("kiln idea", None, None))
        .unwrap();
    let kiln = p.org.deliveries("kiln").unwrap().unwrap();
    assert_eq!(
        kiln.iter()
            .filter(|d| d.kind == EventKind::TaskAdded)
            .count(),
        1
    );
    assert!(kiln.iter().all(|d| !d.text.contains("lathe idea")));
}

/// A database as schema 9 has it (before migration 0010), made the way hived makes one (WAL),
/// with three tasks, an open question and the events in `extra`.
fn schema_9(path: &Path, extra: &[(&str, &str, Option<&str>, &str)]) {
    let c = rusqlite::Connection::open(path).unwrap();
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    c.pragma_update(None, "foreign_keys", "ON").unwrap();
    for sql in &db::MIGRATIONS[..9] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 9).unwrap();
    let ts = "2026-12-21T10:00:00Z";
    c.execute(
        "INSERT INTO projects (name, root, updated_at) VALUES ('kiln', '/k', ?1)",
        [ts],
    )
    .unwrap();
    for (id, risk) in [("T1", "low"), ("T2", "high"), ("T3", "low")] {
        let sql = "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at, risk)
                   VALUES ('kiln', ?1, 'Core', 'planned', ?2, ?2, ?3)";
        c.execute(sql, rusqlite::params![id, ts, risk]).unwrap();
    }
    let sql = "INSERT INTO questions (project, id, text, task, raised_at)
               VALUES ('kiln', 'Q1', 'Which?', 'T2', ?1)";
    c.execute(sql, [ts]).unwrap();
    let base = [
        ("task.added", "T1", Some("you"), "{}"),
        ("task.edited", "T2", None, r#"{"fields":["risk"]}"#),
        ("needs-you", "T2", None, r#"{"reason":"merge"}"#),
    ];
    for (kind, task, agent, data) in base.iter().copied().chain(extra.iter().copied()) {
        let sql = "INSERT INTO events (ts, project, kind, task, agent, data)
                   VALUES (?1, 'kiln', ?2, ?3, ?4, ?5)";
        c.execute(sql, rusqlite::params![ts, kind, task, agent, data])
            .unwrap();
    }
}

/// Rows in a schema-9 database whose data is valid JSON of an unexpected shape: the migration
/// must open the database, keep every row and leave the levels as they were.
#[test]
fn migration_0010_from_schema_9_keeps_rows_whatever_their_data_looks_like() {
    let dir = temp("mig-odd");
    let path = dir.join("v9.db");
    schema_9(
        &path,
        &[
            ("task.edited", "T1", None, "[]"),
            ("task.edited", "T1", Some("you"), "\"risk\""),
            ("task.added", "T2", Some("you"), "null"),
            ("task.edited", "T3", Some("you"), r#"{"fields":"risk"}"#),
            (
                "decision.returned",
                "T3",
                Some("you"),
                r#"{"event": 9999, "action": "rate"}"#,
            ),
            (
                "task.edited",
                "T2",
                None,
                r#"{"fields":["risk"],"unverified":null}"#,
            ),
        ],
    );
    SqliteStore::open(&path).expect("the migration opens the database");
    // Opening it a second time changes nothing.
    let store = SqliteStore::open(&path).unwrap().with_project("kiln");
    let conn = rusqlite::Connection::open(&path).unwrap();
    let rows = |sql: &str| -> Vec<(String, Option<String>)> {
        let mut st = conn.prepare(sql).unwrap();
        let out = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        out.map(Result::unwrap).collect()
    };
    let risks = rows("SELECT id, risk FROM tasks ORDER BY id");
    let want = [("T1", "low"), ("T2", "high"), ("T3", "low")];
    assert_eq!(
        risks,
        want.map(|(i, r)| (i.to_string(), Some(r.to_string())))
            .to_vec()
    );
    // T2's last risk edit has no agent, so nobody set it and there is no floor.
    assert_eq!(
        Store::risks(&store, "kiln").unwrap()["T2"].risk_by,
        Some(RatedBy::Hive)
    );
    let open: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM questions WHERE status = 'open'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(open, 1);
    // Event 9999 doesn't exist, so no decision was sent back.
    let asks = rows("SELECT id, asks FROM tasks WHERE id = 'T3'");
    assert_eq!(asks[0].1, None);
}

/// Two processes open an old database at once, as two session hiveds would at the first start
/// after the upgrade. Both must open it. `db::migrate` reads `user_version` before its
/// transaction, so the second runs the last migration again. Every migration has had this; T27
/// fixes it and takes the `ignore` off.
#[test]
#[ignore = "T27: db::migrate reads the version outside its transaction"]
fn an_old_schema_database_opened_by_two_processes_at_once_opens_for_both() {
    for round in 0..5 {
        let dir = temp(&format!("mig-race-{round}"));
        let path = dir.join("v9.db");
        schema_9(&path, &[]);
        let out = race(2, |_| {
            SqliteStore::open(&path)
                .map(|_| ())
                .map_err(|e| format!("{e:#}"))
        });
        assert!(out.iter().all(Result::is_ok), "round {round}: {out:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// --- the routes --------------------------------------------------------------------------------

async fn serve(p: &Project) -> SocketAddr {
    let listener = http::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(http::serve_with(listener, p.org.clone(), TOKEN.into()));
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
