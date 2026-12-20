//! HTTP routes for the dashboard and hooks (docs/components/hived.md#http).
//! Binds to 127.0.0.1 only. JSON shapes: docs/hived-contract.md#http.
//!
//! The handlers read through [`Store`], so the storage and HTTP tasks can be built in parallel:
//! storage implements `Store` on the database; [`EmptyStore`] stands in until then.
//! Every store call runs on the blocking pool (`spawn_blocking`), since SQLite blocks.
//!
//! The dashboard is plain HTML, CSS and JS in `hived/assets/`, compiled into the binary.
//! Set `HIVED_ASSETS=<dir>` to serve them from disk instead, so edits show on reload.

use crate::event::{Event, NeedsYouReason};
use crate::model::{Level, Question, Stage};
use crate::tools::TaskView;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use tokio_stream::wrappers::ReceiverStream;

pub const PORT: u16 = 7473;

/// `GET /api/projects` item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub name: String,
    pub root: String,
    pub agents_active: usize,
    /// Every stage, zero included.
    pub counts: BTreeMap<Stage, usize>,
    pub needs_you: usize,
}

/// `GET /api/projects/{p}`: everything the dashboard draws for one project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectState {
    pub name: String,
    pub root: String,
    /// Board order.
    pub tasks: Vec<TaskView>,
    /// Running agents (not stopped).
    pub agents: Vec<AgentView>,
    /// Oldest first.
    pub needs_you: Vec<NeedsYouItem>,
    pub open_questions: Vec<Question>,
    /// The latest 100 events, oldest first; the stream continues from the last `id`.
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentView {
    pub id: i64,
    pub role: String,
    pub level: Level,
    pub model: Option<String>,
    pub session: Option<String>,
    pub task: Option<String>,
    pub branch: Option<String>,
    pub since: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NeedsYouItem {
    pub reason: NeedsYouReason,
    pub task: Option<String>,
    pub question: Option<String>,
    /// One line for the card: "gate failed 3×, needs a decision".
    pub detail: String,
    pub since: String,
}

/// What the routes read and write. Calls may block on SQLite, so once a real store
/// is wired in, handlers should call it through `tokio::task::spawn_blocking`.
pub trait Store: Send + Sync + 'static {
    fn projects(&self) -> anyhow::Result<Vec<ProjectSummary>>;
    fn project(&self, name: &str) -> anyhow::Result<Option<ProjectState>>;
    /// Stores a validated event and returns its id.
    fn append_event(&self, event: &Event) -> anyhow::Result<i64>;
    /// A project's events with `id > after`, oldest first, at most `limit`.
    /// The stream polls this from the client's `Last-Event-ID`.
    fn events_after(&self, project: &str, after: i64, limit: usize) -> anyhow::Result<Vec<Event>>;
}

/// No projects, accepts events and forgets them. The stub until storage lands.
pub struct EmptyStore;

impl Store for EmptyStore {
    fn projects(&self) -> anyhow::Result<Vec<ProjectSummary>> {
        Ok(vec![])
    }
    fn project(&self, _name: &str) -> anyhow::Result<Option<ProjectState>> {
        Ok(None)
    }
    fn append_event(&self, _event: &Event) -> anyhow::Result<i64> {
        Ok(0)
    }
    fn events_after(
        &self,
        _project: &str,
        _after: i64,
        _limit: usize,
    ) -> anyhow::Result<Vec<Event>> {
        Ok(vec![])
    }
}

pub type SharedStore = Arc<dyn Store>;

/// How often a stream asks the store for new events.
pub const STREAM_POLL: Duration = Duration::from_millis(500);
/// Most events one `events_after` call returns to a stream.
pub const STREAM_BATCH: usize = 200;

pub fn router(store: SharedStore) -> Router {
    Router::new()
        .route("/", get(dashboard))
        .route("/assets/{file}", get(asset))
        .route("/events", post(post_event))
        .route("/api/projects", get(list_projects))
        .route("/api/projects/{p}", get(get_project))
        .route("/api/projects/{p}/stream", get(stream))
        .with_state(store)
}

/// Binds `127.0.0.1:<port>`, never another interface. Port 0 picks a free one (tests).
pub async fn bind(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await
}

/// Serves the routes on a listener from [`bind`] until the process ends.
pub async fn serve(listener: TcpListener, store: SharedStore) -> std::io::Result<()> {
    axum::serve(listener, router(store)).await
}

/// Every error body is `{"error": "<message>"}`.
pub fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

fn internal(e: anyhow::Error) -> Response {
    error(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
}

/// Runs one store call on the blocking pool.
async fn blocking<T, F>(store: &SharedStore, f: F) -> anyhow::Result<T>
where
    T: Send + 'static,
    F: FnOnce(&dyn Store) -> anyhow::Result<T> + Send + 'static,
{
    let store = store.clone();
    tokio::task::spawn_blocking(move || f(&*store)).await?
}

/// The dashboard's files: (name, content type, embedded text).
const ASSETS: [(&str, &str, &str); 3] = [
    (
        "index.html",
        "text/html; charset=utf-8",
        include_str!("../assets/index.html"),
    ),
    (
        "dashboard.css",
        "text/css; charset=utf-8",
        include_str!("../assets/dashboard.css"),
    ),
    (
        "dashboard.js",
        "text/javascript; charset=utf-8",
        include_str!("../assets/dashboard.js"),
    ),
];

fn asset_response(name: &str) -> Response {
    let Some((name, mime, embedded)) = ASSETS.into_iter().find(|(n, _, _)| *n == name) else {
        return error(StatusCode::NOT_FOUND, format!("no asset {name}"));
    };
    let body = match std::env::var_os("HIVED_ASSETS") {
        Some(dir) => match std::fs::read_to_string(std::path::Path::new(&dir).join(name)) {
            Ok(text) => text,
            Err(e) => return internal(anyhow::anyhow!("reading {name} from HIVED_ASSETS: {e}")),
        },
        None => embedded.to_string(),
    };
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

/// `GET /`: the dashboard page (`assets/index.html`).
pub async fn dashboard() -> Response {
    asset_response("index.html")
}

/// `GET /assets/{file}`: the dashboard's CSS and JS.
pub async fn asset(Path(file): Path<String>) -> Response {
    asset_response(&file)
}

/// `POST /events`: one event as JSON. 202 `{"id": n}`, or 400 `{"error"}` when invalid.
/// A sent `id` is ignored: the store assigns it.
pub async fn post_event(State(store): State<SharedStore>, body: String) -> Response {
    let mut event: Event = match serde_json::from_str(&body) {
        Ok(e) => e,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.to_string()),
    };
    if let Err(e) = event.validate() {
        return error(StatusCode::BAD_REQUEST, e.to_string());
    }
    event.id = None;
    match blocking(&store, move |s| s.append_event(&event)).await {
        Ok(id) => (StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response(),
        Err(e) => internal(e),
    }
}

/// `GET /api/projects`: `[ProjectSummary]`.
pub async fn list_projects(State(store): State<SharedStore>) -> Response {
    match blocking(&store, |s| s.projects()).await {
        Ok(p) => Json(p).into_response(),
        Err(e) => internal(e),
    }
}

/// `GET /api/projects/{p}`: `ProjectState`, or 404.
pub async fn get_project(State(store): State<SharedStore>, Path(p): Path<String>) -> Response {
    let name = p.clone();
    match blocking(&store, move |s| s.project(&name)).await {
        Ok(Some(state)) => Json(state).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, format!("no project {p}")),
        Err(e) => internal(e),
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct StreamQuery {
    /// Start after this event id. `Last-Event-ID` (sent by a reconnecting browser) wins.
    pub after: Option<i64>,
}

/// `GET /api/projects/{p}/stream`: server-sent events, one per stored event:
/// `id: <event id>` and `data: <Event JSON>`, polling [`Store::events_after`] every
/// [`STREAM_POLL`]. Starts after `Last-Event-ID`, else `?after=<id>`, else after the
/// newest event (only new ones). 404 for an unknown project.
pub async fn stream(
    State(store): State<SharedStore>,
    Path(p): Path<String>,
    Query(q): Query<StreamQuery>,
    headers: HeaderMap,
) -> Response {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<i64>().ok());
    let name = p.clone();
    let newest = match blocking(&store, move |s| s.project(&name)).await {
        Ok(Some(state)) => state.events.iter().filter_map(|e| e.id).max().unwrap_or(0),
        Ok(None) => return error(StatusCode::NOT_FOUND, format!("no project {p}")),
        Err(e) => return internal(e),
    };
    let after = last_event_id.or(q.after).unwrap_or(newest);
    let (tx, rx) = mpsc::channel(64);
    tokio::spawn(pump(store, p, after, tx));
    Sse::new(ReceiverStream::new(rx))
        .keep_alive(KeepAlive::default())
        .into_response()
}

type SseItem = Result<SseEvent, Infallible>;

/// Polls the store and forwards new events until the client goes away.
async fn pump(store: SharedStore, project: String, mut after: i64, tx: mpsc::Sender<SseItem>) {
    let mut tick = tokio::time::interval(STREAM_POLL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if tx.is_closed() {
            return;
        }
        // Drain: a full batch means there may be more right now.
        loop {
            let p = project.clone();
            let batch =
                match blocking(&store, move |s| s.events_after(&p, after, STREAM_BATCH)).await {
                    Ok(b) => b,
                    Err(e) => {
                        let note = SseEvent::default().comment(format!("store error: {e:#}"));
                        if tx.send(Ok(note)).await.is_err() {
                            return;
                        }
                        break;
                    }
                };
            let full = batch.len() >= STREAM_BATCH;
            for event in batch {
                let Some(id) = event.id else { continue };
                after = after.max(id);
                let Ok(sse) = SseEvent::default().id(id.to_string()).json_data(&event) else {
                    continue;
                };
                if tx.send(Ok(sse)).await.is_err() {
                    return;
                }
            }
            if !full {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> SharedStore {
        Arc::new(EmptyStore)
    }

    async fn body(r: Response) -> (StatusCode, serde_json::Value) {
        let status = r.status();
        let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[test]
    fn router_builds() {
        let _ = router(store());
    }

    #[tokio::test]
    async fn post_event_validates() {
        let ok = r#"{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"session.start"}"#;
        let (s, v) = body(post_event(State(store()), ok.into()).await).await;
        assert_eq!((s, v), (StatusCode::ACCEPTED, json!({"id": 0})));

        let bad = r#"{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"gate.run","task":"T1"}"#;
        let (s, v) = body(post_event(State(store()), bad.into()).await).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(v["error"].as_str().unwrap().contains("gate.run"));
    }

    #[tokio::test]
    async fn project_routes() {
        let (s, v) = body(list_projects(State(store())).await).await;
        assert_eq!((s, v), (StatusCode::OK, json!([])));
        let (s, v) = body(get_project(State(store()), Path("kiln".into())).await).await;
        assert_eq!(
            (s, v),
            (StatusCode::NOT_FOUND, json!({"error": "no project kiln"}))
        );
    }
}
