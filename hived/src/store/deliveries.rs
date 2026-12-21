//! Actions reaching the session they're for (T17,
//! docs/components/dashboard.md#actions-reach-the-session-theyre-for).
//!
//! An action is an event the person (`you`) made from the dashboard or app. It is pending
//! until a session takes it with `action.delivered {event}`; who may take it is worked out
//! here from the events, so nothing else stores a target. Events at or below
//! `delivery_floor` (the newest id when migration 0005 ran) are never pending.

use super::*;
use crate::event::{EventData, EventKind};
use crate::http::{ActionError, Delivery, DeliveryTarget, YOU};
use rusqlite::TransactionBehavior;
use serde_json::json;

/// The event kinds that are actions to deliver when `you` made them.
const ACTIONS: [EventKind; 5] = [
    EventKind::MergeApproved,
    EventKind::TaskStage,
    EventKind::TaskTick,
    EventKind::QuestionAnswered,
    EventKind::TaskRelease,
];

fn floor(conn: &Connection) -> rusqlite::Result<i64> {
    Ok(conn
        .query_row("SELECT MAX(event) FROM delivery_floor", [], |r| {
            r.get::<_, Option<i64>>(0)
        })
        .optional()?
        .flatten()
        .unwrap_or(0))
}

/// Action ids already taken, with the session that took each.
fn taken(conn: &Connection, project: &str) -> rusqlite::Result<HashMap<i64, Option<String>>> {
    conn.prepare(
        "SELECT json_extract(data, '$.event'), session FROM events
         WHERE project = ?1 AND kind = 'action.delivered'",
    )?
    .query_map([project], |r| {
        Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?))
    })?
    .filter_map(|r| match r {
        Ok((Some(id), s)) => Some(Ok((id, s))),
        Ok((None, _)) => None,
        Err(e) => Some(Err(e)),
    })
    .collect()
}

/// The session holding the task's claim just before event `before`: the latest
/// `task.claim` or `task.release` before it, if that's a claim with a session.
fn claim_session(
    conn: &Connection,
    project: &str,
    task: &str,
    before: i64,
) -> rusqlite::Result<Option<String>> {
    let last: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT kind, session FROM events
             WHERE project = ?1 AND task = ?2 AND id < ?3 AND kind IN ('task.claim', 'task.release')
             ORDER BY id DESC LIMIT 1",
            params![project, task, before],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match last {
        Some((kind, session)) if kind == "task.claim" => session,
        _ => None,
    })
}

/// Whether the task's event just before `id` is a release by you (the release's own move).
fn after_release(conn: &Connection, project: &str, task: &str, id: i64) -> rusqlite::Result<bool> {
    let prev: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT kind, agent FROM events WHERE project = ?1 AND task = ?2 AND id < ?3
             ORDER BY id DESC LIMIT 1",
            params![project, task, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(matches!(prev, Some((k, Some(a))) if k == "task.release" && a == YOU))
}

/// The session that asked question `id` (its `question.open`), when it had one.
fn asker(conn: &Connection, project: &str, id: &str) -> rusqlite::Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT session FROM events
             WHERE project = ?1 AND kind = 'question.open' AND json_extract(data, '$.id') = ?2
             ORDER BY id DESC LIMIT 1",
            params![project, id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .filter(|s| s != YOU))
}

/// Whether the session's latest lifecycle event in this project is `session.end`.
fn ended(conn: &Connection, project: &str, session: &str) -> rusqlite::Result<bool> {
    let last: Option<String> = conn
        .query_row(
            "SELECT kind FROM events
             WHERE project = ?1 AND session = ?2 AND kind IN ('session.start', 'session.end')
             ORDER BY id DESC LIMIT 1",
            params![project, session],
            |r| r.get(0),
        )
        .optional()?;
    Ok(last.as_deref() == Some("session.end"))
}

fn quoted(s: &str) -> String {
    format!("“{}”", s.trim())
}

/// Who the action is for, and the prompt they get; `None` when it no longer applies.
fn resolve(conn: &Connection, project: &str, e: &Event) -> rusqlite::Result<Option<Delivery>> {
    let id = e.id.unwrap_or_default();
    let view = match &e.task {
        Some(t) => task_view(conn, project, t)?,
        None => None,
    };
    // A finished task has nothing left to act on.
    if view.as_ref().is_some_and(|v| v.task.stage == Stage::Done) {
        return Ok(None);
    }
    let t = e.task.clone().unwrap_or_default();
    let organiser = DeliveryTarget {
        session: None,
        organiser: true,
    };
    let to_task = |session: Option<String>| match session {
        Some(s) => DeliveryTarget {
            session: Some(s),
            organiser: false,
        },
        None => organiser.clone(),
    };
    let data = e.validate().ok();
    let mut question = None;
    let (to, text) = match (e.kind, data) {
        (EventKind::MergeApproved, Some(EventData::Approval(a))) => {
            // A later send-back clears the approval: then there's nothing to merge.
            if !view.as_ref().is_some_and(|v| v.approved) {
                return Ok(None);
            }
            let note = a
                .note
                .map(|n| format!(", with this note: {}", quoted(&n)))
                .unwrap_or_default();
            (
                organiser.clone(),
                format!(
                    "The person approved {t}'s merge on the hive dashboard{note}. That is their \
                     approval: merge it now with /hive:merge {t}, without asking them again."
                ),
            )
        }
        (EventKind::TaskStage, Some(EventData::Stage(s))) => {
            // A release moves the task back as well; the release itself is the action.
            if after_release(conn, project, &t, id)? {
                return Ok(None);
            }
            let to = to_task(claim_session(conn, project, &t, id)?);
            let reason = s
                .reason
                .as_deref()
                .filter(|r| !r.trim().is_empty())
                .map(|r| format!(": {}", quoted(r)))
                .unwrap_or_default();
            let text = if s.to == Stage::Building && !to.organiser {
                format!(
                    "The person sent {t} back to building on the hive dashboard{reason}. Fix \
                     that, pass the gate, then move {t} on as /hive:build says (verifying, then \
                     review or needs-you)."
                )
            } else {
                format!(
                    "The person moved {t} from `{}` to `{}` on the hive dashboard{reason}. Carry \
                     on from there; you don't need to ask them about it again.",
                    s.from, s.to
                )
            };
            (to, text)
        }
        (EventKind::TaskTick, Some(EventData::Tick(k))) => {
            let to = to_task(claim_session(conn, project, &t, id)?);
            let what = if k.done {
                "ticked"
            } else {
                "unticked (not met)"
            };
            let mut text = format!(
                "The person {what} {t}'s done-when item {} on the hive dashboard: {}.",
                k.item,
                quoted(&k.text)
            );
            if let Some(v) = &view
                && k.done
                && v.task.stage == Stage::NeedsYou
                && v.task.manual_open() == 0
            {
                text.push_str(&format!(
                    " Every manual check is now ticked: move {t} to review \
                     (move_task {t} review \"manual checks ticked\")."
                ));
            }
            (to, text)
        }
        (EventKind::QuestionAnswered, Some(EventData::Question(q))) => {
            let asked: Option<String> = conn
                .query_row(
                    "SELECT text FROM questions WHERE project = ?1 AND id = ?2",
                    params![project, q.id],
                    |r| r.get(0),
                )
                .optional()?;
            let session = match asker(conn, project, &q.id)? {
                Some(s) => Some(s),
                None if e.task.is_some() => claim_session(conn, project, &t, id)?,
                None => None,
            };
            question = Some(q.id.clone());
            let about = asked
                .map(|a| format!(" ({})", quoted(&a)))
                .unwrap_or_default();
            (
                to_task(session),
                format!(
                    "The person answered {}{about} on the hive dashboard: {}. Carry on with that \
                     answer.",
                    q.id,
                    quoted(&q.text)
                ),
            )
        }
        (EventKind::TaskRelease, _) => match claim_session(conn, project, &t, id)? {
            Some(s) => (
                to_task(Some(s)),
                format!(
                    "The person released your claim on {t} from the hive dashboard. Stop work on \
                     {t}: it is no longer yours."
                ),
            ),
            // Nobody held it with a session: nobody to tell.
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let gone = match &to.session {
        Some(s) => ended(conn, project, s)?,
        None => false,
    };
    Ok(Some(Delivery {
        event: id,
        kind: e.kind,
        task: e.task.clone(),
        question,
        to,
        text,
        since: e.ts.clone(),
        gone,
    }))
}

/// The project's pending actions, oldest first.
pub(crate) fn pending(conn: &Connection, project: &str) -> rusqlite::Result<Vec<Delivery>> {
    let floor = floor(conn)?;
    let taken = taken(conn, project)?;
    let kinds: Vec<String> = ACTIONS
        .iter()
        .map(|k| format!("'{}'", k.as_str()))
        .collect();
    let actions: Vec<Event> = conn
        .prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM events
             WHERE project = ?1 AND id > ?2 AND agent = ?3 AND kind IN ({})
             ORDER BY id",
            kinds.join(", ")
        ))?
        .query_map(params![project, floor, YOU], event_from_row)?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = vec![];
    for e in actions {
        if taken.contains_key(&e.id.unwrap_or_default()) {
            continue;
        }
        if let Some(d) = resolve(conn, project, &e)? {
            out.push(d);
        }
    }
    Ok(out)
}

impl SqliteStore {
    pub(crate) fn pending_deliveries(
        &self,
        project: &str,
    ) -> anyhow::Result<Option<Vec<Delivery>>> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        if !project_exists(&tx, project)? {
            return Ok(None);
        }
        Ok(Some(pending(&tx, project)?))
    }

    /// `session` takes action `event`: one `action.delivered`, in one immediate transaction
    /// so two sessions racing for it can't both win.
    pub(crate) fn deliver(
        &self,
        project: &str,
        event: i64,
        session: String,
    ) -> Result<Delivery, ActionError> {
        let mut conn = self.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(anyhow::Error::from)?;
        if !project_exists(&tx, project).map_err(anyhow::Error::from)? {
            return Err(ActionError::no_project(project));
        }
        if let Some(by) = taken(&tx, project)
            .map_err(anyhow::Error::from)?
            .get(&event)
        {
            let by = by.as_deref().unwrap_or("a session");
            return Err(ActionError::Conflict(format!(
                "action {event} was already delivered to {by}"
            )));
        }
        let d = pending(&tx, project)
            .map_err(anyhow::Error::from)?
            .into_iter()
            .find(|d| d.event == event)
            .ok_or_else(|| {
                ActionError::NotFound(format!("no pending action {event} in this project"))
            })?;
        if let Some(target) = &d.to.session
            && *target != session
        {
            return Err(ActionError::Conflict(format!(
                "action {event} is for session {target}, not {session}"
            )));
        }
        let e = Event {
            id: None,
            ts: time::now(),
            project: project.to_string(),
            kind: EventKind::ActionDelivered,
            task: d.task.clone(),
            agent: None,
            level: None,
            session: Some(session),
            branch: None,
            data: json!({ "event": event }),
        };
        insert_event(&tx, &e).map_err(anyhow::Error::from)?;
        tx.commit().map_err(anyhow::Error::from)?;
        Ok(d)
    }
}

/// Each action against a scratch hived (a temp database file, a server on port 0 with a
/// test token): it's pending for the right session, taken once, and refused the second time.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::board;
    use crate::http;
    use crate::tools::{AskInput, ClaimTaskInput, HiveTools, MoveTaskInput};
    use serde_json::Value;
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    const TOKEN: &str = "d0d0cafed0d0cafed0d0cafed0d0cafed0d0cafed0d0cafed0d0cafed0d0cafe";
    const BOARD: &str = "\
# Board: kiln

## T1: Approve me
- status: planned
- files: a/**

## T2: Send me back
- status: planned
- files: b/**

## T3: Tick me
- status: planned
- files: c/**
- done-when:
  - [ ] Manual check: 1. Open it; you should see it.

## T4: Ask about me
- status: planned
- files: d/**

## T5: Release me
- status: planned
- files: e/**
";

    struct Scratch {
        addr: SocketAddr,
        store: Arc<SqliteStore>,
        dir: std::path::PathBuf,
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The store as `session` (a task's own session) would act through MCP.
    fn as_session(s: &SqliteStore, session: &str) -> SqliteStore {
        SqliteStore {
            conn: s.conn.clone(),
            project: Some("kiln".into()),
            session: Some(session.into()),
            actor: None,
        }
    }

    async fn scratch(tag: &str) -> Scratch {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "hived-deliveries-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SqliteStore::open(&dir.join("hive.db")).unwrap();
        store.register_project("kiln", "/src/kiln", "").unwrap();
        store
            .import_board("kiln", &board::parse(BOARD).unwrap())
            .unwrap();
        let store = Arc::new(store);
        let listener = http::bind(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(http::serve_with(listener, store.clone(), TOKEN.into()));
        Scratch { addr, store, dir }
    }

    /// `task` claimed by `session`, then moved through to `to`.
    fn claim(s: &SqliteStore, session: &str, task: &str, to: &[Stage]) {
        let me = as_session(s, session);
        me.claim_task(ClaimTaskInput {
            id: task.into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: format!("wt/{task}"),
        })
        .unwrap();
        for st in to {
            me.move_task(MoveTaskInput {
                id: task.into(),
                to: *st,
                reason: Some("test".into()),
            })
            .unwrap();
        }
    }

    async fn send(addr: SocketAddr, method: &str, path: &str, body: &str) -> (u16, Value) {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\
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

    async fn pending(addr: SocketAddr) -> Vec<Value> {
        let (st, v) = send(addr, "GET", "/api/projects/kiln/deliveries", "").await;
        assert_eq!(st, 200, "{v}");
        v.as_array().unwrap().clone()
    }

    async fn post(addr: SocketAddr, path: &str, body: Value) -> (u16, Value) {
        send(addr, "POST", path, &body.to_string()).await
    }

    async fn take(addr: SocketAddr, event: &Value, session: &str) -> (u16, Value) {
        let path = format!("/api/projects/kiln/deliveries/{}", event["event"]);
        post(addr, &path, json!({ "session": session })).await
    }

    /// The only pending action, checked to be for `who` (a session, or the organiser).
    async fn only(addr: SocketAddr, who: Option<&str>) -> Value {
        let p = pending(addr).await;
        assert_eq!(p.len(), 1, "{p:?}");
        let d = p[0].clone();
        match who {
            Some(s) => assert_eq!(d["to"], json!({"session": s, "organiser": false}), "{d}"),
            None => assert_eq!(d["to"], json!({"organiser": true}), "{d}"),
        }
        d
    }

    /// Takes it as `session`, then sees a second take refused and nothing left pending.
    async fn delivered_once(addr: SocketAddr, d: &Value, session: &str) {
        let (st, v) = take(addr, d, session).await;
        assert_eq!(st, 200, "{v}");
        assert_eq!(v["event"], d["event"]);
        let (st, v) = take(addr, d, session).await;
        assert_eq!(st, 409, "{v}");
        assert!(
            v["error"].as_str().unwrap().contains("already delivered"),
            "{v}"
        );
        assert!(pending(addr).await.is_empty());
        let (_, evs) = send(
            addr,
            "GET",
            "/api/projects/kiln/events?kind=action.delivered",
            "",
        )
        .await;
        let mine: Vec<&Value> = evs
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["data"]["event"] == d["event"])
            .collect();
        assert_eq!(mine.len(), 1, "{evs}");
        assert_eq!(mine[0]["session"], session);
    }

    #[tokio::test]
    async fn approve_merge_reaches_the_organiser_once() {
        let s = scratch("approve").await;
        claim(&s.store, "s-t1", "T1", &[Stage::Verifying, Stage::NeedsYou]);
        assert!(
            pending(s.addr).await.is_empty(),
            "the child's own moves aren't actions"
        );
        let (st, v) = post(
            s.addr,
            "/api/projects/kiln/tasks/T1/approve",
            json!({"note": "ship it"}),
        )
        .await;
        assert_eq!(st, 200, "{v}");
        let d = only(s.addr, None).await;
        assert_eq!(d["kind"], "merge.approved");
        assert_eq!(d["task"], "T1");
        let text = d["text"].as_str().unwrap();
        assert!(
            text.contains("/hive:merge T1") && text.contains("“ship it”"),
            "{text}"
        );
        // Any organiser session may take it; the first one wins.
        delivered_once(s.addr, &d, "s-organiser").await;
        let (st, _) = take(s.addr, &d, "s-organiser-2").await;
        assert_eq!(st, 409);
    }

    #[tokio::test]
    async fn send_back_reaches_the_task_session_only() {
        let s = scratch("send-back").await;
        claim(&s.store, "s-t2", "T2", &[Stage::Verifying, Stage::NeedsYou]);
        let body = json!({"to": "building", "reason": "the menu is missing"});
        let (st, v) = post(s.addr, "/api/projects/kiln/tasks/T2/move", body).await;
        assert_eq!(st, 200, "{v}");
        let d = only(s.addr, Some("s-t2")).await;
        let text = d["text"].as_str().unwrap();
        assert!(
            text.contains("sent T2 back") && text.contains("the menu is missing"),
            "{text}"
        );
        let (st, v) = take(s.addr, &d, "s-someone-else").await;
        assert_eq!(st, 409, "{v}");
        assert!(
            v["error"].as_str().unwrap().contains("for session s-t2"),
            "{v}"
        );
        delivered_once(s.addr, &d, "s-t2").await;
    }

    #[tokio::test]
    async fn manual_tick_and_no_reach_the_task_session() {
        let s = scratch("tick").await;
        claim(&s.store, "s-t3", "T3", &[Stage::Verifying, Stage::NeedsYou]);
        let (st, v) = post(
            s.addr,
            "/api/projects/kiln/tasks/T3/tick",
            json!({"item": 1}),
        )
        .await;
        assert_eq!(st, 200, "{v}");
        let d = only(s.addr, Some("s-t3")).await;
        assert_eq!(d["kind"], "task.tick");
        let text = d["text"].as_str().unwrap();
        assert!(text.contains("ticked T3's done-when item 1"), "{text}");
        assert!(text.contains("move T3 to review"), "{text}");
        delivered_once(s.addr, &d, "s-t3").await;

        // "No, send back" on a manual check is a move to building with the reason.
        let (st, v) = post(
            s.addr,
            "/api/projects/kiln/tasks/T3/tick",
            json!({"item": 1, "done": false}),
        )
        .await;
        assert_eq!(st, 200, "{v}");
        let d = only(s.addr, Some("s-t3")).await;
        assert!(d["text"].as_str().unwrap().contains("unticked"), "{d}");
        delivered_once(s.addr, &d, "s-t3").await;
        let body = json!({"to": "building", "reason": "Manual check failed: nothing opens"});
        let (st, v) = post(s.addr, "/api/projects/kiln/tasks/T3/move", body).await;
        assert_eq!(st, 200, "{v}");
        let d = only(s.addr, Some("s-t3")).await;
        assert!(d["text"].as_str().unwrap().contains("nothing opens"), "{d}");
        delivered_once(s.addr, &d, "s-t3").await;
    }

    #[tokio::test]
    async fn an_answer_reaches_the_session_that_asked() {
        let s = scratch("answer").await;
        claim(&s.store, "s-t4", "T4", &[]);
        as_session(&s.store, "s-t4")
            .ask(AskInput {
                question: "Which crate?".into(),
                task: Some("T4".into()),
                about: None,
                context: None,
            })
            .unwrap();
        let (st, v) = post(
            s.addr,
            "/api/projects/kiln/questions/Q1/answer",
            json!({"text": "arboard"}),
        )
        .await;
        assert_eq!(st, 200, "{v}");
        let d = only(s.addr, Some("s-t4")).await;
        assert_eq!(d["question"], "Q1");
        let text = d["text"].as_str().unwrap();
        assert!(
            text.contains("“arboard”") && text.contains("Which crate?"),
            "{text}"
        );
        delivered_once(s.addr, &d, "s-t4").await;
    }

    #[tokio::test]
    async fn a_release_reaches_the_session_that_held_it() {
        let s = scratch("release").await;
        claim(&s.store, "s-t5", "T5", &[]);
        let (st, v) = post(s.addr, "/api/projects/kiln/tasks/T5/release", json!({})).await;
        assert_eq!(st, 200, "{v}");
        let d = only(s.addr, Some("s-t5")).await;
        assert!(
            d["text"]
                .as_str()
                .unwrap()
                .contains("released your claim on T5"),
            "{d}"
        );
        delivered_once(s.addr, &d, "s-t5").await;
    }

    /// A session that has ended keeps its action, marked `gone`, until it's back.
    #[tokio::test]
    async fn a_gone_session_keeps_its_action_waiting() {
        let s = scratch("gone").await;
        claim(&s.store, "s-t2", "T2", &[Stage::Verifying, Stage::NeedsYou]);
        let life = |kind: &str| {
            json!({"ts": time::now(), "project": "kiln", "kind": kind, "session": "s-t2"})
                .to_string()
        };
        let (st, _) = send(s.addr, "POST", "/events", &life("session.end")).await;
        assert_eq!(st, 202);
        let (st, _) = post(
            s.addr,
            "/api/projects/kiln/tasks/T2/move",
            json!({"to": "building"}),
        )
        .await;
        assert_eq!(st, 200);
        let d = only(s.addr, Some("s-t2")).await;
        assert_eq!(d["gone"], true);
        let (st, _) = send(s.addr, "POST", "/events", &life("session.start")).await;
        assert_eq!(st, 202);
        let d = only(s.addr, Some("s-t2")).await;
        assert_eq!(d["gone"], false);
        delivered_once(s.addr, &d, "s-t2").await;
    }

    #[tokio::test]
    async fn hooks_cant_forge_a_delivery_and_stale_actions_drop() {
        let s = scratch("edges").await;
        let forged = json!({"ts": time::now(), "project": "kiln", "kind": "action.delivered",
                            "session": "x", "data": {"event": 1}});
        let (st, _) = send(s.addr, "POST", "/events", &forged.to_string()).await;
        assert_eq!(st, 400);

        // An approval later undone by a send-back is no longer pending for the organiser.
        claim(&s.store, "s-t1", "T1", &[Stage::Verifying, Stage::NeedsYou]);
        let (st, _) = post(s.addr, "/api/projects/kiln/tasks/T1/approve", json!({})).await;
        assert_eq!(st, 200);
        let (st, _) = post(
            s.addr,
            "/api/projects/kiln/tasks/T1/move",
            json!({"to": "building"}),
        )
        .await;
        assert_eq!(st, 200);
        let p = pending(s.addr).await;
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0]["kind"], "task.stage");

        // Unknown and already-past events: 404.
        let (st, _) = post(
            s.addr,
            "/api/projects/kiln/deliveries/9999",
            json!({"session": "x"}),
        )
        .await;
        assert_eq!(st, 404);
        let (st, _) = post(
            s.addr,
            "/api/projects/kiln/deliveries/1",
            json!({"session": " "}),
        )
        .await;
        assert_eq!(st, 400);
    }

    /// Actions taken before migration 0005 are never delivered.
    #[test]
    fn the_floor_hides_older_actions() {
        let s = SqliteStore::open_in_memory().unwrap();
        s.register_project("kiln", "/src/kiln", "").unwrap();
        s.import_board("kiln", &board::parse(BOARD).unwrap())
            .unwrap();
        claim(&s, "s-t2", "T2", &[Stage::Verifying, Stage::NeedsYou]);
        s.move_as_you("kiln", "T2", Stage::Building, None).unwrap();
        assert_eq!(s.pending_deliveries("kiln").unwrap().unwrap().len(), 1);
        s.lock()
            .execute(
                "UPDATE delivery_floor SET event = (SELECT MAX(id) FROM events)",
                [],
            )
            .unwrap();
        assert!(s.pending_deliveries("kiln").unwrap().unwrap().is_empty());
    }
}
