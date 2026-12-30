//! `HiveTools` on SQLite. Every change runs in one `BEGIN IMMEDIATE` transaction with its events.

use super::records::{RecordFilter, RecordStore};
use super::*;
use crate::event::{EventKind, NeedsYouReason};
use crate::model::{Question, QuestionAbout, QuestionStatus};
use crate::tools::{
    AddTaskInput, AnswerInput, AskInput, BoardRules, ClaimTaskInput, DecideInput, Decision,
    EditTaskInput, HiveTools, ListTasksInput, Listed, MoveTaskInput, Risks, Roundup, SetRulesInput,
    TaskIdInput, TickInput, ToolResult, WidenInput, Widened, Widenings,
};
use crate::tools::{FoundRecords, RECORDS_NOTE, SearchRecordsInput};
use rusqlite::{Transaction, TransactionBehavior};
use serde_json::{Value, json};
use std::collections::BTreeMap;

impl SqliteStore {
    /// The bound project, which must be registered.
    pub(super) fn bound(&self, conn: &Connection) -> ToolResult<String> {
        let p = self.project.as_deref().ok_or(ToolError::NoProject)?;
        if !project_exists(conn, p).map_err(storage)? {
            return Err(ToolError::NoProject);
        }
        Ok(p.to_string())
    }

    /// Runs `f` in a `BEGIN IMMEDIATE` transaction on the bound project; commits on `Ok`.
    fn write<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>, &str, &Policy) -> ToolResult<T>,
    ) -> ToolResult<T> {
        self.bound_tx(TransactionBehavior::Immediate, false, f)
    }

    fn read<T>(
        &self,
        f: impl FnOnce(&Connection, &str, &Policy) -> rusqlite::Result<T>,
    ) -> ToolResult<T> {
        // A deferred transaction: one consistent snapshot for the whole read.
        self.bound_tx(
            TransactionBehavior::Deferred,
            false,
            |tx, project, policy| f(tx, project, policy).map_err(storage),
        )
    }

    /// [`in_tx`](Self::in_tx) on the bound project, with its policy.
    fn bound_tx<T>(
        &self,
        behavior: TransactionBehavior,
        plans: bool,
        f: impl FnOnce(&Transaction<'_>, &str, &Policy) -> ToolResult<T>,
    ) -> ToolResult<T> {
        let wanted = |conn: &Connection| {
            let mut wanted = vec![];
            if let Some(p) = self.project.as_deref()
                && needs_policy(conn, p, plans)?
            {
                wanted.push(p.to_string());
            }
            Ok(wanted)
        };
        self.in_tx(behavior, storage, wanted, |tx, policies| {
            let project = self.bound(tx)?;
            f(tx, &project, policies.get(&project))
        })
    }

    /// An event from this session, with the claim's agent, level and branch when there is one.
    pub(super) fn event(
        &self,
        project: &str,
        kind: EventKind,
        task: Option<&str>,
        claim: Option<&Claim>,
        data: Value,
    ) -> Event {
        let mut e = Event {
            id: None,
            ts: time::now(),
            project: project.to_string(),
            kind,
            task: task.map(String::from),
            agent: claim.map(|c| c.agent.clone()),
            level: claim.map(|c| c.level),
            session: self
                .session
                .clone()
                .or_else(|| claim.and_then(|c| c.session.clone())),
            branch: claim.map(|c| c.branch.clone()),
            data,
        };
        // An action from the dashboard or app: the person, not the claim's agent (v2).
        if let Some(actor) = &self.actor {
            (e.agent, e.level, e.session) = (Some(actor.clone()), None, None);
        }
        e
    }

    pub(super) fn send(&self, tx: &Connection, e: Event) -> ToolResult<()> {
        insert_event(tx, &e).map(|_| ()).map_err(storage)
    }

    /// The running agent row for this session and role, or a new one.
    fn agent_for(
        &self,
        tx: &Connection,
        project: &str,
        role: &str,
        level: Level,
    ) -> ToolResult<i64> {
        if let Some(session) = &self.session {
            let found: Option<i64> = tx
                .query_row(
                    "SELECT id FROM agents WHERE project = ?1 AND session = ?2 AND role = ?3
                     AND stopped_at IS NULL ORDER BY id DESC LIMIT 1",
                    params![project, session, role],
                    |r| r.get(0),
                )
                .optional()
                .map_err(storage)?;
            if let Some(id) = found {
                return Ok(id);
            }
        }
        tx.execute(
            "INSERT INTO agents (project, role, level, session, started_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![project, role, level.as_str(), self.session, time::now()],
        )
        .map_err(storage)?;
        Ok(tx.last_insert_rowid())
    }

    /// Ends the task's open assignment. An agent with no session (so no hook will stop it)
    /// stops with its last assignment.
    fn end_assignment(
        &self,
        tx: &Connection,
        project: &str,
        task: &str,
        reason: &str,
    ) -> ToolResult<()> {
        let now = time::now();
        let agent: Option<i64> = tx
            .query_row(
                "SELECT agent FROM assignments WHERE project = ?1 AND task = ?2 AND ended_at IS NULL",
                params![project, task],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        tx.execute(
            "UPDATE assignments SET ended_at = ?3, end_reason = ?4
             WHERE project = ?1 AND task = ?2 AND ended_at IS NULL",
            params![project, task, now, reason],
        )
        .map_err(storage)?;
        if let Some(agent) = agent {
            tx.execute(
                "UPDATE agents SET stopped_at = ?2 WHERE id = ?1 AND session IS NULL AND stopped_at IS NULL
                 AND NOT EXISTS (SELECT 1 FROM assignments WHERE agent = ?1 AND ended_at IS NULL)",
                params![agent, now],
            )
            .map_err(storage)?;
        }
        Ok(())
    }

    /// Sets the stage (and `stage_since`) and sends `task.stage`, plus `needs-you` when it goes there.
    #[allow(clippy::too_many_arguments)]
    fn set_stage(
        &self,
        tx: &Connection,
        project: &str,
        row: &TaskRow,
        to: Stage,
        reason: Option<&str>,
        needs: Option<NeedsYouReason>,
        claim: Option<&Claim>,
    ) -> ToolResult<()> {
        let from = row.task.stage;
        let now = time::now();
        let (blocked_from, blocked_reason) = if to == Stage::Blocked {
            (Some(from.as_str()), reason)
        } else {
            (None, None)
        };
        tx.execute(
            "UPDATE tasks SET stage = ?3, stage_since = ?4, updated_at = ?4, blocked_from = ?5, blocked_reason = ?6
             WHERE project = ?1 AND id = ?2",
            params![project, row.task.id, to.as_str(), now, blocked_from, blocked_reason],
        )
        .map_err(storage)?;
        let mut data = json!({"from": from, "to": to});
        if let Some(r) = reason {
            data["reason"] = json!(r);
        }
        let id = Some(row.task.id.as_str());
        self.send(
            tx,
            self.event(project, EventKind::TaskStage, id, claim, data),
        )?;
        if to == Stage::NeedsYou {
            let reason = needs.unwrap_or_else(|| needs_you_reason(reason, from, &row.task));
            self.send(
                tx,
                self.event(
                    project,
                    EventKind::NeedsYou,
                    id,
                    claim,
                    json!({"reason": reason}),
                ),
            )?;
        }
        Ok(())
    }

    /// Stores a new open question and sends `question.open`; the task's stage is the caller's.
    pub(super) fn insert_question(
        &self,
        tx: &Connection,
        project: &str,
        input: &AskInput,
        claim: Option<&Claim>,
    ) -> ToolResult<String> {
        let n: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(CAST(SUBSTR(id, 2) AS INTEGER)), 0) FROM questions WHERE project = ?1",
                [project],
                |r| r.get(0),
            )
            .map_err(storage)?;
        let id = format!("Q{}", n + 1);
        let about = match input.about.unwrap_or(QuestionAbout::Project) {
            QuestionAbout::Project => "project",
            QuestionAbout::Hive => "hive",
        };
        tx.execute(
            "INSERT INTO questions (project, id, text, task, about, context, raised_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                project,
                id,
                input.question,
                input.task,
                about,
                input.context,
                time::now()
            ],
        )
        .map_err(storage)?;
        self.send(
            tx,
            self.event(
                project,
                EventKind::QuestionOpen,
                input.task.as_deref(),
                claim,
                self.mark_worktree(json!({"id": id, "text": input.question})),
            ),
        )?;
        Ok(id)
    }

    pub(super) fn view(
        &self,
        tx: &Connection,
        project: &str,
        id: &str,
        policy: &Policy,
    ) -> ToolResult<TaskView> {
        task_view(tx, project, id, policy)
            .map_err(storage)?
            .ok_or_else(|| ToolError::UnknownTask(id.to_string()))
    }
}

pub(super) fn find<'a>(rows: &'a [TaskRow], id: &str) -> ToolResult<&'a TaskRow> {
    rows.iter()
        .find(|r| r.task.id == id)
        .ok_or_else(|| ToolError::UnknownTask(id.to_string()))
}

/// Why a task moved to `needs-you`: the move's reason when it starts with one of the names
/// (`merge`, `decision: pick a crate`…), else from where it came: unticked manual items →
/// `manual-check`, from `verifying` → `gate-exhausted`, from `review` → `merge`, else `decision`.
pub(crate) fn needs_you_reason(reason: Option<&str>, from: Stage, task: &Task) -> NeedsYouReason {
    let named = reason
        .and_then(|r| {
            r.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .next()
        })
        .and_then(|w| serde_json::from_value(json!(w.to_ascii_lowercase())).ok());
    named.unwrap_or(if task.manual_open() > 0 {
        NeedsYouReason::ManualCheck
    } else {
        match from {
            Stage::Verifying => NeedsYouReason::GateExhausted,
            Stage::Review => NeedsYouReason::Merge,
            _ => NeedsYouReason::Decision,
        }
    })
}

pub(crate) fn load_questions(
    conn: &Connection,
    project: &str,
    open_only: bool,
) -> rusqlite::Result<Vec<Question>> {
    let mut stmt = conn.prepare(
        "SELECT id, text, task, about, context, status, answer, raised_at, answered_at
         FROM questions WHERE project = ?1 AND (?2 = 0 OR status = 'open')",
    )?;
    let mut qs = stmt
        .query_map(params![project, open_only], |r| {
            let about: String = r.get(3)?;
            let status: String = r.get(5)?;
            Ok(Question {
                id: r.get(0)?,
                text: r.get(1)?,
                task: r.get(2)?,
                about: if about == "hive" {
                    QuestionAbout::Hive
                } else {
                    QuestionAbout::Project
                },
                context: r.get(4)?,
                status: if status == "answered" {
                    QuestionStatus::Answered
                } else {
                    QuestionStatus::Open
                },
                answer: r.get(6)?,
                raised_at: r.get(7)?,
                answered_at: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    qs.sort_by_key(|q| {
        let n = q.id.strip_prefix('Q').and_then(|d| d.parse::<u64>().ok());
        (n.unwrap_or(u64::MAX), q.id.clone())
    });
    Ok(qs)
}

pub(super) fn question(conn: &Connection, project: &str, id: &str) -> ToolResult<Question> {
    load_questions(conn, project, false)
        .map_err(storage)?
        .into_iter()
        .find(|q| q.id == id)
        .ok_or_else(|| ToolError::UnknownQuestion(id.to_string()))
}

impl HiveTools for SqliteStore {
    fn list_tasks(&self, input: ListTasksInput) -> ToolResult<Vec<TaskView>> {
        let all = self.read(task_views)?;
        Ok(match input.stage {
            Some(s) => all.into_iter().filter(|v| v.task.stage == s).collect(),
            None => all,
        })
    }

    fn next_ready(&self) -> ToolResult<Vec<TaskView>> {
        Ok(self
            .read(task_views)?
            .into_iter()
            .filter(|v| v.ready)
            .collect())
    }

    fn claim_task(&self, input: ClaimTaskInput) -> ToolResult<TaskView> {
        Ok(self.claim_listed(input)?.view)
    }

    /// The claim and its warning from one transaction.
    fn claim_listed(&self, input: ClaimTaskInput) -> ToolResult<Listed> {
        self.write(|tx, project, policy| {
            let rows = load_tasks(tx, project).map_err(storage)?;
            let row = find(&rows, &input.id)?;
            if let Some(branch) = &row.task.owner {
                return Err(ToolError::AlreadyClaimed {
                    id: input.id.clone(),
                    branch: branch.clone(),
                });
            }
            let waiting = waiting_on(row, &rows);
            if row.task.stage != Stage::Planned || !waiting.is_empty() {
                return Err(ToolError::NotReady {
                    id: input.id.clone(),
                    stage: row.task.stage,
                    waiting_on: waiting,
                });
            }
            if let Some(b) = Running::new(&rows, policy).blocked(row) {
                return Err(b.error(&input.id));
            }
            let agent = self.agent_for(tx, project, &input.agent, input.level)?;
            let now = time::now();
            let inserted = tx.execute(
                "INSERT INTO assignments (project, task, agent, session, branch, started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![project, input.id, agent, self.session, input.branch, now],
            );
            if let Err(e) = inserted {
                // The unique open-assignment index: only reachable if the lock above were bypassed.
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                    return Err(ToolError::AlreadyClaimed {
                        id: input.id.clone(),
                        branch: "another session".into(),
                    });
                }
                return Err(storage(e));
            }
            let claim = Claim {
                agent: input.agent.clone(),
                level: input.level,
                branch: input.branch.clone(),
                session: self.session.clone(),
                since: now,
            };
            self.send(
                tx,
                self.event(
                    project,
                    EventKind::TaskClaim,
                    Some(&input.id),
                    Some(&claim),
                    json!({}),
                ),
            )?;
            self.set_stage(tx, project, row, Stage::Building, None, None, Some(&claim))?;
            let view = self.view(tx, project, &input.id, policy)?;
            let mut overlaps =
                super::overlaps(tx, project, policy, Some(&input.id)).map_err(storage)?;
            let risks = load_risks(tx, project).map_err(storage)?;
            let mut widened = super::widen::load_widened(tx, project).map_err(storage)?;
            Ok(Listed::new(view, &mut overlaps)
                .with_widened(&mut widened)
                .with_risk(&risks))
        })
    }

    fn move_task(&self, input: MoveTaskInput) -> ToolResult<TaskView> {
        self.write(|tx, project, policy| {
            let rows = load_tasks(tx, project).map_err(storage)?;
            let row = find(&rows, &input.id)?;
            let (from, to) = (row.task.stage, input.to);
            let bad = || ToolError::BadMove {
                id: input.id.clone(),
                from,
                to,
            };
            let allowed = match (from, to) {
                // Unblocking returns to where it was blocked from; an imported block (unknown
                // origin) may only go back to `planned`.
                (Stage::Blocked, _) => {
                    to != Stage::Blocked
                        && Stage::can_unblock_to(row.blocked_from.unwrap_or(Stage::Planned), to)
                }
                // Building needs a claim: use `claim_task`.
                (Stage::Planned, Stage::Building) => false,
                _ => from.can_move_to(to),
            };
            if !allowed {
                return Err(bad());
            }
            let claims = open_claims(tx, project).map_err(storage)?;
            let claim = claims.get(&input.id);
            self.set_stage(tx, project, row, to, input.reason.as_deref(), None, claim)?;
            match to {
                Stage::Done => self.end_assignment(tx, project, &input.id, "done")?,
                // `building → planned` is a release (docs/hived-contract.md#stage-moves).
                Stage::Planned if from == Stage::Building && claim.is_some() => {
                    self.end_assignment(tx, project, &input.id, "released")?;
                    self.send(
                        tx,
                        self.event(
                            project,
                            EventKind::TaskRelease,
                            Some(&input.id),
                            claim,
                            json!({}),
                        ),
                    )?;
                }
                _ => {}
            }
            self.view(tx, project, &input.id, policy)
        })
    }

    fn release_task(&self, input: TaskIdInput) -> ToolResult<TaskView> {
        self.write(|tx, project, policy| {
            let rows = load_tasks(tx, project).map_err(storage)?;
            let row = find(&rows, &input.id)?;
            let claims = open_claims(tx, project).map_err(storage)?;
            let claim = claims.get(&input.id).ok_or_else(|| ToolError::NotClaimed {
                id: input.id.clone(),
            })?;
            self.end_assignment(tx, project, &input.id, "released")?;
            self.send(
                tx,
                self.event(project, EventKind::TaskRelease, Some(&input.id), Some(claim), json!({})),
            )?;
            match (row.task.stage, row.blocked_from) {
                (Stage::Building, _) => {
                    self.set_stage(tx, project, row, Stage::Planned, None, None, Some(claim))?;
                }
                // Blocked while building: unblocking will find it unclaimed, so back to planned.
                (Stage::Blocked, Some(Stage::Building)) => {
                    tx.execute(
                        "UPDATE tasks SET blocked_from = 'planned', updated_at = ?3 WHERE project = ?1 AND id = ?2",
                        params![project, input.id, time::now()],
                    )
                    .map_err(storage)?;
                }
                _ => {}
            }
            self.view(tx, project, &input.id, policy)
        })
    }

    fn tick(&self, input: TickInput) -> ToolResult<TaskView> {
        self.write(|tx, project, policy| {
            let rows = load_tasks(tx, project).map_err(storage)?;
            let row = find(&rows, &input.id)?;
            let mut items = row.task.done_when.clone();
            let count = items.len();
            let item = (input.item as usize)
                .checked_sub(1)
                .and_then(|i| items.get_mut(i))
                .ok_or_else(|| ToolError::UnknownItem {
                    id: input.id.clone(),
                    item: input.item,
                    count,
                })?;
            item.done = input.done;
            let text = item.text.clone();
            let done_when = serde_json::to_string(&items).map_err(storage)?;
            tx.execute(
                "UPDATE tasks SET done_when = ?3, updated_at = ?4 WHERE project = ?1 AND id = ?2",
                params![project, input.id, done_when, time::now()],
            )
            .map_err(storage)?;
            let claims = open_claims(tx, project).map_err(storage)?;
            self.send(
                tx,
                self.event(
                    project,
                    EventKind::TaskTick,
                    Some(&input.id),
                    claims.get(&input.id),
                    self.mark_worktree(
                        json!({"item": input.item, "text": text, "done": input.done}),
                    ),
                ),
            )?;
            self.view(tx, project, &input.id, policy)
        })
    }

    fn ask(&self, input: AskInput) -> ToolResult<Question> {
        self.write(|tx, project, _| {
            let rows = load_tasks(tx, project).map_err(storage)?;
            let row = input.task.as_deref().map(|t| find(&rows, t)).transpose()?;
            let claims = open_claims(tx, project).map_err(storage)?;
            let claim = input.task.as_deref().and_then(|t| claims.get(t));
            let id = self.insert_question(tx, project, &input, claim)?;
            if let Some(row) = row
                && !matches!(row.task.stage, Stage::Spec | Stage::NeedsYou | Stage::Done)
            {
                let reason = format!("answer {id}");
                self.set_stage(
                    tx,
                    project,
                    row,
                    Stage::NeedsYou,
                    Some(&reason),
                    Some(NeedsYouReason::Answer),
                    claim,
                )?;
            }
            question(tx, project, &id)
        })
    }

    fn answer(&self, input: AnswerInput) -> ToolResult<Question> {
        self.write(|tx, project, policy| {
            let q = question(tx, project, &input.id)?;
            if q.status == QuestionStatus::Answered {
                return Err(ToolError::AlreadyAnswered(input.id.clone()));
            }
            let claims = open_claims(tx, project).map_err(storage)?;
            let claim = q.task.as_deref().and_then(|t| claims.get(t));
            let mut text = input.text.clone();
            // The person's yes to a request for more files adds them; a session's answer never
            // does, since a child could answer its own question.
            if self.actor.is_some()
                && let Some(t) = &q.task
                && super::widen::is_yes(&input.text, t)
                && let Some(yes) = super::widen::say_yes(tx, project, &input.id, policy)?
            {
                if !yes.added.is_empty() {
                    let data = json!({"added": yes.added, "why": yes.why});
                    self.send(
                        tx,
                        self.event(project, EventKind::TaskFiles, Some(&yes.task), claim, data),
                    )?;
                    self.settle_widenings(tx, project, &yes.task, Some(&input.id))?;
                }
                text = format!("{} ({})", text.trim(), yes.note);
            }
            tx.execute(
                "UPDATE questions SET status = 'answered', answer = ?3, answered_at = ?4
                 WHERE project = ?1 AND id = ?2",
                params![project, input.id, text, time::now()],
            )
            .map_err(storage)?;
            self.send(
                tx,
                self.event(
                    project,
                    EventKind::QuestionAnswered,
                    q.task.as_deref(),
                    claim,
                    json!({"id": input.id, "text": text}),
                ),
            )?;
            question(tx, project, &input.id)
        })
    }

    fn overlaps(&self) -> ToolResult<Overlaps> {
        self.read(|tx, project, policy| super::overlaps(tx, project, policy, None))
    }

    fn risks(&self) -> ToolResult<Risks> {
        self.read(|tx, project, _| load_risks(tx, project))
    }

    fn widened(&self) -> ToolResult<Widenings> {
        self.read(|tx, project, _| super::widen::load_widened(tx, project))
    }

    fn widen_files(&self, input: WidenInput) -> ToolResult<Widened> {
        self.write(|tx, project, policy| self.widen_files_in(tx, project, input, policy))
    }

    fn decide(&self, input: DecideInput) -> ToolResult<Decision> {
        self.decide_as_organiser(input)
    }

    fn roundup(&self) -> ToolResult<Roundup> {
        self.bound_tx(
            TransactionBehavior::Deferred,
            true,
            |conn, project, policy| {
                let views = task_views(conn, project, policy).map_err(storage)?;
                let open_questions = load_questions(conn, project, true).map_err(storage)?;
                let needs = state::needs_you(conn, project, &views, &open_questions, policy)
                    .map_err(storage)?;
                let mut counts: BTreeMap<Stage, usize> =
                    Stage::ALL.iter().map(|s| (*s, 0)).collect();
                for v in &views {
                    *counts.entry(v.task.stage).or_default() += 1;
                }
                let ready: Vec<String> = views
                    .iter()
                    .filter(|v| v.ready)
                    .map(|v| v.task.id.clone())
                    .collect();
                let next_step = next_step(&views, &needs, &ready);
                Ok(Roundup {
                    counts,
                    ready,
                    open_questions,
                    next_step,
                })
            },
        )
    }

    fn add_task(&self, input: AddTaskInput) -> ToolResult<TaskView> {
        self.write(|tx, project, policy| self.add_task_in(tx, project, input, policy))
    }

    fn edit_task(&self, input: EditTaskInput) -> ToolResult<TaskView> {
        self.edit_task_risk(input, None, None)
    }

    fn edit_task_risk(
        &self,
        input: EditTaskInput,
        risk: Option<Option<Risk>>,
        reason: Option<String>,
    ) -> ToolResult<TaskView> {
        self.write(|tx, project, policy| {
            self.edit_task_in(tx, project, input, (risk, reason), policy)
        })
    }

    fn remove_task(&self, input: TaskIdInput) -> ToolResult<TaskView> {
        self.write(|tx, project, policy| self.remove_task_in(tx, project, input, policy))
    }

    fn get_rules(&self) -> ToolResult<BoardRules> {
        self.read(|conn, project, _| super::board_edit::load_rules(conn, project))
    }

    fn set_rules(&self, input: SetRulesInput) -> ToolResult<BoardRules> {
        self.write(|tx, project, _| self.set_rules_in(tx, project, input))
    }

    fn search_records(&self, input: SearchRecordsInput) -> ToolResult<FoundRecords> {
        // This session's project only.
        let project = self.bound(&self.lock())?;
        let found = RecordStore::find_records(
            self,
            &RecordFilter {
                project: Some(project),
                task: input.task,
                kind: input.kind.map(|k| k.as_str().to_string()),
                words: input.words,
                limit: Some(input.limit.unwrap_or(5).clamp(1, 10)),
            },
        )
        .map_err(storage)?;
        Ok(FoundRecords {
            note: RECORDS_NOTE,
            records: found.records,
        })
    }
}

fn ready_step(views: &[TaskView], id: &str) -> String {
    let title = views
        .iter()
        .find(|v| v.task.id == id)
        .map(|v| v.task.title.as_str())
        .unwrap_or("");
    format!("Claim {id} ({title}): it is ready.")
}

/// One sentence: what a person (or the lead) should do next.
fn next_step(views: &[TaskView], needs: &[crate::http::NeedsYouItem], ready: &[String]) -> String {
    // Work that can start now comes before plans waiting for approval (tasks in `spec`).
    let plan = |n: &&crate::http::NeedsYouItem| {
        n.reason == NeedsYouReason::Decision
            && n.task.as_deref().is_some_and(|t| {
                views
                    .iter()
                    .any(|v| v.task.id == t && v.task.stage == Stage::Spec)
            })
    };
    let first = needs.iter().find(|n| !plan(n));
    if first.is_none()
        && let Some(id) = ready.first()
    {
        return ready_step(views, id);
    }
    if let Some(n) = first.or(needs.first()) {
        let what = match (&n.task, &n.question) {
            (Some(t), _) => t.clone(),
            (None, Some(q)) => q.clone(),
            (None, None) => "Something".into(),
        };
        return format!("{what} needs you: {}.", n.detail);
    }
    if let Some(id) = ready.first() {
        return ready_step(views, id);
    }
    let busy: Vec<&str> = views
        .iter()
        .filter(|v| IN_PROGRESS.contains(&v.task.stage))
        .map(|v| v.task.id.as_str())
        .collect();
    if !busy.is_empty() {
        return format!("Wait for {} in progress.", busy.join(", "));
    }
    if views.is_empty() {
        return "Plan the first tasks: the board is empty.".into();
    }
    if views.iter().all(|v| v.task.stage == Stage::Done) {
        return "Everything is done: plan the next tasks.".into();
    }
    if let Some(b) = views.iter().find(|v| v.task.stage == Stage::Blocked) {
        let why = b.blocked_reason.as_deref().unwrap_or("no reason given");
        return format!("Unblock {} ({why}).", b.task.id);
    }
    "Move the next task forward: nothing is ready or in progress.".into()
}
