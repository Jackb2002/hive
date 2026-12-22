//! Moving a project's files in: a board (tasks as a board file states them) and
//! `.hive/events.jsonl`. The one-time import of `.hive/board.md` is in `board_edit.rs`.

use super::*;
use crate::board::Board;
use rusqlite::TransactionBehavior;

/// What [`SqliteStore::import_events_file`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventImport {
    pub imported: usize,
    /// Lines identical to an event already stored (an earlier import of the same file).
    pub duplicates: usize,
    /// `line N: why` for lines that didn't parse or validate; they are skipped.
    pub rejected: Vec<String>,
}

/// The agent role recorded for claims that came from a board's `owner` field.
pub const IMPORTED_ROLE: &str = "imported";

impl SqliteStore {
    /// Makes the project's tasks match `board` (the project must be registered).
    ///
    /// The board wins for every task it lists: title, stage, depends, files, spec, done-when,
    /// and `owner`, which becomes the open claim (an `imported` agent, already stopped, holds
    /// it). Tasks missing from the board are kept, since ids are never reused. `stage_since`
    /// changes only when the stage does. Rules are not touched. No events are sent
    /// (a stage the board changes sends `task.stage`).
    pub fn import_board(&self, project: &str, board: &Board) -> anyhow::Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        anyhow::ensure!(
            project_exists(&tx, project)?,
            "project {project} is not registered"
        );
        let existing = load_tasks(&tx, project)?;
        import_tasks(&tx, project, &board.tasks, &existing)?;
        tx.commit()?;
        Ok(board.tasks.len())
    }

    /// Imports a `.hive/events.jsonl` (one event per line, as v0 hooks write it). Bad lines are
    /// skipped and reported; lines identical to a stored event are skipped, so importing the
    /// same file twice adds nothing. History only: `agents` is not updated (unlike
    /// `Store::append_event`). The file is left as it is.
    pub fn import_events_file(&self, path: &Path) -> anyhow::Result<EventImport> {
        let text = read(path)?;
        let mut report = EventImport::default();
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let mut event = match serde_json::from_str::<Event>(line) {
                Ok(e) => e,
                Err(e) => {
                    report.rejected.push(format!("line {}: {e}", i + 1));
                    continue;
                }
            };
            // As append_event: the hooks wrote a branch, not a task (T24). Take the claim that
            // was open on that branch when the event happened.
            // Claims are stored to the second; drop a fraction so text order is time order.
            let ts = format!("{}Z", event.ts.get(..19).unwrap_or(&event.ts));
            fill_branch_task(&tx, &mut event, Some(&ts))?;
            if let Err(e) = event.validate() {
                report.rejected.push(format!("line {}: {e}", i + 1));
                continue;
            }
            // A file anyone can write can't speak for the person or take their actions (T17).
            // A line stored before its kind was marked is still the same line.
            let as_written = is_stored(&tx, &event)?;
            super::deliveries::mark_unverified(&mut event);
            if as_written || is_stored(&tx, &event)? {
                report.duplicates += 1;
            } else {
                insert_event(&tx, &event)?;
                report.imported += 1;
            }
        }
        tx.commit()?;
        Ok(report)
    }
}

/// Gives an event with a branch and no task the task claimed on that branch: the open claim,
/// or with `at`, the claim open at that time. Leaves it alone when there's none.
pub(super) fn fill_branch_task(
    conn: &Connection,
    event: &mut Event,
    at: Option<&str>,
) -> rusqlite::Result<()> {
    let Some(branch) = event.branch.as_deref().filter(|_| event.task.is_none()) else {
        return Ok(());
    };
    event.task = match at {
        None => conn
            .query_row(
                "SELECT task FROM assignments WHERE project = ?1 AND branch = ?2
                 AND ended_at IS NULL ORDER BY id DESC LIMIT 1",
                params![event.project, branch],
                |r| r.get(0),
            )
            .optional()?,
        Some(ts) => conn
            .query_row(
                "SELECT task FROM assignments WHERE project = ?1 AND branch = ?2
                 AND started_at <= ?3 AND (ended_at IS NULL OR ended_at > ?3)
                 ORDER BY id DESC LIMIT 1",
                params![event.project, branch, ts],
                |r| r.get(0),
            )
            .optional()?,
    };
    Ok(())
}

/// Inserts or updates `tasks` as a board states them (see [`SqliteStore::import_board`]);
/// `existing` is the project's tasks before. Runs in the caller's transaction.
pub(super) fn import_tasks(
    tx: &Connection,
    project: &str,
    tasks: &[crate::model::Task],
    existing: &[TaskRow],
) -> anyhow::Result<()> {
    let now = time::now();
    for t in tasks {
        let old = existing.iter().find(|r| r.task.id == t.id);
        // A stage the board changed under hived's feet is a stage change like any other: it
        // answers a pending start request, and the log shows it.
        if let Some(o) = old.filter(|o| o.task.stage != t.stage) {
            insert_event(
                tx,
                &Event {
                    id: None,
                    ts: now.clone(),
                    project: project.to_string(),
                    kind: crate::event::EventKind::TaskStage,
                    task: Some(t.id.clone()),
                    agent: None,
                    level: None,
                    session: None,
                    branch: None,
                    data: serde_json::json!({"from": o.task.stage, "to": t.stage}),
                },
            )?;
        }
        let since = match old {
            Some(o) if o.task.stage == t.stage => o.stage_since.clone(),
            _ => now.clone(),
        };
        // The board has no `blocked_from`: keep what we know if it is still blocked.
        let blocked_from = old
            .filter(|o| t.stage == Stage::Blocked && o.task.stage == Stage::Blocked)
            .and_then(|o| o.blocked_from.map(Stage::as_str));
        let blocked_reason = old
            .filter(|_| t.stage == Stage::Blocked)
            .and_then(|o| o.blocked_reason.clone());
        tx.execute(
            "INSERT INTO tasks (project, id, title, stage, depends, files, spec, done_when,
                                blocked_from, blocked_reason, stage_since, updated_at, role)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(project, id) DO UPDATE SET title = ?3, stage = ?4, depends = ?5,
               files = ?6, spec = ?7, done_when = ?8, blocked_from = ?9, blocked_reason = ?10,
               stage_since = ?11, updated_at = ?12, role = ?13",
            params![
                project,
                t.id,
                t.title,
                t.stage.as_str(),
                serde_json::to_string(&t.depends)?,
                serde_json::to_string(&t.files)?,
                t.spec,
                serde_json::to_string(&t.done_when)?,
                blocked_from,
                blocked_reason,
                since,
                now,
                t.role.map(|r| r.as_str())
            ],
        )?;
        let held = old.and_then(|o| o.task.owner.as_deref());
        if held != t.owner.as_deref() {
            tx.execute(
                "UPDATE assignments SET ended_at = ?3, end_reason = 'abandoned'
                 WHERE project = ?1 AND task = ?2 AND ended_at IS NULL",
                params![project, t.id, now],
            )?;
            if let Some(branch) = &t.owner {
                tx.execute(
                    "INSERT INTO agents (project, role, level, started_at, stopped_at)
                     VALUES (?1, ?2, 'senior', ?3, ?3)",
                    params![project, IMPORTED_ROLE, now],
                )?;
                let agent = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO assignments (project, task, agent, branch, started_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![project, t.id, agent, branch, now],
                )?;
            }
        }
    }
    Ok(())
}

fn is_stored(conn: &Connection, e: &Event) -> rusqlite::Result<bool> {
    let data = if e.data.is_null() {
        "{}".to_string()
    } else {
        e.data.to_string()
    };
    conn.query_row(
        "SELECT 1 FROM events WHERE ts = ?1 AND project = ?2 AND kind = ?3 AND task IS ?4
         AND agent IS ?5 AND level IS ?6 AND session IS ?7 AND branch IS ?8 AND data = ?9 LIMIT 1",
        params![
            e.ts,
            e.project,
            e.kind.as_str(),
            e.task,
            e.agent,
            e.level.map(Level::as_str),
            e.session,
            e.branch,
            data
        ],
        |_| Ok(()),
    )
    .optional()
    .map(|r| r.is_some())
}
