//! HTTP routes for the dashboard and hooks (docs/components/hived.md#http).
//! Binds to 127.0.0.1 only. JSON shapes: docs/hived-contract.md#http.
//!
//! The handlers read through [`Store`], so the storage and HTTP tasks can be built in parallel:
//! storage implements `Store` on the database; [`EmptyStore`] stands in until then.

use crate::event::{Event, NeedsYouReason};
use crate::model::{Level, Question, Stage};
use crate::tools::TaskView;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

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

pub fn router(store: SharedStore) -> Router {
    Router::new()
        .route("/", get(dashboard))
        .route("/events", post(post_event))
        .route("/api/projects", get(list_projects))
        .route("/api/projects/{p}", get(get_project))
        .route("/api/projects/{p}/stream", get(stream))
        .with_state(store)
}

/// Every error body is `{"error": "<message>"}`.
pub fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

fn internal(e: anyhow::Error) -> Response {
    error(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
}

/// `GET /`: the dashboard page. Placeholder until the dashboard task.
pub async fn dashboard() -> Html<&'static str> {
    Html("<!doctype html><title>hive</title><p>hived is running. Dashboard coming in v1.</p>")
}

/// `POST /events`: one event as JSON. 202 `{"id": n}`, or 400 `{"error"}` when invalid.
pub async fn post_event(State(store): State<SharedStore>, body: String) -> Response {
    let event: Event = match serde_json::from_str(&body) {
        Ok(e) => e,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.to_string()),
    };
    if let Err(e) = event.validate() {
        return error(StatusCode::BAD_REQUEST, e.to_string());
    }
    match store.append_event(&event) {
        Ok(id) => (StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response(),
        Err(e) => internal(e),
    }
}

/// `GET /api/projects`: `[ProjectSummary]`.
pub async fn list_projects(State(store): State<SharedStore>) -> Response {
    match store.projects() {
        Ok(p) => Json(p).into_response(),
        Err(e) => internal(e),
    }
}

/// `GET /api/projects/{p}`: `ProjectState`, or 404.
pub async fn get_project(State(store): State<SharedStore>, Path(p): Path<String>) -> Response {
    match store.project(&p) {
        Ok(Some(state)) => Json(state).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, format!("no project {p}")),
        Err(e) => internal(e),
    }
}

/// `GET /api/projects/{p}/stream`: server-sent events, one per stored event:
/// `id: <event id>` and `data: <Event JSON>`. Resumes after `Last-Event-ID`.
/// Stub: sends one comment and closes.
pub async fn stream(Path(_p): Path<String>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        ": hived stream stub\n\n",
    )
        .into_response()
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
