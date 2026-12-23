//! Conveyor mode (T21, T37, docs/components/organiser.md): the calls the organiser makes for the
//! person (`decide`), the one rule for what it may decide on, sending a decision back, and what
//! the dashboard reads about them.
//!
//! A decision is an `organiser.decided` event, written in the same transaction as what it
//! does. Only `decide` writes a trusted one: `POST /events` and events files are marked
//! `unverified` whoever they name, and nothing here reads a marked one.

use super::deliveries::UNVERIFIED;
use super::tools_impl::{load_questions, question};
use super::*;
use crate::event::{EventKind, NeedsYouReason};
use crate::http::{ActionError, Conveyor, NeedsYouItem, YOU};
use crate::model::{AlwaysAsk, Autonomy, Question, QuestionStatus, Risk};
use crate::tools::{DecideAction, DecideInput, Decision, ToolResult};
use rusqlite::{Transaction, TransactionBehavior};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Who the decisions' events name.
const ORGANISER: &str = "organiser";

/// How many decisions the project route lists.
const DECISIONS_SHOWN: i64 = 30;

fn refused<T>(why: impl Into<String>) -> ToolResult<T> {
    Err(ToolError::NotDecided(why.into()))
}

fn required<'a>(
    value: &'a Option<String>,
    what: &str,
    action: DecideAction,
) -> ToolResult<&'a str> {
    match value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => Ok(v),
        None => refused(format!("`{}` needs `{what}`", action.as_str())),
    }
}

/// What hive's rules and permissions live in: a task that may change one of these always asks.
const OWN_RULES: [&str; 3] = [
    "hive.toml",
    ".claude/settings.json",
    ".claude/settings.local.json",
];

/// Whether a task with these `files` could change one of [`OWN_RULES`].
pub(super) fn own_rules(files: &[String]) -> bool {
    let own: Vec<String> = OWN_RULES.iter().map(|f| f.to_string()).collect();
    // `docs/../hive.toml` is the same file under a name no pattern check sees through.
    let up = |f: &String| f.split(['/', '\\', '{', '}', ',']).any(|p| p == "..");
    files.iter().any(up) || super::overlap::lists_overlap(files, &own)
}

/// What else hive's gates, checks and hooks live in, which `widen_files` never grants either. Kept out
/// of [`OWN_RULES`], so tasks that already name these don't start to ask.
const OWN_SCRIPTS: [&str; 9] = [
    ".claude-plugin/**",
    "hooks/**",
    "scripts/gate*",
    "scripts/pause*",
    "scripts/lib*",
    "scripts/run-checks*",
    "scripts/event*",
    "scripts/lifecycle*",
    "scripts/post-edit*",
];

/// Whether `widen_files` must refuse `globs`: they could change [`OWN_RULES`] or
/// [`OWN_SCRIPTS`].
pub(super) fn never_widens(globs: &[String]) -> bool {
    let scripts: Vec<String> = OWN_SCRIPTS.iter().map(|f| f.to_string()).collect();
    own_rules(globs)
        || super::overlap::lists_overlap(globs, &scripts)
        || globs.iter().any(|g| folder_in_braces(g))
}

/// `{docs/a,scripts/gate.sh}`: the pattern check splits on `/` before it reads braces, so it
/// can't tell where this leads. When unsure, it could be anywhere.
pub(super) fn folder_in_braces(glob: &str) -> bool {
    let mut depth = 0u32;
    glob.chars().any(|c| {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth > 0 && matches!(c, '/' | '\\')
    })
}

/// Why a task whose files are hive's own rules is the person's.
const OWN_RULES_ASK: &str = "its files could change hive's own rules or permissions (hive.toml or \
                             .claude settings)";
/// Why a task whose checks beat hive is the person's.
const GATE_ASKS: &str =
    "its checks have used up their retries more than once: hive couldn't fix them";

/// The one rule for "may hive decide on this task": `None` when it may, else why it is the
/// person's, in words the organiser can quote. `decide`, what the dashboard says the organiser
/// has first, and a question on no task all ask here.
fn persons(
    conn: &Connection,
    project: &str,
    autonomy: Autonomy,
    row: &TaskRow,
) -> rusqlite::Result<Option<String>> {
    let id = &row.task.id;
    let reason = row.risk_reason.as_deref().filter(|r| !r.is_empty());
    let bracket = reason.map(|r| format!(" ({r})")).unwrap_or_default();
    if let Some(asks) = row.asks {
        let words = asks.words();
        // A sent-back task's reason already starts with the words.
        let what = match reason {
            Some(r) if r.starts_with(words) => r.to_string(),
            _ => format!("{words}{bracket}"),
        };
        return Ok(Some(format!(
            "{id} always asks, whatever the autonomy setting: {what}: the person decides"
        )));
    }
    if own_rules(&row.task.files) {
        return Ok(Some(format!(
            "{id} always asks, whatever the autonomy setting: {OWN_RULES_ASK}: the person decides"
        )));
    }
    if sent_back_since(conn, project, id)? {
        return Ok(Some(format!(
            "{id} always asks, whatever the autonomy setting: {}: the person decides",
            AlwaysAsk::SentBack.words()
        )));
    }
    let Some(risk) = row.risk else {
        return Ok(Some(format!(
            "{id} has no risk level: rate it first (decide rate)"
        )));
    };
    if !autonomy.allows(risk) {
        let runs = match autonomy {
            Autonomy::Careful => "only low risk",
            Autonomy::Balanced => "only low and medium risk",
            Autonomy::HandsOff => "every level",
        };
        return Ok(Some(format!(
            "{id} is {risk} risk{bracket} and this project's autonomy is `{}`, which runs {runs} \
             unasked: the person decides",
            autonomy.as_str()
        )));
    }
    if row.task.stage == Stage::NeedsYou && gate_beaten(conn, project, row)? {
        return Ok(Some(format!("{id} is the person's: {GATE_ASKS}")));
    }
    Ok(None)
}

/// What [`persons`] finds that the task's own rating doesn't say, for the dashboard: `None` when
/// the rating says it all.
fn unsaid(conn: &Connection, project: &str, row: &TaskRow) -> rusqlite::Result<Option<String>> {
    if row.asks.is_some() || row.task.stage == Stage::Done {
        return Ok(None);
    }
    Ok(if own_rules(&row.task.files) {
        Some(OWN_RULES_ASK.into())
    } else if sent_back_since(conn, project, &row.task.id)? {
        Some(AlwaysAsk::SentBack.words().into())
    } else if row.task.stage == Stage::NeedsYou && gate_beaten(conn, project, row)? {
        Some(GATE_ASKS.into())
    } else {
        None
    })
}

/// Whether the person sent back a decision on `task` and hasn't set or cleared its level since.
/// This hived marks the task `sent-back` as well; one from before T37 only raises its level.
fn sent_back_since(conn: &Connection, project: &str, task: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        &format!(
            "SELECT COALESCE(MAX(id) FILTER (WHERE kind = 'decision.returned'), 0)
                    > COALESCE(MAX(id) FILTER (WHERE kind = 'task.edited'
                        AND EXISTS (SELECT 1 FROM json_each(data, '$.fields') f
                                    WHERE f.value = 'risk')), 0)
             FROM events
             WHERE project = ?1 AND task = ?2 AND agent = ?3
               AND kind IN ('decision.returned', 'task.edited')
               AND json_extract(data, '$.{UNVERIFIED}') IS NULL"
        ),
        params![project, task, YOU],
        |r| r.get(0),
    )
}

/// Whether `row`, in `needs-you`, is there for `gate-exhausted` for the second time or more.
/// Only hived's own events count: a hook's are marked.
fn gate_beaten(conn: &Connection, project: &str, row: &TaskRow) -> rusqlite::Result<bool> {
    let all: Vec<(String, Option<String>)> = conn
        .prepare(&format!(
            "SELECT ts, json_extract(data, '$.reason') FROM events
             WHERE project = ?1 AND task = ?2 AND kind = 'needs-you'
               AND json_extract(data, '$.{UNVERIFIED}') IS NULL
             ORDER BY id"
        ))?
        .query_map([project, &row.task.id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let exhausted = |reason: &Option<String>| reason.as_deref() == Some("gate-exhausted");
    let now = all
        .last()
        .is_some_and(|(ts, reason)| *ts >= row.stage_since && exhausted(reason));
    Ok(now && all.iter().filter(|(_, r)| exhausted(r)).count() >= 2)
}

/// Why a question on no task is the person's: a task its asking session ever claimed that hive
/// may not decide on, or a worktree whose session claimed nothing (a child's question, whatever
/// it names). `None` when hive may answer it.
fn asked_from_a_task_of_yours(
    conn: &Connection,
    project: &str,
    autonomy: Autonomy,
    rows: &[TaskRow],
    question: &str,
) -> rusqlite::Result<Option<String>> {
    let theirs = |why: &str| {
        Some(format!(
            "{question} was asked by the session of a task that is the person's: {why}"
        ))
    };
    let asked: Vec<(Option<String>, bool)> = conn
        .prepare(
            "SELECT session, json_extract(data, '$.worktree') IS NOT NULL FROM events
             WHERE project = ?1 AND kind = 'question.open' AND json_extract(data, '$.id') = ?2",
        )?
        .query_map([project, question], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (session, worktree) in asked {
        let claimed: Vec<String> = conn
            .prepare("SELECT task FROM assignments WHERE project = ?1 AND session = ?2")?
            .query_map(params![project, session], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if claimed.is_empty() && worktree {
            return Ok(theirs("it works in a worktree and claimed nothing"));
        }
        for task in claimed {
            let why = match rows.iter().find(|r| r.task.id == task) {
                Some(row) => persons(conn, project, autonomy, row)?,
                None => Some(format!("{task} is gone")),
            };
            if let Some(why) = why {
                return Ok(theirs(&why));
            }
        }
    }
    Ok(None)
}

/// Whether the last tick of manual item `text` is one a merge may rest on: the person's, the
/// organiser's, or one from a session in the main checkout that never claimed the task (a yes
/// given in chat). A child ticking it is not.
fn ticked_by_another(
    conn: &Connection,
    project: &str,
    task: &str,
    item: usize,
    text: &str,
) -> rusqlite::Result<bool> {
    let last = conn
        .query_row(
            "SELECT e.agent IN ('you', 'organiser')
                    OR (e.session IS NOT NULL AND json_extract(e.data, '$.worktree') IS NULL
                        AND NOT EXISTS (
                          SELECT 1 FROM assignments a
                          WHERE a.project = e.project AND a.task = e.task AND a.session = e.session))
             FROM events e
             WHERE e.project = ?1 AND e.task = ?2 AND e.kind = 'task.tick'
               AND json_extract(e.data, '$.text') = ?3 AND json_extract(e.data, '$.item') = ?4
               AND json_extract(e.data, '$.unverified') IS NULL
             ORDER BY e.id DESC LIMIT 1",
            params![project, task, text, item as i64],
            |r| r.get::<_, Option<bool>>(0),
        )
        .optional()?;
    Ok(last.flatten().unwrap_or(false))
}

/// Whether hived itself recorded that `task` came to `needs-you` to be merged. A `needs-you`
/// event posted by a hook can change the reason shown, but not this.
fn came_to_be_merged(
    conn: &Connection,
    project: &str,
    task: &str,
    since: &str,
) -> rusqlite::Result<bool> {
    let last: Option<Option<String>> = conn
        .query_row(
            "SELECT json_extract(data, '$.reason') FROM events
             WHERE project = ?1 AND task = ?2 AND kind = 'needs-you' AND ts >= ?3
               AND json_extract(data, '$.unverified') IS NULL
             ORDER BY id DESC LIMIT 1",
            [project, task, since],
            |r| r.get(0),
        )
        .optional()?;
    Ok(last.flatten().as_deref() == Some("merge"))
}

/// The start already recorded for `task` that nothing has answered: no claim, release or
/// stage change since, and not sent back.
fn open_start(conn: &Connection, project: &str, task: &str) -> rusqlite::Result<Option<i64>> {
    let started: Vec<i64> = conn
        .prepare(
            "SELECT id FROM events
             WHERE project = ?1 AND task = ?2 AND kind = 'organiser.decided'
               AND json_extract(data, '$.action') = 'start'
               AND json_extract(data, '$.unverified') IS NULL
               AND id > COALESCE((SELECT MAX(id) FROM events
                     WHERE project = ?1 AND task = ?2
                       AND kind IN ('task.stage', 'task.claim', 'task.release')), 0)",
        )?
        .query_map([project, task], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if started.is_empty() {
        return Ok(None);
    }
    let returned = returned_events(conn, project)?;
    Ok(started.into_iter().find(|id| !returned.contains(id)))
}

fn open_question(tx: &Connection, project: &str, id: &str) -> ToolResult<Question> {
    let q = question(tx, project, id)?;
    if q.status == QuestionStatus::Answered {
        return Err(ToolError::AlreadyAnswered(q.id));
    }
    Ok(q)
}

impl SqliteStore {
    /// Marks what a child writes: `worktree` when this session works in a linked worktree, so
    /// `decide` knows one that never claimed, or came back under a new session id.
    pub(super) fn mark_worktree(&self, mut data: Value) -> Value {
        if self.worktree {
            data["worktree"] = json!(true);
        }
        data
    }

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
        if reason.is_empty() || reason.contains(BREAKS) {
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
        let marks = handed_over(tx, project).map_err(storage)?;
        // Whether hive may decide on the task at all.
        let may = |id: &str| -> ToolResult<()> {
            let row = rows
                .iter()
                .find(|r| r.task.id == id)
                .ok_or_else(|| ToolError::UnknownTask(id.to_string()))?;
            match persons(tx, project, policy.autonomy, row).map_err(storage)? {
                Some(why) => refused(why),
                None => Ok(()),
            }
        };
        // A task passed on, or with a decision sent back, is the person's while it stays in
        // this needs-you; a question passed on or sent back stays theirs.
        let still_yours = |id: &str| {
            let passed = rows.iter().find(|r| r.task.id == id).is_some_and(|r| {
                r.task.stage == Stage::NeedsYou
                    && marks.iter().any(|m| m.on_task(id, &r.stage_since))
            });
            if passed {
                refused(format!("{id} was passed on to the person: they decide"))
            } else {
                Ok(())
            }
        };
        let named = |id: &Option<String>| {
            id.as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(String::from)
        };
        let (on_task, on_question) = (named(&input.task), named(&input.question));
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
        // What `rate` gave, and what the task had.
        let mut rated: Option<(Risk, Option<Risk>, Option<AlwaysAsk>)> = None;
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
                may(id)?;
                if view.task.files.is_empty() {
                    return refused(format!(
                        "{id} doesn't say which files it may change: work them out first (edit_task)"
                    ));
                }
                if view.task.done_when.is_empty() {
                    return refused(format!(
                        "{id} has no done-when items yet: work them out first (edit_task)"
                    ));
                }
                not_paused()?;
                if let Some(event) = open_start(tx, project, id).map_err(storage)? {
                    return refused(format!(
                        "{id} was already started (decision {event}) and no child has claimed it \
                         yet: if that child is gone, ask the person"
                    ));
                }
                task = Some(id.to_string());
            }
            Merge => {
                let id = required(&input.task, "task", action)?;
                let view = self.view(tx, project, id, policy)?;
                may(id)?;
                still_yours(id)?;
                if load_questions(tx, project, true)
                    .map_err(storage)?
                    .iter()
                    .any(|q| q.task.as_deref() == Some(id))
                {
                    return refused(format!("{id} has an open question: it is answered first"));
                }
                let to_merge = view.needs_you_reason == Some(NeedsYouReason::Merge)
                    && came_to_be_merged(tx, project, id, &view.stage_since).map_err(storage)?;
                if !to_merge {
                    return refused(format!("{id} isn't in needs-you to be merged"));
                }
                if view.task.manual_open() > 0 {
                    return refused(format!("{id} has an unticked manual check"));
                }
                for (i, c) in view.task.done_when.iter().enumerate() {
                    if c.manual
                        && !ticked_by_another(tx, project, id, i + 1, &c.text).map_err(storage)?
                    {
                        return refused(format!(
                            "item {} of {id} is a manual check no one but a child has ticked: untick it \
                             and check it yourself, or pass it on",
                            i + 1
                        ));
                    }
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
                if marks.iter().any(|m| m.question.as_deref() == Some(id)) {
                    return refused(format!(
                        "{id} is the person's: it was passed on, or they sent its answer back"
                    ));
                }
                if let Some(t) = &on_task
                    && q.task.as_deref() != Some(t.as_str())
                {
                    return refused(format!("{id} isn't a question on {t}"));
                }
                if let Some(t) = &q.task {
                    may(t)?;
                    still_yours(t)?;
                } else if let Some(why) =
                    asked_from_a_task_of_yours(tx, project, policy.autonomy, &rows, id)
                        .map_err(storage)?
                {
                    return refused(why);
                }
                if super::widen::asked(tx, project, id)
                    .map_err(storage)?
                    .is_some_and(|a| a.own_rules)
                {
                    return refused(format!(
                        "{id} asks for hive's own rules, permissions or gate scripts: only the \
                         person grants that (pass it on)"
                    ));
                }
                task = q.task;
                asked = Some(q.id);
            }
            Tick => {
                let id = required(&input.task, "task", action)?;
                let Some(n) = input.item else {
                    return refused("`tick` needs `item`");
                };
                may(id)?;
                still_yours(id)?;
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
                if let Some(id) = &on_task {
                    may(id)?;
                    still_yours(id)?;
                    task = Some(id.clone());
                }
            }
            Pass => {
                if on_task.is_none() && on_question.is_none() {
                    return refused("`pass` needs `task` or `question`");
                }
                if let Some(id) = &on_question {
                    let q = open_question(tx, project, id)?;
                    task = q.task;
                    asked = Some(q.id);
                }
                if let Some(id) = &on_task {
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
            Rate => {
                let id = required(&input.task, "task", action)?;
                let asks = input.asks;
                let level = match (asks, input.risk) {
                    (Some(_), _) => Risk::High,
                    (None, Some(r)) => r,
                    (None, None) => return refused("`rate` needs `risk`"),
                };
                let row = rows
                    .iter()
                    .find(|r| r.task.id == id)
                    .ok_or_else(|| ToolError::UnknownTask(id.to_string()))?;
                if self.ever_claimed(tx, project, id).map_err(storage)? {
                    return refused(format!(
                        "this session has claimed {id}: the session that builds a task can't \
                         rate it"
                    ));
                }
                if row.task.stage == Stage::Done {
                    return refused(format!("{id} is done: there is nothing left to rate"));
                }
                if let Some(person) = row.risk_person
                    && level < person
                {
                    return refused(format!(
                        "the person set {id} to {person}: a session can't lower that"
                    ));
                }
                if let Some(set) = row.asks {
                    return refused(format!(
                        "{id} already always asks ({}): only the person clears that",
                        set.words()
                    ));
                }
                if let Some(own) = asks.filter(|a| a.hiveds_own()) {
                    return refused(format!(
                        "only hived sets `{}` ({}): give the risk itself",
                        own.as_str(),
                        own.words()
                    ));
                }
                // A new reason alone never replaces the one beside the person's level.
                let same = row.risk == Some(level)
                    && asks.is_none()
                    && (row.risk_person == row.risk || row.risk_reason.as_deref() == Some(reason));
                if same {
                    return refused(format!("{id} is already {level} risk: nothing to change"));
                }
                rated = Some((level, row.risk, asks));
                text = None;
                task = Some(id.to_string());
            }
        }

        // A yes to a request for more files adds them, and the answer says what came of it.
        let mut yes = None;
        if let (Answer, Some(id), Some(t), Some(answer)) = (action, &asked, &task, &given)
            && super::widen::is_yes(answer, t)
        {
            yes = super::widen::say_yes(tx, project, id, policy)?;
            if let Some(y) = &yes {
                text = Some(format!("{answer} ({})", y.note));
            }
        }

        let mut data = json!({"action": action, "reason": reason});
        // What this yes added, for sending it back to take out again.
        if let Some(y) = yes.as_ref().filter(|y| !y.added.is_empty()) {
            data["added"] = json!(y.added);
        }
        for (key, value) in [
            ("question", asked.as_ref().map(|q| json!(q))),
            ("item", item.map(|i| json!(i))),
            ("text", text.as_ref().map(|t| json!(t))),
            ("risk", rated.map(|(r, ..)| json!(r))),
            ("was", rated.and_then(|(_, was, _)| was).map(|r| json!(r))),
            ("asks", rated.and_then(|(.., a)| a).map(|a| json!(a))),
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

        if let (Answer, Some(id), Some(answer)) = (action, &asked, &text) {
            tx.execute(
                "UPDATE questions SET status = 'answered', answer = ?3, answered_at = ?4
                 WHERE project = ?1 AND id = ?2",
                params![project, id, answer, time::now()],
            )
            .map_err(storage)?;
            let data = json!({"id": id, "text": answer});
            self.send(tx, by_organiser(EventKind::QuestionAnswered, data))?;
        }
        if let Some(y) = yes.filter(|y| !y.added.is_empty()) {
            let data = json!({"added": y.added, "why": y.why});
            self.send(tx, by_organiser(EventKind::TaskFiles, data))?;
            self.settle_widenings(tx, project, &y.task, None)?;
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

        if let (Some((level, _, asks)), Some(id)) = (rated, &task) {
            let (stored, medium) = risk_columns(Some(level), asks.is_some());
            tx.execute(
                "UPDATE tasks SET risk = ?3, risk_reason = ?4, asks = ?5, updated_at = ?6,
                   risk_level = ?7
                 WHERE project = ?1 AND id = ?2",
                params![
                    project,
                    id,
                    stored,
                    reason,
                    asks.map(AlwaysAsk::as_str),
                    time::now(),
                    medium
                ],
            )
            .map_err(storage)?;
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
            risk: rated.map(|(r, ..)| r),
            was: rated.and_then(|(_, was, _)| was),
            asks: rated.and_then(|(.., a)| a),
            returned: false,
        })
    }

    /// The person sends back decision `event`: `decision.returned` from you, the task made
    /// high risk and always asking, and an answer or a tick undone, in one immediate
    /// transaction.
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
            .ok_or_else(|| ActionError::NotFound(format!("no decision {event} in this project")))?;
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
        // Nothing more about this task goes through unasked, whatever the autonomy setting.
        if let Some(t) = &d.task {
            let mut why = AlwaysAsk::SentBack.words().to_string();
            let said: Vec<&str> = note
                .as_deref()
                .unwrap_or_default()
                .split(BREAKS)
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            if !said.is_empty() {
                why = format!("{why}: {}", said.join(" "));
            }
            // What is risky in the task stays its mark, with its reason: only clearing the level
            // lifts that, while setting one is enough for `sent-back`.
            tx.execute(
                "UPDATE tasks SET risk = 'high', risk_level = NULL, updated_at = ?3,
                   risk_reason = CASE WHEN asks IS NULL OR asks IN ('sent-back', 'proposed')
                                 THEN ?4 ELSE risk_reason END,
                   asks = CASE WHEN asks IS NULL OR asks IN ('sent-back', 'proposed')
                          THEN 'sent-back' ELSE asks END
                 WHERE project = ?1 AND id = ?2",
                params![project, t, now, why],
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
        // The files a yes added go out with it: those, not all the question asked for.
        if d.action == DecideAction::Answer
            && let Some(t) = &d.task
        {
            // NULL on every decision but a yes that added files.
            let added: Option<String> = tx
                .query_row(
                    "SELECT json_extract(data, '$.added') FROM events WHERE id = ?1",
                    [event],
                    |r| r.get(0),
                )
                .map_err(fail)?;
            let added: Vec<String> = match added {
                Some(list) => serde_json::from_str(&list).map_err(anyhow::Error::from)?,
                None => vec![],
            };
            let rows = load_tasks(&tx, project).map_err(fail)?;
            if let Some(row) = rows
                .iter()
                .find(|r| &r.task.id == t && r.task.stage != Stage::Done)
            {
                let (removed, kept): (Vec<String>, Vec<String>) = row
                    .task
                    .files
                    .iter()
                    .cloned()
                    .partition(|f| added.contains(f));
                if !removed.is_empty() {
                    let list = serde_json::to_string(&kept).map_err(anyhow::Error::from)?;
                    tx.execute(
                        "UPDATE tasks SET files = ?3 WHERE project = ?1 AND id = ?2",
                        params![project, t, list],
                    )
                    .map_err(fail)?;
                    let data = json!({"added": [], "removed": removed,
                        "why": "the yes that added them was sent back"});
                    insert_event(&tx, &you(EventKind::TaskFiles, Some(YOU), data)).map_err(fail)?;
                }
            }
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
        let autonomy = conveyor_setting(&root);
        let on = autonomy.is_some();
        let decisions = decisions(&self.lock(), project)?;
        let (with_organiser, yours) = if on {
            self.whose(project)?
        } else {
            Default::default()
        };
        Ok(Conveyor {
            on,
            decisions,
            with_organiser,
            autonomy,
            yours,
        })
    }

    /// The needs-you items the organiser has first, and why tasks are the person's that their
    /// rating doesn't say.
    fn whose(&self, project: &str) -> anyhow::Result<(Vec<String>, BTreeMap<String, String>)> {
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
                let mut yours = BTreeMap::new();
                for row in load_tasks(tx, project)? {
                    if let Some(why) = unsaid(tx, project, &row)? {
                        yours.insert(row.task.id, why);
                    }
                }
                let items = organiser_items(tx, project, policy, &views, &items)?;
                Ok((items, yours))
            },
        )
    }
}

/// The project's autonomy while conveyor is on, else `None`: one read of `root`'s `hive.toml`,
/// no git, so it may be called with the store's lock held.
pub(super) fn conveyor_setting(root: &str) -> Option<Autonomy> {
    let s = crate::settings::load(&Path::new(root).join("hive.toml")).ok()?;
    let value = |key: &str| s.values.get(key).map(String::as_str);
    (value("organiser.conveyor") == Some("on"))
        .then(|| Autonomy::parse(value("organiser.autonomy")))
}

/// The needs-you items the organiser has first: each by its question's id, else its task's.
pub(super) fn organiser_items(
    conn: &Connection,
    project: &str,
    policy: &Policy,
    views: &[TaskView],
    items: &[NeedsYouItem],
) -> rusqlite::Result<Vec<String>> {
    if !policy.conveyor || items.is_empty() {
        return Ok(vec![]);
    }
    let rows = load_tasks(conn, project)?;
    let marks = handed_over(conn, project)?;
    let mut ids: Vec<String> = vec![];
    for n in items {
        let view = n
            .task
            .as_deref()
            .and_then(|t| views.iter().find(|v| v.task.id == t));
        let may = match (&n.task, &n.question) {
            (Some(t), _) => match rows.iter().find(|r| &r.task.id == t) {
                Some(row) => persons(conn, project, policy.autonomy, row)?.is_none(),
                None => false,
            },
            (None, Some(q)) => {
                asked_from_a_task_of_yours(conn, project, policy.autonomy, &rows, q)?.is_none()
            }
            (None, None) => false,
        };
        let own = match &n.question {
            Some(q) => super::widen::asked(conn, project, q)?.is_some_and(|a| a.own_rules),
            None => false,
        };
        let plan = n.question.is_none() && view.is_some_and(|v| v.task.stage == Stage::Spec);
        let mine = may
            && !own
            && !plan
            && !view.is_some_and(|v| v.approved)
            && !(n.reason == NeedsYouReason::Merge && policy.merges_ask)
            && n.reason != NeedsYouReason::Permission
            && !marks.iter().any(|m| m.covers(n));
        if let Some(id) = n.question.as_ref().or(n.task.as_ref()).filter(|_| mine) {
            ids.push(id.clone());
        }
    }
    Ok(ids)
}

/// A `pass`, or a decision sent back: from then on the item is the person's.
struct HandedOver {
    task: Option<String>,
    question: Option<String>,
    ts: String,
}

impl HandedOver {
    /// About the task itself, not a question on it, and since it came to wait.
    fn on_task(&self, id: &str, since: &str) -> bool {
        self.question.is_none() && self.task.as_deref() == Some(id) && self.ts.as_str() >= since
    }

    fn covers(&self, n: &NeedsYouItem) -> bool {
        (self.question.is_some() && self.question == n.question)
            || n.task.as_deref().is_some_and(|t| self.on_task(t, &n.since))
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
        risk: d.risk,
        was: d.was,
        asks: d.asks,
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
