//! Task records (T49, docs/components/handover.md#task-records): the brief, the report, the
//! reviews and the failed checks of each task. All their storage is here, so nothing reaches
//! the database without passing [`redact`] first, and no error or log carries a record's text.

use super::{SqliteStore, project_exists, time};
use crate::model::Level;
use crate::redact::redact;
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, params_from_iter};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The most of a record's text that is kept.
pub const RECORD_MAX: usize = 64 * 1024;
/// Of a longer one: this much of its start, and the rest of [`RECORD_MAX`] from its end.
const RECORD_HEAD: usize = 16 * 1024;
/// Room kept inside [`RECORD_MAX`] for the line saying what was cut.
const CUT_LINE: usize = 100;
/// The longest id a sender may give a record.
const KEY_MAX: usize = 64;
/// The most a search answers when not told, and the most it ever answers.
pub const RECORDS_LIMIT: usize = 20;
pub const RECORDS_LIMIT_MAX: usize = 100;
/// A search's extract, in characters.
const EXTRACT: usize = 300;
/// The largest brief file read by the import.
const IMPORT_MAX: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordKind {
    Brief,
    Report,
    Review,
    Check,
}

impl RecordKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RecordKind::Brief => "brief",
            RecordKind::Report => "report",
            RecordKind::Review => "review",
            RecordKind::Check => "check",
        }
    }
}

/// A record as sent: the body of `POST /records`.
#[derive(Debug, Clone, Deserialize)]
pub struct NewRecord {
    pub project: String,
    pub kind: RecordKind,
    pub text: String,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub ts: Option<String>,
    /// The sender's own random id for this record: the same one again is the same record.
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    /// The record's id: a new one, or the latest when this is the same text again.
    Saved(i64),
    /// Why nothing was kept. Not an error.
    NotSaved(&'static str),
}

/// A record without its text.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordMeta {
    pub id: i64,
    pub project: String,
    pub task: String,
    pub kind: String,
    pub ts: String,
    pub role: String,
    pub level: Option<String>,
    pub session: Option<String>,
    pub branch: Option<String>,
    /// The size of the text as sent.
    pub bytes: i64,
    pub cut: bool,
    /// How many things were removed from it.
    pub redacted: i64,
    /// Which of its task's records of this kind it is, from 1, and how many there are.
    pub version: i64,
    pub versions: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordHit {
    #[serde(flatten)]
    pub meta: RecordMeta,
    /// One line around the first word found.
    pub extract: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordText {
    #[serde(flatten)]
    pub meta: RecordMeta,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    /// Newest first, at most the limit.
    pub records: Vec<RecordHit>,
    /// How many match in all.
    pub total: i64,
}

#[derive(Debug, Clone, Default)]
pub struct RecordFilter {
    /// `None`: every project.
    pub project: Option<String>,
    pub task: Option<String>,
    pub kind: Option<String>,
    /// Each must be in the text, or in the task's title or id.
    pub words: Option<String>,
    pub limit: Option<usize>,
}

/// What the routes do with records (`http_records`).
pub trait RecordStore {
    fn save_record(&self, record: NewRecord) -> Result<SaveOutcome>;
    fn find_records(&self, filter: &RecordFilter) -> Result<Found>;
    /// `None` when the project has no such record.
    fn record(&self, project: &str, id: i64) -> Result<Option<RecordText>>;
    /// Deletes that task's records, and nothing else: how many there were. One made before this
    /// that arrives afterwards isn't saved.
    fn delete_task_records(&self, project: &str, task: &str) -> Result<usize>;
}

/// `T12`: the only shape of task id a record is kept under.
pub fn is_task_id(id: &str) -> bool {
    id.strip_prefix('T')
        .is_some_and(|n| !n.is_empty() && n.len() <= 9 && n.bytes().all(|c| c.is_ascii_digit()))
}

/// A short name such as a role or branch: redacted like any text, one line, bounded.
fn label(value: Option<&str>) -> Option<String> {
    let v = value?.trim();
    if v.is_empty() {
        return None;
    }
    let (v, _) = redact(v);
    let v: String = v.chars().filter(|c| !c.is_control()).take(200).collect();
    (!v.is_empty()).then_some(v)
}

fn is_time(ts: &str) -> bool {
    ts.len() == 20
        && ts.bytes().zip(*b"0000-00-00T00:00:00Z").all(|(c, p)| {
            if p == b'0' {
                c.is_ascii_digit()
            } else {
                c == p
            }
        })
}

/// `text` within [`RECORD_MAX`], with a line saying what was cut, and whether anything was.
fn cut(text: String) -> (String, bool) {
    if text.len() <= RECORD_MAX {
        return (text, false);
    }
    let mut head = RECORD_HEAD;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - (RECORD_MAX - RECORD_HEAD - CUT_LINE);
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    let out = format!(
        "{}\n[hive cut {} bytes here: the whole text was {} bytes]\n{}",
        &text[..head],
        tail - head,
        text.len(),
        &text[tail..]
    );
    (out, true)
}

/// A record ready to be written: its text redacted and cut, its short fields redacted and
/// bounded. Made before the database is locked, since redacting a long text takes a while.
struct Prepared {
    text: String,
    bytes: i64,
    cut: bool,
    redacted: i64,
    role: Option<String>,
    level: Option<String>,
    session: Option<String>,
    /// As stored; the claim is looked up by the branch as sent.
    branch: Option<String>,
    key: Option<String>,
}

fn prepare(r: &NewRecord) -> Prepared {
    let (text, redacted) = redact(&r.text);
    let (text, was_cut) = cut(text);
    Prepared {
        text,
        bytes: r.text.len() as i64,
        cut: was_cut,
        redacted: redacted as i64,
        role: label(r.role.as_deref()),
        // A level that isn't one counts as none given.
        level: r.level.clone().filter(|l| l.parse::<Level>().is_ok()),
        session: label(r.session.as_deref()),
        branch: label(r.branch.as_deref()),
        key: r.key.clone().filter(|k| {
            !k.is_empty()
                && k.len() <= KEY_MAX
                && k.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        }),
    }
}

/// Saves one prepared record inside a transaction.
fn save(conn: &Connection, r: &NewRecord, p: &Prepared) -> rusqlite::Result<SaveOutcome> {
    use SaveOutcome::{NotSaved, Saved};
    if !project_exists(conn, &r.project)? {
        return Ok(NotSaved("hived doesn't have that project"));
    }
    // Sent twice (the first answer was lost): the record it made.
    if let Some(key) = &p.key {
        let sent: Option<i64> = conn
            .query_row(
                "SELECT id FROM records WHERE project = ?1 AND sent_key = ?2",
                params![r.project, key],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = sent {
            return Ok(Saved(id));
        }
    }
    if p.text.trim().is_empty() {
        return Ok(NotSaved("there is no text"));
    }
    // The task's claim on this branch: the open one, else the latest that ended.
    let branch = r.branch.as_deref().map(str::trim).filter(|b| !b.is_empty());
    let claim: Option<(String, String, String)> = match branch {
        Some(branch) => conn
            .query_row(
                "SELECT a.task, g.role, g.level FROM assignments a JOIN agents g ON g.id = a.agent
                 WHERE a.project = ?1 AND a.branch = ?2
                 ORDER BY (a.ended_at IS NULL) DESC, a.id DESC LIMIT 1",
                params![r.project, branch],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?,
        None => None,
    };
    let given = r.task.as_deref().map(str::trim).filter(|t| !t.is_empty());
    let claimed = claim.as_ref().map(|c| c.0.as_str());
    // A report is its own branch's task's, whatever it starts with.
    if r.kind == RecordKind::Report && given.is_some() && given != claimed {
        return Ok(NotSaved("the branch isn't working on that task"));
    }
    let Some(task) = given.or(claimed).filter(|t| is_task_id(t)) else {
        return Ok(NotSaved("no task for it"));
    };
    // A record made before the task's records were deleted stays deleted: a copy sent late, or
    // an import. Times are to the second, so one made in the same second counts as before.
    if let Some(ts) = r.ts.as_deref().filter(|t| is_time(t)) {
        let deleted: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM record_deletions
             WHERE project = ?1 AND task = ?2 AND at >= ?3)",
            params![r.project, task, ts],
            |row| row.get(0),
        )?;
        if deleted {
            return Ok(NotSaved("that task's records were deleted since"));
        }
    }
    let of_claim = claim.as_ref().filter(|c| c.0 == task);
    let (mut role, mut level) = (p.role.clone(), p.level.clone());
    if r.kind == RecordKind::Brief {
        role = role.or_else(|| Some("organiser".into()));
        level = level.or_else(|| Some("lead".into()));
    } else if let Some((_, r_role, r_level)) = of_claim {
        role = role.or_else(|| label(Some(r_role)));
        level = level.or_else(|| Some(r_level.clone()));
    }
    let role = role.unwrap_or_else(|| "unknown".into());
    // The same text again says nothing new; every failed check is its own attempt.
    if r.kind != RecordKind::Check {
        let latest: Option<(i64, String, i64)> = conn
            .query_row(
                "SELECT id, body, bytes FROM records
                 WHERE project = ?1 AND task = ?2 AND kind = ?3 AND role = ?4
                 ORDER BY id DESC LIMIT 1",
                params![r.project, task, r.kind.as_str(), role],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((id, body, size)) = latest
            && body == p.text
            && (!p.cut || size == p.bytes)
        {
            return Ok(Saved(id));
        }
    }
    let ts =
        r.ts.clone()
            .filter(|t| is_time(t))
            .unwrap_or_else(time::now);
    conn.execute(
        "INSERT INTO records (project, task, kind, ts, role, level, session, branch, body, bytes, cut, redacted, sent_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            r.project,
            task,
            r.kind.as_str(),
            ts,
            role,
            level,
            p.session,
            p.branch,
            p.text,
            p.bytes,
            p.cut,
            p.redacted,
            p.key,
        ],
    )?;
    Ok(Saved(conn.last_insert_rowid()))
}

const META: &str = "r.id, r.project, r.task, r.kind, r.ts, r.role, r.level, r.session, r.branch,
    r.bytes, r.cut, r.redacted,
    (SELECT COUNT(*) FROM records v WHERE v.project = r.project AND v.task = r.task
       AND v.kind = r.kind AND v.id <= r.id),
    (SELECT COUNT(*) FROM records v WHERE v.project = r.project AND v.task = r.task
       AND v.kind = r.kind)";

fn meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecordMeta> {
    Ok(RecordMeta {
        id: row.get(0)?,
        project: row.get(1)?,
        task: row.get(2)?,
        kind: row.get(3)?,
        ts: row.get(4)?,
        role: row.get(5)?,
        level: row.get(6)?,
        session: row.get(7)?,
        branch: row.get(8)?,
        bytes: row.get(9)?,
        cut: row.get(10)?,
        redacted: row.get(11)?,
        version: row.get(12)?,
        versions: row.get(13)?,
    })
}

/// One line of `text` around the first of `words` found in it, else its start.
fn extract(text: &str, words: &[String]) -> String {
    let low = text.to_ascii_lowercase();
    let found = words.iter().filter_map(|w| low.find(w.as_str())).min();
    let mut from = found.map_or(0, |at| at.saturating_sub(EXTRACT / 3));
    while !text.is_char_boundary(from) {
        from -= 1;
    }
    let mut out = String::new();
    if from > 0 {
        out.push('…');
    }
    let mut space = false;
    let mut chars = text[from..].chars();
    for c in chars.by_ref() {
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
        if out.chars().count() >= EXTRACT {
            break;
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// The `T<n>.md` files directly in a folder, by name.
fn brief_files(dir: &Path) -> Result<Vec<(String, std::path::PathBuf)>> {
    let mut out = vec![];
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        // `file_type` doesn't follow a link: one could name any file on the machine.
        if entry.file_type()?.is_file() && name.strip_suffix(".md").is_some_and(is_task_id) {
            out.push((name, entry.path()));
        }
    }
    out.sort();
    Ok(out)
}

/// What [`SqliteStore::import_done_briefs`] did, by file name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BriefImport {
    pub imported: Vec<String>,
    /// Imported before: never again, also after its records are deleted.
    pub already: Vec<String>,
    /// Not saved: empty, or a file that couldn't be read.
    pub skipped: Vec<String>,
}

impl SqliteStore {
    /// Imports each `T<n>.md` of `dir` as its task's brief, once per project and file name.
    /// The files are left where they are.
    pub fn import_done_briefs(&self, project: &str, dir: &Path) -> Result<BriefImport> {
        let mut report = BriefImport::default();
        for (name, path) in brief_files(dir)? {
            let task = name.trim_end_matches(".md").to_string();
            let Ok(info) = std::fs::metadata(&path) else {
                report.skipped.push(name);
                continue;
            };
            let read = (info.len() <= IMPORT_MAX)
                .then(|| std::fs::read(&path).ok())
                .flatten();
            let Some(raw) = read else {
                report.skipped.push(name);
                continue;
            };
            let ts = info
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| time::format_unix(d.as_secs() as i64));
            let record = NewRecord {
                project: project.to_string(),
                kind: RecordKind::Brief,
                text: String::from_utf8_lossy(&raw).into_owned(),
                task: Some(task),
                branch: None,
                role: None,
                level: None,
                session: None,
                ts,
                key: None,
            };
            let prepared = prepare(&record);
            let mut conn = self.lock();
            conn.pragma_update(None, "secure_delete", "ON")?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            anyhow::ensure!(
                project_exists(&tx, project)?,
                "hived doesn't have the project `{project}`: open a session in it first"
            );
            let new = tx.execute(
                "INSERT OR IGNORE INTO record_imports (project, file, at) VALUES (?1, ?2, ?3)",
                params![project, name, time::now()],
            )?;
            if new == 0 {
                report.already.push(name);
                continue;
            }
            match save(&tx, &record, &prepared)? {
                SaveOutcome::Saved(_) => {
                    tx.commit()?;
                    report.imported.push(name);
                }
                SaveOutcome::NotSaved(_) => report.skipped.push(name),
            }
        }
        Ok(report)
    }

    /// How many records a project has, and of how many tasks (for `hived export`).
    pub fn count_records(&self, project: &str) -> Result<(i64, i64)> {
        Ok(self.lock().query_row(
            "SELECT COUNT(*), COUNT(DISTINCT task) FROM records WHERE project = ?1",
            [project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
}

impl RecordStore for SqliteStore {
    fn save_record(&self, record: NewRecord) -> Result<SaveOutcome> {
        let prepared = prepare(&record);
        let mut conn = self.lock();
        // Whatever SQLite moves or frees while writing is zeroed, so a deletion leaves no copy.
        conn.pragma_update(None, "secure_delete", "ON")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outcome = save(&tx, &record, &prepared)?;
        tx.commit()?;
        Ok(outcome)
    }

    fn find_records(&self, filter: &RecordFilter) -> Result<Found> {
        let words: Vec<String> = filter
            .words
            .as_deref()
            .unwrap_or("")
            .split_whitespace()
            .take(10)
            .map(str::to_ascii_lowercase)
            .collect();
        let mut wheres = vec!["1".to_string()];
        let mut values: Vec<String> = vec![];
        let given = |v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(String::from)
        };
        for (column, value) in [
            ("r.project", filter.project.clone()),
            (
                "r.task",
                given(&filter.task).map(|t| t.to_ascii_uppercase()),
            ),
            ("r.kind", given(&filter.kind)),
        ] {
            if let Some(v) = value {
                values.push(v);
                wheres.push(format!("{column} = ?{}", values.len()));
            }
        }
        for w in &words {
            values.push(w.clone());
            let n = values.len();
            // `instr`, not `LIKE`: `%` and `_` are just characters.
            wheres.push(format!(
                "(instr(lower(r.body), ?{n}) > 0 OR instr(lower(r.task), ?{n}) > 0
                  OR instr(lower(COALESCE(t.title, '')), ?{n}) > 0)"
            ));
        }
        let from = format!(
            "FROM records r LEFT JOIN tasks t ON t.project = r.project AND t.id = r.task WHERE {}",
            wheres.join(" AND ")
        );
        let limit = filter
            .limit
            .unwrap_or(RECORDS_LIMIT)
            .clamp(1, RECORDS_LIMIT_MAX);
        let conn = self.lock();
        let total = conn.query_row(
            &format!("SELECT COUNT(*) {from}"),
            params_from_iter(&values),
            |r| r.get(0),
        )?;
        let records = conn
            .prepare(&format!(
                "SELECT {META}, r.body {from} ORDER BY r.ts DESC, r.id DESC LIMIT {limit}"
            ))?
            .query_map(params_from_iter(&values), |row| {
                let body: String = row.get(14)?;
                Ok(RecordHit {
                    meta: meta(row)?,
                    extract: extract(&body, &words),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Found { records, total })
    }

    fn record(&self, project: &str, id: i64) -> Result<Option<RecordText>> {
        Ok(self
            .lock()
            .query_row(
                &format!("SELECT {META}, r.body FROM records r WHERE r.project = ?1 AND r.id = ?2"),
                params![project, id],
                |row| {
                    Ok(RecordText {
                        meta: meta(row)?,
                        text: row.get(14)?,
                    })
                },
            )
            .optional()?)
    }

    fn delete_task_records(&self, project: &str, task: &str) -> Result<usize> {
        let mut conn = self.lock();
        conn.pragma_update(None, "secure_delete", "ON")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "DELETE FROM records WHERE project = ?1 AND task = ?2",
            params![project, task],
        )?;
        // Written when there was nothing to delete too: a record may still be on its way.
        tx.execute(
            "INSERT OR REPLACE INTO record_deletions (project, task, at) VALUES (?1, ?2, ?3)",
            params![project, task, time::now()],
        )?;
        tx.commit()?;
        // Empties the write-ahead log, which still holds the text. Another reader can be in
        // the way; the next checkpoint does it then.
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        Ok(n)
    }
}
