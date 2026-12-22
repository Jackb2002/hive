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
mod deliveries;
#[cfg(test)]
mod deliveries_edges;
mod import;
pub mod overlap;
mod state;
pub mod time;
mod tools_impl;

pub use board_edit::BoardImport;
pub use deliveries::mark_unverified;
pub use import::EventImport;

use crate::db;
use crate::event::Event;
use crate::model::{CheckItem, Level, Stage, Task};
use crate::tools::{Claim, Overlap, Overlaps, TaskView, ToolError};
use anyhow::Context;
use rusqlite::{Connection, OptionalExtension, params};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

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
}

impl SqliteStore {
    /// Wraps an open connection that already has the schema (`db::open`).
    pub fn new(conn: Connection) -> Self {
        SqliteStore {
            conn: Arc::new(Mutex::new(conn)),
            project: None,
            session: None,
            actor: None,
        }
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

    /// Reads the project's [`Policy`] now, before a write transaction, when a task is at work
    /// and so the write may depend on it. Git runs outside the store's lock.
    fn preload_policy(&self, project: &str) -> LazyPolicy {
        let root: Option<String> = {
            let conn = self.lock();
            let at_work = load_tasks(&conn, project).is_ok_and(|rows| running(&rows));
            at_work
                .then(|| {
                    conn.query_row(
                        "SELECT root FROM projects WHERE name = ?1",
                        [project],
                        |r| r.get(0),
                    )
                    .ok()
                })
                .flatten()
        };
        match root {
            Some(r) => LazyPolicy::from(Policy::at(Path::new(&r))),
            None => LazyPolicy::new(),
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

/// Every task of a project in board order, with `owner` from open assignments.
pub(crate) fn load_tasks(conn: &Connection, project: &str) -> rusqlite::Result<Vec<TaskRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, stage, depends, files, spec, done_when, blocked_from, blocked_reason, stage_since, role
         FROM tasks WHERE project = ?1",
    )?;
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

/// What the main checkout's `hive.toml` says about tasks running side by side
/// (docs/config.md). The default, also when the file can't be read, refuses any overlap.
#[derive(Debug, Default)]
pub(crate) struct Policy {
    /// `[organiser] overlap = "rebase"`: overlapping files are allowed and rebased at merge.
    rebase: bool,
    /// `project.serial_files`: no two running tasks may both be able to change these.
    serial: Vec<String>,
}

/// A [`Policy`] read at most once, and only when something depends on it: reading runs git, so
/// writes fill it before taking their transaction ([`SqliteStore::preload_policy`]).
pub(crate) type LazyPolicy = OnceCell<Policy>;

impl Policy {
    /// Reads the project's `hive.toml` in its main checkout: not `projects.config`, which may
    /// be a task worktree's older copy.
    fn load(conn: &Connection, project: &str) -> Policy {
        let root: Option<String> = conn
            .query_row(
                "SELECT root FROM projects WHERE name = ?1",
                [project],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        root.map(|r| Policy::at(Path::new(&r))).unwrap_or_default()
    }

    fn at(root: &Path) -> Policy {
        let Ok(s) = crate::settings::load(&crate::settings::file(root)) else {
            return Policy::default();
        };
        Policy {
            rebase: s.values.get("organiser.overlap").map(String::as_str) == Some("rebase"),
            serial: s
                .values
                .get("project.serial_files")
                .map(|v| split_patterns(v))
                .unwrap_or_default(),
        }
    }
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

/// One running task that `row` meets.
#[derive(Debug)]
pub(crate) struct Clash {
    pub task: String,
    /// Its `files` patterns that meet `row`'s; empty when one of the two depends on the other
    /// (docs/board-format.md#rules), so their files don't count.
    pub files: Vec<String>,
    /// When both can change serial files (the same one or not): the entries they can change.
    /// A dependency doesn't excuse these: both are running.
    pub serial: Vec<String>,
}

/// The tasks in progress that `row` overlaps or shares serial files with. `claim_task`,
/// readiness, the dashboard's start and `edit_task` all decide from this.
pub(crate) fn clashes(row: &TaskRow, rows: &[TaskRow], policy: &Policy) -> Vec<Clash> {
    let by_id: HashMap<&str, &TaskRow> = rows.iter().map(|r| (r.task.id.as_str(), r)).collect();
    let touched = |files: &[String]| -> Vec<&String> {
        policy
            .serial
            .iter()
            .filter(|s| files.iter().any(|f| overlap::patterns_overlap(f, s)))
            .collect()
    };
    let mine = touched(&row.task.files);
    rows.iter()
        .filter(|o| o.task.id != row.task.id && IN_PROGRESS.contains(&o.task.stage))
        .filter_map(|o| {
            let ordered = depends_on(&row.task.id, &o.task.id, &by_id)
                || depends_on(&o.task.id, &row.task.id, &by_id);
            let files: Vec<String> = o
                .task
                .files
                .iter()
                .filter(|f| {
                    !ordered
                        && row
                            .task
                            .files
                            .iter()
                            .any(|g| overlap::patterns_overlap(f, g))
                })
                .cloned()
                .collect();
            let theirs = touched(&o.task.files);
            let serial: Vec<String> = if mine.is_empty() || theirs.is_empty() {
                vec![]
            } else {
                policy
                    .serial
                    .iter()
                    .filter(|s| mine.contains(s) || theirs.contains(s))
                    .cloned()
                    .collect()
            };
            (!files.is_empty() || !serial.is_empty()).then(|| Clash {
                task: o.task.id.clone(),
                files,
                serial,
            })
        })
        .collect()
}

/// Why `row` can't run alongside what is running.
#[derive(Debug)]
pub(crate) enum Blocked {
    /// `overlap = "refuse"` and files meet: each running task and its patterns that do.
    Files(Vec<(String, Vec<String>)>),
    /// Serial files, under either setting: the running tasks, and the serial entries.
    Serial {
        with: Vec<String>,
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
            Blocked::Serial { with, files } => ToolError::SerialFiles { id, with, files },
        }
    }
}

pub(crate) fn blocked(row: &TaskRow, rows: &[TaskRow], policy: &Policy) -> Option<Blocked> {
    let all = clashes(row, rows, policy);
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
        files,
    })
}

/// Planned with every dependency done: what's left is whether it can run alongside the rest.
fn startable(row: &TaskRow, rows: &[TaskRow]) -> bool {
    row.task.stage == Stage::Planned && waiting_on(row, rows).is_empty()
}

fn running(rows: &[TaskRow]) -> bool {
    rows.iter().any(|r| IN_PROGRESS.contains(&r.task.stage))
}

/// The [`Overlaps`] to warn about: only under `rebase`, on startable and running tasks.
pub(crate) fn overlaps(
    conn: &Connection,
    project: &str,
    policy: &LazyPolicy,
) -> rusqlite::Result<Overlaps> {
    let rows = load_tasks(conn, project)?;
    let listed: Vec<&TaskRow> = rows
        .iter()
        .filter(|r| IN_PROGRESS.contains(&r.task.stage) || startable(r, &rows))
        .collect();
    // Without a task at work there is nothing to meet, and no reason to read the setting.
    let meets = running(&rows)
        && listed.iter().any(|r| {
            rows.iter().any(|o| {
                o.task.id != r.task.id
                    && IN_PROGRESS.contains(&o.task.stage)
                    && overlap::lists_overlap(&r.task.files, &o.task.files)
            })
        });
    if !meets {
        return Ok(Overlaps::new());
    }
    let policy = policy.get_or_init(|| Policy::load(conn, project));
    if !policy.rebase {
        return Ok(Overlaps::new());
    }
    Ok(listed
        .into_iter()
        .filter_map(|r| {
            let each: Vec<Overlap> = clashes(r, &rows, policy)
                .into_iter()
                .filter(|c| !c.files.is_empty())
                .map(|c| Overlap {
                    task: c.task,
                    files: c.files,
                })
                .collect();
            (!each.is_empty()).then(|| (r.task.id.clone(), each))
        })
        .collect())
}

/// Every task of a project as `TaskView`s, board order.
pub(crate) fn task_views(
    conn: &Connection,
    project: &str,
    policy: &LazyPolicy,
) -> rusqlite::Result<Vec<TaskView>> {
    let rows = load_tasks(conn, project)?;
    let running = running(&rows);
    let is_ready = |r: &TaskRow| {
        startable(r, &rows)
            && (!running
                || blocked(r, &rows, policy.get_or_init(|| Policy::load(conn, project))).is_none())
    };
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

/// Tasks with a `merge.approved` newer than their latest `task.stage`: approved since they
/// last moved. `TaskView.approved` also needs the task to still be in `needs-you`.
pub(crate) fn approved_tasks(
    conn: &Connection,
    project: &str,
) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT task FROM events WHERE project = ?1 AND task IS NOT NULL
           AND kind IN ('task.stage', 'merge.approved')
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
    policy: &LazyPolicy,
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
