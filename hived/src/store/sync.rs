//! Keeping `.hive/board.md` and hived in step (docs/v1.1-plan.md#board-sync).
//!
//! The file owns task definitions (title, depends, files, spec, done-when text); hived owns
//! state (stage, claims, blocked reason); a done-when item is ticked if either side ticked it.
//! [`SqliteStore::sync_board`] runs one round; `hived` calls it every 2 s.
//!
//! Several processes sync the same project at once. A round that has something to do runs in
//! one `BEGIN IMMEDIATE` transaction, writing the file before it commits, so rounds are
//! serialized across processes: none merges or writes from a stale view. `board_sync`
//! remembers the file's text as of the last round, which tells "the file changed" from
//! "hived changed". The file is only written when its text would change, so processes that
//! agree never rewrite it, and a board that doesn't parse is neither merged nor overwritten.

use super::import::{import_tasks, render_over, write_atomic};
use super::*;
use crate::board::{self, Board};
use rusqlite::TransactionBehavior;

/// What a sync round remembers per project. Created here rather than in a migration so the
/// sync needs no schema version of its own; it holds nothing that can't be rebuilt (losing it
/// only makes the next round merge the file once more).
const SYNC_TABLE: &str = "CREATE TABLE IF NOT EXISTS board_sync (
  project    TEXT PRIMARY KEY REFERENCES projects(name) ON DELETE CASCADE,
  path       TEXT NOT NULL,   -- the board file synced
  text       TEXT NOT NULL,   -- its content as of the last round
  synced_at  TEXT NOT NULL
)";

/// What one [`SqliteStore::sync_board`] round did. All empty: nothing to do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// hived had no tasks for the project, so the whole board came in, stages and owners too.
    pub imported: bool,
    /// Tasks added from the file (all of them on an import).
    pub added: Vec<String>,
    /// Tasks whose definition (or ticks) changed from the file.
    pub updated: Vec<String>,
    /// Tasks hived has that the file doesn't: kept, never deleted (and written back).
    pub missing: Vec<String>,
    /// The file was rewritten from hived.
    pub written: bool,
    /// The file changed but doesn't parse: nothing merged or written until it does.
    pub error: Option<String>,
}

impl SyncReport {
    pub fn is_empty(&self) -> bool {
        *self == SyncReport::default()
    }
}

impl SqliteStore {
    /// One sync round between the project's tasks and its board file at `path`:
    /// - the file changed since the last round → its definitions are merged in (new tasks
    ///   added in the file's stage; changed definitions updated; ticks OR-ed by item text;
    ///   tasks missing from it kept);
    /// - then, if the file doesn't read as hived's board (with its own `## Rules` and unknown
    ///   sections kept), it is rewritten.
    ///
    /// No file: nothing happens (hived doesn't create one). A file that doesn't parse is
    /// reported in [`SyncReport::error`] and left alone. No events are sent.
    pub fn sync_board(&self, project: &str, path: &Path) -> anyhow::Result<SyncReport> {
        // Most rounds have nothing to do: find out without taking the write lock.
        let Some(file) = read_board(path)? else {
            return Ok(SyncReport::default());
        };
        {
            let conn = self.lock();
            ensure_table(&conn)?;
            if !project_exists(&conn, project)? {
                anyhow::bail!("project {project} is not registered");
            }
            if last_text(&conn, project, path)?.as_deref() == Some(file.as_str())
                && desired(&conn, project, &file)? == file
            {
                return Ok(SyncReport::default());
            }
        }

        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Read again under the lock: another process may have written it meanwhile.
        let Some(file) = read_board(path)? else {
            return Ok(SyncReport::default());
        };
        let mut report = SyncReport::default();
        if last_text(&tx, project, path)?.as_deref() != Some(file.as_str()) {
            match board::parse(&file) {
                Ok(b) => merge(&tx, project, &b, &mut report)?,
                Err(e) => {
                    report.error = Some(e.to_string());
                    return Ok(report);
                }
            }
        }
        let want = desired(&tx, project, &file)?;
        let mut synced = file.as_str();
        if want != file {
            // Only replace what was merged: a save since then is merged next round instead.
            if read_board(path)?.as_deref() == Some(file.as_str()) {
                write_atomic(path, &want)?;
                report.written = true;
                synced = &want;
            }
        }
        tx.execute(
            "INSERT INTO board_sync (project, path, text, synced_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(project) DO UPDATE SET path = ?2, text = ?3, synced_at = ?4",
            params![project, path.to_string_lossy(), synced, time::now()],
        )?;
        tx.commit()?;
        Ok(report)
    }
}

fn ensure_table(conn: &Connection) -> rusqlite::Result<()> {
    let there = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'board_sync'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !there {
        conn.execute_batch(SYNC_TABLE)?;
    }
    Ok(())
}

/// The file's text, `None` if there is no file.
fn read_board(path: &Path) -> anyhow::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow::Error::new(e).context(format!("reading {}", path.display()))),
    }
}

/// The file's text as of the last round, if the last round synced this same file.
fn last_text(conn: &Connection, project: &str, path: &Path) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT text FROM board_sync WHERE project = ?1 AND path = ?2",
        params![project, path.to_string_lossy()],
        |r| r.get(0),
    )
    .optional()
}

/// What the file should read: hived's board over the file's own rules and extra sections.
fn desired(conn: &Connection, project: &str, file: &str) -> anyhow::Result<String> {
    let board = Board {
        project: project.to_string(),
        rules: vec![],
        tasks: load_tasks(conn, project)?
            .into_iter()
            .map(|r| r.task)
            .collect(),
    };
    Ok(render_over(board, file))
}

/// Merges a parsed board file into the project's tasks, in the caller's transaction.
fn merge(
    tx: &Connection,
    project: &str,
    file: &Board,
    report: &mut SyncReport,
) -> anyhow::Result<()> {
    let existing = load_tasks(tx, project)?;
    let ids = |tasks: &[crate::model::Task]| tasks.iter().map(|t| t.id.clone()).collect();
    if existing.is_empty() {
        // The first sync is the import, in this one transaction (F5).
        import_tasks(tx, project, &file.tasks, &existing)?;
        report.imported = !file.tasks.is_empty();
        report.added = ids(&file.tasks);
        return Ok(());
    }
    let (known, new): (Vec<_>, Vec<_>) = file
        .tasks
        .iter()
        .cloned()
        .partition(|t| existing.iter().any(|r| r.task.id == t.id));
    import_tasks(tx, project, &new, &existing)?;
    report.added = ids(&new);
    let now = time::now();
    for t in &known {
        let old = &existing
            .iter()
            .find(|r| r.task.id == t.id)
            .expect("partitioned on this")
            .task;
        let done_when: Vec<CheckItem> = t
            .done_when
            .iter()
            .map(|c| {
                let ticked = old.done_when.iter().any(|o| o.text == c.text && o.done);
                CheckItem::new(c.text.clone(), c.done || ticked)
            })
            .collect();
        if (&t.title, &t.depends, &t.files, &t.spec, &done_when, t.role)
            == (
                &old.title,
                &old.depends,
                &old.files,
                &old.spec,
                &old.done_when,
                old.role,
            )
        {
            continue;
        }
        tx.execute(
            "UPDATE tasks SET title = ?3, depends = ?4, files = ?5, spec = ?6, done_when = ?7,
               updated_at = ?8, role = ?9
             WHERE project = ?1 AND id = ?2",
            params![
                project,
                t.id,
                t.title,
                serde_json::to_string(&t.depends)?,
                serde_json::to_string(&t.files)?,
                t.spec,
                serde_json::to_string(&done_when)?,
                now,
                t.role.map(|r| r.as_str())
            ],
        )?;
        report.updated.push(t.id.clone());
    }
    report.missing = existing
        .iter()
        .filter(|r| !file.tasks.iter().any(|t| t.id == r.task.id))
        .map(|r| r.task.id.clone())
        .collect();
    Ok(())
}
