//! `hived`: serves the HTTP API and dashboard on 127.0.0.1:7473 (`HIVE_PORT` overrides it).
//! `hived --mcp`: serves MCP over stdio for one session, bound to the project whose `hive.toml`
//! is in the working directory or a parent. It also serves the web server while no other
//! `hived` does, so the first session starts the dashboard and the rest share it.
//! A scratch project (under the temp folder or a `scratchpad`, as `scripts/events.sh` decides)
//! is not registered, and its events are not imported, while the live database would be used
//! (`HIVE_DB` unset, or naming `~/.hive/hive.db`): `--mcp` there serves "no project" instead.
//! Every process opens the same database: `~/.hive/hive.db`, or `$HIVE_DB` (a skipped scratch
//! session opens none).
//! Every process also keeps board files in step with the database every 2 s: `--mcp` its own
//! project's, plain `hived` every registered project's (docs/v1.1-plan.md#board-sync).

use anyhow::{Context, Result, bail};
use hived::http::Store as _;
use hived::store::{SqliteStore, SyncReport};
use hived::{db, http, mcp};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How often each process syncs board files.
const SYNC_EVERY: Duration = Duration::from_secs(2);

/// How often an `hived --mcp` whose port was taken tries again, so the web server comes back
/// when the session that ran it ends.
const RETRY_WEB: Duration = Duration::from_secs(5);

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => serve_web().await,
        Some("--mcp") => serve_mcp().await,
        Some(other) => bail!("unknown argument `{other}`. Usage: hived [--mcp]"),
    }
}

/// `HIVE_PORT`, else 7473: the same rule the hook scripts use to find hived.
fn port() -> Result<u16> {
    match std::env::var("HIVE_PORT") {
        Ok(p) if !p.is_empty() => p
            .parse()
            .with_context(|| format!("HIVE_PORT `{p}` is not a port number")),
        _ => Ok(http::PORT),
    }
}

async fn serve_web() -> Result<()> {
    let path = db::default_path()?;
    let store = SqliteStore::open(&path)?;
    let port = port()?;
    sync_in_background(SqliteStore::open(&path)?, "hived", None);
    let listener = http::bind(port)
        .await
        .with_context(|| format!("binding 127.0.0.1:{port}"))?;
    eprintln!(
        "hived: {} on http://{}",
        path.display(),
        listener.local_addr()?
    );
    http::serve(listener, Arc::new(store)).await?;
    Ok(())
}

/// stdout carries MCP, so everything for people goes to stderr.
async fn serve_mcp() -> Result<()> {
    let cwd = std::env::current_dir()?;
    let project = match mcp::project::find(&cwd) {
        Ok(project) => project,
        Err(e) => {
            eprintln!("hived --mcp: {e}; every tool will say so");
            // A hive.toml that is there but unreadable or nameless, in a scratch project on the
            // live database: hive would be off anyway, so say that rather than "no hive.toml".
            let found = match &e {
                mcp::project::FindError::NoName(path) | mcp::project::FindError::Read(path, _) => {
                    path.parent()
                }
                mcp::project::FindError::NotFound(_) => None,
            };
            if found.is_some_and(mcp::project::is_scratch) && mcp::project::uses_live_db() {
                return mcp::serve_stdio(mcp::Unavailable::scratch_project()).await;
            }
            return mcp::serve_stdio(mcp::Unavailable::no_project()).await;
        }
    };
    if mcp::project::uses_live_db()
        && (mcp::project::is_scratch(&project.dir) || mcp::project::is_scratch(&project.root))
    {
        eprintln!(
            "hived --mcp: {} is a scratch project (under the temp folder or a scratchpad); not registering it in {}. Set HIVE_DB to use another database.",
            project.dir.display(),
            db::default_path()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "~/.hive/hive.db".to_string())
        );
        return mcp::serve_stdio(mcp::Unavailable::scratch_project()).await;
    }
    let path = db::default_path()?;
    let store = SqliteStore::open(&path)?
        .with_project(&project.name)
        .with_env_session();
    let board = board_file(&project.root);
    let (store, syncer, name, board) = tokio::task::spawn_blocking(move || -> Result<_> {
        register(&store, &project)?;
        eprintln!(
            "hived --mcp: project `{}` at {}, database {}",
            project.name,
            project.root.display(),
            path.display()
        );
        // The first round runs before any tool does, so a new project's board is there.
        let mut syncer = Syncer::new(SqliteStore::open(&path)?, "hived --mcp");
        syncer.round(&project.name, &board);
        Ok((store, syncer, project.name, board))
    })
    .await??;
    sync_in_background(syncer.store, "hived --mcp", Some((name, board)));
    tokio::spawn(web_while_free(port()?));
    mcp::serve_stdio(store).await
}

/// Records the project (its main checkout and config) and brings in the events hooks wrote to
/// `.hive/events.jsonl` while hived was down (events already stored are skipped). The board
/// comes in through the sync.
fn register(store: &SqliteStore, project: &mcp::project::Project) -> Result<()> {
    let root = project.root.to_string_lossy();
    store.register_project(&project.name, &root, &project.config)?;
    import_events(store, &project.dir.join(".hive").join("events.jsonl"));
    Ok(())
}

/// The board file of the project whose main checkout is `root`.
fn board_file(root: &Path) -> PathBuf {
    root.join(".hive").join("board.md")
}

/// Runs board sync rounds on their own thread for as long as the process lives: for `only`
/// (a project and its board file), or else for every registered project.
fn sync_in_background(store: SqliteStore, who: &'static str, only: Option<(String, PathBuf)>) {
    std::thread::spawn(move || {
        let mut syncer = Syncer::new(store, who);
        // Stored roots may be a task worktree (v1 stored the session's folder): resolve each once.
        let mut boards: HashMap<String, PathBuf> = HashMap::new();
        loop {
            std::thread::sleep(SYNC_EVERY);
            let targets = match &only {
                Some(t) => vec![t.clone()],
                None => match syncer.store.projects() {
                    Ok(ps) => ps
                        .into_iter()
                        .map(|p| {
                            let board = boards.entry(p.root.clone()).or_insert_with(|| {
                                board_file(&mcp::project::main_checkout(Path::new(&p.root)))
                            });
                            (p.name, board.clone())
                        })
                        .collect(),
                    Err(e) => {
                        syncer.once("", format!("{who}: can't list projects: {e:#}"));
                        continue;
                    }
                },
            };
            for (name, board) in targets {
                syncer.round(&name, &board);
            }
        }
    });
}

/// Runs sync rounds and reports them on stderr, saying each problem once until it changes.
struct Syncer {
    store: SqliteStore,
    who: &'static str,
    /// The last problem reported, per project.
    said: HashMap<String, String>,
}

impl Syncer {
    fn new(store: SqliteStore, who: &'static str) -> Self {
        Syncer {
            store,
            who,
            said: HashMap::new(),
        }
    }

    fn round(&mut self, project: &str, board: &Path) {
        let who = self.who;
        let file = board.display();
        if let Some(branch) = board.parent().and_then(mcp::project::off_default_branch) {
            return self.once(
                project,
                format!("{who}: not syncing {file}: the main checkout is on `{branch}`, not the default branch"),
            );
        }
        let r = match self.store.sync_board(project, board) {
            Ok(r) => r,
            Err(e) => {
                return self.once(project, format!("{who}: can't sync {file}: {e:#}"));
            }
        };
        if let Some(e) = &r.error {
            return self.once(
                project,
                format!("{who}: {file} skipped until it parses: {e}"),
            );
        }
        self.said.remove(project);
        let SyncReport {
            imported,
            added,
            updated,
            missing,
            written,
            ..
        } = r;
        if imported {
            eprintln!("{who}: imported {} tasks from {file}", added.len());
        } else if !added.is_empty() {
            eprintln!("{who}: added {} from {file}", added.join(", "));
        }
        if !updated.is_empty() {
            eprintln!("{who}: updated {} from {file}", updated.join(", "));
        }
        if !missing.is_empty() {
            eprintln!(
                "{who}: {} not in {file}; kept (tasks are never deleted)",
                missing.join(", ")
            );
        }
        if written {
            eprintln!("{who}: wrote {file}");
        }
    }

    fn once(&mut self, project: &str, message: String) {
        if self.said.get(project) != Some(&message) {
            eprintln!("{message}");
            self.said.insert(project.to_string(), message);
        }
    }
}

/// A bad events file shouldn't stop the session's tools, so this only reports.
fn import_events(store: &SqliteStore, file: &Path) {
    if !file.is_file() {
        return;
    }
    match store.import_events_file(file) {
        Ok(r) => {
            if r.imported > 0 || !r.rejected.is_empty() {
                eprintln!(
                    "hived --mcp: {} events imported from {} ({} already stored, {} skipped)",
                    r.imported,
                    file.display(),
                    r.duplicates,
                    r.rejected.len()
                );
            }
            for why in r.rejected {
                eprintln!("hived --mcp:   skipped {why}");
            }
        }
        Err(e) => eprintln!("hived --mcp: can't import {}: {e:#}", file.display()),
    }
}

/// Serves the web server whenever the port is free: at once if this is the first `hived`,
/// later if the one serving it stops. Runs until the MCP session ends.
async fn web_while_free(port: u16) {
    loop {
        if let Ok(listener) = http::bind(port).await {
            let store = match db::default_path().and_then(|p| SqliteStore::open(&p)) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("hived --mcp: no web server: {e:#}");
                    return;
                }
            };
            eprintln!("hived --mcp: dashboard on http://127.0.0.1:{port}");
            if let Err(e) = http::serve(listener, Arc::new(store)).await {
                eprintln!("hived --mcp: web server stopped: {e}");
            }
        }
        tokio::time::sleep(RETRY_WEB).await;
    }
}
