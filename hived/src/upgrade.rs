//! Handing the dashboard port to a newer hived (T19; docs/components/hived.md#starting-it).
//!
//! Every hived knows its [`Build`]: version, git commit and build time (stamped by `build.rs`),
//! the schema it migrates to, and when this process started. One process serves the web server;
//! when another, newer build finds the port held, it reads the holder's build from
//! `GET /api/build` and, if the holder is older, asks it to hand over with
//! `POST /api/handover` (token-guarded). The holder stops serving HTTP (an `--mcp` one keeps its
//! MCP session) and the newer one binds the port. A process that handed over waits longer before
//! taking a free port again, so a newer one gets there first.
//!
//! `hived upgrade` first runs the pending migrations on a copy of the database
//! ([`check_migrations_on_copy`]) and refuses with the error if one fails, then takes the port.

use crate::db;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

/// Overrides the build time (Unix seconds), so tests can run an "older" and a "newer" hived
/// from one binary. Read only by debug builds: a release hived ignores it.
pub const TEST_BUILT_ENV: &str = "HIVED_TEST_BUILT";

/// How long one request to another hived may take.
const ASK_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a newer hived keeps trying to bind after the holder agreed to hand over.
const BIND_AFTER_HANDOVER: Duration = Duration::from_secs(10);

/// One hived build, as `GET /api/build` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    /// The crate version (`Cargo.toml`).
    pub version: String,
    /// Short git commit, `-dirty` when hived's files differed from it, or `unknown`.
    pub commit: String,
    /// When it was built, in Unix seconds.
    pub built: u64,
    /// How many migrations it knows (the schema it brings a database to).
    pub schema: usize,
    /// When this process started (`YYYY-MM-DDTHH:MM:SSZ`).
    #[serde(default)]
    pub started: String,
    /// This process's id.
    #[serde(default)]
    pub pid: u32,
}

impl Build {
    /// Newer schema first, then the later build. Commit, start time and pid don't count.
    pub fn newer_than(&self, other: &Build) -> bool {
        self.order(other) == Ordering::Greater
    }

    fn order(&self, other: &Build) -> Ordering {
        (self.schema, self.built).cmp(&(other.schema, other.built))
    }

    /// `0.1.0 (abc1234, built 2026-12-21T10:00:00Z)`, for messages.
    pub fn describe(&self) -> String {
        format!(
            "{} ({}, built {})",
            self.version,
            self.commit,
            crate::store::time::format_unix(self.built as i64)
        )
    }
}

/// This process's build. The start time is the first call's, so call it early.
pub fn this_build() -> Build {
    static STARTED: OnceLock<String> = OnceLock::new();
    let started = STARTED.get_or_init(crate::store::time::now).clone();
    let test_built = if cfg!(debug_assertions) {
        std::env::var(TEST_BUILT_ENV)
            .ok()
            .and_then(|v| v.trim().parse().ok())
    } else {
        None
    };
    let built = test_built.unwrap_or_else(|| env!("HIVED_BUILT").parse().unwrap_or(0));
    Build {
        version: env!("CARGO_PKG_VERSION").to_string(),
        commit: env!("HIVED_GIT_COMMIT").to_string(),
        built,
        schema: db::MIGRATIONS.len(),
        started,
        pid: std::process::id(),
    }
}

/// The serving side: this build, and the switch that stops the web server on a hand-over.
#[derive(Debug)]
pub struct Server {
    pub build: Build,
    stop: watch::Sender<Option<Build>>,
    /// Set by [`crate::http::serve_until_handover`]: something stops the web server when it is
    /// handed over. Without it `POST /api/handover` answers `409`.
    watched: std::sync::atomic::AtomicBool,
}

impl Server {
    pub fn new(build: Build) -> Self {
        Self {
            build,
            stop: watch::channel(None).0,
            watched: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn set_watched(&self) {
        self.watched
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether a hand-over would really free the port.
    pub fn can_hand_over(&self) -> bool {
        self.watched.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Stops the web server (the routes finish their answers, streams end) for `to`.
    pub fn hand_over(&self, to: Build) {
        self.stop.send_replace(Some(to));
    }

    /// Who it was handed to, once it has been.
    pub fn handed_to(&self) -> Option<Build> {
        self.stop.borrow().clone()
    }

    /// Resolves when the web server has been handed over.
    pub async fn stopped(&self) {
        let mut rx = self.stop.subscribe();
        let _ = rx.wait_for(Option::is_some).await;
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<Build>> {
        self.stop.subscribe()
    }
}

/// What answers on the port when this process can't bind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    /// A hived that told its build.
    Hived(Build),
    /// Something that doesn't answer `GET /api/build` (a hived from before T19, or not hived).
    Unknown(String),
}

/// Why [`take_port`] didn't get the port.
#[derive(Debug)]
pub enum NotTaken {
    /// The holder is this build or a newer one: it keeps the port.
    NotOlder(Build),
    /// The holder can't be asked, or said no.
    Refused(String),
}

impl std::fmt::Display for NotTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotTaken::NotOlder(b) => write!(
                f,
                "the port is served by hived {}, as new as this one or newer",
                b.describe()
            ),
            NotTaken::Refused(why) => f.write_str(why),
        }
    }
}

/// Whether this process may ask another hived for the port. A debug build (`cargo build`,
/// `cargo test`, `cargo run`) on the live database never asks: it would always count as newer
/// than the installed release and take the live dashboard. Tests use their own `HIVE_DB`.
pub fn may_ask() -> bool {
    !cfg!(debug_assertions) || !crate::mcp::project::uses_live_db()
}

/// Binds `port`, or, when it is held by an older hived, asks that one to hand over and binds
/// it once it has let go. If another older hived binds the port in the gap, it asks that one
/// too, until [`BIND_AFTER_HANDOVER`] runs out. A holder that drops the ask is most likely
/// already handing over to someone else, so the holder is looked at again for as long.
pub async fn take_port(port: u16, token: &str, me: &Build) -> Result<TcpListener, NotTaken> {
    let mut asked: Option<tokio::time::Instant> = None;
    let mut unknown_tries = 0;
    // When an ask was first dropped (no agreement yet), and why the last one was.
    let mut dropped: Option<(tokio::time::Instant, String)> = None;
    loop {
        let bind_err = match crate::http::bind(port).await {
            Ok(l) => return Ok(l),
            Err(e) => e,
        };
        if let Some(at) = asked
            && at.elapsed() >= BIND_AFTER_HANDOVER
        {
            return Err(NotTaken::Refused(format!(
                "the old hived agreed to hand over, but port {port} is still taken: {bind_err}"
            )));
        }
        if asked.is_none()
            && let Some((since, why)) = &dropped
            && since.elapsed() >= BIND_AFTER_HANDOVER
        {
            return Err(NotTaken::Refused(why.clone()));
        }
        match holder(port).await {
            Holder::Hived(theirs) if !me.newer_than(&theirs) => {
                return Err(NotTaken::NotOlder(theirs));
            }
            Holder::Hived(_) if !may_ask() => {
                return Err(NotTaken::Refused(format!(
                    "port {port} is held by an older hived, but a debug build on the live database never asks for it"
                )));
            }
            Holder::Hived(_) => match ask_handover(port, token, me).await {
                Ok(()) => {
                    asked.get_or_insert_with(tokio::time::Instant::now);
                }
                // Not agreed yet: a dropped ask is retried, any other failure ends it.
                Err(e) if asked.is_none() && is_dropped(&e) => {
                    let since = dropped.map_or_else(tokio::time::Instant::now, |(at, _)| at);
                    let why =
                        format!("the hived on port {port} dropped the request to hand over: {e:#}");
                    dropped = Some((since, why));
                }
                Err(e) if asked.is_none() => return Err(NotTaken::Refused(format!("{e:#}"))),
                // Once one agreed, a failed ask is the old one shutting down: keep trying.
                Err(_) => {}
            },
            // Nothing answered: the holder may have just let go (or is only probing the port).
            Holder::Unknown(_) if asked.is_some() || dropped.is_some() => {}
            Holder::Unknown(_) if unknown_tries < 3 => unknown_tries += 1,
            Holder::Unknown(why) => {
                return Err(NotTaken::Refused(format!(
                    "port {port} is held by something that can't hand over ({why}); a hived from before T19 keeps it until its session ends"
                )));
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Reads the build of whatever serves `port`.
pub async fn holder(port: u16) -> Holder {
    match request(port, "GET", "/api/build", None, None).await {
        Ok((200, body)) => match serde_json::from_str::<Build>(&body) {
            Ok(b) => Holder::Hived(b),
            Err(e) => Holder::Unknown(format!("GET /api/build: {e}")),
        },
        Ok((status, _)) => Holder::Unknown(format!("GET /api/build answered {status}")),
        Err(e) => Holder::Unknown(format!("{e:#}")),
    }
}

/// `POST /api/handover` with this build; Ok once the holder agreed.
pub async fn ask_handover(port: u16, token: &str, me: &Build) -> Result<()> {
    let body = serde_json::to_string(me)?;
    let (status, answer) = request(port, "POST", "/api/handover", Some(token), Some(&body)).await?;
    if status == 200 {
        return Ok(());
    }
    let why = serde_json::from_str::<serde_json::Value>(&answer)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
        .unwrap_or(answer);
    bail!("the hived on port {port} wouldn't hand over ({status}): {why}")
}

/// The reply ended before its headers did: the other side closed on us.
#[derive(Debug)]
struct CutOff(u16);

impl std::fmt::Display for CutOff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "empty or cut-off reply from port {}", self.0)
    }
}

impl std::error::Error for CutOff {}

/// Whether a request failed because the connection was refused or closed on it, as against a
/// timeout or a reply that says something.
fn is_dropped(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind as K;
    e.is::<CutOff>()
        || e.downcast_ref::<std::io::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                K::ConnectionRefused
                    | K::ConnectionReset
                    | K::ConnectionAborted
                    | K::BrokenPipe
                    | K::UnexpectedEof
            )
        })
}

/// One HTTP/1.1 request to `127.0.0.1:<port>`; returns the status and body.
async fn request(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String)> {
    let go = async {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await?;
        let body = body.unwrap_or("");
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        if let Some(t) = token {
            req.push_str(&format!("{}: {t}\r\n", crate::http::TOKEN_HEADER));
        }
        req.push_str("\r\n");
        req.push_str(body);
        s.write_all(req.as_bytes()).await?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await?;
        anyhow::Ok(String::from_utf8_lossy(&raw).into_owned())
    };
    let raw = tokio::time::timeout(ASK_TIMEOUT, go)
        .await
        .with_context(|| format!("no answer from port {port}"))??;
    // Checked before the status: `HTTP/1.1 4` would otherwise read as status 4.
    let http = raw.starts_with("HTTP/") || "HTTP/".starts_with(&raw);
    if http && !raw.contains("\r\n\r\n") {
        return Err(CutOff(port).into());
    }
    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .with_context(|| format!("not HTTP from port {port}"))?;
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    Ok((status, body))
}

/// What [`check_migrations_on_copy`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyCheck {
    /// The database's schema before.
    pub from: usize,
    /// The schema the copy reached.
    pub to: usize,
}

/// Copies the database (a consistent snapshot, WAL included) next to it, runs this build's
/// pending migrations on the copy and removes it. Errors carry the failing migration. The
/// database itself is only read. No database yet: nothing to check (`from == to == 0`).
pub fn check_migrations_on_copy(path: &Path) -> Result<CopyCheck> {
    if !path.is_file() {
        return Ok(CopyCheck { from: 0, to: 0 });
    }
    let live = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("opening {} to copy it", path.display()))?;
    live.busy_timeout(Duration::from_secs(5))?;
    let from: i64 = live.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let known = db::MIGRATIONS.len();
    if from as usize > known {
        bail!(
            "{} is at schema {from}, newer than this build's {known}; refusing to run an older hived on it",
            path.display()
        );
    }
    let copy = copy_path(path);
    if copy.exists() {
        bail!(
            "{} is already there (left by an earlier check?); remove it and try again",
            copy.display()
        );
    }
    let _cleanup = RemoveOnDrop(copy.clone());
    live.execute("VACUUM INTO ?1", [copy.to_string_lossy()])
        .with_context(|| format!("copying {} to {}", path.display(), copy.display()))?;
    drop(live);
    let mut conn = rusqlite::Connection::open(&copy)
        .with_context(|| format!("opening the copy {}", copy.display()))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    db::migrate(&mut conn)
        .with_context(|| format!("on a copy of {} (schema {from} to {known})", path.display()))?;
    Ok(CopyCheck {
        from: from as usize,
        to: known,
    })
}

fn copy_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "hive.db".into());
    path.with_file_name(format!(".{name}.upgrade-check.{}", std::process::id()))
}

struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let mut p = self.0.clone().into_os_string();
            p.push(suffix);
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(schema: usize, built: u64) -> Build {
        Build {
            version: "0.1.0".into(),
            commit: "abc".into(),
            built,
            schema,
            started: String::new(),
            pid: 1,
        }
    }

    #[test]
    fn newer_is_schema_then_build_time() {
        assert!(b(9, 1).newer_than(&b(8, 100)));
        assert!(b(8, 2).newer_than(&b(8, 1)));
        assert!(!b(8, 1).newer_than(&b(8, 1)));
        assert!(!b(8, 100).newer_than(&b(9, 1)));
    }

    /// Asks a fake that reads the request, sends `reply` and closes.
    async fn asked(reply: &'static str) -> anyhow::Error {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        // Not joined: if nothing connected it would wait for ever.
        std::thread::spawn(move || {
            let mut s = l.accept().unwrap().0;
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            // The whole request, so that closing sends no reset.
            while !req.ends_with(b"}") {
                let n = s.read(&mut buf).unwrap();
                if n == 0 {
                    return;
                }
                req.extend_from_slice(&buf[..n]);
            }
            s.write_all(reply.as_bytes()).unwrap();
        });
        ask_handover(port, "token", &b(1, 1)).await.unwrap_err()
    }

    #[tokio::test]
    async fn only_an_empty_or_cut_off_reply_counts_as_dropped() {
        for cut in ["", "HT", "HTTP/1.1 4", "HTTP/1.1 200 OK\r\nContent-Le"] {
            let e = asked(cut).await;
            assert!(is_dropped(&e), "{cut:?}: {e:#}");
        }
        for said in [
            "hello, I am not hived\n",
            "HTTP/1.1 500 No\r\n\r\n",
            "HTTP/1.1 409 No\r\n\r\n",
        ] {
            let e = asked(said).await;
            assert!(!is_dropped(&e), "{said:?}: {e:#}");
        }
    }

    #[test]
    fn copy_check_leaves_the_database_alone() {
        let dir = std::env::temp_dir().join(format!("hived-upgrade-unit-{}", std::process::id()));
        // An earlier run with the same process id may have left one.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hive.db");
        drop(db::open(&path).unwrap());
        // Back to schema 7: migration 8's `CREATE TABLE boards` now fails.
        let c = rusqlite::Connection::open(&path).unwrap();
        c.pragma_update(None, "user_version", 7).unwrap();
        drop(c);
        let err = check_migrations_on_copy(&path).unwrap_err();
        assert!(format!("{err:#}").contains("migration 8"), "{err:#}");
        let c = rusqlite::Connection::open(&path).unwrap();
        let v: i64 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 7, "the database itself is untouched");
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains("upgrade-check"))
            .collect();
        assert!(left.is_empty(), "copy removed: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
