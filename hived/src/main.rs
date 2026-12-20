//! `hived`: serves the HTTP API and dashboard on 127.0.0.1:7473 (`HIVE_PORT` overrides it).
//! `hived --mcp`: serves MCP over stdio for one session, bound to the project whose `hive.toml`
//! is in the working directory or a parent. It also serves the web server while no other
//! `hived` does, so the first session starts the dashboard and the rest share it.
//! Every process opens the same database: `~/.hive/hive.db`, or `$HIVE_DB`.

use anyhow::{Context, Result, bail};
use hived::store::SqliteStore;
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
            return mcp::serve_stdio(mcp::Unavailable::no_project()).await;
        }
    };
    let path = db::default_path()?;
    let store = SqliteStore::open(&path)?
        .with_project(&project.name)
        .with_env_session();
    let store = tokio::task::spawn_blocking(move || {
        register(&store, &project).map(|()| {
            eprintln!(
                "hived --mcp: project `{}` at {}, database {}",
                project.name,
                project.root.display(),
                path.display()
            );
            store
        })
    })
    .await??;
    tokio::spawn(web_while_free(port()?));
    mcp::serve_stdio(store).await
}

/// Records the project's folder and config, and brings in what its files hold that the
/// database doesn't: the board, only while hived has no tasks for the project (after that the
/// database is the board), and the events hooks wrote to the file while hived was down
/// (events already stored are skipped).
fn register(store: &SqliteStore, project: &mcp::project::Project) -> Result<()> {
    let name = project.name.as_str();
    let root = project.root.to_string_lossy();
    store.register_project(name, &root, &project.config)?;
    let hive = project.root.join(".hive");
    let board = hive.join("board.md");
    if board.is_file() && store.export_board(name)?.tasks.is_empty() {
        let n = store
            .import_board_file(name, &board)
            .with_context(|| format!("importing {}", board.display()))?;
        eprintln!("hived --mcp: imported {n} tasks from {}", board.display());
    }
    import_events(store, &hive.join("events.jsonl"));
    Ok(())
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
