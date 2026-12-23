//! The board lives in hived (T24, docs/hived-contract.md#the-board-lives-in-hived-t24):
//! adding, editing and removing tasks, the board's rules, the one-time import of a project's
//! old `.hive/board.md`, and the Markdown export.

use super::import::import_tasks;
use super::*;
use crate::board::{self, Board, Extras};
use crate::event::EventKind;
use crate::model::{AlwaysAsk, Risk, Task};
use crate::tools::{
    AddTaskInput, BoardRules, EditTaskInput, SetRulesInput, TaskIdInput, ToolResult,
};
use rusqlite::{Transaction, TransactionBehavior};
use serde_json::json;
use std::path::PathBuf;

/// Stages a new task may start in.
const ADDABLE: [Stage; 3] = [Stage::Backlog, Stage::Spec, Stage::Planned];
/// Stages a task may be removed from (and it must be unclaimed).
const REMOVABLE: [Stage; 5] = [
    Stage::Backlog,
    Stage::Spec,
    Stage::Planned,
    Stage::Blocked,
    Stage::Done,
];

/// A task's risk columns.
#[derive(PartialEq)]
struct Rated {
    risk: Option<Risk>,
    reason: Option<String>,
    person: Option<Risk>,
    asks: Option<AlwaysAsk>,
}

/// A `risk_reason`: trimmed, one line, blank meaning none.
fn risk_reason(text: Option<&str>) -> ToolResult<Option<String>> {
    let Some(t) = text.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if t.contains(BREAKS) {
        return Err(ToolError::BadTask("`risk_reason` must be one line".into()));
    }
    Ok(Some(t.to_string()))
}

/// What [`SqliteStore::import_board_once`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoardImport {
    /// Tasks the file had that hived didn't: added as the file states them.
    pub added: Vec<String>,
    /// Tasks hived already had: left exactly as they are.
    pub kept: Vec<String>,
    /// The file's rules and intro were taken (hived had none).
    pub rules: bool,
    /// Tasks the file had that were removed in hived since (their number is at or below the
    /// board's last id): left out, so a file that comes back can't bring them back.
    pub skipped: Vec<String>,
    /// Where the file was renamed to; `None` if another process got there first.
    pub renamed_to: Option<PathBuf>,
    /// The import committed but the rename failed: the file is still there, and the next
    /// start imports nothing twice.
    pub rename_error: Option<String>,
}

/// `T12` → 12.
fn number(id: &str) -> Option<i64> {
    id.strip_prefix('T')?.parse().ok()
}

pub(crate) fn load_rules(conn: &Connection, project: &str) -> rusqlite::Result<BoardRules> {
    Ok(conn
        .query_row(
            "SELECT intro, rules FROM boards WHERE project = ?1",
            [project],
            |r| {
                Ok(BoardRules {
                    intro: r.get(0)?,
                    rules: json_list(r.get(1)?)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

fn last_id(conn: &Connection, project: &str) -> rusqlite::Result<i64> {
    Ok(conn
        .query_row(
            "SELECT last_id FROM boards WHERE project = ?1",
            [project],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

/// Makes sure the project has a `boards` row.
fn ensure_board(conn: &Connection, project: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO boards (project, updated_at) VALUES (?1, ?2) ON CONFLICT(project) DO NOTHING",
        params![project, time::now()],
    )?;
    Ok(())
}

/// Raises `last_id` to at least `n`.
fn note_id(conn: &Connection, project: &str, n: i64) -> rusqlite::Result<()> {
    ensure_board(conn, project)?;
    conn.execute(
        "UPDATE boards SET last_id = MAX(last_id, ?2) WHERE project = ?1",
        params![project, n],
    )?;
    Ok(())
}

fn store_rules(conn: &Connection, project: &str, r: &BoardRules) -> anyhow::Result<()> {
    ensure_board(conn, project)?;
    conn.execute(
        "UPDATE boards SET intro = ?2, rules = ?3, updated_at = ?4 WHERE project = ?1",
        params![
            project,
            r.intro,
            serde_json::to_string(&r.rules)?,
            time::now()
        ],
    )?;
    Ok(())
}

/// One trimmed, non-empty line, else `BadTask` naming `what`.
pub(super) fn one_line(text: &str, what: &str) -> ToolResult<String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(ToolError::BadTask(format!("{what} is empty")));
    }
    if t.contains(BREAKS) {
        return Err(ToolError::BadTask(format!(
            "{what} must be one line: `{}`",
            t.split(BREAKS).next().unwrap_or_default()
        )));
    }
    Ok(t.to_string())
}

fn title(text: &str) -> ToolResult<String> {
    if text.trim().is_empty() {
        return Err(ToolError::BadTask("a task needs a title".into()));
    }
    one_line(text, "the title")
}

/// Trimmed lines, blank ones dropped, each checked to be one line.
fn lines(items: &[String], what: &str) -> ToolResult<Vec<String>> {
    items
        .iter()
        .filter(|s| !s.trim().is_empty())
        .map(|s| one_line(s, what))
        .collect()
}

/// `depends` trimmed and without repeats; each must be on the board, not `id` itself, and
/// together they may not make a cycle through `id`.
fn check_depends(
    rows: &[TaskRow],
    id: Option<&str>,
    depends: &[String],
) -> ToolResult<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for d in depends.iter().map(|d| d.trim()).filter(|d| !d.is_empty()) {
        if Some(d) == id {
            return Err(ToolError::BadTask(format!("{d} can't depend on itself")));
        }
        if !rows.iter().any(|r| r.task.id == d) {
            return Err(ToolError::BadTask(format!(
                "depends on {d}, which isn't on the board"
            )));
        }
        if !out.iter().any(|o| o == d) {
            out.push(d.to_string());
        }
    }
    if let Some(id) = id {
        let mut graph: HashMap<&str, &[String]> = rows
            .iter()
            .map(|r| (r.task.id.as_str(), r.task.depends.as_slice()))
            .collect();
        graph.insert(id, &out);
        let mut seen = HashSet::new();
        let mut stack: Vec<&str> = out.iter().map(String::as_str).collect();
        while let Some(t) = stack.pop() {
            if t == id {
                return Err(ToolError::BadTask(format!(
                    "those depends make a cycle: {id} would wait on itself"
                )));
            }
            if seen.insert(t) {
                stack.extend(
                    graph
                        .get(t)
                        .into_iter()
                        .flat_map(|d| d.iter().map(String::as_str)),
                );
            }
        }
    }
    Ok(out)
}

/// A spec link: one line, may be empty.
fn spec(text: &str) -> ToolResult<String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(String::new());
    }
    one_line(t, "the spec")
}

/// The longest `files` pattern taken; longer ones already stored still load.
const FILES_PATTERN_MAX: usize = 4096;

/// `files` patterns: trimmed, blank ones dropped, each one line with no comma outside `{…}`
/// (the export writes them as a comma list: docs/board-format.md).
pub(super) fn files(items: &[String]) -> ToolResult<Vec<String>> {
    let out = lines(items, "a files pattern")?;
    // The overlap check recurses over a pattern's folders, so its length is bounded.
    if out.iter().any(|f| f.chars().count() > FILES_PATTERN_MAX) {
        return Err(ToolError::BadTask(format!(
            "a files pattern is at most {FILES_PATTERN_MAX} characters"
        )));
    }
    if let Some(f) = out.iter().find(|f| !braces_balance(f)) {
        return Err(ToolError::BadTask(format!(
            "a files pattern has a `{{` without its `}}`: `{f}`"
        )));
    }
    if let Some(f) = out.iter().find(|f| board::list(f).len() != 1) {
        return Err(ToolError::BadTask(format!(
            "a files pattern can't have a comma outside braces: `{f}`"
        )));
    }
    Ok(out)
}

/// Every `{` closed by a later `}` and no stray `}`.
fn braces_balance(pattern: &str) -> bool {
    let mut depth = 0i32;
    for c in pattern.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

/// The intro: trimmed; no line in it may read as a board heading (`# Board:`, `## Rules`,
/// `## T<n>: …`), or the export would turn it into one.
fn intro(text: &str) -> ToolResult<String> {
    let t = text.trim();
    for line in t.lines().map(str::trim_end) {
        let heading = line.starts_with("# Board:")
            || line.strip_prefix("## ").is_some_and(|h| {
                let h = h.trim();
                h == "Rules" || board::task_heading(h).is_some()
            });
        if heading {
            return Err(ToolError::BadTask(format!(
                "the intro can't have a board heading in it: `{line}`"
            )));
        }
    }
    Ok(t.to_string())
}

/// New done-when items, each keeping the tick of an old item with the same text (each old
/// item lends its tick once). While the task is claimed its worker ticks by position, so every
/// old item kept must stay where it was.
fn new_done_when(old: &[CheckItem], items: &[String], claimed: bool) -> ToolResult<Vec<CheckItem>> {
    let texts = lines(items, "a done-when item")?;
    let mut used = vec![false; old.len()];
    let mut out = Vec::with_capacity(texts.len());
    for t in texts {
        let found = (0..old.len()).find(|&i| !used[i] && old[i].text == t);
        if let Some(i) = found {
            used[i] = true;
        }
        let ticked = found.is_some_and(|i| old[i].done);
        out.push(CheckItem::new(t, ticked));
    }
    if claimed {
        for (i, o) in old.iter().enumerate() {
            if out.get(i).is_some_and(|n| n.text == o.text) {
                continue;
            }
            return Err(ToolError::BadTask(format!(
                "the task is claimed and its worker ticks items by number: keep item {} \
                 (`{}`) where it is, and add new items after the last",
                i + 1,
                o.text
            )));
        }
    }
    Ok(out)
}

impl SqliteStore {
    pub(super) fn add_task_in(
        &self,
        tx: &Transaction<'_>,
        project: &str,
        input: AddTaskInput,
        policy: &Policy,
    ) -> ToolResult<TaskView> {
        let rows = load_tasks(tx, project).map_err(storage)?;
        let title = title(&input.title)?;
        let stage = input.stage.unwrap_or(Stage::Planned);
        if !ADDABLE.contains(&stage) {
            return Err(ToolError::BadTask(format!(
                "a new task starts in backlog, spec or planned, not `{stage}`"
            )));
        }
        let person = self.actor.is_some();
        let child =
            !person && (self.worktree || self.holds_a_claim(tx, project).map_err(storage)?);
        if child && input.risk.is_some_and(|r| r != Risk::High) {
            return Err(ToolError::BadTask(
                "a task's own session can't add a low-risk or medium-risk task: add it without \
                 a risk level, or as high"
                    .into(),
            ));
        }
        let reason = risk_reason(input.risk_reason.as_deref())?;
        if input.risk.is_none() && reason.is_some() {
            return Err(ToolError::BadTask("`risk_reason` goes with `risk`".into()));
        }
        let conveyor = super::deliveries::conveyor_on(tx, project).map_err(storage)?;
        if conveyor && !person && !child && input.risk.is_some() && reason.is_none() {
            return Err(ToolError::BadTask(
                "say why in `risk_reason`: one line".into(),
            ));
        }
        // What a child adds is a proposal: nobody asked for it, so it waits for the person.
        let (risk, reason, asks) = if conveyor && child {
            let words = AlwaysAsk::Proposed.words();
            let why = reason.map_or_else(|| words.to_string(), |r| format!("{words}: {r}"));
            (Some(Risk::High), Some(why), Some(AlwaysAsk::Proposed))
        } else {
            (input.risk, reason, None)
        };
        let (stored, level) = risk_columns(risk, asks.is_some());
        let depends = check_depends(&rows, None, &input.depends)?;
        let spec = spec(&input.spec)?;
        let files = files(&input.files)?;
        let done_when: Vec<CheckItem> = lines(&input.done_when, "a done-when item")?
            .into_iter()
            .map(|t| CheckItem::new(t, false))
            .collect();
        let highest = rows
            .iter()
            .filter_map(|r| number(&r.task.id))
            .max()
            .unwrap_or(0);
        let n = last_id(tx, project)
            .map_err(storage)?
            .max(highest)
            .checked_add(1)
            .ok_or_else(|| ToolError::BadTask("the board has run out of task ids".into()))?;
        let id = format!("T{n}");
        let now = time::now();
        tx.execute(
            "INSERT INTO tasks (project, id, title, stage, depends, files, spec, done_when,
                                stage_since, updated_at, role, risk, risk_level, risk_reason,
                                risk_person, asks)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                project,
                id,
                title,
                stage.as_str(),
                serde_json::to_string(&depends).map_err(storage)?,
                serde_json::to_string(&files).map_err(storage)?,
                spec,
                serde_json::to_string(&done_when).map_err(storage)?,
                now,
                input.role.map(|r| r.as_str()),
                stored,
                level,
                reason,
                risk.filter(|_| person).map(Risk::as_str),
                asks.map(AlwaysAsk::as_str)
            ],
        )
        .map_err(storage)?;
        note_id(tx, project, n).map_err(storage)?;
        self.send(
            tx,
            self.event(
                project,
                EventKind::TaskAdded,
                Some(&id),
                None,
                json!({"title": title}),
            ),
        )?;
        self.view(tx, project, &id, policy)
    }

    pub(super) fn edit_task_in(
        &self,
        tx: &Transaction<'_>,
        project: &str,
        input: EditTaskInput,
        rating: (Option<Option<Risk>>, Option<String>),
        policy: &Policy,
    ) -> ToolResult<TaskView> {
        let rows = load_tasks(tx, project).map_err(storage)?;
        let found = rows
            .iter()
            .find(|r| r.task.id == input.id)
            .ok_or_else(|| ToolError::UnknownTask(input.id.clone()))?;
        let old = found.task.clone();
        let rated = self.rating_after(tx, project, found, rating)?;
        let mut new = old.clone();
        if let Some(t) = &input.title {
            new.title = title(t)?;
        }
        if let Some(s) = &input.spec {
            new.spec = spec(s)?;
        }
        if let Some(f) = &input.files {
            new.files = files(f)?;
        }
        if let Some(d) = &input.depends {
            new.depends = check_depends(&rows, Some(&input.id), d)?;
        }
        // A session that builds tasks: in a linked worktree, holding a claim, or one that
        // claimed this task before.
        let builds = self.actor.is_none()
            && (self.worktree
                || self.holds_a_claim(tx, project).map_err(storage)?
                || self.ever_claimed(tx, project, &input.id).map_err(storage)?);
        // What a task may change decides whether it always asks, so its builder can't take
        // hive's own rules out of the list.
        if new.files != old.files
            && super::conveyor::own_rules(&old.files)
            && !super::conveyor::own_rules(&new.files)
            && builds
            && super::deliveries::conveyor_on(tx, project).map_err(storage)?
        {
            return Err(ToolError::BadTask(format!(
                "{}'s files could change hive's own rules, so it always asks: a session that \
                 builds tasks can't take them out",
                input.id
            )));
        }
        // Nor may it take what `widen_files` would refuse it by editing instead.
        if new.files != old.files
            && builds
            && let Some(glob) = super::widen::not_covered(&old.files, new.files.clone())
                .into_iter()
                .find(|g| super::widen::never_for_a_builder(g))
        {
            return Err(ToolError::BadTask(format!(
                "`{glob}` could change hive's own rules, permissions or gate scripts: a session \
                 that builds tasks can't add it with edit_task. Ask with widen_files"
            )));
        }
        // Nor what the person took back, while the question about it waits for them.
        if new.files != old.files
            && builds
            && let Some(q) = super::widen::sent_back(
                tx,
                project,
                &input.id,
                &super::widen::not_covered(&old.files, new.files.clone()),
            )
            .map_err(storage)?
        {
            return Err(ToolError::BadTask(format!(
                "the person sent back the yes to {q}, so they answer it before {} gets those files",
                input.id
            )));
        }
        // Nor, by a dependency, make the overlap rule skip a task someone is building. One
        // that released its claim on the other end is still its builder; one that holds both
        // ends has nobody to get past.
        let claims = open_claims(tx, project).map_err(storage)?;
        let own = |id: &str| {
            self.session.is_some() && claims.get(id).is_some_and(|c| c.session == self.session)
        };
        for d in new.depends.iter().filter(|d| !old.depends.contains(d)) {
            if (claims.contains_key(&input.id) || claims.contains_key(d))
                && !(own(&input.id) && own(d))
                && (builds
                    || (self.actor.is_none()
                        && self.ever_claimed(tx, project, d).map_err(storage)?))
            {
                return Err(ToolError::BadTask(format!(
                    "a session that builds tasks can't make {} depend on {d} while one of them \
                     is claimed: the overlap rule would skip them",
                    input.id
                )));
            }
        }
        if let Some(r) = input.role {
            new.role = r;
        }
        if let Some(items) = &input.done_when {
            new.done_when = new_done_when(&old.done_when, items, old.owner.is_some())?;
        }
        // A task at work keeps the promise claim_task made: no other task at work shares its
        // files (unless one depends on the other).
        let at_work = old.owner.is_some() || IN_PROGRESS.contains(&old.stage);
        if at_work && (new.files != old.files || new.depends != old.depends) {
            let mut changed = rows.clone();
            for r in &mut changed {
                if r.task.id == input.id {
                    r.task.files = new.files.clone();
                    r.task.depends = new.depends.clone();
                }
            }
            let row = changed
                .iter()
                .find(|r| r.task.id == input.id)
                .expect("found above");
            let before = rows
                .iter()
                .find(|r| r.task.id == input.id)
                .expect("found above");
            if let Some(b) = blocked_by_edit(before, &rows, row, &changed, policy) {
                return Err(b.error(&input.id));
            }
        }
        let mut fields = vec![];
        for (name, changed) in [
            ("title", new.title != old.title),
            ("depends", new.depends != old.depends),
            ("files", new.files != old.files),
            ("role", new.role != old.role),
            ("risk", rated.is_some()),
            ("spec", new.spec != old.spec),
            ("done_when", new.done_when != old.done_when),
        ] {
            if changed {
                fields.push(name);
            }
        }
        if fields.is_empty() {
            return self.view(tx, project, &input.id, policy);
        }
        let (stored, level) = risk_columns(
            rated.as_ref().map_or(found.risk, |r| r.risk),
            rated.as_ref().map_or(found.asks, |r| r.asks).is_some(),
        );
        tx.execute(
            "UPDATE tasks SET title = ?3, depends = ?4, files = ?5, spec = ?6, done_when = ?7,
               role = ?8, updated_at = ?9, risk = ?10, risk_reason = ?11, risk_person = ?12,
               asks = ?13, risk_level = ?14
             WHERE project = ?1 AND id = ?2",
            params![
                project,
                input.id,
                new.title,
                serde_json::to_string(&new.depends).map_err(storage)?,
                serde_json::to_string(&new.files).map_err(storage)?,
                new.spec,
                serde_json::to_string(&new.done_when).map_err(storage)?,
                new.role.map(|r| r.as_str()),
                time::now(),
                stored,
                rated.as_ref().map_or(&found.risk_reason, |r| &r.reason),
                rated
                    .as_ref()
                    .map_or(found.risk_person, |r| r.person)
                    .map(Risk::as_str),
                rated
                    .as_ref()
                    .map_or(found.asks, |r| r.asks)
                    .map(AlwaysAsk::as_str),
                level
            ],
        )
        .map_err(storage)?;
        self.send(
            tx,
            self.event(
                project,
                EventKind::TaskEdited,
                Some(&input.id),
                None,
                json!({"fields": fields}),
            ),
        )?;
        if new.files != old.files {
            self.settle_widenings(tx, project, &input.id, None)?;
        }
        self.view(tx, project, &input.id, policy)
    }

    /// Whether the session this store serves holds an open claim in the project: a child.
    pub(super) fn holds_a_claim(&self, conn: &Connection, project: &str) -> rusqlite::Result<bool> {
        let Some(session) = &self.session else {
            return Ok(false);
        };
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM assignments
               WHERE project = ?1 AND session = ?2 AND ended_at IS NULL)",
            params![project, session],
            |r| r.get(0),
        )
    }

    /// Whether this session ever held a claim on the task: it built it, so it may not rate it.
    pub(super) fn ever_claimed(
        &self,
        conn: &Connection,
        project: &str,
        task: &str,
    ) -> rusqlite::Result<bool> {
        let Some(session) = &self.session else {
            return Ok(false);
        };
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM assignments
               WHERE project = ?1 AND task = ?2 AND session = ?3)",
            params![project, task, session],
            |r| r.get(0),
        )
    }

    /// What an edit leaves the task's rating as, or `None` when it changes nothing. The person
    /// may set anything, and it becomes the floor; a level settles what hived marked itself, but
    /// not what is risky in the task: that asks until they clear the level. A child rates nothing. Another session may
    /// give a first level or raise one, with a reason: lowering is `decide`'s `rate`.
    fn rating_after(
        &self,
        conn: &Connection,
        project: &str,
        row: &TaskRow,
        (risk, reason): (Option<Option<Risk>>, Option<String>),
    ) -> ToolResult<Option<Rated>> {
        let id = &row.task.id;
        let reason = risk_reason(reason.as_deref())?;
        let Some(to) = risk else {
            return match reason {
                None => Ok(None),
                Some(_) => Err(ToolError::BadTask("`risk_reason` goes with `risk`".into())),
            };
        };
        let before = Rated {
            risk: row.risk,
            reason: row.risk_reason.clone(),
            person: row.risk_person,
            asks: row.asks,
        };
        if self.actor.is_some() {
            let asks = to.and(row.asks).filter(|a| !a.hiveds_own());
            let after = Rated {
                risk: to,
                reason: match asks {
                    Some(_) => reason.or_else(|| row.risk_reason.clone()),
                    None => to.and(reason),
                },
                person: to,
                asks,
            };
            return Ok((after != before).then_some(after));
        }
        let new_reason = reason
            .as_ref()
            .is_some_and(|r| row.risk_reason.as_ref() != Some(r));
        if to == row.risk && !new_reason {
            return Ok(None);
        }
        let refuse = |why: String| Err(ToolError::BadTask(why));
        let claims = open_claims(conn, project).map_err(storage)?;
        if self.session.is_some() && claims.get(id).is_some_and(|c| c.session == self.session) {
            return refuse(format!(
                "you hold the claim on {id}, so you can't change its risk"
            ));
        }
        if self.worktree
            || self.holds_a_claim(conn, project).map_err(storage)?
            || self.ever_claimed(conn, project, id).map_err(storage)?
        {
            return refuse(format!(
                "this session builds tasks, so it can't rate {id}: the organiser or the \
                 person does"
            ));
        }
        let Some(to) = to else {
            return refuse(format!(
                "only the person can clear {id}'s risk, on the dashboard"
            ));
        };
        if row.risk.is_some_and(|was| to < was) {
            return refuse(format!(
                "edit_task can't lower {id}'s risk: the organiser does that with `decide`, \
                 `action: \"rate\"`"
            ));
        }
        // The reason shown beside the person's level, or what the task always asks for, stays.
        if Some(to) == row.risk && (row.asks.is_some() || row.risk_person == row.risk) {
            return refuse(format!(
                "{id}'s level and its reason are the person's to change"
            ));
        }
        if reason.is_none() && super::deliveries::conveyor_on(conn, project).map_err(storage)? {
            return refuse("say why in `risk_reason`: one line".into());
        }
        Ok(Some(Rated {
            risk: Some(to),
            reason,
            ..before
        }))
    }

    pub(super) fn remove_task_in(
        &self,
        tx: &Transaction<'_>,
        project: &str,
        input: TaskIdInput,
        policy: &Policy,
    ) -> ToolResult<TaskView> {
        let rows = load_tasks(tx, project).map_err(storage)?;
        let id = input.id;
        let row = rows
            .iter()
            .find(|r| r.task.id == id)
            .ok_or_else(|| ToolError::UnknownTask(id.clone()))?;
        let cant = |why: String| ToolError::CantRemove {
            id: id.clone(),
            why,
        };
        if let Some(branch) = &row.task.owner {
            return Err(cant(format!("it is claimed by {branch}")));
        }
        // Added again it would have no level set by the person and nothing it always asks for.
        if self.actor.is_none()
            && row.task.stage != Stage::Done
            && (row.asks.is_some() || row.risk_person.is_some())
            && super::deliveries::conveyor_on(tx, project).map_err(storage)?
        {
            return Err(cant(
                "the person set its risk, or it always asks: only they can remove it, on the \
                 dashboard"
                    .into(),
            ));
        }
        let asking: bool = tx
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM questions
                   WHERE project = ?1 AND task = ?2 AND status = 'open')",
                params![project, id],
                |r| r.get(0),
            )
            .map_err(storage)?;
        if asking {
            return Err(cant("it has an open question; answer it first".into()));
        }
        if !REMOVABLE.contains(&row.task.stage) {
            return Err(cant(format!(
                "it is `{}`; only a task in backlog, spec, planned, blocked or done can go",
                row.task.stage
            )));
        }
        let dependents: Vec<&str> = rows
            .iter()
            .filter(|r| r.task.depends.contains(&id))
            .map(|r| r.task.id.as_str())
            .collect();
        if !dependents.is_empty() {
            return Err(cant(format!("{} depend on it", dependents.join(", "))));
        }
        let view = self.view(tx, project, &id, policy)?;
        if let Some(n) = number(&id) {
            note_id(tx, project, n).map_err(storage)?;
        }
        tx.execute(
            "DELETE FROM tasks WHERE project = ?1 AND id = ?2",
            params![project, id],
        )
        .map_err(storage)?;
        self.send(
            tx,
            self.event(
                project,
                EventKind::TaskRemoved,
                Some(&id),
                None,
                json!({"title": view.task.title}),
            ),
        )?;
        Ok(view)
    }

    pub(super) fn set_rules_in(
        &self,
        tx: &Transaction<'_>,
        project: &str,
        input: SetRulesInput,
    ) -> ToolResult<BoardRules> {
        let mut r = load_rules(tx, project).map_err(storage)?;
        r.rules = lines(&input.rules, "a rule")?;
        if let Some(intro) = input.intro {
            r.intro = self::intro(&intro)?;
        }
        store_rules(tx, project, &r).map_err(storage)?;
        self.send(
            tx,
            self.event(
                project,
                EventKind::RulesChanged,
                None,
                None,
                json!({"count": r.rules.len()}),
            ),
        )?;
        Ok(r)
    }

    /// Imports `<root>/.hive/board.md` once, if it is there, then renames it
    /// `board.md.imported` (`.imported-2`, … when taken). The database wins: tasks hived has
    /// are left exactly as they are; tasks only the file has are added as it states them
    /// (stage, owner as an `imported` claim, ticks); its rules and intro are taken only when
    /// the project has neither. No events. `Ok(None)`: no file. A file that doesn't parse is
    /// an error and is left where it is.
    pub fn import_board_once(
        &self,
        project: &str,
        root: &Path,
    ) -> anyhow::Result<Option<BoardImport>> {
        let path = root.join(".hive").join("board.md");
        if !path.is_file() {
            return Ok(None);
        }
        let mut report = BoardImport::default();
        {
            let mut conn = self.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            anyhow::ensure!(
                project_exists(&tx, project)?,
                "project {project} is not registered"
            );
            // Read under the lock: another process may have imported and renamed it meanwhile.
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => {
                    return Err(
                        anyhow::Error::new(e).context(format!("reading {}", path.display()))
                    );
                }
            };
            let file = board::parse(&text).with_context(|| format!("{}", path.display()))?;
            check_file_depends(&file.tasks)?;
            let existing = load_tasks(&tx, project)?;
            let removed_up_to = last_id(&tx, project)?;
            let mut new: Vec<Task> = vec![];
            for t in &file.tasks {
                if existing.iter().any(|r| r.task.id == t.id) {
                    report.kept.push(t.id.clone());
                } else if removed_up_to > 0 && number(&t.id).is_some_and(|n| n <= removed_up_to) {
                    report.skipped.push(t.id.clone());
                } else {
                    new.push(t.clone());
                }
            }
            // A new task may not wait on one that was removed in hived: it would never be
            // ready, and the export wouldn't parse. Left alone, like a cycle.
            for t in &new {
                if let Some(d) = t.depends.iter().find(|d| report.skipped.contains(d)) {
                    anyhow::bail!(
                        "{} depends on {d}, which was removed in hived; fix the file's depends",
                        t.id
                    );
                }
            }
            import_tasks(&tx, project, &new, &existing)?;
            report.added = new.into_iter().map(|t| t.id).collect();
            let rules = load_rules(&tx, project)?;
            if rules.rules.is_empty() && rules.intro.is_empty() {
                let ex = board::extras(&text);
                let mut intro = vec![ex.preamble];
                intro.extend(ex.sections.into_iter().map(|(_, s)| s));
                let intro = intro
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let taken = BoardRules {
                    intro,
                    rules: file.rules.clone(),
                };
                report.rules = taken != BoardRules::default();
                store_rules(&tx, project, &taken)?;
            }
            let highest = file.tasks.iter().filter_map(|t| number(&t.id)).max();
            note_id(&tx, project, highest.unwrap_or(0))?;
            tx.execute(
                "UPDATE boards SET imported_from = ?2, imported_at = ?3 WHERE project = ?1",
                params![project, path.to_string_lossy(), time::now()],
            )?;
            tx.commit()?;
        }
        // One process at a time, under the write lock: on Windows two renames of one file at once
        // can both succeed, and each would say it had moved the file.
        let renamed = {
            let mut conn = self.lock();
            conn.transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(anyhow::Error::from)
                .and_then(|_lock| rename_imported(&path))
        };
        match renamed {
            Ok(to) => report.renamed_to = to,
            Err(e) => report.rename_error = Some(format!("{e:#}")),
        }
        Ok(Some(report))
    }

    /// The project's board, board order, with its rules and intro; `owner` from open claims.
    pub fn export_board(&self, project: &str) -> anyhow::Result<(Board, BoardRules)> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        anyhow::ensure!(
            project_exists(&tx, project)?,
            "no project {project} in this database"
        );
        let rules = load_rules(&tx, project)?;
        let board = Board {
            project: project.to_string(),
            rules: rules.rules.clone(),
            tasks: load_tasks(&tx, project)?
                .into_iter()
                .map(|r| r.task)
                .collect(),
        };
        Ok((board, rules))
    }

    /// `hived export <project>`: the board as Markdown (docs/board-format.md).
    pub fn export_markdown(&self, project: &str) -> anyhow::Result<String> {
        let (board, rules) = self.export_board(project)?;
        let extras = Extras {
            preamble: rules.intro,
            sections: vec![],
        };
        Ok(board::render_keeping(&board, &extras))
    }
}

/// A board file's `depends` may not name the task itself or make a cycle.
fn check_file_depends(tasks: &[Task]) -> anyhow::Result<()> {
    let graph: HashMap<&str, &[String]> = tasks
        .iter()
        .map(|t| (t.id.as_str(), t.depends.as_slice()))
        .collect();
    for t in tasks {
        anyhow::ensure!(!t.depends.contains(&t.id), "{} depends on itself", t.id);
        let mut seen = HashSet::new();
        let mut stack: Vec<&str> = t.depends.iter().map(String::as_str).collect();
        while let Some(d) = stack.pop() {
            anyhow::ensure!(d != t.id, "the depends make a cycle through {}", t.id);
            if seen.insert(d) {
                stack.extend(
                    graph
                        .get(d)
                        .into_iter()
                        .flat_map(|x| x.iter().map(String::as_str)),
                );
            }
        }
    }
    Ok(())
}

/// Renames an imported board file to the first free `board.md.imported`, `-2`, …
/// `None` when the file is already gone (another process renamed it).
fn rename_imported(path: &Path) -> anyhow::Result<Option<PathBuf>> {
    for i in 1.. {
        let name = if i == 1 {
            "board.md.imported".to_string()
        } else {
            format!("board.md.imported-{i}")
        };
        let to = path.with_file_name(name);
        if to.exists() {
            continue;
        }
        return match std::fs::rename(path, &to) {
            Ok(()) => Ok(Some(to)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(anyhow::Error::new(e).context(format!("renaming {}", path.display()))),
        };
    }
    unreachable!()
}
