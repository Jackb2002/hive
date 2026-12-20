//! Actions from the dashboard and app (v2, docs/v2-plan.md#new-routes): the tools run as
//! agent `you` with no session on a named project, plus approving a merge and reading events
//! with filters. `http::Store` on `SqliteStore` (state.rs) calls these.

use super::*;
use crate::event::EventKind;
use crate::http::{ActionError, EventFilter, YOU};
use crate::model::Question;
use crate::tools::{AnswerInput, HiveTools, MoveTaskInput, TaskIdInput, TickInput};
use rusqlite::TransactionBehavior;
use serde_json::json;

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
        let mut conn = self.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(anyhow::Error::from)?;
        if !project_exists(&tx, project).map_err(anyhow::Error::from)? {
            return Err(ActionError::no_project(project));
        }
        let view = task_view(&tx, project, id)
            .map_err(anyhow::Error::from)?
            .ok_or_else(|| ActionError::NotFound(format!("no task {id} in this project")))?;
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
        insert_event(&tx, &event).map_err(anyhow::Error::from)?;
        let view = task_view(&tx, project, id)
            .map_err(anyhow::Error::from)?
            .ok_or_else(|| ActionError::NotFound(format!("no task {id} in this project")))?;
        tx.commit().map_err(anyhow::Error::from)?;
        Ok(view)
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
