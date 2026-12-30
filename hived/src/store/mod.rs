//! Storage: [`SqliteStore`], implementing `tools::HiveTools` and `http::Store` over `db`.
//! Built in task H1 (docs/v1-plan.md). Contract: docs/hived-contract.md.
//!
//! One `SqliteStore` holds one connection. Every `hived` process on the machine opens its own
//! store on the same file; writes that check-then-change (a claim, a move) run in a
//! `BEGIN IMMEDIATE` transaction, so they are serialized across processes, and the unique
//! open-assignment index backs the claim up.
//!
//! The tools act on the bound project ([`SqliteStore::with_project`]); `Store` (HTTP) and the
//! imports name their project.

mod actions;
mod board_edit;
mod conveyor;
mod deliveries;
#[cfg(test)]
mod deliveries_edges;
mod import;
pub mod overlap;
pub mod records;
mod state;
pub mod time;
mod tools_impl;
mod widen;

pub use board_edit::BoardImport;
pub use deliveries::mark_unverified;
pub use import::EventImport;

use crate::db;
use crate::event::Event;
use crate::model::{AlwaysAsk, Autonomy, CheckItem, Level, Risk, Stage, Task};
use crate::tools::{Claim, Overlap, Overlaps, RatedBy, Rating, Risks, TaskView, ToolError};
use anyhow::Context;
use overlap::Pattern;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

/// Every character that ends a line: none may be in a one-line reason.
const BREAKS: [char; 7] = [
    '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
];

/// The environment variable holding the Claude Code session id in `hived --mcp`.
pub const SESSION_ENV: &str = "CLAUDE_CODE_SESSION_ID";

pub struct SqliteStore {
    /// Shared with the stores [`acting_for`](Self::acting_for) makes, never across processes.
    conn: Arc<Mutex<Connection>>,
    project: Option<String>,
    session: Option<String>,
    /// Who the tools' events name instead of the claim's agent: `you` for actions taken in
    /// the dashboard or app (docs/v2-plan.md#new-routes). Those events carry no level or session.
    actor: Option<String>,
    /// This process was started in a linked worktree, so it serves a child session, which
    /// may not `decide`.
    worktree: bool,
}

impl SqliteStore {
    /// Wraps an open connection that already has the schema (`db::open`).
    pub fn new(conn: Connection) -> Self {
        SqliteStore {
            conn: Arc::new(Mutex::new(conn)),
            project: None,
            session: None,
            actor: None,
            worktree: false,
        }
    }

    /// Says whether the session this store serves works in a linked worktree (a child).
    pub fn with_worktree(mut self, worktree: bool) -> Self {
        self.worktree = worktree;
        self
    }

    /// Opens (creating if needed) the database at `path`; see [`db::open`].
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        Ok(Self::new(db::open(path)?))
    }

    /// A private in-memory database, for tests.
    pub fn open_in_memory() -> anyhow::Result<Self> {
        Ok(Self::new(db::open_in_memory()?))
    }

    /// Binds the tools to a project (`project.name` in `hive.toml`). Without one, or until the
    /// project is registered, every tool fails with `NoProject`.
    pub fn with_project(mut self, project: impl Into<String>) -> Self {
        self.project = Some(project.into());
        self
    }

    /// The Claude Code session this store serves: recorded on claims, agents and events, so
    /// the hooks' `session.end` for it stops the agents its claims started.
    pub fn with_session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }

    /// [`with_session`](Self::with_session) from `$CLAUDE_CODE_SESSION_ID`, which Claude Code
    /// sets for the MCP servers it starts (the same id the hooks get as `session_id`).
    /// Unset or empty: no session, as in v1.
    pub fn with_env_session(self) -> Self {
        self.with_session_from(std::env::var(SESSION_ENV).ok())
    }

    /// [`with_session`](Self::with_session) when `session` holds an id; blank means none.
    pub fn with_session_from(mut self, session: Option<String>) -> Self {
        self.session = session
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub fn project_name(&self) -> Option<&str> {
        self.project.as_deref()
    }

    /// Adds or updates a project: its main checkout and `hive.toml` text.
    pub fn register_project(&self, name: &str, root: &str, config: &str) -> anyhow::Result<()> {
        anyhow::ensure!(!name.trim().is_empty(), "project name is empty");
        self.lock().execute(
            "INSERT INTO projects (name, root, config, updated_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(name) DO UPDATE SET root = ?2, config = ?3, updated_at = ?4",
            params![name, root, config, time::now()],
        )?;
        Ok(())
    }

    /// Runs `f` in a transaction with the [`Policies`] it needs. Reading `hive.toml` runs git,
    /// which is never done under the store's lock or in a transaction: when `wanted` names a
    /// project not read yet, the transaction and lock are let go, it is read, and the
    /// transaction starts over. Commits on `Ok`.
    fn in_tx<T, E>(
        &self,
        behavior: TransactionBehavior,
        fail: impl Fn(rusqlite::Error) -> E,
        wanted: impl Fn(&Connection) -> rusqlite::Result<Vec<String>>,
        f: impl FnOnce(&Transaction<'_>, &Policies) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut policies = Policies::default();
        loop {
            let unread: Vec<(String, Option<String>)> = {
                let mut conn = self.lock();
                let tx = conn.transaction_with_behavior(behavior).map_err(&fail)?;
                let unread: Vec<(String, Option<String>)> = wanted(&tx)
                    .map_err(&fail)?
                    .into_iter()
                    .filter(|p| !policies.0.contains_key(p))
                    .map(|p| {
                        let root = tx
                            .query_row("SELECT root FROM projects WHERE name = ?1", [&p], |r| {
                                r.get(0)
                            })
                            .optional()?;
                        Ok((p, root))
                    })
                    .collect::<rusqlite::Result<_>>()
                    .map_err(&fail)?;
                if unread.is_empty() {
                    let out = f(&tx, &policies)?;
                    tx.commit().map_err(&fail)?;
                    return Ok(out);
                }
                unread
            };
            for (project, root) in unread {
                let policy = root.map(|r| Policy::at(Path::new(&r))).unwrap_or_default();
                policies.0.insert(project, policy);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves no half-done transaction (it rolls back on drop).
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn storage(e: impl std::fmt::Display) -> ToolError {
    ToolError::Storage(e.to_string())
}

fn project_exists(conn: &Connection, project: &str) -> rusqlite::Result<bool> {
    conn.query_row("SELECT 1 FROM projects WHERE name = ?1", [project], |_| {
        Ok(())
    })
    .optional()
    .map(|r| r.is_some())
}

/// A `tasks` row.
#[derive(Debug, Clone)]
pub(crate) struct TaskRow {
    /// `owner` is filled from the open assignment.
    pub task: Task,
    pub blocked_from: Option<Stage>,
    pub blocked_reason: Option<String>,
    pub stage_since: String,
    pub risk: Option<Risk>,
    pub risk_reason: Option<String>,
    /// The level the person set: a session never goes below it.
    pub risk_person: Option<Risk>,
    pub asks: Option<AlwaysAsk>,
}

/// `T12` → 12, for board order. Other ids sort after, by text.
fn board_key(id: &str) -> (u64, String) {
    let n = id
        .strip_prefix('T')
        .and_then(|d| d.parse().ok())
        .unwrap_or(u64::MAX);
    (n, id.to_string())
}

fn json_list<T: serde::de::DeserializeOwned>(text: String) -> rusqlite::Result<Vec<T>> {
    serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into())
    })
}

fn parse_name<T: std::str::FromStr>(text: String) -> rusqlite::Result<T>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    text.parse().map_err(|e: T::Err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into())
    })
}

/// A task's level in SQL: one a hived from before T37 can't read or mustn't decide on is kept as
/// `high` with the real level in `risk_level` (migration 0010).
const RISK_SQL: &str =
    "CASE WHEN risk = 'high' AND risk_level IS NOT NULL THEN risk_level ELSE risk END";

/// What `risk` and `risk_level` hold for a level, on a task that always asks or not.
fn risk_columns(risk: Option<Risk>, asks: bool) -> (Option<&'static str>, Option<&'static str>) {
    match risk {
        Some(r) if r == Risk::Medium || (asks && r == Risk::Low) => {
            (Some(Risk::High.as_str()), Some(r.as_str()))
        }
        other => (other.map(Risk::as_str), None),
    }
}

/// Every task of a project in board order, with `owner` from open assignments.
pub(crate) fn load_tasks(conn: &Connection, project: &str) -> rusqlite::Result<Vec<TaskRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, title, stage, depends, files, spec, done_when, blocked_from, blocked_reason, stage_since, role, {RISK_SQL}, risk_reason, risk_person, asks
         FROM tasks WHERE project = ?1"
    ))?;
    let mut rows = stmt
        .query_map([project], |r| {
            let blocked_from: Option<String> = r.get(7)?;
            Ok(TaskRow {
                task: Task {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    stage: parse_name(r.get(2)?)?,
                    depends: json_list(r.get(3)?)?,
                    owner: None,
                    files: json_list(r.get(4)?)?,
                    spec: r.get(5)?,
                    done_when: json_list::<CheckItem>(r.get(6)?)?,
                    role: r
                        .get::<_, Option<String>>(10)?
                        .map(parse_name)
                        .transpose()?,
                },
                blocked_from: blocked_from.map(parse_name).transpose()?,
                blocked_reason: r.get(8)?,
                stage_since: r.get(9)?,
                risk: r
                    .get::<_, Option<String>>(11)?
                    .map(parse_name)
                    .transpose()?,
                risk_reason: r.get(12)?,
                risk_person: r
                    .get::<_, Option<String>>(13)?
                    .map(parse_name)
                    .transpose()?,
                asks: r
                    .get::<_, Option<String>>(14)?
                    .map(parse_name)
                    .transpose()?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.sort_by_key(|r| board_key(&r.task.id));
    let claims = open_claims(conn, project)?;
    for r in &mut rows {
        r.task.owner = claims.get(&r.task.id).map(|c| c.branch.clone());
    }
    Ok(rows)
}

/// The ratings of the project's tasks that have a level.
pub(crate) fn load_risks(conn: &Connection, project: &str) -> rusqlite::Result<Risks> {
    conn.prepare(&format!(
        "SELECT id, {RISK_SQL}, risk_reason, risk_person, asks FROM tasks
         WHERE project = ?1 AND risk IS NOT NULL"
    ))?
    .query_map([project], |r| {
        let risk = parse_name::<Risk>(r.get(1)?)?;
        let person = r
            .get::<_, Option<String>>(3)?
            .map(parse_name::<Risk>)
            .transpose()?;
        let asks = r
            .get::<_, Option<String>>(4)?
            .map(parse_name::<AlwaysAsk>)
            .transpose()?;
        let marked = asks.is_some_and(AlwaysAsk::hiveds_own);
        let by = if person == Some(risk) && !marked {
            RatedBy::You
        } else {
            RatedBy::Hive
        };
        let rating = Rating {
            risk: Some(risk),
            risk_reason: r.get(2)?,
            risk_by: Some(by),
            asks,
        };
        Ok((r.get(0)?, rating))
    })?
    .collect()
}

/// Open assignments by task id.
pub(crate) fn open_claims(
    conn: &Connection,
    project: &str,
) -> rusqlite::Result<HashMap<String, Claim>> {
    let mut stmt = conn.prepare(
        "SELECT a.task, g.role, g.level, a.branch, a.session, a.started_at
         FROM assignments a JOIN agents g ON g.id = a.agent
         WHERE a.project = ?1 AND a.ended_at IS NULL",
    )?;
    stmt.query_map([project], |r| {
        Ok((
            r.get::<_, String>(0)?,
            Claim {
                agent: r.get(1)?,
                level: parse_name::<Level>(r.get(2)?)?,
                branch: r.get(3)?,
                session: r.get(4)?,
                since: r.get(5)?,
            },
        ))
    })?
    .collect()
}

/// Stages whose work is in a worktree right now: `next_ready`'s overlap check looks at these.
pub(crate) const IN_PROGRESS: [Stage; 3] = [Stage::Building, Stage::Verifying, Stage::Review];

/// `a` depends on `b`, directly or through other tasks.
fn depends_on(a: &str, b: &str, by_id: &HashMap<&str, &TaskRow>) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![a];
    while let Some(t) = stack.pop() {
        if !seen.insert(t) {
            continue;
        }
        if let Some(row) = by_id.get(t) {
            for d in &row.task.depends {
                if d == b {
                    return true;
                }
                stack.push(d);
            }
        }
    }
    false
}

/// Dependencies of `row` that are not `done` (missing ones count as not done).
pub(crate) fn waiting_on(row: &TaskRow, rows: &[TaskRow]) -> Vec<String> {
    row.task
        .depends
        .iter()
        .filter(|d| {
            !rows
                .iter()
                .any(|o| &o.task.id == *d && o.task.stage == Stage::Done)
        })
        .cloned()
        .collect()
}

/// What hived reads from the main checkout's `hive.toml` (docs/config.md): how tasks may run
/// side by side, and whether plans wait for approval. The default, also when the file can't be
/// read, refuses any overlap.
#[derive(Debug)]
pub(crate) struct Policy {
    /// `[organiser] overlap = "rebase"`: overlapping files are allowed and rebased at merge.
    rebase: bool,
    /// `project.serial_files`: no two tasks holding them may both be able to change these.
    serial: Vec<String>,
    /// `[workflow] approve_plans = "yes"`: tasks in `spec` need you.
    pub(crate) approve_plans: bool,
    /// `[organiser] conveyor = "on"`: the organiser may `decide`.
    pub(crate) conveyor: bool,
    /// `[organiser] autonomy`: the risk levels it may decide on.
    pub(crate) autonomy: Autonomy,
    /// Merges ask the person: unless `[workflow] needs_you` is `failures` or `manual-checks`.
    pub(crate) merges_ask: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Policy::NONE
    }
}

/// The [`Policy`] of each project a transaction needs ([`SqliteStore::in_tx`]).
#[derive(Debug, Default)]
pub(crate) struct Policies(HashMap<String, Policy>);

impl Policies {
    /// The project's, or the default when nothing in the transaction depends on it.
    pub(crate) fn get(&self, project: &str) -> &Policy {
        static DEFAULT: Policy = Policy::NONE;
        self.0.get(project).unwrap_or(&DEFAULT)
    }
}

impl Policy {
    /// Nothing turned on.
    const NONE: Policy = Policy {
        rebase: false,
        serial: Vec::new(),
        approve_plans: false,
        conveyor: false,
        autonomy: Autonomy::Careful,
        merges_ask: true,
    };

    /// Reads `hive.toml` in the project's main checkout: not `projects.config`, which may be a
    /// task worktree's older copy. Runs git.
    fn at(root: &Path) -> Policy {
        let Ok(s) = crate::settings::load(&crate::settings::file(root)) else {
            return Policy::default();
        };
        let is = |key: &str, value: &str| s.values.get(key).map(String::as_str) == Some(value);
        Policy {
            rebase: is("organiser.overlap", "rebase"),
            serial: s
                .values
                .get("project.serial_files")
                .map(|v| serial_entries(v))
                .unwrap_or_default(),
            approve_plans: is("workflow.approve_plans", "yes"),
            conveyor: is("organiser.conveyor", "on"),
            autonomy: Autonomy::parse(s.values.get("organiser.autonomy").map(String::as_str)),
            merges_ask: !(is("workflow.needs_you", "failures")
                || is("workflow.needs_you", "manual-checks")),
        }
    }
}

/// Whether anything a transaction answers can depend on the project's `hive.toml`: a task that
/// holds files (running, or claimed and waiting), or, with `waiting`, anything that could need
/// you: a plan in `spec`, a task in `needs-you` or an open question.
fn needs_policy(conn: &Connection, project: &str, waiting: bool) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM tasks t WHERE t.project = ?1 AND (
           t.stage IN ('building', 'verifying', 'review')
           OR (?2 AND t.stage IN ('spec', 'needs-you'))
           OR (t.stage IN ('needs-you', 'blocked') AND EXISTS (SELECT 1 FROM assignments a
                 WHERE a.project = t.project AND a.task = t.id AND a.ended_at IS NULL))))
           OR (?2 AND EXISTS (SELECT 1 FROM questions q
                 WHERE q.project = ?1 AND q.status = 'open'))",
        params![project, waiting],
        |r| r.get(0),
    )
}

/// `project.serial_files` as written: a comma-separated string, or a one-line TOML array of
/// strings (`["a", "b"]`; a glob such as `[ab].lock` is not one).
fn serial_entries(value: &str) -> Vec<String> {
    let inner = value
        .trim()
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'));
    let Some(mut rest) = inner
        .map(str::trim_start)
        .filter(|v| v.starts_with(['"', '\'']))
    else {
        return split_patterns(value);
    };
    let mut out = vec![];
    while let Some(start) = rest.find(['"', '\'']) {
        let quote = &rest[start..start + 1];
        let body = &rest[start + 1..];
        let Some(end) = body.find(quote) else { break };
        out.extend(split_patterns(&body[..end]));
        rest = &body[end + 1..];
    }
    out
}

/// `a, b/{c,d}` → `a`, `b/{c,d}`: split on the commas outside braces.
fn split_patterns(list: &str) -> Vec<String> {
    let (mut out, mut part, mut depth) = (vec![], String::new(), 0usize);
    for c in list.chars().chain([',']) {
        match c {
            ',' if depth == 0 => {
                let p = std::mem::take(&mut part);
                if !p.trim().is_empty() {
                    out.push(p.trim().to_string());
                }
                continue;
            }
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        part.push(c);
    }
    out
}

/// A task that holds its serial files: at work, or claimed and waiting for you or blocked (it
/// comes back to work, so another may not take them meanwhile).
fn holds_serial(row: &TaskRow) -> bool {
    IN_PROGRESS.contains(&row.task.stage)
        || (matches!(row.task.stage, Stage::NeedsYou | Stage::Blocked) && row.task.owner.is_some())
}

/// One task that `row` meets.
#[derive(Debug)]
pub(crate) struct Clash {
    pub task: String,
    /// Its `files` patterns that meet `row`'s; empty when one of the two depends on the other
    /// (docs/board-format.md#rules), so their files don't count.
    pub files: Vec<String>,
    /// When both can change serial files (the same one or not): the entries they can change.
    /// A dependency doesn't excuse these: both are running.
    pub serial: Vec<String>,
    /// It is claimed but not at work: only serial files count against it.
    pub waiting: bool,
}

/// A board as the clash rules see it. What every task is compared with is worked out once: a
/// read asks about each task, inside the claim's write transaction.
pub(crate) struct Running<'a> {
    by_id: HashMap<&'a str, &'a TaskRow>,
    policy: &'a Policy,
    serial: Vec<Pattern>,
    /// The tasks holding files, board order.
    holders: Vec<Holder<'a>>,
}

struct Holder<'a> {
    row: &'a TaskRow,
    files: Vec<Pattern>,
    /// Per entry of `Policy::serial`: this task can change it.
    serial: Vec<bool>,
}

fn patterns(list: &[String]) -> Vec<Pattern> {
    list.iter().map(|p| Pattern::new(p)).collect()
}

/// Which of the `serial` entries `files` can change.
fn touched(files: &[Pattern], serial: &[Pattern]) -> Vec<bool> {
    serial
        .iter()
        .map(|s| files.iter().any(|f| f.overlaps(s)))
        .collect()
}

impl<'a> Running<'a> {
    pub fn new(rows: &'a [TaskRow], policy: &'a Policy) -> Self {
        let serial = patterns(&policy.serial);
        let holders = rows
            .iter()
            .filter(|r| holds_serial(r))
            .map(|row| {
                let files = patterns(&row.task.files);
                Holder {
                    row,
                    serial: touched(&files, &serial),
                    files,
                }
            })
            .collect();
        Running {
            by_id: rows.iter().map(|r| (r.task.id.as_str(), r)).collect(),
            policy,
            serial,
            holders,
        }
    }

    /// The tasks in progress that `row` overlaps, and those holding serial files it shares.
    /// `claim_task`, readiness, the dashboard's start and `edit_task` all decide from this.
    pub fn clashes(&self, row: &TaskRow) -> Vec<Clash> {
        if self.holders.is_empty() {
            return vec![];
        }
        let my_files = patterns(&row.task.files);
        // Only worth asking when some other task holds a serial file.
        let mine = if self
            .holders
            .iter()
            .any(|h| h.row.task.id != row.task.id && h.serial.contains(&true))
        {
            touched(&my_files, &self.serial)
        } else {
            vec![]
        };
        self.holders
            .iter()
            .filter(|h| h.row.task.id != row.task.id)
            .filter_map(|h| {
                let o = h.row;
                let waiting = !IN_PROGRESS.contains(&o.task.stage);
                let mut files: Vec<String> = if waiting {
                    vec![]
                } else {
                    let met = h.files.iter().zip(&o.task.files);
                    met.filter(|(f, _)| my_files.iter().any(|g| f.overlaps(g)))
                        .map(|(_, name)| name.clone())
                        .collect()
                };
                if !files.is_empty()
                    && (depends_on(&row.task.id, &o.task.id, &self.by_id)
                        || depends_on(&o.task.id, &row.task.id, &self.by_id))
                {
                    files.clear();
                }
                let serial: Vec<String> = if mine.contains(&true) && h.serial.contains(&true) {
                    let either = mine.iter().zip(&h.serial).map(|(m, t)| *m || *t);
                    let entries = self.policy.serial.iter().zip(either);
                    entries
                        .filter(|(_, e)| *e)
                        .map(|(s, _)| s.clone())
                        .collect()
                } else {
                    vec![]
                };
                (!files.is_empty() || !serial.is_empty()).then(|| Clash {
                    task: o.task.id.clone(),
                    files,
                    serial,
                    waiting,
                })
            })
            .collect()
    }

    pub fn blocked(&self, row: &TaskRow) -> Option<Blocked> {
        decide(&self.clashes(row), self.policy)
    }

    /// The overlaps to warn about for `row` (see [`overlaps`]).
    fn warned(&self, row: &TaskRow) -> Vec<Overlap> {
        let running = IN_PROGRESS.contains(&row.task.stage);
        if !self.policy.rebase || !(running || startable(row, &self.by_id)) {
            return vec![];
        }
        let all = self.clashes(row);
        if !running && decide(&all, self.policy).is_some() {
            return vec![];
        }
        all.into_iter()
            .filter(|c| !c.files.is_empty())
            .map(|c| Overlap {
                task: c.task,
                files: c.files,
            })
            .collect()
    }
}

/// Why `row` can't run alongside what is running.
#[derive(Debug)]
pub(crate) enum Blocked {
    /// `overlap = "refuse"` and files meet: each running task and its patterns that do.
    Files(Vec<(String, Vec<String>)>),
    /// Serial files, under either setting: the tasks holding them, which of those are not at
    /// work (`waiting`), and the serial entries.
    Serial {
        with: Vec<String>,
        waiting: Vec<String>,
        files: Vec<String>,
    },
}

impl Blocked {
    /// The tools' error for task `id`.
    pub fn error(self, id: &str) -> ToolError {
        let id = id.to_string();
        match self {
            Blocked::Files(each) => ToolError::FilesOverlap {
                id,
                with: each.into_iter().map(|(task, _)| task).collect(),
            },
            Blocked::Serial {
                with,
                waiting,
                files,
            } => ToolError::SerialFiles {
                id,
                with,
                waiting,
                files,
            },
        }
    }
}

/// [`Running::blocked`] for an edit of a task at work, `old` → `row`: only what the edit adds or widens
/// counts, so a task can still be narrowed after the setting changed. A pattern one of the old
/// ones covers reaches nothing new.
pub(crate) fn blocked_by_edit(
    old: &TaskRow,
    old_rows: &[TaskRow],
    row: &TaskRow,
    rows: &[TaskRow],
    policy: &Policy,
) -> Option<Blocked> {
    let before = Running::new(old_rows, policy).clashes(old);
    let new: Vec<&String> = row
        .task
        .files
        .iter()
        .filter(|n| !old.task.files.iter().any(|o| overlap::covers(o, n)))
        .collect();
    let meets = |patterns: &[String]| {
        new.iter()
            .any(|n| patterns.iter().any(|p| overlap::patterns_overlap(n, p)))
    };
    let mut all = Running::new(rows, policy).clashes(row);
    for c in &mut all {
        let Some(was) = before.iter().find(|b| b.task == c.task) else {
            continue;
        };
        if !was.files.is_empty() && !meets(&c.files) {
            c.files.clear();
        }
        if !was.serial.is_empty() && !meets(&policy.serial) {
            c.serial.clear();
        }
    }
    decide(&all, policy)
}

fn decide(all: &[Clash], policy: &Policy) -> Option<Blocked> {
    if !policy.rebase {
        let each: Vec<(String, Vec<String>)> = all
            .iter()
            .filter(|c| !c.files.is_empty())
            .map(|c| (c.task.clone(), c.files.clone()))
            .collect();
        if !each.is_empty() {
            return Some(Blocked::Files(each));
        }
    }
    let serial: Vec<&Clash> = all.iter().filter(|c| !c.serial.is_empty()).collect();
    if serial.is_empty() {
        return None;
    }
    let mut files: Vec<String> = vec![];
    for f in serial.iter().flat_map(|c| &c.serial) {
        if !files.contains(f) {
            files.push(f.clone());
        }
    }
    Some(Blocked::Serial {
        with: serial.iter().map(|c| c.task.clone()).collect(),
        waiting: serial
            .iter()
            .filter(|c| c.waiting)
            .map(|c| c.task.clone())
            .collect(),
        files,
    })
}

/// Planned with every dependency done: what's left is whether it can run alongside the rest.
fn startable(row: &TaskRow, by_id: &HashMap<&str, &TaskRow>) -> bool {
    row.task.stage == Stage::Planned
        && row.task.depends.iter().all(|d| {
            by_id
                .get(d.as_str())
                .is_some_and(|o| o.task.stage == Stage::Done)
        })
}

/// The [`Overlaps`] to warn about: only under `rebase`, on running tasks and on planned ones
/// that could start (one that serial files hold back won't run beside anything yet). With
/// `only`, just that task's.
pub(crate) fn overlaps(
    conn: &Connection,
    project: &str,
    policy: &Policy,
    only: Option<&str>,
) -> rusqlite::Result<Overlaps> {
    if !policy.rebase {
        return Ok(Overlaps::new());
    }
    let rows = load_tasks(conn, project)?;
    let running = Running::new(&rows, policy);
    Ok(rows
        .iter()
        .filter(|r| only.is_none_or(|id| r.task.id == id))
        .map(|r| (r.task.id.clone(), running.warned(r)))
        .filter(|(_, each)| !each.is_empty())
        .collect())
}

/// Every task of a project as `TaskView`s, board order.
pub(crate) fn task_views(
    conn: &Connection,
    project: &str,
    policy: &Policy,
) -> rusqlite::Result<Vec<TaskView>> {
    let rows = load_tasks(conn, project)?;
    let running = Running::new(&rows, policy);
    let is_ready = |r: &TaskRow| startable(r, &running.by_id) && running.blocked(r).is_none();
    let mut claims = open_claims(conn, project)?;
    let approved = approved_tasks(conn, project)?;
    let asked: HashSet<String> = tools_impl::load_questions(conn, project, true)?
        .into_iter()
        .filter_map(|q| q.task)
        .collect();
    let mut requests = open_start_requests(conn, project)?;
    let mut views: Vec<TaskView> = rows
        .iter()
        .map(|r| TaskView {
            task: r.task.clone(),
            ready: is_ready(r),
            claim: claims.remove(&r.task.id),
            stage_since: r.stage_since.clone(),
            blocked_reason: r.blocked_reason.clone(),
            approved: r.task.stage == Stage::NeedsYou && approved.contains(&r.task.id),
            needs_you_reason: None,
            start_requested: requests.remove(&r.task.id).map(|(_, ts)| ts),
        })
        .collect();
    for v in views.iter_mut().filter(|v| v.task.stage == Stage::NeedsYou) {
        v.needs_you_reason = Some(if asked.contains(&v.task.id) {
            crate::event::NeedsYouReason::Answer
        } else {
            state::reason_from_events(conn, project, v)?
        });
    }
    Ok(views)
}

/// The planned tasks the person asked to start that nothing has answered yet: task → (event id,
/// ts). Only hived's own `start.requested` from you count (not a hook's); a later
/// `task.stage`, `task.claim` or `task.release` answers it, so leaving planned and coming
/// back is a new state.
pub(crate) fn open_start_requests(
    conn: &Connection,
    project: &str,
) -> rusqlite::Result<HashMap<String, (i64, String)>> {
    let mut stmt = conn.prepare(
        "SELECT e.task, e.id, e.ts FROM events e JOIN tasks t ON t.project = e.project AND t.id = e.task
         WHERE e.project = ?1 AND e.kind = 'start.requested' AND e.agent = 'you'
           AND json_extract(e.data, '$.unverified') IS NULL AND t.stage = 'planned'
           AND e.id = (SELECT MAX(x.id) FROM events x
                        WHERE x.project = e.project AND x.task = e.task
                          AND x.kind IN ('start.requested', 'task.stage', 'task.claim', 'task.release')
                          AND (x.kind != 'start.requested'
                               OR (x.agent = 'you' AND json_extract(x.data, '$.unverified') IS NULL)))",
    )?;
    stmt.query_map([project], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect()
}

/// Tasks with a `merge.approved` from you newer than their latest `task.stage`: approved since
/// they last moved. One that came in over `POST /events` or an events file doesn't count. `TaskView.approved` also needs the task to still be in `needs-you`.
pub(crate) fn approved_tasks(
    conn: &Connection,
    project: &str,
) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT task FROM events WHERE project = ?1 AND task IS NOT NULL
           AND (kind = 'task.stage'
                OR (kind = 'merge.approved' AND agent = 'you'
                    AND json_extract(data, '$.unverified') IS NULL))
         GROUP BY task
         HAVING MAX(CASE WHEN kind = 'merge.approved' THEN id END)
              > COALESCE(MAX(CASE WHEN kind = 'task.stage' THEN id END), 0)",
    )?;
    stmt.query_map([project], |r| r.get(0))?.collect()
}

pub(crate) fn task_view(
    conn: &Connection,
    project: &str,
    id: &str,
    policy: &Policy,
) -> rusqlite::Result<Option<TaskView>> {
    Ok(task_views(conn, project, policy)?
        .into_iter()
        .find(|v| v.task.id == id))
}

/// Stores an event (its `id` is ignored) and returns the new id.
pub(crate) fn insert_event(conn: &Connection, e: &Event) -> rusqlite::Result<i64> {
    let data = if e.data.is_null() {
        "{}".to_string()
    } else {
        e.data.to_string()
    };
    conn.execute(
        "INSERT INTO events (ts, project, kind, task, agent, level, session, branch, data)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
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
    )?;
    Ok(conn.last_insert_rowid())
}

pub(crate) const EVENT_COLUMNS: &str =
    "id, ts, project, kind, task, agent, level, session, branch, data";

/// `kind IN (...)` over the kinds this build knows. Lists of events read only these, so a
/// copy of hived older than the database (still running in some session after an upgrade)
/// skips kinds added later instead of failing every read.
pub(crate) fn known_kinds() -> String {
    let kinds: Vec<String> = crate::event::EventKind::ALL
        .iter()
        .map(|k| format!("'{}'", k.as_str()))
        .collect();
    format!("kind IN ({})", kinds.join(", "))
}

pub(crate) fn event_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Event> {
    let level: Option<String> = r.get(6)?;
    let data: String = r.get(9)?;
    Ok(Event {
        id: Some(r.get(0)?),
        ts: r.get(1)?,
        project: r.get(2)?,
        kind: parse_name(r.get(3)?)?,
        task: r.get(4)?,
        agent: r.get(5)?,
        level: level.map(parse_name).transpose()?,
        session: r.get(7)?,
        branch: r.get(8)?,
        data: serde_json::from_str(&data).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, e.into())
        })?,
    })
}

/// Reads a file, naming it in the error.
fn read(path: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}
