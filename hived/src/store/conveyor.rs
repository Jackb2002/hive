//! Conveyor mode (T21, docs/components/organiser.md): the calls the organiser makes for the
//! person (`decide`), sending one back, and what the dashboard reads about them.
//!
//! A decision is an `organiser.decided` event, written in the same transaction as what it
//! does. Only `decide` writes a trusted one: `POST /events` and events files are marked
//! `unverified` whoever they name, and nothing here reads a marked one.

use super::deliveries::UNVERIFIED;
use super::tools_impl::{load_questions, question};
use super::*;
use crate::event::{EventKind, NeedsYouReason};
use crate::http::{ActionError, Conveyor, NeedsYouItem, YOU};
use crate::model::{Question, QuestionStatus};
use crate::tools::{DecideAction, DecideInput, Decision, ToolResult};
use rusqlite::{Transaction, TransactionBehavior};
use serde_json::{Value, json};

/// Who the decisions' events name.
const ORGANISER: &str = "organiser";

/// How many decisions the project route lists.
const DECISIONS_SHOWN: i64 = 30;

fn refused<T>(why: impl Into<String>) -> ToolResult<T> {
    Err(ToolError::NotDecided(why.into()))
}

fn required<'a>(value: &'a Option<String>, what: &str, action: DecideAction) -> ToolResult<&'a str> {
    match value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => Ok(v),
        None => refused(format!("`{}` needs `{what}`", action.as_str())),
    }
}

/// Only a task with `risk: low` is the organiser's to decide on.
fn low(rows: &[TaskRow], id: &str) -> ToolResult<()> {
    let row = rows
        .iter()
        .find(|r| r.task.id == id)
        .ok_or_else(|| ToolError::UnknownTask(id.to_string()))?;
    match row.risk {
        Some(Risk::Low) => Ok(()),
        Some(Risk::High) => refused(format!("{id} is high risk: the person decides")),
        None => refused(format!(
            "{id} has no risk level, so it counts as high risk: the person decides"
        )),
    }
}

fn open_question(tx: &Connection, project: &str, id: &str) -> ToolResult<Question> {
    let q = question(tx, project, id)?;
    if q.status == QuestionStatus::Answered {
        return Err(ToolError::AlreadyAnswered(q.id));
    }
    Ok(q)
}

impl SqliteStore {
    /// `decide` (see [`crate::tools::HiveTools::decide`]).
    pub(super) fn decide_as_organiser(&self, input: DecideInput) -> ToolResult<Decision> {
        let project = self.project.clone().ok_or(ToolError::NoProject)?;
        // The pause marker runs git, so it's read before the transaction.
        let root: Option<String> = self
            .lock()
            .query_row(
                "SELECT root FROM projects WHERE name = ?1",
                [&project],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        let paused = matches!(input.action, DecideAction::Start | DecideAction::Merge)
            .then(|| root.and_then(|r| crate::pause::read(Path::new(&r))))
            .flatten();
        let wanted = |_: &Connection| Ok(vec![project.clone()]);
        self.in_tx(
            TransactionBehavior::Immediate,
            storage,
            wanted,
            |tx, policies| {
                let project = self.bound(tx)?;
                let policy = policies.get(&project);
                self.decide_in(tx, &project, policy, paused.is_some(), &input)
            },
        )
    }

    fn decide_in(
        &self,
        tx: &Transaction<'_>,
        project: &str,
        policy: &Policy,
        paused: bool,
        input: &DecideInput,
    ) -> ToolResult<Decision> {
        use DecideAction::*;
        let action = input.action;
        if !policy.conveyor {
            return refused(
                "conveyor isn't on: it takes `conveyor = \"on\"` under `[organiser]` in the main \
                 checkout's hive.toml. Ask the person",
            );
        }
        let reason = input.reason.trim();
        if reason.is_empty() || reason.contains(['\n', '\r']) {
            return refused("`reason` must be one line saying why");
        }
        if self.worktree {
            return refused(
                "this session works in a linked worktree, so it is a child: only the organiser \
                 decides",
            );
        }
        if self.holds_a_claim(tx, project).map_err(storage)? {
            return refused(
                "this session holds a claimed task, so it is a child: only the organiser decides",
            );
        }
        let not_paused = || {
            if paused {
                refused("hive is paused: nothing starts or merges until it's resumed")
            } else {
                Ok(())
            }
        };
        let rows = load_tasks(tx, project).map_err(storage)?;
        let given = input
            .text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from);
        // What the record names, and the tick's new list.
        let mut task: Option<String> = None;
        let mut asked: Option<String> = None;
        let mut item: Option<u32> = None;
        let mut text = given.clone();
        let mut ticked: Option<Vec<CheckItem>> = None;
        match action {
            Start => {
                let id = required(&input.task, "task", action)?;
                let view = self.view(tx, project, id, policy)?;
                if view.task.stage != Stage::Planned {
                    return refused(format!(
                        "{id} is `{}`: only a planned, ready task can be started",
                        view.task.stage
                    ));
                }
                if !view.ready {
                    return refused(format!(
                        "{id} isn't ready: it waits for a dependency or for files in use"
                    ));
                }
                low(&rows, id)?;
                not_paused()?;
                task = Some(id.to_string());
            }
            Merge => {
                let id = required(&input.task, "task", action)?;
                let view = self.view(tx, project, id, policy)?;
                low(&rows, id)?;
                if load_questions(tx, project, true)
                    .map_err(storage)?
                    .iter()
                    .any(|q| q.task.as_deref() == Some(id))
                {
                    return refused(format!("{id} has an open question: it is answered first"));
                }
                if view.needs_you_reason != Some(NeedsYouReason::Merge) {
                    return refused(format!("{id} isn't in needs-you to be merged"));
                }
                if view.task.manual_open() > 0 {
                    return refused(format!("{id} has an unticked manual check"));
                }
                if policy.merges_ask {
                    return refused(
                        "`[workflow] needs_you` asks the person for every merge: they approve it",
                    );
                }
                not_paused()?;
                task = Some(id.to_string());
            }
            Answer => {
                let id = required(&input.question, "question", action)?;
                required(&input.text, "text", action)?;
                let q = open_question(tx, project, id)?;
                if let Some(t) = &input.task
                    && q.task.as_deref() != Some(t.as_str())
                {
                    return refused(format!("{id} isn't a question on {t}"));
                }
                if let Some(t) = &q.task {
                    low(&rows, t)?;
                }
                task = q.task;
                asked = Some(q.id);
            }
            Tick => {
                let id = required(&input.task, "task", action)?;
                let Some(n) = input.item else {
                    return refused("`tick` needs `item`");
                };
                low(&rows, id)?;
                let row = rows.iter().find(|r| r.task.id == id).expect("checked");
                let mut items = row.task.done_when.clone();
                let count = items.len();
                let found = (n as usize)
                    .checked_sub(1)
                    .and_then(|i| items.get_mut(i))
                    .ok_or_else(|| ToolError::UnknownItem {
                        id: id.to_string(),
                        item: n,
                        count,
                    })?;
                if !found.manual {
                    return refused(format!(
                        "item {n} of {id} isn't a manual check: the task's worker ticks it"
                    ));
                }
                if found.done {
                    return refused(format!("item {n} of {id} is already ticked"));
                }
                found.done = true;
                text = Some(found.text.clone());
                ticked = Some(items);
                task = Some(id.to_string());
                item = Some(n);
            }
            Settle => {
                required(&input.text, "text", action)?;
                if let Some(id) = &input.task {
                    low(&rows, id)?;
                    task = Some(id.clone());
                }
            }
            Pass => {
                if input.task.is_none() && input.question.is_none() {
                    return refused("`pass` needs `task` or `question`");
                }
                if let Some(id) = &input.question {
                    let q = open_question(tx, project, id)?;
                    task = q.task;
                    asked = Some(q.id);
                }
                if let Some(id) = &input.task {
                    let row = rows
                        .iter()
                        .find(|r| &r.task.id == id)
                        .ok_or_else(|| ToolError::UnknownTask(id.clone()))?;
                    if row.task.stage != Stage::NeedsYou {
                        return refused(format!(
                            "{id} is `{}`: there is nothing to pass on unless it is in needs-you",
                            row.task.stage
                        ));
                    }
                    task = Some(id.clone());
                }
            }
        }

        let mut data = json!({"action": action, "reason": reason});
        for (key, value) in [
            ("question", asked.as_ref().map(|q| json!(q))),
            ("item", item.map(|i| json!(i))),
            ("text", text.as_ref().map(|t| json!(t))),
        ] {
            if let Some(v) = value {
                data[key] = v;
            }
        }
        let claims = open_claims(tx, project).map_err(storage)?;
        let claim = task.as_deref().and_then(|t| claims.get(t));
        // The organiser's events, not the claim's agent's.
        let by_organiser = |kind: EventKind, data: Value| {
            let mut e = self.event(project, kind, task.as_deref(), None, data);
            (e.agent, e.level) = (Some(ORGANISER.to_string()), None);
            e.branch = claim.map(|c| c.branch.clone());
            e
        };
        let record = by_organiser(EventKind::OrganiserDecided, data);
        let ts = record.ts.clone();
        let event = insert_event(tx, &record).map_err(storage)?;

        if let (Answer, Some(id), Some(answer)) = (action, &asked, &given) {
            tx.execute(
                "UPDATE questions SET status = 'answered', answer = ?3, answered_at = ?4
                 WHERE project = ?1 AND id = ?2",
                params![project, id, answer, time::now()],
            )
            .map_err(storage)?;
            let data = json!({"id": id, "text": answer});
            self.send(tx, by_organiser(EventKind::QuestionAnswered, data))?;
        }
        if let (Some(items), Some(id), Some(n)) = (&ticked, &task, item) {
            tx.execute(
                "UPDATE tasks SET done_when = ?3, updated_at = ?4 WHERE project = ?1 AND id = ?2",
                params![
                    project,
                    id,
                    serde_json::to_string(items).map_err(storage)?,
                    time::now()
                ],
            )
            .map_err(storage)?;
            let data = json!({"item": n, "text": text, "done": true, "by": ORGANISER});
            self.send(tx, by_organiser(EventKind::TaskTick, data))?;
        }

        Ok(Decision {
            event,
            ts,
            action,
            task,
            question: asked,
            item,
            reason: reason.to_string(),
            text,
            returned: false,
        })
    }

    /// The person sends back decision `event`: `decision.returned` from you, the task made
    /// high risk, and an answer or a tick undone, in one immediate transaction.
    pub(crate) fn return_decision(
        &self,
        project: &str,
        event: i64,
        note: Option<String>,
    ) -> Result<Decision, ActionError> {
        let fail = |e: rusqlite::Error| ActionError::from(anyhow::Error::from(e));
        let mut conn = self.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(fail)?;
        if !project_exists(&tx, project).map_err(fail)? {
            return Err(ActionError::no_project(project));
        }
        let mut d = tx
            .query_row(
                "SELECT id, ts, task, data FROM events
                 WHERE project = ?1 AND id = ?2 AND kind = 'organiser.decided'
                   AND json_extract(data, '$.unverified') IS NULL",
                params![project, event],
                decision_from_row,
            )
            .optional()
            .map_err(fail)?
            .ok_or_else(|| {
                ActionError::NotFound(format!("no decision {event} in this project"))
            })?;
        if d.action == DecideAction::Pass {
            return Err(ActionError::BadInput(
                "that was passed to you: there is nothing to send back".into(),
            ));
        }
        if returned_events(&tx, project)
            .map_err(fail)?
            .contains(&event)
        {
            return Err(ActionError::Conflict(format!(
                "decision {event} was already sent back"
            )));
        }
        let now = time::now();
        let you = |kind: EventKind, agent: Option<&str>, data: Value| Event {
            id: None,
            ts: now.clone(),
            project: project.to_string(),
            kind,
            task: d.task.clone(),
            agent: agent.map(String::from),
            level: None,
            session: None,
            branch: None,
            data,
        };
        let mut data = json!({"event": event, "action": d.action});
        if let Some(n) = note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            data["note"] = json!(n);
        }
        insert_event(&tx, &you(EventKind::DecisionReturned, Some(YOU), data)).map_err(fail)?;
        // Nothing more about this task goes through unasked.
        if let Some(t) = &d.task {
            tx.execute(
                "UPDATE tasks SET risk = 'high', updated_at = ?3 WHERE project = ?1 AND id = ?2",
                params![project, t, now],
            )
            .map_err(fail)?;
        }
        if d.action == DecideAction::Answer
            && let Some(q) = &d.question
        {
            tx.execute(
                "UPDATE questions SET status = 'open', answer = NULL, answered_at = NULL
                 WHERE project = ?1 AND id = ?2 AND status = 'answered'",
                params![project, q],
            )
            .map_err(fail)?;
        }
        if d.action == DecideAction::Tick
            && let (Some(t), Some(n), Some(text)) = (&d.task, d.item, &d.text)
        {
            let rows = load_tasks(&tx, project).map_err(fail)?;
            if let Some(row) = rows
                .iter()
                .find(|r| &r.task.id == t && r.task.stage != Stage::Done)
            {
                let mut items = row.task.done_when.clone();
                let same = (n as usize)
                    .checked_sub(1)
                    .and_then(|i| items.get_mut(i))
                    .filter(|c| c.done && &c.text == text);
                if let Some(c) = same {
                    c.done = false;
                    let list = serde_json::to_string(&items).map_err(anyhow::Error::from)?;
                    tx.execute(
                        "UPDATE tasks SET done_when = ?3 WHERE project = ?1 AND id = ?2",
                        params![project, t, list],
                    )
                    .map_err(fail)?;
                    // Not from `you`: the send-back is the action to deliver, not this.
                    let data = json!({"item": n, "text": text, "done": false});
                    insert_event(&tx, &you(EventKind::TaskTick, None, data)).map_err(fail)?;
                }
            }
        }
        tx.commit().map_err(fail)?;
        d.returned = true;
        Ok(d)
    }

    /// What the project route says about conveyor mode. With it off, one file read and one
    /// query.
    pub(crate) fn conveyor_of(&self, project: &str) -> anyhow::Result<Conveyor> {
        let root: Option<String> = self
            .lock()
            .query_row(
                "SELECT root FROM projects WHERE name = ?1",
                [project],
                |r| r.get(0),
            )
            .optional()?;
        let Some(root) = root else {
            return Ok(Conveyor::default());
        };
        // Read straight from the stored root: no git.
        let on = crate::settings::load(&Path::new(&root).join("hive.toml"))
            .ok()
            .is_some_and(|s| {
                s.values.get("organiser.conveyor").map(String::as_str) == Some("on")
            });
        let decisions = decisions(&self.lock(), project)?;
        let with_organiser = if on {
            self.with_organiser(project)?
        } else {
            vec![]
        };
        Ok(Conveyor {
            on,
            decisions,
            with_organiser,
        })
    }

    fn with_organiser(&self, project: &str) -> anyhow::Result<Vec<String>> {
        let wanted = |_: &Connection| Ok(vec![project.to_string()]);
        self.in_tx(
            TransactionBehavior::Deferred,
            anyhow::Error::from,
            wanted,
            |tx, policies| {
                let policy = policies.get(project);
                let views = task_views(tx, project, policy)?;
                let questions = load_questions(tx, project, true)?;
                let items = state::needs_you(tx, project, &views, &questions, policy)?;
                if items.is_empty() {
                    return Ok(vec![]);
                }
                let risks = load_risks(tx, project)?;
                let marks = handed_over(tx, project)?;
                let mine = |n: &NeedsYouItem| {
                    let view = n
                        .task
                        .as_deref()
                        .and_then(|t| views.iter().find(|v| v.task.id == t));
                    let low = match &n.task {
                        Some(t) => risks.get(t) == Some(&Risk::Low),
                        None => n.question.is_some(),
                    };
                    let plan = n.question.is_none()
                        && view.is_some_and(|v| v.task.stage == Stage::Spec);
                    low && !plan
                        && !view.is_some_and(|v| v.approved)
                        && !(n.reason == NeedsYouReason::Merge && policy.merges_ask)
                        && n.reason != NeedsYouReason::Permission
                        && !marks.iter().any(|m| m.covers(n))
                };
                let mut ids: Vec<String> = vec![];
                for n in items.iter().filter(|n| mine(n)) {
                    for id in [&n.task, &n.question].into_iter().flatten() {
                        if !ids.contains(id) {
                            ids.push(id.clone());
                        }
                    }
                }
                Ok(ids)
            },
        )
    }
}

/// A `pass`, or a decision sent back: from then on the item is the person's.
struct HandedOver {
    task: Option<String>,
    question: Option<String>,
    ts: String,
}

impl HandedOver {
    fn covers(&self, n: &NeedsYouItem) -> bool {
        let same = |a: &Option<String>, b: &Option<String>| a.is_some() && a == b;
        self.ts >= n.since
            && (same(&self.task, &n.task) || same(&self.question, &n.question))
    }
}

fn handed_over(conn: &Connection, project: &str) -> rusqlite::Result<Vec<HandedOver>> {
    let row = |r: &rusqlite::Row<'_>| {
        Ok(HandedOver {
            task: r.get(0)?,
            question: r.get(1)?,
            ts: r.get(2)?,
        })
    };
    let mut marks: Vec<HandedOver> = conn
        .prepare(&format!(
            "SELECT task, json_extract(data, '$.question'), ts FROM events
             WHERE project = ?1 AND kind = 'organiser.decided'
               AND json_extract(data, '$.action') = 'pass'
               AND json_extract(data, '$.{UNVERIFIED}') IS NULL"
        ))?
        .query_map([project], row)?
        .collect::<rusqlite::Result<_>>()?;
    let returned: Vec<HandedOver> = conn
        .prepare(&format!(
            "SELECT r.task, json_extract(d.data, '$.question'), r.ts
             FROM events r
             JOIN events d ON d.project = r.project AND d.id = json_extract(r.data, '$.event')
             WHERE r.project = ?1 AND r.kind = 'decision.returned'
               AND json_extract(r.data, '$.{UNVERIFIED}') IS NULL"
        ))?
        .query_map([project], row)?
        .collect::<rusqlite::Result<_>>()?;
    marks.extend(returned);
    Ok(marks)
}

/// The ids of the decisions sent back.
fn returned_events(conn: &Connection, project: &str) -> rusqlite::Result<HashSet<i64>> {
    conn.prepare(
        "SELECT json_extract(data, '$.event') FROM events
         WHERE project = ?1 AND kind = 'decision.returned'
           AND json_extract(data, '$.unverified') IS NULL",
    )?
    .query_map([project], |r| r.get(0))?
    .collect()
}

/// A row of `id, ts, task, data` of an `organiser.decided` event.
fn decision_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Decision> {
    let data: String = r.get(3)?;
    let d: crate::event::DecidedData = serde_json::from_str(&data).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, e.into())
    })?;
    Ok(Decision {
        event: r.get(0)?,
        ts: r.get(1)?,
        action: d.action,
        task: r.get(2)?,
        question: d.question,
        item: d.item,
        reason: d.reason,
        text: d.text,
        returned: false,
    })
}

/// The newest decisions, `pass` ones left out.
fn decisions(conn: &Connection, project: &str) -> rusqlite::Result<Vec<Decision>> {
    let mut all: Vec<Decision> = conn
        .prepare(
            "SELECT id, ts, task, data FROM events
             WHERE project = ?1 AND kind = 'organiser.decided'
               AND json_extract(data, '$.unverified') IS NULL
               AND json_extract(data, '$.action') != 'pass'
             ORDER BY id DESC LIMIT ?2",
        )?
        .query_map(params![project, DECISIONS_SHOWN], decision_from_row)?
        .collect::<rusqlite::Result<_>>()?;
    if !all.is_empty() {
        let returned = returned_events(conn, project)?;
        for d in &mut all {
            d.returned = returned.contains(&d.event);
        }
    }
    Ok(all)
}
