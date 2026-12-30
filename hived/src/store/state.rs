//! `http::Store` on SQLite: what the dashboard reads, and events from hooks.

use super::tools_impl::load_questions;
use super::*;
use crate::event::{AgentData, EventData, EventKind, NeedsYouReason};
use crate::http::{
    ActionError, AgentView, Conveyor, Delivery, EventFilter, NeedsYouItem, ProjectState,
    ProjectSummary, Store,
};
use crate::model::Question;
use crate::tools::{Decision, Risks};
use std::collections::BTreeMap;

/// How many events `ProjectState` carries.
const RECENT_EVENTS: usize = 100;

fn counts(views: &[TaskView]) -> BTreeMap<Stage, usize> {
    let mut c: BTreeMap<Stage, usize> = Stage::ALL.iter().map(|s| (*s, 0)).collect();
    for v in views {
        *c.entry(v.task.stage).or_default() += 1;
    }
    c
}

/// What waits for a person, oldest first: each task in `needs-you`, and each open question
/// not already shown on its task's card.
///
/// A task's reason: an open question on it → `answer`; else the latest `needs-you` event for
/// it since it entered the stage; else unticked manual items → `manual-check`; else `decision`.
pub(crate) fn needs_you(
    conn: &Connection,
    project: &str,
    views: &[TaskView],
    open_questions: &[Question],
    policy: &Policy,
) -> rusqlite::Result<Vec<NeedsYouItem>> {
    let mut items = vec![];
    let mut shown: Vec<&str> = vec![];
    for v in views.iter().filter(|v| v.task.stage == Stage::NeedsYou) {
        let id = v.task.id.as_str();
        let q = open_questions
            .iter()
            .find(|q| q.task.as_deref() == Some(id));
        let (reason, detail) = if let Some(q) = q {
            shown.push(&q.id);
            (NeedsYouReason::Answer, format!("{}: {}", q.id, q.text))
        } else {
            let reason = reason_from_events(conn, project, v)?;
            let said = latest_event(conn, project, id, EventKind::TaskStage, &v.stage_since)?
                .and_then(|e| {
                    e.data
                        .get("reason")
                        .and_then(|r| r.as_str())
                        .map(String::from)
                });
            (
                reason,
                said.unwrap_or_else(|| default_detail(reason, &v.task)),
            )
        };
        items.push(NeedsYouItem {
            reason,
            task: Some(id.to_string()),
            question: q.map(|q| q.id.clone()),
            detail,
            since: v.stage_since.clone(),
        });
    }
    let spec: Vec<&TaskView> = views
        .iter()
        .filter(|v| v.task.stage == Stage::Spec)
        .collect();
    if policy.approve_plans {
        for v in spec {
            items.push(NeedsYouItem {
                reason: NeedsYouReason::Decision,
                task: Some(v.task.id.clone()),
                question: None,
                detail: "plan to approve: move it to planned to start it".into(),
                since: v.stage_since.clone(),
            });
        }
    }
    for q in open_questions
        .iter()
        .filter(|q| !shown.contains(&q.id.as_str()))
    {
        items.push(NeedsYouItem {
            reason: NeedsYouReason::Answer,
            task: q.task.clone(),
            question: Some(q.id.clone()),
            detail: q.text.clone(),
            since: q.raised_at.clone(),
        });
    }
    items.sort_by(|a, b| a.since.cmp(&b.since));
    Ok(items)
}

fn default_detail(reason: NeedsYouReason, task: &Task) -> String {
    match reason {
        NeedsYouReason::ManualCheck => format!("{} manual check(s) to tick", task.manual_open()),
        NeedsYouReason::Merge => "ready to merge".into(),
        NeedsYouReason::Decision => "needs a decision".into(),
        NeedsYouReason::Answer => "a question to answer".into(),
        NeedsYouReason::Permission => "waiting for a permission".into(),
        NeedsYouReason::GateExhausted => "the gate failed and its retries are used up".into(),
    }
}

/// The task's latest event of `kind` at or after `since`.
/// The reason a task in `needs-you` is there: the latest `needs-you` event since it entered
/// the stage, else unticked manual items → `manual-check`, else `decision`.
pub(crate) fn reason_from_events(
    conn: &Connection,
    project: &str,
    v: &TaskView,
) -> rusqlite::Result<NeedsYouReason> {
    let sent = latest_event(
        conn,
        project,
        &v.task.id,
        EventKind::NeedsYou,
        &v.stage_since,
    )?
    .and_then(|e| match e.validate() {
        Ok(EventData::NeedsYou(d)) => Some(d.reason),
        _ => None,
    });
    Ok(sent.unwrap_or(if v.task.manual_open() > 0 {
        NeedsYouReason::ManualCheck
    } else {
        NeedsYouReason::Decision
    }))
}

fn latest_event(
    conn: &Connection,
    project: &str,
    task: &str,
    kind: EventKind,
    since: &str,
) -> rusqlite::Result<Option<Event>> {
    conn.query_row(
        &format!(
            "SELECT {EVENT_COLUMNS} FROM events WHERE project = ?1 AND task = ?2 AND kind = ?3 AND ts >= ?4
             ORDER BY id DESC LIMIT 1"
        ),
        params![project, task, kind.as_str(), since],
        event_from_row,
    )
    .optional()
}

fn agents(conn: &Connection, project: &str) -> rusqlite::Result<Vec<AgentView>> {
    let mut stmt = conn.prepare(
        "SELECT g.id, g.role, g.level, g.model, g.session, a.task, a.branch, g.started_at
         FROM agents g
         LEFT JOIN assignments a ON a.agent = g.id AND a.ended_at IS NULL
         WHERE g.project = ?1 AND g.stopped_at IS NULL
         ORDER BY g.id",
    )?;
    stmt.query_map([project], |r| {
        Ok(AgentView {
            id: r.get(0)?,
            role: r.get(1)?,
            level: parse_name(r.get(2)?)?,
            model: r.get(3)?,
            session: r.get(4)?,
            task: r.get(5)?,
            branch: r.get(6)?,
            since: r.get(7)?,
        })
    })?
    .collect()
}

fn summary(
    conn: &Connection,
    name: String,
    root: String,
    policy: &Policy,
) -> rusqlite::Result<ProjectSummary> {
    let views = task_views(conn, &name, policy)?;
    let questions = load_questions(conn, &name, true)?;
    let needs = needs_you(conn, &name, &views, &questions, policy)?;
    // What the organiser has first (conveyor mode) doesn't need you yet.
    let first = super::conveyor::organiser_items(conn, &name, policy, &views, &needs)?.len();
    let agents_active: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agents WHERE project = ?1 AND stopped_at IS NULL",
        [&name],
        |r| r.get(0),
    )?;
    Ok(ProjectSummary {
        counts: counts(&views),
        name,
        root,
        agents_active: agents_active as usize,
        needs_you: needs.len() - first,
    })
}

/// Keeps `agents` in step with hook events: `agent.start` adds a running agent,
/// `agent.stop` stops this session's latest running agent of that role, `session.end`
/// stops every agent of the session. Only for registered projects (`agents` has a foreign key).
fn track_agents(conn: &Connection, e: &Event, data: &EventData) -> rusqlite::Result<()> {
    if !project_exists(conn, &e.project)? {
        return Ok(());
    }
    match (e.kind, data) {
        (EventKind::AgentStart, EventData::Agent(AgentData { role, model, .. })) => {
            // The level is required; hive's own agents send it, others default to junior.
            let level = e.level.unwrap_or(Level::Junior);
            conn.execute(
                "INSERT INTO agents (project, role, level, model, session, started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![e.project, role, level.as_str(), model, e.session, e.ts],
            )?;
        }
        (EventKind::AgentStop, EventData::Agent(AgentData { role, .. })) => {
            conn.execute(
                "UPDATE agents SET stopped_at = ?4 WHERE id = (
                   SELECT id FROM agents WHERE project = ?1 AND session IS ?2 AND role = ?3
                   AND stopped_at IS NULL ORDER BY id DESC LIMIT 1)",
                params![e.project, e.session, role, e.ts],
            )?;
        }
        (EventKind::SessionEnd, _) if e.session.is_some() => {
            conn.execute(
                "UPDATE agents SET stopped_at = ?3 WHERE project = ?1 AND session = ?2 AND stopped_at IS NULL",
                params![e.project, e.session, e.ts],
            )?;
        }
        _ => {}
    }
    Ok(())
}

impl Store for SqliteStore {
    fn records(&self) -> Option<&dyn super::records::RecordStore> {
        Some(self)
    }

    fn projects(&self) -> anyhow::Result<Vec<ProjectSummary>> {
        let wanted = |conn: &Connection| {
            let names: Vec<String> = conn
                .prepare("SELECT name FROM projects")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut wanted = vec![];
            for name in names {
                if needs_policy(conn, &name, true)? {
                    wanted.push(name);
                }
            }
            Ok(wanted)
        };
        self.in_tx(
            TransactionBehavior::Deferred,
            anyhow::Error::from,
            wanted,
            |tx, policies| {
                let names: Vec<(String, String)> = tx
                    .prepare("SELECT name, root FROM projects ORDER BY name")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(names
                    .into_iter()
                    .map(|(name, root)| {
                        let policy = policies.get(&name);
                        summary(tx, name, root, policy)
                    })
                    .collect::<rusqlite::Result<_>>()?)
            },
        )
    }

    fn overlaps(&self, project: &str) -> anyhow::Result<crate::tools::Overlaps> {
        let wanted = |conn: &Connection| {
            Ok(if needs_policy(conn, project, false)? {
                vec![project.to_string()]
            } else {
                vec![]
            })
        };
        self.in_tx(
            TransactionBehavior::Deferred,
            anyhow::Error::from,
            wanted,
            |tx, policies| Ok(super::overlaps(tx, project, policies.get(project), None)?),
        )
    }

    fn project(&self, name: &str) -> anyhow::Result<Option<ProjectState>> {
        // The pause marker is read after the store's lock is let go: it runs git.
        let Some(mut state) = self.project_locked(name)? else {
            return Ok(None);
        };
        state.paused = crate::pause::read(std::path::Path::new(&state.root));
        Ok(Some(state))
    }

    fn append_event(&self, event: &Event) -> anyhow::Result<i64> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // The hooks no longer read a board file to find their branch's task (T24): an event
        // with a branch and no task gets the task whose open claim is on that branch. Filled
        // before checking, so kinds that need a task can come with only a branch.
        let mut event = event.clone();
        super::import::fill_branch_task(&tx, &mut event, None)?;
        let data = event.validate()?;
        let event = &event;
        let id = insert_event(&tx, event)?;
        track_agents(&tx, event, &data)?;
        tx.commit()?;
        Ok(id)
    }

    fn events_after(&self, project: &str, after: i64, limit: usize) -> anyhow::Result<Vec<Event>> {
        let conn = self.lock();
        let events = conn
            .prepare(&format!(
                "SELECT {EVENT_COLUMNS} FROM events WHERE project = ?1 AND id > ?2 AND {} ORDER BY id LIMIT ?3",
                known_kinds()
            ))?
            .query_map(
                params![project, after, limit.min(i64::MAX as usize) as i64],
                event_from_row,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(events)
    }

    fn events_matching(
        &self,
        project: &str,
        filter: &EventFilter,
    ) -> anyhow::Result<Option<Vec<Event>>> {
        self.events_filtered(project, filter)
    }

    fn project_root(&self, project: &str) -> anyhow::Result<Option<String>> {
        Ok(self
            .lock()
            .query_row(
                "SELECT root FROM projects WHERE name = ?1",
                [project],
                |r| r.get(0),
            )
            .optional()?)
    }

    fn act_move(
        &self,
        project: &str,
        id: &str,
        to: Stage,
        reason: Option<String>,
    ) -> Result<TaskView, ActionError> {
        self.move_as_you(project, id, to, reason)
    }

    fn act_start(
        &self,
        project: &str,
        id: &str,
        to: Stage,
    ) -> Result<Option<serde_json::Value>, ActionError> {
        self.start_as_you(project, id, to)
    }

    fn act_tick(
        &self,
        project: &str,
        id: &str,
        item: u32,
        done: bool,
    ) -> Result<TaskView, ActionError> {
        self.tick_as_you(project, id, item, done)
    }

    fn act_release(&self, project: &str, id: &str) -> Result<TaskView, ActionError> {
        self.release_as_you(project, id)
    }

    fn act_approve(
        &self,
        project: &str,
        id: &str,
        note: Option<String>,
    ) -> Result<TaskView, ActionError> {
        self.approve_as_you(project, id, note)
    }

    fn act_answer(&self, project: &str, id: &str, text: String) -> Result<Question, ActionError> {
        self.answer_as_you(project, id, text)
    }

    fn rules(&self, project: &str) -> anyhow::Result<Option<crate::tools::BoardRules>> {
        let conn = self.lock();
        if !project_exists(&conn, project)? {
            return Ok(None);
        }
        Ok(Some(super::board_edit::load_rules(&conn, project)?))
    }

    fn act_add_task(
        &self,
        project: &str,
        input: crate::tools::AddTaskInput,
    ) -> Result<TaskView, ActionError> {
        self.add_task_as_you(project, input)
    }

    fn act_edit_task(
        &self,
        project: &str,
        input: crate::tools::EditTaskInput,
    ) -> Result<TaskView, ActionError> {
        self.edit_task_as_you(project, input, None, None)
    }

    fn act_edit_task_risk(
        &self,
        project: &str,
        input: crate::tools::EditTaskInput,
        risk: Option<Option<crate::model::Risk>>,
        reason: Option<String>,
    ) -> Result<TaskView, ActionError> {
        self.edit_task_as_you(project, input, risk, reason)
    }

    fn act_remove_task(&self, project: &str, id: &str) -> Result<TaskView, ActionError> {
        self.remove_task_as_you(project, id)
    }

    fn act_set_rules(
        &self,
        project: &str,
        input: crate::tools::SetRulesInput,
    ) -> Result<crate::tools::BoardRules, ActionError> {
        self.set_rules_as_you(project, input)
    }

    fn deliveries(&self, project: &str) -> anyhow::Result<Option<Vec<Delivery>>> {
        self.pending_deliveries(project)
    }

    fn widened(&self, project: &str) -> anyhow::Result<crate::tools::Widenings> {
        Ok(super::widen::load_widened(&self.lock(), project)?)
    }

    fn risks(&self, project: &str) -> anyhow::Result<Risks> {
        Ok(load_risks(&self.lock(), project)?)
    }

    fn conveyor(&self, project: &str) -> anyhow::Result<Conveyor> {
        self.conveyor_of(project)
    }

    fn act_return_decision(
        &self,
        project: &str,
        event: i64,
        note: Option<String>,
    ) -> Result<Decision, ActionError> {
        self.return_decision(project, event, note)
    }

    fn act_deliver(
        &self,
        project: &str,
        event: i64,
        session: String,
    ) -> Result<Delivery, ActionError> {
        self.deliver(project, event, session)
    }

    fn act_give_back(&self, project: &str, event: i64, session: String) -> Result<(), ActionError> {
        self.give_back(project, event, session)
    }
}

impl SqliteStore {
    /// `project` without the pause state, all under the store's lock.
    fn project_locked(&self, name: &str) -> anyhow::Result<Option<ProjectState>> {
        let wanted = |conn: &Connection| {
            Ok(if needs_policy(conn, name, true)? {
                vec![name.to_string()]
            } else {
                vec![]
            })
        };
        self.in_tx(TransactionBehavior::Deferred, anyhow::Error::from, wanted, |tx, policies| {
        let policy = policies.get(name);
        let root: Option<String> = tx
            .query_row("SELECT root FROM projects WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(root) = root else { return Ok(None) };
        let tasks = task_views(tx, name, policy)?;
        let open_questions = load_questions(tx, name, true)?;
        let needs_you = needs_you(tx, name, &tasks, &open_questions, policy)?;
        let mut events: Vec<Event> = tx
            .prepare(&format!(
                "SELECT {EVENT_COLUMNS} FROM events WHERE project = ?1 AND {} ORDER BY id DESC LIMIT ?2",
                known_kinds()
            ))?
            .query_map(params![name, RECENT_EVENTS as i64], event_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        events.reverse();
        Ok(Some(ProjectState {
            name: name.to_string(),
            root,
            paused: None,
            agents: agents(tx, name)?,
            rules: super::board_edit::load_rules(tx, name)?,
            tasks,
            needs_you,
            open_questions,
            events,
        }))
        })
    }
}
