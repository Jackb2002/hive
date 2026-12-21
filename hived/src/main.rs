//! `hived`: serves the HTTP API and dashboard on 127.0.0.1:7473 (`HIVE_PORT` overrides it).
//! `hived --mcp`: serves MCP over stdio for one session, bound to the project whose `hive.toml`
//! is in the working directory or a parent. It also serves the web server while no other
//! `hived` does, so the first session starts the dashboard and the rest share it.
//! A scratch project (under the temp folder or a `scratchpad`, as `scripts/events.sh` decides)
//! is not registered, and its events are not imported, while the live database would be used
//! (`HIVE_DB` unset, or naming `~/.hive/hive.db`): `--mcp` there serves "no project" instead.
//! Every process opens the same database: `~/.hive/hive.db`, or `$HIVE_DB` (a skipped scratch
//! session opens none).
//! `hived export <project>`: prints the project's board as Markdown (docs/board-format.md).
//! The board lives only in the database (T24). At start, a process imports a project's old
//! `.hive/board.md` once and renames it (`--mcp` its own project's, plain `hived` every
//! registered project's): docs/hived-contract.md#the-board-lives-in-hived-t24.

use anyhow::{Context, Result, bail};
use hived::store::{BoardImport, SqliteStore};
use hived::{db, http, mcp};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// How often an `hived --mcp` whose port was taken tries again, so the web server comes back
/// when the session that ran it ends.
const RETRY_WEB: Duration = Duration::from_secs(5);

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => serve_web().await,
        Some("--mcp") => serve_mcp().await,
        Some("export") => match args.get(1) {
            Some(project) if args.len() == 2 => export(project),
            _ => bail!("usage: hived export <project>"),
        },
        Some(other) => {
            bail!("unknown argument `{other}`. Usage: hived [--mcp | export <project>]")
        }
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

/// Prints the board; writes nothing.
fn export(project: &str) -> Result<()> {
    let path = db::default_path()?;
    if !path.is_file() {
        bail!("no database at {}", path.display());
    }
    let store = SqliteStore::open(&path)?;
    print!("{}", store.export_markdown(project)?);
    Ok(())
}

async fn serve_web() -> Result<()> {
    let path = db::default_path()?;
    let store = SqliteStore::open(&path)?;
    let port = port()?;
    import_all_boards(&store);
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
    let store = tokio::task::spawn_blocking(move || -> Result<_> {
        register(&store, &project)?;
        eprintln!(
            "hived --mcp: project `{}` at {}, database {}",
            project.name,
            project.root.display(),
            path.display()
        );
        // Before any tool runs, so an old project's board is there.
        import_board(&store, &project.name, &project.root, "hived --mcp");
        Ok(store)
    })
    .await??;
    tokio::spawn(web_while_free(port()?));
    mcp::serve_stdio(store).await
}

/// Records the project (its main checkout and config) and brings in the events hooks wrote to
/// `.hive/events.jsonl` while hived was down (events already stored are skipped).
fn register(store: &SqliteStore, project: &mcp::project::Project) -> Result<()> {
    let root = project.root.to_string_lossy();
    store.register_project(&project.name, &root, &project.config)?;
    import_events(store, &project.dir.join(".hive").join("events.jsonl"));
    Ok(())
}

/// Imports every registered project's old `.hive/board.md` once (plain `hived`).
fn import_all_boards(store: &SqliteStore) {
    use hived::http::Store as _;
    match store.projects() {
        Ok(ps) => {
            for p in ps {
                // Stored roots may be a task worktree (v1 stored the session's folder).
                let root = mcp::project::main_checkout(Path::new(&p.root));
                import_board(store, &p.name, &root, "hived");
            }
        }
        Err(e) => eprintln!("hived: can't list projects: {e:#}"),
    }
}

/// Imports `<root>/.hive/board.md` once, if there, and says what happened. A board that
/// doesn't parse is reported and left alone; the tools still work.
fn import_board(store: &SqliteStore, project: &str, root: &Path, who: &str) {
    let file = root.join(".hive").join("board.md");
    match store.import_board_once(project, root) {
        Ok(None) => {}
        Ok(Some(BoardImport {
            added,
            kept,
            skipped,
            rules,
            renamed_to,
            rename_error,
        })) => {
            eprintln!(
                "{who}: imported {} once: {} tasks added, {} already in hived and kept as they are{}{}",
                file.display(),
                added.len(),
                kept.len(),
                if skipped.is_empty() {
                    String::new()
                } else {
                    format!(", {} removed in hived and left out", skipped.join(", "))
                },
                if rules { ", rules taken" } else { "" }
            );
            if let Some(to) = renamed_to {
                eprintln!(
                    "{who}: renamed it {}; hived holds the board now",
                    to.display()
                );
            }
            if let Some(e) = rename_error {
                eprintln!("{who}: couldn't rename it ({e}); the import is done and won't repeat");
            }
        }
        Err(e) => eprintln!("{who}: not importing {}: {e:#}", file.display()),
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
