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
//! Task records are not part of it, and it says so on stderr.
//! `hived import-briefs [<folder>]`: in a project's folder, imports its finished briefs as task
//! records, once each (docs/components/handover.md#task-records).
//! `hived upgrade`: runs the pending migrations on a copy of the database first and refuses if
//! one fails; then migrates the database and takes the web server over from an older hived.
//! The newest build always serves the dashboard (T19): a newer hived that finds the port held by
//! an older one asks it to hand over (`POST /api/handover`, token-guarded). An older `--mcp` one
//! stops serving HTTP and keeps its MCP session; a plain `hived` that hands over exits.
//! The board lives only in the database (T24). At start, a process imports a project's old
//! `.hive/board.md` once and renames it (`--mcp` its own project's, plain `hived` every
//! registered project's): docs/hived-contract.md#the-board-lives-in-hived-t24.

use anyhow::{Context, Result, bail};
use hived::store::{BoardImport, SqliteStore};
use hived::upgrade::{self, Build, NotTaken, Server};
use hived::{db, http, mcp};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// How often an `hived --mcp` whose port was taken tries again, so the web server comes back
/// when the session that ran it ends, and a newer build takes it from an older one.
const RETRY_WEB: Duration = Duration::from_secs(5);
/// How many tries in a row an `--mcp` that handed its web server over must find the port free
/// before it takes it again, so a newer hived (retrying every [`RETRY_WEB`]) gets it first.
const YIELDED_FREE_TRIES: u32 = 3;

#[tokio::main]
async fn main() -> Result<()> {
    // Fixes this process's start time, which `GET /api/build` shows.
    let _ = upgrade::this_build();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => serve_web(false).await,
        Some("upgrade") if args.len() == 1 => serve_web(true).await,
        Some("--mcp") => serve_mcp().await,
        Some("import-briefs") if args.len() <= 2 => import_briefs(args.get(1)),
        Some("export") => match args.get(1) {
            Some(project) if args.len() == 2 => export(project),
            _ => bail!("usage: hived export <project>"),
        },
        Some(other) => {
            bail!(
                "unknown argument `{other}`. Usage: hived [--mcp | upgrade | export <project> | import-briefs [<folder>]]"
            )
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
    let (records, tasks) = store.count_records(project)?;
    eprintln!(
        "task records are not included: {records} records of {tasks} tasks stay in hived's database"
    );
    Ok(())
}

/// Imports `<folder>/T<n>.md` (default `<main checkout>/.hive/briefs/done`) as briefs of the
/// project here. Prints file names and counts, never their text.
fn import_briefs(folder: Option<&String>) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let project = mcp::project::find(&cwd)?;
    if mcp::project::uses_live_db()
        && (mcp::project::is_scratch(&project.dir) || mcp::project::is_scratch(&project.root))
    {
        bail!("this is a scratch project, so hive is off; set HIVE_DB to use a test database");
    }
    let dir = match folder {
        Some(f) => std::path::PathBuf::from(f),
        None => project.root.join(".hive").join("briefs").join("done"),
    };
    let store = SqliteStore::open(&db::default_path()?)?;
    let report = store.import_done_briefs(&project.name, &dir)?;
    println!(
        "{}: {} briefs imported, {} imported before, {} skipped",
        project.name,
        report.imported.len(),
        report.already.len(),
        report.skipped.len()
    );
    for (what, files) in [("imported", &report.imported), ("skipped", &report.skipped)] {
        if !files.is_empty() {
            println!("{what}: {}", files.join(", "));
        }
    }
    Ok(())
}

/// Plain `hived`, and `hived upgrade` (`upgrade`: check the migrations on a copy first). Takes
/// the port from an older hived; exits when a newer one takes it.
async fn serve_web(upgrade: bool) -> Result<()> {
    let path = db::default_path()?;
    let port = port()?;
    let me = upgrade::this_build();
    let who = if upgrade { "hived upgrade" } else { "hived" };
    if upgrade {
        let copy = path.clone();
        let checked =
            tokio::task::spawn_blocking(move || upgrade::check_migrations_on_copy(&copy))
                .await?
                .map_err(|e| {
                    anyhow::anyhow!(
                        "refusing to upgrade: {e:#}. Nothing changed; the hived serving port {port} stays"
                    )
                })?;
        if !path.is_file() {
            eprintln!(
                "{who}: no database at {} yet; it will be made at schema {}",
                path.display(),
                checked.to
            );
        } else if checked.from == checked.to {
            eprintln!(
                "{who}: {} is at schema {}; no migrations pending",
                path.display(),
                checked.to
            );
        } else {
            eprintln!(
                "{who}: migrations {}..={} ran cleanly on a copy of {}",
                checked.from + 1,
                checked.to,
                path.display()
            );
        }
    }
    // Before touching the database: a build as new or newer already serving keeps the port.
    if let upgrade::Holder::Hived(b) = upgrade::holder(port).await
        && !me.newer_than(&b)
    {
        if upgrade && same_build(&b, &me) {
            eprintln!(
                "{who}: port {port} is already served by this build {}; nothing to do",
                b.describe()
            );
            return Ok(());
        }
        bail!(
            "{who}: can't serve 127.0.0.1:{port}: {}",
            NotTaken::NotOlder(b)
        );
    }
    let store = SqliteStore::open(&path)?;
    import_all_boards(&store);
    let token = http::token_path().and_then(|p| http::load_or_create_token(&p))?;
    let mut said_waiting = false;
    let listener = loop {
        match upgrade::take_port(port, &token, &me).await {
            Ok(l) => break l,
            Err(NotTaken::NotOlder(b)) if upgrade && same_build(&b, &me) => {
                eprintln!(
                    "{who}: port {port} is already served by this build {}; nothing to do",
                    b.describe()
                );
                return Ok(());
            }
            // The database is migrated now, so `upgrade` waits for a holder that can't hand
            // over (a hived from before T19) to let go, rather than leave nothing new serving.
            Err(NotTaken::Refused(why)) if upgrade => {
                if !said_waiting {
                    eprintln!("{who}: {why}; trying again every {}s", RETRY_WEB.as_secs());
                    said_waiting = true;
                }
                tokio::time::sleep(RETRY_WEB).await;
            }
            Err(e) => bail!("{who}: can't serve 127.0.0.1:{port}: {e}"),
        }
    };
    eprintln!(
        "{who}: {} on http://{}, build {}",
        path.display(),
        listener.local_addr()?,
        me.describe()
    );
    let server = Arc::new(Server::new(me));
    if let Some(to) = http::serve_until_handover(listener, Arc::new(store), token, server).await? {
        eprintln!(
            "{who}: handed the web server to hived {}; exiting",
            to.describe()
        );
    }
    Ok(())
}

/// The same build: schema, build time and commit all match.
fn same_build(a: &Build, b: &Build) -> bool {
    a.schema == b.schema && a.built == b.built && a.commit == b.commit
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
        // A child session: it may not `decide` (conveyor mode).
        let store = store.with_worktree(mcp::project::in_linked_worktree(&cwd));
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

/// Serves the web server whenever it can: at once if this is the first `hived`, later if the
/// one serving it stops, and by asking an older build that holds the port to hand over (T19).
/// When a newer hived asks this one, it stops serving HTTP and keeps the MCP session; after that
/// it takes a free port only once it has stayed free for [`YIELDED_FREE_TRIES`] tries, so a
/// newer one gets there first. Runs until the MCP session ends.
async fn web_while_free(port: u16) {
    let me = upgrade::this_build();
    let token = match http::token_path().and_then(|p| http::load_or_create_token(&p)) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("hived --mcp: no web server: {e:#}");
            return;
        }
    };
    let mut yielded_to: Option<Build> = None;
    let mut free_tries = 0;
    loop {
        let listener = match &yielded_to {
            None => upgrade::take_port(port, &token, &me).await.ok(),
            Some(_) => match http::bind(port).await {
                Ok(l) => {
                    free_tries += 1;
                    if free_tries >= YIELDED_FREE_TRIES {
                        Some(l)
                    } else {
                        None // dropped: the port stays free for a newer hived
                    }
                }
                Err(_) => {
                    // Held: still ask, in case the holder is older than this one.
                    free_tries = 0;
                    upgrade::take_port(port, &token, &me).await.ok()
                }
            },
        };
        if let Some(listener) = listener {
            let store = match db::default_path().and_then(|p| SqliteStore::open(&p)) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("hived --mcp: no web server: {e:#}");
                    return;
                }
            };
            eprintln!(
                "hived --mcp: dashboard on http://127.0.0.1:{port}, build {}",
                me.describe()
            );
            let server = Arc::new(Server::new(me.clone()));
            match http::serve_until_handover(listener, Arc::new(store), token.clone(), server).await
            {
                Ok(Some(to)) => {
                    eprintln!(
                        "hived --mcp: handed the web server to hived {}; the MCP session goes on",
                        to.describe()
                    );
                    yielded_to = Some(to);
                    free_tries = 0;
                }
                Ok(None) => {}
                Err(e) => eprintln!("hived --mcp: web server stopped: {e}"),
            }
        }
        tokio::time::sleep(RETRY_WEB).await;
    }
}
