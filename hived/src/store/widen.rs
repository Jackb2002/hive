//! `widen_files`: a claimed task asks for files outside its `files`, and what a yes to the
//! question a refusal leaves does (docs/hived-contract.md#asking-for-more-files).

use super::board_edit::{files, one_line};
use super::deliveries::UNVERIFIED;
use super::tools_impl::{find, question};
use super::*;
use crate::event::EventKind;
use crate::model::Question;
use crate::tools::{AskInput, Listed, ToolResult, WidenInput, Widened, Widening, Widenings};
use serde_json::json;

/// The grants of every task that has any, oldest first: each `task.files` hived wrote itself,
/// less the globs since taken out of `files` or taken back. A glob granted twice is under its latest grant.
pub(crate) fn load_widened(conn: &Connection, project: &str) -> rusqlite::Result<Widenings> {
    let mut stmt = conn.prepare(&format!(
        "SELECT e.task, e.ts, e.data, t.files FROM events e
         JOIN tasks t ON t.project = e.project AND t.id = e.task
         WHERE e.project = ?1 AND e.kind = 'task.files'
           AND json_extract(e.data, '$.{UNVERIFIED}') IS NULL
         ORDER BY e.id DESC"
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
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for row in rows {
        let (task, ts, data, now) = row?;
        let Ok(data) = serde_json::from_str::<crate::event::FilesData>(&data) else {
            continue;
        };
        for f in data.removed {
            seen.insert((task.clone(), f));
        }
        let files: Vec<String> = data
            .added
            .into_iter()
            .filter(|f| now.contains(f) && seen.insert((task.clone(), f.clone())))
            .collect();
        if !files.is_empty() {
            out.entry(task).or_default().push(Widening {
                files,
                why: data.why,
                ts,
            });
        }
    }
    out.values_mut().for_each(|grants| grants.reverse());
    Ok(out)
}

/// `glob` as a path from the project root, `./` and doubled slashes dropped (on Windows `\\`
/// is a slash). `BadTask` for one that could name a file some other way, which the check of
/// hive's own rules wouldn't see through.
fn from_root(glob: &str) -> ToolResult<String> {
    let bad = |why: &str| {
        Err(ToolError::BadTask(format!(
            "`{glob}` isn't a plain path from the project root: {why}"
        )))
    };
    if !cfg!(windows) && glob.contains('\\') {
        return bad("it has a `\\`");
    }
    let path = glob.replace('\\', "/");
    if path.starts_with(['/', '~']) {
        return bad("it starts outside the project");
    }
    if path.contains(':') {
        return bad("it has a `:`");
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let Some(first) = parts.first() else {
        return bad("it names no file");
    };
    // Further along `$` is part of a name, as in `routes/$id.tsx`.
    if first.starts_with('$') {
        return bad("it starts with a variable");
    }
    // A folder inside braces cuts them apart here; such a glob is refused as hive's own.
    let cut = super::conveyor::folder_in_braces(&path);
    let mut dots = vec![];
    for (i, part) in parts.iter().enumerate() {
        // `..` itself is left to the check of hive's own rules, which refuses it.
        if *part != ".." && part.ends_with(['.', ' ']) {
            return bad("a name in it ends with a dot or a space");
        }
        let short = part
            .split('~')
            .skip(1)
            .any(|rest| rest.starts_with(|c: char| c.is_ascii_digit() || "*?[{".contains(c)));
        if short {
            return bad("it has a Windows short name");
        }
        // `*` and `**` take no dot entry.
        if !cut && !["*", "**"].contains(part) && part.contains(['*', '?', '[', '{']) {
            match overlap::compile(part) {
                // `.claude/{,x}/settings.json` is also `.claude/settings.json`, one folder
                // fewer than the pattern check counts.
                Some(g) if g.is_match("") => {
                    return bad("a name in it can be empty: give each path on its own");
                }
                Some(g) if !g.is_match("..") => {
                    if g.is_match(".") {
                        dots.push(i);
                    }
                }
                _ => return bad("a wildcard or brace in it can stand for `..`"),
            }
        }
    }
    // A segment that can stand for `.` may be no folder at all: what is left must not reach
    // hive's own files, whichever of them are taken that way.
    if dots.len() > 4 {
        return bad("too many of its names can stand for `.`");
    }
    for taken in 1..1usize << dots.len() {
        let rest: Vec<&str> = parts
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                !dots
                    .iter()
                    .enumerate()
                    .any(|(n, d)| d == i && taken >> n & 1 == 1)
            })
            .map(|(_, p)| *p)
            .collect();
        if rest.is_empty() || super::conveyor::never_widens(&[rest.join("/")]) {
            return bad(
                "with `.` for a wildcard or brace in it, it could be one of hive's own files",
            );
        }
    }
    Ok(parts.join("/"))
}

/// Whether only the person, the organiser or a yes may add `glob` to a claimed task: it could
/// change hive's own rules, or is written so that hive can't tell.
pub(super) fn never_for_a_builder(glob: &str) -> bool {
    from_root(glob).map_or(true, |g| super::conveyor::never_widens(&[g]))
}

/// The globs of `asked` that `has` doesn't list or cover yet, without repeats. A `..` is never
/// taken as covered: it may lead out of what covers it on paper.
pub(super) fn not_covered(has: &[String], asked: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for g in asked {
        // `[...slug]` is a name, not a way up.
        let up = g.split(['/', '\\', '{', '}', ',']).any(|p| p == "..");
        let covered = has.contains(&g) || (!up && has.iter().any(|f| overlap::covers(f, &g)));
        if !covered && !out.contains(&g) {
            out.push(g);
        }
    }
    out
}

/// Whether an answer to a widening question is a yes: the Yes option, or just `yes`.
pub(super) fn is_yes(answer: &str, task: &str) -> bool {
    let said = answer.trim().trim_end_matches(['.', '!']);
    said.eq_ignore_ascii_case("yes") || said.eq_ignore_ascii_case(&yes_option(task))
}

fn yes_option(task: &str) -> String {
    format!("Yes: add to {task}'s files")
}

/// What a question from a refused `widen_files` asked for.
pub(super) struct Asked {
    pub task: String,
    globs: Vec<String>,
    why: String,
    /// Refused as hive's own rules: the person's alone to grant.
    pub own_rules: bool,
}

/// The request behind question `id`, when it came from `widen_files`.
pub(super) fn asked(conn: &Connection, project: &str, id: &str) -> rusqlite::Result<Option<Asked>> {
    conn.query_row(
        "SELECT task, globs, globs_why, own_rules FROM questions
         WHERE project = ?1 AND id = ?2 AND globs IS NOT NULL AND task IS NOT NULL",
        params![project, id],
        |r| {
            Ok(Asked {
                task: r.get(0)?,
                globs: json_list(r.get(1)?)?,
                why: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                own_rules: r.get::<_, Option<bool>>(3)?.unwrap_or(false),
            })
        },
    )
    .optional()
}

/// The open question of `task` whose yes the person sent back and whose globs meet `globs`.
pub(super) fn sent_back(
    conn: &Connection,
    project: &str,
    task: &str,
    globs: &[String],
) -> rusqlite::Result<Option<String>> {
    let open: Vec<(String, Vec<String>)> = conn
        .prepare(&format!(
            "SELECT q.id, q.globs FROM questions q
             WHERE q.project = ?1 AND q.task = ?2 AND q.status = 'open' AND q.globs IS NOT NULL
               AND EXISTS (
                 SELECT 1 FROM events r
                 JOIN events d ON d.project = r.project AND d.id = json_extract(r.data, '$.event')
                 WHERE r.project = q.project AND r.kind = 'decision.returned'
                   AND json_extract(r.data, '$.{UNVERIFIED}') IS NULL
                   AND json_extract(d.data, '$.question') = q.id)
             ORDER BY q.raised_at, q.id"
        ))?
        .query_map(params![project, task], |r| {
            Ok((r.get(0)?, json_list(r.get(1)?)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(open
        .into_iter()
        .find(|(_, asked)| overlap::lists_overlap(asked, globs))
        .map(|(id, _)| id))
}

/// What a yes did: the globs it added to `task` (for a `task.files` event, which is the
/// caller's to send) and the line that tells the session.
pub(super) struct Yes {
    pub task: String,
    pub added: Vec<String>,
    pub why: String,
    pub note: String,
}

fn add_files(conn: &Connection, project: &str, row: &TaskRow, added: &[String]) -> ToolResult<()> {
    let mut now = row.task.files.clone();
    now.extend(added.iter().cloned());
    conn.execute(
        "UPDATE tasks SET files = ?3, updated_at = ?4 WHERE project = ?1 AND id = ?2",
        params![
            project,
            row.task.id,
            serde_json::to_string(&now).map_err(storage)?,
            time::now()
        ],
    )
    .map_err(storage)?;
    Ok(())
}

/// `row` with only `globs` as its files: what the other tasks are compared with.
fn only(row: &TaskRow, globs: &[String]) -> TaskRow {
    let mut candidate = row.clone();
    candidate.task.files = globs.to_vec();
    candidate
}

/// Under `rebase`, the tasks at work that `clashes` says to rebase against.
fn warnings(clashes: Vec<Clash>) -> Vec<Overlap> {
    clashes
        .into_iter()
        .filter(|c| !c.files.is_empty())
        .map(|c| Overlap {
            task: c.task,
            files: c.files,
        })
        .collect()
}

/// Carries out a yes to question `id`, if `widen_files` opened it. Rule 2 is checked again
/// first: while another task still has the files, nothing is added.
pub(super) fn say_yes(
    conn: &Connection,
    project: &str,
    id: &str,
    policy: &Policy,
) -> ToolResult<Option<Yes>> {
    let Some(a) = asked(conn, project, id).map_err(storage)? else {
        return Ok(None);
    };
    let rows = load_tasks(conn, project).map_err(storage)?;
    let task = a.task;
    let mut yes = Yes {
        added: vec![],
        why: a.why,
        note: String::new(),
        task: task.clone(),
    };
    let Some(row) = rows
        .iter()
        .find(|r| r.task.id == task && r.task.stage != Stage::Done)
    else {
        yes.note = format!("nothing was added: {task} is done or gone");
        return Ok(Some(yes));
    };
    let added = not_covered(&row.task.files, a.globs);
    if added.is_empty() {
        yes.note = format!("they are in {task}'s files already");
        return Ok(Some(yes));
    }
    let clashes = Running::new(&rows, policy).clashes(&only(row, &added));
    if let Some(blocked) = decide(&clashes, policy) {
        yes.note = format!(
            "nothing was added yet: {}. Ask again with widen_files once that task is out of \
             the way",
            blocked.error(&task)
        );
        return Ok(Some(yes));
    }
    add_files(conn, project, row, &added)?;
    let warned: Vec<String> = warnings(clashes).into_iter().map(|o| o.task).collect();
    let rebase = if warned.is_empty() {
        String::new()
    } else {
        format!(
            "; {} may change them too, so rebase at merge",
            warned.join(", ")
        )
    };
    yes.note = format!(
        "hive added {} to {task}'s files{rebase}",
        quoted_list(&added)
    );
    yes.added = added;
    Ok(Some(yes))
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
        let asked = asked
            .iter()
            .map(|g| from_root(g))
            .collect::<ToolResult<Vec<String>>>()?;
        let added = not_covered(&row.task.files, asked);
        if added.is_empty() {
            self.settle_widenings(tx, project, &input.id, None)?;
            return self.widened_answer(tx, project, &input.id, policy, added, vec![]);
        }

        // The person took these back: they answer first, though nothing else is in the way now.
        if let Some(id) = sent_back(tx, project, &input.id, &added).map_err(storage)? {
            let mut answer = self.widened_answer(tx, project, &input.id, policy, vec![], vec![])?;
            answer.granted = false;
            answer.refused = Some(format!(
                "the person sent back the yes to {id}, so they answer it first"
            ));
            answer.question = Some(question(tx, project, &id)?);
            return Ok(answer);
        }

        let clashes = Running::new(&rows, policy).clashes(&only(row, &added));
        let own_rules = super::conveyor::never_widens(&added);
        let (refused, overlaps) = if own_rules {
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
            (None, warnings(clashes))
        };

        if let Some(refused) = refused {
            let mut globs = added;
            globs.sort();
            let asked = Asked {
                task: input.id.clone(),
                globs,
                why,
                own_rules,
            };
            let q = self.widen_question(tx, project, &asked, &refused, claim)?;
            let mut answer =
                self.widened_answer(tx, project, &input.id, policy, vec![], overlaps)?;
            answer.granted = false;
            answer.refused = Some(refused);
            answer.question = Some(q);
            return Ok(answer);
        }

        add_files(tx, project, row, &added)?;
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
        self.settle_widenings(tx, project, &input.id, None)?;
        self.widened_answer(tx, project, &input.id, policy, added, overlaps)
    }

    /// Answers each open widening question of `task` whose globs are all in its `files` now,
    /// but `except`, so it doesn't hold up the merge.
    pub(super) fn settle_widenings(
        &self,
        tx: &Connection,
        project: &str,
        task: &str,
        except: Option<&str>,
    ) -> ToolResult<()> {
        let rows = load_tasks(tx, project).map_err(storage)?;
        let row = find(&rows, task)?;
        let open = super::tools_impl::load_questions(tx, project, true).map_err(storage)?;
        for q in open {
            if q.task.as_deref() != Some(task) || Some(q.id.as_str()) == except {
                continue;
            }
            let Some(a) = asked(tx, project, &q.id).map_err(storage)? else {
                continue;
            };
            if !not_covered(&row.task.files, a.globs.clone()).is_empty() {
                continue;
            }
            let text = format!("hive: {} now in {task}'s files", quoted_list(&a.globs));
            tx.execute(
                "UPDATE questions SET status = 'answered', answer = ?3, answered_at = ?4
                 WHERE project = ?1 AND id = ?2",
                params![project, q.id, text, time::now()],
            )
            .map_err(storage)?;
            let claims = open_claims(tx, project).map_err(storage)?;
            self.send(
                tx,
                self.event(
                    project,
                    EventKind::QuestionAnswered,
                    Some(task),
                    claims.get(task),
                    json!({"id": q.id, "text": text}),
                ),
            )?;
        }
        Ok(())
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
    fn widen_question(
        &self,
        tx: &Connection,
        project: &str,
        a: &Asked,
        refused: &str,
        claim: &Claim,
    ) -> ToolResult<Question> {
        let globs = serde_json::to_string(&a.globs).map_err(storage)?;
        let open: Option<String> = tx
            .query_row(
                "SELECT id FROM questions
                 WHERE project = ?1 AND task = ?2 AND globs = ?3 AND status = 'open'",
                params![project, a.task, globs],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(id) = open {
            return question(tx, project, &id);
        }
        let task = &a.task;
        let input = AskInput {
            question: format!(
                "Add {} to {task}'s files? Why: {}. hive refused: {refused}.",
                quoted_list(&a.globs),
                a.why.trim_end_matches('.')
            ),
            task: Some(task.clone()),
            about: None,
            // The buttons on the dashboard and panel: each line is an answer.
            context: Some(format!("- {}\n- No: {task} goes without", yes_option(task))),
        };
        let id = self.insert_question(tx, project, &input, Some(claim))?;
        tx.execute(
            "UPDATE questions SET globs = ?3, globs_why = ?4, own_rules = ?5
             WHERE project = ?1 AND id = ?2",
            params![project, id, globs, a.why, a.own_rules],
        )
        .map_err(storage)?;
        question(tx, project, &id)
    }
}
