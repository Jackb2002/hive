//! Actions from the dashboard and app (v2, docs/v2-plan.md#new-routes): the tools run as
//! agent `you` with no session on a named project, plus approving a merge and reading events
//! with filters. `http::Store` on `SqliteStore` (state.rs) calls these.

use super::*;
use crate::event::EventKind;
use crate::http::{ActionError, EventFilter, YOU};
use crate::model::Question;
use crate::tools::{
    AddTaskInput, AnswerInput, BoardRules, EditTaskInput, HiveTools, MoveTaskInput, SetRulesInput,
    TaskIdInput, TickInput,
};
use rusqlite::TransactionBehavior;
use serde_json::json;

/// How long a start request stands before the person may ask again.
const START_REASK_SECS: i64 = 120;

impl SqliteStore {
    /// A store on the same connection, bound to `project`, whose events name `you` and no
    /// session. `404` when the project isn't registered.
    fn acting_for(&self, project: &str) -> Result<SqliteStore, ActionError> {
        if !project_exists(&self.lock(), project).map_err(anyhow::Error::from)? {
            return Err(ActionError::no_project(project));
        }
        Ok(SqliteStore {
            conn: self.conn.clone(),
            project: Some(project.to_string()),
            session: None,
            actor: Some(YOU.to_string()),
            worktree: false,
        })
    }

    pub(crate) fn move_as_you(
        &self,
        project: &str,
        id: &str,
        to: Stage,
        reason: Option<String>,
    ) -> Result<TaskView, ActionError> {
        let input = MoveTaskInput {
            id: id.to_string(),
            to,
            reason,
        };
        Ok(self.acting_for(project)?.move_task(input)?)
    }

    /// A planned task dropped on `building` (T13): checks it can start (not paused, its
    /// dependencies done, its files free of running tasks, not asked for already) and records
    /// `start.requested` from you; the task doesn't move. `None` for any other move.
    pub(crate) fn start_as_you(
        &self,
        project: &str,
        id: &str,
        to: Stage,
    ) -> Result<Option<serde_json::Value>, ActionError> {
        if to != Stage::Building {
            return Ok(None);
        }
        // The pause marker runs git, so it's read before the lock is taken.
        let root: Option<String> = self
            .lock()
            .query_row(
                "SELECT root FROM projects WHERE name = ?1",
                [project],
                |r| r.get(0),
            )
            .optional()
            .map_err(anyhow::Error::from)?;
        let paused = root.and_then(|r| crate::pause::read(std::path::Path::new(&r)));
        let wanted = |conn: &Connection| {
            Ok(if needs_policy(conn, project, false)? {
                vec![project.to_string()]
            } else {
                vec![]
            })
        };
        let fail = |e: rusqlite::Error| ActionError::from(anyhow::Error::from(e));
        self.in_tx(TransactionBehavior::Immediate, fail, wanted, |tx, policies| {
        let policy = policies.get(project);
        if !project_exists(tx, project).map_err(anyhow::Error::from)? {
            return Err(ActionError::no_project(project));
        }
        let rows = load_tasks(tx, project).map_err(anyhow::Error::from)?;
        let Some(row) = rows.iter().find(|r| r.task.id == id) else {
            return Err(ActionError::NotFound(format!(
                "no task {id} in this project"
            )));
        };
        if row.task.stage != Stage::Planned {
            return Ok(None);
        }
        if let Some(p) = paused {
            let since = if p.since.is_empty() {
                String::new()
            } else {
                format!(" since {}", p.since)
            };
            return Err(ActionError::Conflict(format!(
                "Paused by {}{since}: nothing starts until it's resumed.",
                p.by
            )));
        }
        let waiting = waiting_on(row, &rows);
        if !waiting.is_empty() {
            return Err(ActionError::Conflict(format!(
                "{id} can't start: waiting for {}.",
                waiting.join(", ")
            )));
        }
        match Running::new(&rows, policy).blocked(row) {
            Some(Blocked::Files(each)) => {
                let each: Vec<String> = each
                    .iter()
                    .map(|(task, files)| format!("{task} is using ({})", files.join(", ")))
                    .collect();
                return Err(ActionError::Conflict(format!(
                    "{id} can't start: it changes files {}.",
                    each.join(" and ")
                )));
            }
            Some(Blocked::Serial {
                with,
                waiting,
                files,
            }) => {
                let held = if waiting.is_empty() {
                    String::new()
                } else {
                    format!(
                        " {} is claimed and waiting: it must be done or released first.",
                        waiting.join(" and ")
                    )
                };
                return Err(ActionError::Conflict(format!(
                    "{id} can't start: it touches serial files ({}), and so does {}. They run one at a time.{held}",
                    files.join(", "),
                    with.join(" and ")
                )));
            }
            None => {}
        }
        // An open request blocks another for two minutes; after that the person may ask again
        // (the organiser may have declined it).
        if let Some((_, ts)) = open_start_requests(tx, project)
            .map_err(anyhow::Error::from)?
            .get(id)
        {
            let waited: i64 = tx
                .query_row(
                    "SELECT CAST(strftime('%s', 'now') AS INTEGER) - CAST(strftime('%s', ?1) AS INTEGER)",
                    [ts],
                    |r| r.get(0),
                )
                .map_err(anyhow::Error::from)?;
            if waited < START_REASK_SECS {
                return Err(ActionError::Conflict(format!(
                    "Already asked to start {id}."
                )));
            }
        }
        let event = Event {
            id: None,
            ts: time::now(),
            project: project.to_string(),
            kind: EventKind::StartRequested,
            task: Some(id.to_string()),
            agent: Some(YOU.to_string()),
            level: None,
            session: None,
            branch: None,
            data: json!({}),
        };
        insert_event(tx, &event).map_err(anyhow::Error::from)?;
        let view = task_view(tx, project, id, policy).map_err(anyhow::Error::from)?;
        Ok(Some(json!({ "requested": true, "task": view })))
        })
    }

    pub(crate) fn tick_as_you(
        &self,
        project: &str,
        id: &str,
        item: u32,
        done: bool,
    ) -> Result<TaskView, ActionError> {
        let input = TickInput {
            id: id.to_string(),
            item,
            done,
        };
        Ok(self.acting_for(project)?.tick(input)?)
    }

    pub(crate) fn release_as_you(&self, project: &str, id: &str) -> Result<TaskView, ActionError> {
        let input = TaskIdInput { id: id.to_string() };
        Ok(self.acting_for(project)?.release_task(input)?)
    }

    pub(crate) fn add_task_as_you(
        &self,
        project: &str,
        input: AddTaskInput,
    ) -> Result<TaskView, ActionError> {
        Ok(self.acting_for(project)?.add_task(input)?)
    }

    pub(crate) fn edit_task_as_you(
        &self,
        project: &str,
        input: EditTaskInput,
        risk: Option<Option<crate::model::Risk>>,
        reason: Option<String>,
    ) -> Result<TaskView, ActionError> {
        Ok(self
            .acting_for(project)?
            .edit_task_risk(input, risk, reason)?)
    }

    pub(crate) fn remove_task_as_you(
        &self,
        project: &str,
        id: &str,
    ) -> Result<TaskView, ActionError> {
        let input = TaskIdInput { id: id.to_string() };
        Ok(self.acting_for(project)?.remove_task(input)?)
    }

    pub(crate) fn set_rules_as_you(
        &self,
        project: &str,
        input: SetRulesInput,
    ) -> Result<BoardRules, ActionError> {
        Ok(self.acting_for(project)?.set_rules(input)?)
    }

    pub(crate) fn answer_as_you(
        &self,
        project: &str,
        id: &str,
        text: String,
    ) -> Result<Question, ActionError> {
        let input = AnswerInput {
            id: id.to_string(),
            text,
        };
        Ok(self.acting_for(project)?.answer(input)?)
    }

    /// Approves the merge of a task in `needs-you`: one `merge.approved {note?}` from you,
    /// with the claim's branch. `400` in another stage, `409` if already approved since it
    /// got there.
    pub(crate) fn approve_as_you(
        &self,
        project: &str,
        id: &str,
        note: Option<String>,
    ) -> Result<TaskView, ActionError> {
        let wanted = |conn: &Connection| {
            Ok(if needs_policy(conn, project, false)? {
                vec![project.to_string()]
            } else {
                vec![]
            })
        };
        let fail = |e: rusqlite::Error| ActionError::from(anyhow::Error::from(e));
        self.in_tx(
            TransactionBehavior::Immediate,
            fail,
            wanted,
            |tx, policies| {
                let policy = policies.get(project);
                if !project_exists(tx, project).map_err(anyhow::Error::from)? {
                    return Err(ActionError::no_project(project));
                }
                let view = task_view(tx, project, id, policy)
                    .map_err(anyhow::Error::from)?
                    .ok_or_else(|| {
                        ActionError::NotFound(format!("no task {id} in this project"))
                    })?;
                if view.task.stage != Stage::NeedsYou {
                    return Err(ActionError::BadInput(format!(
                        "{id} is `{}`: only a task in `needs-you` can be approved",
                        view.task.stage
                    )));
                }
                if view.approved {
                    return Err(ActionError::Conflict(format!("{id} is already approved")));
                }
                let mut data = json!({});
                if let Some(n) = note {
                    data["note"] = json!(n);
                }
                let event = Event {
                    id: None,
                    ts: time::now(),
                    project: project.to_string(),
                    kind: EventKind::MergeApproved,
                    task: Some(id.to_string()),
                    agent: Some(YOU.to_string()),
                    level: None,
                    session: None,
                    branch: view.claim.as_ref().map(|c| c.branch.clone()),
                    data,
                };
                insert_event(tx, &event).map_err(anyhow::Error::from)?;
                let view = task_view(tx, project, id, policy)
                    .map_err(anyhow::Error::from)?
                    .ok_or_else(|| {
                        ActionError::NotFound(format!("no task {id} in this project"))
                    })?;
                Ok(view)
            },
        )
    }

    /// A project's events matching `filter`, oldest first (only kinds this build knows);
    /// `None` for an unknown project.
    pub(crate) fn events_filtered(
        &self,
        project: &str,
        filter: &EventFilter,
    ) -> anyhow::Result<Option<Vec<Event>>> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        if !project_exists(&tx, project)? {
            return Ok(None);
        }
        let kinds = if filter.kinds.is_empty() {
            known_kinds()
        } else {
            let names: Vec<String> = filter
                .kinds
                .iter()
                .map(|k| format!("'{}'", k.as_str()))
                .collect();
            format!("kind IN ({})", names.join(", "))
        };
        let events = tx
            .prepare(&format!(
                "SELECT {EVENT_COLUMNS} FROM events
                 WHERE project = ?1 AND id > ?2 AND (?3 IS NULL OR task = ?3) AND {kinds}
                 ORDER BY id LIMIT ?4"
            ))?
            .query_map(
                params![
                    project,
                    filter.after,
                    filter.task,
                    filter.limit.min(i64::MAX as usize) as i64
                ],
                event_from_row,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(events))
    }
}
