//! `widen_files`: a claimed task asks for files outside its `files`
//! (docs/hived-contract.md#asking-for-more-files).

use super::board_edit::{files, one_line};
use super::deliveries::UNVERIFIED;
use super::tools_impl::{find, question};
use super::*;
use crate::event::EventKind;
use crate::model::{Question, QuestionStatus};
use crate::tools::{AskInput, Listed, ToolResult, WidenInput, Widened, Widening, Widenings};
use serde_json::json;

/// The grants of every task that has any, oldest first: each `task.files` hived wrote itself,
/// less the globs since taken out of `files`.
pub(crate) fn load_widened(conn: &Connection, project: &str) -> rusqlite::Result<Widenings> {
    let mut stmt = conn.prepare(&format!(
        "SELECT e.task, e.ts, e.data, t.files FROM events e
         JOIN tasks t ON t.project = e.project AND t.id = e.task
         WHERE e.project = ?1 AND e.kind = 'task.files'
           AND json_extract(e.data, '$.{UNVERIFIED}') IS NULL
         ORDER BY e.id"
    ))?;
    let rows = stmt.query_map([project], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            json_list::<String>(r.get(3)?)?,
        ))
    })?;
    let mut out = Widenings::new();
    for row in rows {
        let (task, ts, data, now) = row?;
        let Ok(data) = serde_json::from_str::<crate::event::FilesData>(&data) else {
            continue;
        };
        let files: Vec<String> = data.added.into_iter().filter(|f| now.contains(f)).collect();
        if !files.is_empty() {
            out.entry(task).or_default().push(Widening {
                files,
                why: data.why,
                ts,
            });
        }
    }
    Ok(out)
}

/// The globs of `asked` that `has` doesn't cover yet, without repeats. A `..` is never taken
/// as covered: it may lead out of what covers it on paper.
fn not_covered(has: &[String], asked: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for g in asked {
        let covered = !g.contains("..") && has.iter().any(|f| overlap::covers(f, &g));
        if !covered && !out.contains(&g) {
            out.push(g);
        }
    }
    out
}

/// `a`, `b`.
fn quoted_list(globs: &[String]) -> String {
    let each: Vec<String> = globs.iter().map(|g| format!("`{g}`")).collect();
    each.join(", ")
}

/// The tasks that stop `candidate` (the task with only the new globs as its `files`) running
/// beside them, as `claim_task` would decide, each with what it has in the way.
fn in_the_way(clashes: &[Clash], policy: &Policy) -> Vec<Overlap> {
    clashes
        .iter()
        .filter_map(|c| {
            let mut files = if policy.rebase {
                vec![]
            } else {
                c.files.clone()
            };
            for s in &c.serial {
                if !files.contains(s) {
                    files.push(s.clone());
                }
            }
            (!files.is_empty()).then(|| Overlap {
                task: c.task.clone(),
                files,
            })
        })
        .collect()
}

impl SqliteStore {
    pub(super) fn widen_files_in(
        &self,
        tx: &Transaction<'_>,
        project: &str,
        input: WidenInput,
        policy: &Policy,
    ) -> ToolResult<Widened> {
        let rows = load_tasks(tx, project).map_err(storage)?;
        let row = find(&rows, &input.id)?;
        let claims = open_claims(tx, project).map_err(storage)?;
        let claim = claims.get(&input.id).ok_or_else(|| ToolError::NotClaimed {
            id: input.id.clone(),
        })?;
        if claim.session != self.session {
            return Err(ToolError::BadTask(format!(
                "only the session holding {}'s claim may ask for more files",
                input.id
            )));
        }
        let asked = files(&input.globs)?;
        if asked.is_empty() {
            return Err(ToolError::BadTask("`globs` is empty".into()));
        }
        let why = one_line(&input.why, "`why`")?;
        let added = not_covered(&row.task.files, asked);
        if added.is_empty() {
            return self.widened_answer(tx, project, &input.id, policy, added, vec![]);
        }

        let mut candidate = row.clone();
        candidate.task.files = added.clone();
        let clashes = Running::new(&rows, policy).clashes(&candidate);
        let (refused, overlaps) = if super::conveyor::never_widens(&added) {
            let why = format!(
                "{} could change hive's own rules, permissions or gate scripts, which hive \
                 never grants itself",
                quoted_list(&added)
            );
            (Some(why), vec![])
        } else if let Some(blocked) = decide(&clashes, policy) {
            (
                Some(blocked.error(&input.id).to_string()),
                in_the_way(&clashes, policy),
            )
        } else {
            // Under `rebase`, what to rebase against.
            let warned = clashes
                .into_iter()
                .filter(|c| !c.files.is_empty())
                .map(|c| Overlap {
                    task: c.task,
                    files: c.files,
                })
                .collect();
            (None, warned)
        };

        if let Some(refused) = refused {
            let q = self.widen_question(tx, project, &input.id, &added, &why, &refused, claim)?;
            let mut answer =
                self.widened_answer(tx, project, &input.id, policy, vec![], overlaps)?;
            answer.granted = false;
            answer.refused = Some(refused);
            answer.question = Some(q);
            return Ok(answer);
        }

        let mut now = row.task.files.clone();
        now.extend(added.iter().cloned());
        tx.execute(
            "UPDATE tasks SET files = ?3, updated_at = ?4 WHERE project = ?1 AND id = ?2",
            params![
                project,
                input.id,
                serde_json::to_string(&now).map_err(storage)?,
                time::now()
            ],
        )
        .map_err(storage)?;
        self.send(
            tx,
            self.event(
                project,
                EventKind::TaskFiles,
                Some(&input.id),
                Some(claim),
                json!({"added": added, "why": why}),
            ),
        )?;
        self.widened_answer(tx, project, &input.id, policy, added, overlaps)
    }

    /// A granted answer, with the task as it now is.
    fn widened_answer(
        &self,
        tx: &Connection,
        project: &str,
        id: &str,
        policy: &Policy,
        added: Vec<String>,
        overlaps: Vec<Overlap>,
    ) -> ToolResult<Widened> {
        let view = self.view(tx, project, id, policy)?;
        let mut warned = super::overlaps(tx, project, policy, Some(id)).map_err(storage)?;
        let mut widened = load_widened(tx, project).map_err(storage)?;
        let risks = load_risks(tx, project).map_err(storage)?;
        Ok(Widened {
            granted: true,
            task: Listed::new(view, &mut warned)
                .with_widened(&mut widened)
                .with_risk(&risks),
            added,
            overlaps,
            refused: None,
            question: None,
        })
    }

    /// The question a refusal leaves for the organiser; the one already open when the task has
    /// asked for these globs before. The task's stage stays, so its session goes on.
    #[allow(clippy::too_many_arguments)]
    fn widen_question(
        &self,
        tx: &Connection,
        project: &str,
        task: &str,
        globs: &[String],
        why: &str,
        refused: &str,
        claim: &Claim,
    ) -> ToolResult<Question> {
        let mut sorted = globs.to_vec();
        sorted.sort();
        let asks = format!("Add {} to {task}'s files? ", quoted_list(&sorted));
        let open = super::tools_impl::load_questions(tx, project, true)
            .map_err(storage)?
            .into_iter()
            .find(|q| {
                q.status == QuestionStatus::Open
                    && q.task.as_deref() == Some(task)
                    && q.text.starts_with(&asks)
            });
        if let Some(q) = open {
            return Ok(q);
        }
        let why = why.trim_end_matches('.');
        let input = AskInput {
            question: format!("{asks}Why: {why}. hive refused: {refused}."),
            task: Some(task.to_string()),
            about: None,
            // The buttons on the dashboard and panel: each line is an answer.
            context: Some(format!(
                "- Yes: add to {task}'s files\n- No: {task} goes without"
            )),
        };
        let id = self.insert_question(tx, project, &input, Some(claim))?;
        question(tx, project, &id)
    }
}
