//! HTTP routes for the dashboard and hooks (docs/components/hived.md#http).
//! Binds to 127.0.0.1 only. JSON shapes: docs/hived-contract.md#http.
//!
//! The handlers read through [`Store`], so the storage and HTTP tasks can be built in parallel:
//! storage implements `Store` on the database; [`EmptyStore`] stands in until then.
//! Every store call runs on the blocking pool (`spawn_blocking`), since SQLite blocks.
//!
//! The dashboard is plain HTML, CSS and JS in `hived/assets/`, compiled into the binary.
//! Set `HIVED_ASSETS=<dir>` to serve them from disk instead, so edits show on reload.
//!
//! v2 adds write routes for the dashboard and app (docs/v2-plan.md#safety-for-write-routes):
//! every route checks `Host` (`421` unless `127.0.0.1:<port>` or `localhost:<port>`, which
//! stops DNS-rebinding pages), and the write routes need `X-Hive-Token`, the token in
//! [`token_path`], which the dashboard page carries in `<meta name="hive-token">`.

use crate::event::{Event, EventKind, NeedsYouReason};
use crate::gate_queue::{Check, GateView, Queue};
use crate::model::{Level, Question, Stage};
use crate::settings::{self, Settings, SettingsError};
use crate::tools::{
    AddTaskInput, BoardRules, Decision, EditTaskInput, Listed, SetRulesInput, TaskView, ToolError,
};
use crate::upgrade::Server;
use axum::extract::{FromRef, FromRequestParts, Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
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
    /// Set while the project is paused (T14); read from the marker file on each read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<crate::pause::Paused>,
    /// Board order.
    pub tasks: Vec<TaskView>,
    /// The board's intro and rules (T24).
    #[serde(default)]
    pub rules: BoardRules,
    /// Running agents (not stopped).
    pub agents: Vec<AgentView>,
    /// Oldest first.
    pub needs_you: Vec<NeedsYouItem>,
    pub open_questions: Vec<Question>,
    /// The latest 100 events, oldest first; the stream continues from the last `id`.
    pub events: Vec<Event>,
}

/// Who a pending action is for (T17): one session, or whichever organiser session takes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeliveryTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub organiser: bool,
}

/// An action the person took on the dashboard or in the app that a session hasn't taken yet
/// (docs/components/dashboard.md#actions-reach-the-session-theyre-for-t17).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Delivery {
    /// The action's event id; `POST …/deliveries/{event}` takes it.
    pub event: i64,
    pub kind: EventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    pub to: DeliveryTarget,
    /// The prompt the session gets.
    pub text: String,
    /// When the action was taken.
    pub since: String,
    /// The target session has ended: the action waits until it's back.
    pub gone: bool,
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

/// The project route's `conveyor` (T21): whether conveyor mode is on, what the organiser
/// decided for the person, and which needs-you items it has yet to settle or pass on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Conveyor {
    pub on: bool,
    /// The newest first; `pass` ones are left out.
    pub decisions: Vec<Decision>,
    /// The task and question ids of the needs-you items the organiser has first. An item is one
    /// of them when its question id (else its task id) is here. Empty unless `on`.
    pub with_organiser: Vec<String>,
    /// `[organiser] autonomy` (T37); `None` unless `on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomy: Option<crate::model::Autonomy>,
    /// Task id → why it is the person's, where its own rating doesn't say (its files, its
    /// checks). Left out when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub yours: BTreeMap<String, String>,
}

/// Why a write route failed, and so its status: `404` unknown project, task or question,
/// `400` bad input or bad move, `409` conflict, `500` anything else.
#[derive(Debug, thiserror::Error)]
pub enum ActionError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    BadInput(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0:#}")]
    Other(anyhow::Error),
}

impl ActionError {
    pub fn status(&self) -> StatusCode {
        match self {
            ActionError::NotFound(_) => StatusCode::NOT_FOUND,
            ActionError::BadInput(_) => StatusCode::BAD_REQUEST,
            ActionError::Conflict(_) => StatusCode::CONFLICT,
            ActionError::Other(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn no_project(project: &str) -> Self {
        ActionError::NotFound(format!("no project {project}"))
    }
}

impl From<ToolError> for ActionError {
    fn from(e: ToolError) -> Self {
        let text = e.to_string();
        match e {
            ToolError::UnknownTask(_)
            | ToolError::UnknownQuestion(_)
            | ToolError::NoProject
            | ToolError::ScratchProject => ActionError::NotFound(text),
            ToolError::UnknownItem { .. }
            | ToolError::BadMove { .. }
            | ToolError::NotReady { .. }
            | ToolError::FilesOverlap { .. }
            | ToolError::SerialFiles { .. }
            | ToolError::BadTask(_)
            | ToolError::NotDecided(_) => ActionError::BadInput(text),
            ToolError::AlreadyClaimed { .. }
            | ToolError::AlreadyAnswered(_)
            | ToolError::NotClaimed { .. }
            | ToolError::CantRemove { .. } => ActionError::Conflict(text),
            ToolError::Storage(_) => ActionError::Other(anyhow::anyhow!(text)),
        }
    }
}

impl From<anyhow::Error> for ActionError {
    fn from(e: anyhow::Error) -> Self {
        ActionError::Other(e)
    }
}

impl From<SettingsError> for ActionError {
    fn from(e: SettingsError) -> Self {
        let text = e.to_string();
        match e {
            SettingsError::BadInput(_) => ActionError::BadInput(text),
            SettingsError::Conflict => ActionError::Conflict(text),
            SettingsError::Io(_) => ActionError::Other(anyhow::anyhow!(text)),
        }
    }
}

impl IntoResponse for ActionError {
    fn into_response(self) -> Response {
        error(self.status(), self.to_string())
    }
}

/// `GET /api/projects/{p}/events` filters.
#[derive(Debug, Clone, PartialEq)]
pub struct EventFilter {
    /// Only events with `id > after`.
    pub after: i64,
    pub task: Option<String>,
    /// Empty: every kind.
    pub kinds: Vec<EventKind>,
    pub limit: usize,
}

/// Default and largest `limit` of the events route.
pub const EVENTS_LIMIT: usize = 200;
pub const EVENTS_LIMIT_MAX: usize = 1000;

impl Default for EventFilter {
    fn default() -> Self {
        EventFilter {
            after: 0,
            task: None,
            kinds: vec![],
            limit: EVENTS_LIMIT,
        }
    }
}

impl EventFilter {
    pub fn matches(&self, e: &Event) -> bool {
        e.id.is_some_and(|id| id > self.after)
            && self
                .task
                .as_ref()
                .is_none_or(|t| e.task.as_ref() == Some(t))
            && (self.kinds.is_empty() || self.kinds.contains(&e.kind))
    }
}

/// What the routes read and write. Calls may block on SQLite, so once a real store
/// is wired in, handlers should call it through `tokio::task::spawn_blocking`.
///
/// The write methods (v2) act as agent `you` with no session. Their defaults refuse, so a
/// read-only store only implements the first four.
pub trait Store: Send + Sync + 'static {
    fn projects(&self) -> anyhow::Result<Vec<ProjectSummary>>;
    /// The task records (T49), of a store that keeps them.
    fn records(&self) -> Option<&dyn crate::store::records::RecordStore> {
        None
    }
    /// Each task's overlaps with running tasks, under `overlap = "rebase"`.
    fn overlaps(&self, _project: &str) -> anyhow::Result<crate::tools::Overlaps> {
        Ok(Default::default())
    }

    /// The `widen_files` grants of a project's tasks that have any.
    fn widened(&self, _project: &str) -> anyhow::Result<crate::tools::Widenings> {
        Ok(Default::default())
    }

    /// The ratings of a project's tasks that have a level.
    fn risks(&self, _project: &str) -> anyhow::Result<crate::tools::Risks> {
        Ok(Default::default())
    }

    /// Conveyor mode's part of the project route: off and empty without it.
    fn conveyor(&self, _project: &str) -> anyhow::Result<Conveyor> {
        Ok(Default::default())
    }

    /// The person sends back the organiser's decision `event` (T21): `404` when there's no
    /// such decision, `409` when already sent back, `400` for a `pass`.
    fn act_return_decision(
        &self,
        project: &str,
        event: i64,
        note: Option<String>,
    ) -> Result<Decision, ActionError> {
        let _ = (project, event, note);
        Err(read_only())
    }

    fn project(&self, name: &str) -> anyhow::Result<Option<ProjectState>>;
    /// Stores a validated event and returns its id.
    fn append_event(&self, event: &Event) -> anyhow::Result<i64>;
    /// A project's events with `id > after`, oldest first, at most `limit`.
    /// The stream polls this from the client's `Last-Event-ID`.
    fn events_after(&self, project: &str, after: i64, limit: usize) -> anyhow::Result<Vec<Event>>;

    /// A project's events matching `filter`, oldest first; `None` for an unknown project.
    fn events_matching(
        &self,
        project: &str,
        filter: &EventFilter,
    ) -> anyhow::Result<Option<Vec<Event>>> {
        if self.project(project)?.is_none() {
            return Ok(None);
        }
        let all = self.events_after(project, filter.after, usize::MAX)?;
        Ok(Some(
            all.into_iter()
                .filter(|e| filter.matches(e))
                .take(filter.limit)
                .collect(),
        ))
    }

    /// The project's root as registered; `None` for an unknown project.
    fn project_root(&self, project: &str) -> anyhow::Result<Option<String>> {
        Ok(self
            .projects()?
            .into_iter()
            .find(|p| p.name == project)
            .map(|p| p.root))
    }

    /// `move_task` as you.
    fn act_move(
        &self,
        project: &str,
        id: &str,
        to: Stage,
        reason: Option<String>,
    ) -> Result<TaskView, ActionError> {
        let _ = (project, id, to, reason);
        Err(read_only())
    }

    /// Dropping a planned task on `building` (T13): a claim needs a branch and a session, so
    /// this checks the task can start and records `start.requested` instead of moving it.
    /// `None` when the move isn't that pair (the caller moves as usual).
    fn act_start(&self, project: &str, id: &str, to: Stage) -> Result<Option<Value>, ActionError> {
        let _ = (project, id, to);
        Ok(None)
    }

    /// `tick` as you.
    fn act_tick(
        &self,
        project: &str,
        id: &str,
        item: u32,
        done: bool,
    ) -> Result<TaskView, ActionError> {
        let _ = (project, id, item, done);
        Err(read_only())
    }

    /// `release_task` as you.
    fn act_release(&self, project: &str, id: &str) -> Result<TaskView, ActionError> {
        let _ = (project, id);
        Err(read_only())
    }

    /// Approves the merge of a task in `needs-you`: sends `merge.approved {note?}`.
    /// `400` when it isn't in `needs-you`, `409` when already approved since it got there.
    fn act_approve(
        &self,
        project: &str,
        id: &str,
        note: Option<String>,
    ) -> Result<TaskView, ActionError> {
        let _ = (project, id, note);
        Err(read_only())
    }

    /// `answer` as you.
    fn act_answer(&self, project: &str, id: &str, text: String) -> Result<Question, ActionError> {
        let _ = (project, id, text);
        Err(read_only())
    }

    /// The board's intro and rules (T24); `None` for an unknown project.
    fn rules(&self, project: &str) -> anyhow::Result<Option<BoardRules>> {
        Ok(self.project(project)?.map(|p| p.rules))
    }

    /// `add_task` as you (T24).
    fn act_add_task(&self, project: &str, input: AddTaskInput) -> Result<TaskView, ActionError> {
        let _ = (project, input);
        Err(read_only())
    }

    /// `edit_task` as you (T24).
    fn act_edit_task(&self, project: &str, input: EditTaskInput) -> Result<TaskView, ActionError> {
        let _ = (project, input);
        Err(read_only())
    }

    /// [`act_edit_task`](Self::act_edit_task) that can also change the risk level and reason.
    fn act_edit_task_risk(
        &self,
        project: &str,
        input: EditTaskInput,
        risk: Option<Option<crate::model::Risk>>,
        reason: Option<String>,
    ) -> Result<TaskView, ActionError> {
        match (risk, reason) {
            (None, None) => self.act_edit_task(project, input),
            _ => Err(read_only()),
        }
    }

    /// `remove_task` as you (T24).
    fn act_remove_task(&self, project: &str, id: &str) -> Result<TaskView, ActionError> {
        let _ = (project, id);
        Err(read_only())
    }

    /// `set_rules` as you (T24).
    fn act_set_rules(
        &self,
        project: &str,
        input: SetRulesInput,
    ) -> Result<BoardRules, ActionError> {
        let _ = (project, input);
        Err(read_only())
    }

    /// The actions waiting for a session to take them, oldest first; `None` for an unknown
    /// project. A store without delivery has none.
    fn deliveries(&self, project: &str) -> anyhow::Result<Option<Vec<Delivery>>> {
        Ok(self.project(project)?.map(|_| vec![]))
    }

    /// `session` takes the pending action `event`: records `action.delivered` once.
    /// `404` when it isn't a pending action, `409` when already taken or meant for another
    /// session.
    fn act_deliver(
        &self,
        project: &str,
        event: i64,
        session: String,
    ) -> Result<Delivery, ActionError> {
        let _ = (project, event, session);
        Err(read_only())
    }

    /// `session` gives back action `event` it took but couldn't hand in: pending again.
    fn act_give_back(&self, project: &str, event: i64, session: String) -> Result<(), ActionError> {
        let _ = (project, event, session);
        Err(read_only())
    }
}

fn read_only() -> ActionError {
    ActionError::Other(anyhow::anyhow!("this store is read-only"))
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
/// How often a quiet stream sends a `: ping` comment. A client that treats a few missed
/// pings as a dead stream (a read timeout of ~15 s) can reconnect within seconds; the
/// server itself only notices a dead client when a write fails.
pub const STREAM_PING: Duration = Duration::from_secs(5);
/// Most events one `events_after` call returns to a stream.
pub const STREAM_BATCH: usize = 200;

/// What protects the routes: the write token, and the port `Host` must name.
#[derive(Debug, Clone)]
pub struct Guard {
    pub token: String,
    /// `None`: any port (a router not on a listener, as in unit tests).
    pub port: Option<u16>,
}

/// The routes' state: the store, the guard, and this process's build and hand-over switch (T19).
#[derive(Clone)]
pub struct AppState {
    pub store: SharedStore,
    pub guard: Arc<Guard>,
    pub server: Arc<Server>,
    /// The stop gates' slots (T20), in memory.
    pub gates: Arc<Queue>,
}

impl FromRef<AppState> for SharedStore {
    fn from_ref(s: &AppState) -> Self {
        s.store.clone()
    }
}

pub fn router(store: SharedStore, guard: Guard) -> Router {
    router_for(
        store,
        guard,
        Arc::new(Server::new(crate::upgrade::this_build())),
    )
}

/// [`router`] for a given [`Server`], whose hand-over stops the streams.
pub fn router_for(store: SharedStore, guard: Guard, server: Arc<Server>) -> Router {
    router_with(store, guard, server, Arc::new(Queue::from_env()))
}

/// [`router_for`] with a given gate queue (tests).
pub fn router_with(
    store: SharedStore,
    guard: Guard,
    server: Arc<Server>,
    gates: Arc<Queue>,
) -> Router {
    let state = AppState {
        store,
        guard: Arc::new(guard),
        server,
        gates,
    };
    let project = "/api/projects/{p}";
    Router::new()
        .route("/", get(dashboard))
        .route("/assets/{file}", get(asset))
        .route("/events", post(post_event))
        .route("/gate", post(gate_check))
        .route("/gate/release", post(gate_release))
        .route("/api/projects", get(list_projects))
        .route("/api/presets", get(list_presets))
        .route("/api/build", get(get_build))
        .route("/api/handover", post(handover))
        .route(project, get(project_with_gates))
        .route(&format!("{project}/stream"), get(stream))
        .route(&format!("{project}/events"), get(list_events))
        .route(
            &format!("{project}/settings"),
            get(get_settings).put(put_settings),
        )
        .route(&format!("{project}/pause"), post(pause))
        .route(&format!("{project}/resume"), post(resume))
        .route(&format!("{project}/rules"), get(get_rules).put(put_rules))
        .route(&format!("{project}/tasks"), post(add_task))
        .route(
            &format!("{project}/tasks/{{id}}"),
            patch(edit_task).delete(remove_task),
        )
        .route(&format!("{project}/tasks/{{id}}/move"), post(move_task))
        .route(&format!("{project}/tasks/{{id}}/tick"), post(tick))
        .route(&format!("{project}/tasks/{{id}}/release"), post(release))
        .route(&format!("{project}/tasks/{{id}}/approve"), post(approve))
        .route(&format!("{project}/questions/{{id}}/answer"), post(answer))
        .route(
            &format!("{project}/decisions/{{event}}/return"),
            post(return_decision),
        )
        .route(&format!("{project}/deliveries"), get(list_deliveries))
        .route(&format!("{project}/deliveries/{{event}}"), post(deliver))
        .route(
            &format!("{project}/deliveries/{{event}}/return"),
            post(give_back),
        )
        .merge(crate::http_records::routes())
        .layer(middleware::from_fn_with_state(state.clone(), check_host))
        .with_state(state)
}

/// Binds `127.0.0.1:<port>`, never another interface. Port 0 picks a free one (tests).
pub async fn bind(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await
}

/// Serves the routes on a listener from [`bind`] until the process ends, with the token from
/// [`token_path`] (made on first start).
pub async fn serve(listener: TcpListener, store: SharedStore) -> std::io::Result<()> {
    let token = token_path()
        .and_then(|p| load_or_create_token(&p))
        .map_err(std::io::Error::other)?;
    serve_with(listener, store, token).await
}

/// [`serve`] with a given token (tests).
pub async fn serve_with(
    listener: TcpListener,
    store: SharedStore,
    token: String,
) -> std::io::Result<()> {
    let port = listener.local_addr()?.port();
    let guard = Guard {
        token,
        port: Some(port),
    };
    axum::serve(listener, router(store, guard)).await
}

/// How long a handed-over web server waits for open requests before it lets them go.
const HANDOVER_DRAIN: Duration = Duration::from_secs(3);

/// Serves the routes until `server` is handed over to a newer hived (T19): then it stops
/// taking connections, frees the port, ends the live streams (the dashboard reconnects to the
/// new one) and returns the build it handed to. `Ok(None)` only if the server stopped by itself.
pub async fn serve_until_handover(
    listener: TcpListener,
    store: SharedStore,
    token: String,
    server: Arc<Server>,
) -> std::io::Result<Option<crate::upgrade::Build>> {
    let port = listener.local_addr()?.port();
    let guard = Guard {
        token,
        port: Some(port),
    };
    server.set_watched();
    let app = router_for(store, guard, server.clone());
    let stopping = server.clone();
    let serve = axum::serve(listener, app).with_graceful_shutdown(async move {
        stopping.stopped().await;
    });
    let mut run = tokio::spawn(async move { serve.await });
    tokio::select! {
        r = &mut run => {
            r.map_err(std::io::Error::other)??;
        }
        _ = async {
            server.stopped().await;
            // Graceful shutdown has dropped the listener by now; give open answers a moment.
            tokio::time::sleep(HANDOVER_DRAIN).await;
        } => {
            // Connections still open after the drain are cut, with the old store.
            run.abort();
        }
    }
    Ok(server.handed_to())
}

/// The header write routes need.
pub const TOKEN_HEADER: &str = "x-hive-token";

/// `~/.hive/token`, or `token` next to `$HIVE_DB` when that is set (so tests never touch
/// `~/.hive`).
pub fn token_path() -> anyhow::Result<PathBuf> {
    let db = crate::db::default_path()?;
    Ok(match db.parent() {
        Some(dir) => dir.join("token"),
        None => PathBuf::from("token"),
    })
}

fn valid_token(t: &str) -> bool {
    t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads the token at `path`, making it first if there is none (or it is not a token):
/// 32 random bytes from the system as hex, mode 0600 (on Windows the user folder's own access rules
/// keep other users out). Made in a side file then linked
/// into place, so two processes starting at once agree on one token.
pub fn load_or_create_token(path: &std::path::Path) -> anyhow::Result<String> {
    use anyhow::Context;
    for _ in 0..3 {
        match std::fs::read_to_string(path) {
            Ok(text) if valid_token(text.trim()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
                }
                return Ok(text.trim().to_string());
            }
            Ok(_) => write_token(path, true)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => write_token(path, false)?,
            Err(e) => {
                return Err(e).with_context(|| format!("reading {}", path.display()));
            }
        }
    }
    anyhow::bail!("could not make a token at {}", path.display())
}

fn write_token(path: &std::path::Path, replace: bool) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Write;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| anyhow::anyhow!("getting random bytes from the system: {e}"))?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    // Unique per call, not just per process: threads (and tests) can race within one process.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".token.{}.{nanos}.{seq}", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(&tmp)
        .with_context(|| format!("creating {}", tmp.display()))?;
    f.write_all(hex.as_bytes())?;
    f.sync_all()?;
    drop(f);
    let placed = if replace {
        std::fs::rename(&tmp, path)
    } else {
        match std::fs::hard_link(&tmp, path) {
            // Another process made one first: theirs wins.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            other => other,
        }
    };
    let _ = std::fs::remove_file(&tmp);
    placed.with_context(|| format!("writing {}", path.display()))
}

/// `Host` must be `127.0.0.1` or `localhost`, with the served port (or none); else `421`.
/// A page on another name that resolves to 127.0.0.1 (DNS rebinding) is refused.
async fn check_host(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(str::to_string)
        .or_else(|| req.uri().authority().map(|a| a.to_string()));
    match host {
        Some(h) if host_allowed(&h, state.guard.port) => next.run(req).await,
        Some(h) => error(
            StatusCode::MISDIRECTED_REQUEST,
            format!("hived only answers to 127.0.0.1 or localhost, not `{h}`"),
        ),
        None => error(StatusCode::MISDIRECTED_REQUEST, "no Host header"),
    }
}

pub fn host_allowed(host: &str, port: Option<u16>) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let (name, given) = match host.rsplit_once(':') {
        Some((n, p)) => match p.parse::<u16>() {
            Ok(p) => (n.to_string(), Some(p)),
            Err(_) => return false,
        },
        None => (host, None),
    };
    let port_ok = match (given, port) {
        (Some(g), Some(p)) => g == p,
        _ => true,
    };
    matches!(name.as_str(), "127.0.0.1" | "localhost") && port_ok
}

/// Present on a write route's handler: `X-Hive-Token` is the guard's token, else `401`.
pub struct Authorized;

impl FromRequestParts<AppState> for Authorized {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        match parts.headers.get(TOKEN_HEADER).map(|v| v.as_bytes()) {
            None => Err(error(
                StatusCode::UNAUTHORIZED,
                "missing X-Hive-Token header (the token is in ~/.hive/token)",
            )),
            Some(given) if same(given, state.guard.token.as_bytes()) => Ok(Authorized),
            Some(_) => Err(error(StatusCode::UNAUTHORIZED, "wrong X-Hive-Token")),
        }
    }
}

/// Compares without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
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
const ASSETS: [(&str, &str, &str); 7] = [
    // The task records (T49): the drawer's section and the search page.
    (
        "records.css",
        "text/css; charset=utf-8",
        include_str!("../assets/records.css"),
    ),
    (
        "records.js",
        "text/javascript; charset=utf-8",
        include_str!("../assets/records.js"),
    ),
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
    // The dashboard's Timeline view (T23), loaded before dashboard.js.
    (
        "timeline.js",
        "text/javascript; charset=utf-8",
        include_str!("../assets/timeline.js"),
    ),
    // Fakes the write routes in the page when the URL has `?demo` (W2); unused otherwise.
    (
        "demo.js",
        "text/javascript; charset=utf-8",
        include_str!("../assets/demo.js"),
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

/// `GET /`: the dashboard page (`assets/index.html`), with the write token in
/// `<meta name="hive-token">` (other sites can't read this response).
pub async fn dashboard(State(state): State<AppState>) -> Response {
    let page = asset_response("index.html");
    if !page.status().is_success() {
        return page;
    }
    let (parts, body) = page.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return internal(anyhow::anyhow!("reading index.html"));
    };
    let html = String::from_utf8_lossy(&bytes);
    let meta = format!(
        "<meta name=\"hive-token\" content=\"{}\">",
        state.guard.token
    );
    let html = match html.find("<head>") {
        Some(i) => format!("{}\n{meta}{}", &html[..i + 6], &html[i + 6..]),
        None => format!("{meta}\n{html}"),
    };
    let mut r = html.into_response();
    *r.headers_mut() = parts.headers;
    r
}

/// `GET /assets/{file}`: the dashboard's CSS and JS.
pub async fn asset(Path(file): Path<String>) -> Response {
    asset_response(&file)
}

/// `GET /api/build`: this hived's [`Build`](crate::upgrade::Build): version, git commit, build
/// time, schema and start time. The dashboard footer shows it; a newer hived reads it to decide
/// whether to ask for the port (T19).
pub async fn get_build(State(app): State<AppState>) -> Response {
    Json(&app.server.build).into_response()
}

/// `POST /api/handover` (token): the body is the asking hived's build. If it is newer than this
/// one, this web server stops (an `--mcp` process keeps its MCP session) and the answer is
/// `{"handed_over": true, "from": <this build>}`; otherwise `409`, and nothing changes.
pub async fn handover(_: Authorized, State(app): State<AppState>, body: String) -> Response {
    let theirs: crate::upgrade::Build = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let mine = &app.server.build;
    if !app.server.can_hand_over() {
        return error(
            StatusCode::CONFLICT,
            "this web server can't hand over (nothing would free its port)",
        );
    }
    if !theirs.newer_than(mine) {
        return error(
            StatusCode::CONFLICT,
            format!(
                "this hived {} is as new as {} or newer; it keeps the port",
                mine.describe(),
                theirs.describe()
            ),
        );
    }
    eprintln!(
        "hived: handing the web server to hived {} (pid {}); this one {} stops serving HTTP",
        theirs.describe(),
        theirs.pid,
        mine.describe()
    );
    app.server.hand_over(theirs);
    Json(json!({ "handed_over": true, "from": mine })).into_response()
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
    // Only the deliveries route records a delivery, with the token (T17).
    if event.kind == EventKind::ActionDelivered {
        return error(
            StatusCode::BAD_REQUEST,
            "`action.delivered` is recorded by POST /api/projects/{p}/deliveries/{event}",
        );
    }
    event.id = None;
    // Hooks have no token: an event that claims to be the person's is kept for the log but
    // never taken for a dashboard action (T17).
    crate::store::mark_unverified(&mut event);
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

/// The project route: [`get_project`]'s state, plus `gates` while any of the project's stop
/// gates is running or queued (T20), `overlaps`, `widened` and `risk` on the tasks that have them, and
/// `conveyor` (T21) while it is on or has decisions to show.
async fn project_with_gates(State(app): State<AppState>, Path(p): Path<String>) -> Response {
    let name = p.clone();
    let state = match blocking(&app.store, move |s| s.project(&name)).await {
        Ok(Some(state)) => state,
        Ok(None) => return error(StatusCode::NOT_FOUND, format!("no project {p}")),
        Err(e) => return internal(e),
    };
    let mut gates: Vec<GateView> = app.gates.view(&p);
    for g in &mut gates {
        g.task = state
            .tasks
            .iter()
            .find(|t| {
                t.claim
                    .as_ref()
                    .is_some_and(|c| Some(&c.branch) == g.branch.as_ref())
            })
            .map(|t| t.task.id.clone());
    }
    let mut body = match serde_json::to_value(state) {
        Ok(v) => v,
        Err(e) => return internal(e.into()),
    };
    let name = p.clone();
    let overlaps = match blocking(&app.store, move |s| s.overlaps(&name)).await {
        Ok(o) => o,
        Err(e) => return internal(e),
    };
    let name = p.clone();
    let widened = match blocking(&app.store, move |s| s.widened(&name)).await {
        Ok(w) => w,
        Err(e) => return internal(e),
    };
    let name = p.clone();
    let (risks, conveyor) = match blocking(&app.store, move |s| {
        Ok((s.risks(&name)?, s.conveyor(&name)?))
    })
    .await
    {
        Ok(x) => x,
        Err(e) => return internal(e),
    };
    if let Some(tasks) = body["tasks"].as_array_mut() {
        for t in tasks {
            let Some(id) = t["id"].as_str().map(String::from) else {
                continue;
            };
            if let Some(o) = overlaps.get(&id) {
                t["overlaps"] = json!(o);
            }
            if let Some(w) = widened.get(&id) {
                t["widened"] = json!(w);
            }
            if let (Some(r), Some(t)) = (risks.get(&id), t.as_object_mut())
                && let Value::Object(rating) = json!(r)
            {
                t.extend(rating);
            }
        }
    }
    if conveyor.on || !conveyor.decisions.is_empty() {
        body["conveyor"] = json!(conveyor);
    }
    if !gates.is_empty() {
        body["gates"] = json!(gates);
    }
    Json(body).into_response()
}

/// `POST /gate` (no token, like `/events`: hooks have none): a stop gate asks for a slot or
/// says it still holds one. `{granted, position, running, since}`.
async fn gate_check(State(app): State<AppState>, body: String) -> Response {
    let check: Check = match parse_body(&body) {
        Ok(c) => c,
        Err(r) => return r,
    };
    if !fits(&check.id) || !fits(&check.project) {
        return error(
            StatusCode::BAD_REQUEST,
            "`id` or `project` is empty or too long",
        );
    }
    Json(app.gates.check(check)).into_response()
}

/// An id or project name of a sensible length, for the gate routes.
fn fits(s: &str) -> bool {
    !s.is_empty() && s.len() <= 400
}

#[derive(Debug, Deserialize)]
struct ReleaseBody {
    id: String,
}

/// `POST /gate/release` `{id}`: the gate is done, or leaves the line. Idempotent.
async fn gate_release(State(app): State<AppState>, body: String) -> Response {
    let b: ReleaseBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if !fits(&b.id) {
        return error(StatusCode::BAD_REQUEST, "`id` is empty or too long");
    }
    app.gates.release(&b.id);
    Json(json!({ "released": b.id })).into_response()
}

#[derive(Debug, Default, Deserialize)]
pub struct StreamQuery {
    /// Start after this event id. `Last-Event-ID` (sent by a reconnecting browser) wins.
    pub after: Option<i64>,
}

/// `GET /api/projects/{p}/stream`: server-sent events, one per stored event:
/// `id: <event id>` and `data: <Event JSON>`, polling [`Store::events_after`] every
/// [`STREAM_POLL`]. Starts after `Last-Event-ID`, else `?after=<id>`, else after the
/// newest event (only new ones). When no event is sent for [`STREAM_PING`] it sends a
/// `: ping` comment line. 404 for an unknown project.
///
/// When the project's stop gates change (T20) it also sends `event: gate`,
/// `data: {"kind":"gate.queue"}` with no `id`, so `after=` is untouched: read the project again.
pub async fn stream(
    State(store): State<SharedStore>,
    State(app): State<AppState>,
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
    tokio::spawn(pump(
        store,
        app.gates.clone(),
        p,
        after,
        tx,
        app.server.subscribe(),
    ));
    Sse::new(ReceiverStream::new(rx))
        // axum writes a comment as `: <text>`, so this is `: ping` on the wire.
        .keep_alive(KeepAlive::new().interval(STREAM_PING).text("ping"))
        .into_response()
}

type SseItem = Result<SseEvent, Infallible>;

/// Polls the store and forwards new events until the client goes away, or this web server is
/// handed over (the stream ends, so the client reconnects to the new one).
async fn pump(
    store: SharedStore,
    gates: Arc<Queue>,
    project: String,
    mut after: i64,
    tx: mpsc::Sender<SseItem>,
    mut handed: tokio::sync::watch::Receiver<Option<crate::upgrade::Build>>,
) {
    let mut tick = tokio::time::interval(STREAM_POLL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // A project that has had a gate is told once on connect: its last read may be out of date.
    let mut shown: Option<Vec<GateView>> = (!gates.has_seen(&project)).then(Vec::new);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = handed.wait_for(Option::is_some) => return,
        }
        if tx.is_closed() || handed.borrow().is_some() {
            return;
        }
        let now = gates.view(&project);
        if shown.as_ref() != Some(&now) {
            shown = Some(now);
            let note = SseEvent::default()
                .event("gate")
                .data(r#"{"kind":"gate.queue"}"#);
            if tx.send(Ok(note)).await.is_err() {
                return;
            }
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

// ---------- v2: actions, events, settings, presets ----------

/// Runs one store action on the blocking pool; the answer is its JSON or its error.
async fn act<T, F>(store: &SharedStore, f: F) -> Response
where
    T: Serialize + Send + 'static,
    F: FnOnce(&dyn Store) -> Result<T, ActionError> + Send + 'static,
{
    let store = store.clone();
    match tokio::task::spawn_blocking(move || f(&*store)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => e.into_response(),
        Err(e) => internal(e.into()),
    }
}

/// A JSON body; an empty one reads as `{}`. `400` when it doesn't fit.
fn parse_body<T: DeserializeOwned>(body: &str) -> Result<T, Response> {
    let body = if body.trim().is_empty() { "{}" } else { body };
    serde_json::from_str(body).map_err(|e| error(StatusCode::BAD_REQUEST, e.to_string()))
}

/// `PATCH /api/projects/{p}/tasks/{id}`: `edit_task`'s fields without the id.
#[derive(Debug, Deserialize)]
pub struct EditBody {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub spec: Option<String>,
    #[serde(default)]
    pub files: Option<Vec<String>>,
    #[serde(default)]
    pub done_when: Option<Vec<String>>,
    #[serde(default)]
    pub depends: Option<Vec<String>>,
    /// `null` clears the role.
    #[serde(default, deserialize_with = "crate::tools::double_option")]
    pub role: Option<Option<crate::model::Role>>,
    /// `null` clears the risk level: hive rates it again.
    #[serde(default, deserialize_with = "crate::tools::double_option")]
    pub risk: Option<Option<crate::model::Risk>>,
    /// Why that level; goes with `risk`.
    #[serde(default)]
    pub risk_reason: Option<String>,
}

/// `GET /api/projects/{p}/rules`: the board's intro and rules.
pub async fn get_rules(State(store): State<SharedStore>, Path(p): Path<String>) -> Response {
    let name = p.clone();
    match blocking(&store, move |s| s.rules(&p)).await {
        Ok(Some(r)) => Json(r).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, format!("no project {name}")),
        Err(e) => internal(e),
    }
}

/// `PUT /api/projects/{p}/rules` `{rules, intro?}`: `set_rules` as you.
pub async fn put_rules(
    _: Authorized,
    State(store): State<SharedStore>,
    Path(p): Path<String>,
    body: String,
) -> Response {
    let b: SetRulesInput = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    act(&store, move |s| s.act_set_rules(&p, b)).await
}

/// `POST /api/projects/{p}/tasks` (body as `add_task`): the new task.
pub async fn add_task(
    _: Authorized,
    State(store): State<SharedStore>,
    Path(p): Path<String>,
    body: String,
) -> Response {
    let b: AddTaskInput = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    act(&store, move |s| {
        let view = s.act_add_task(&p, b)?;
        with_risk(s, &p, view)
    })
    .await
}

/// `PATCH /api/projects/{p}/tasks/{id}` (body as `edit_task`, no id): the changed task.
pub async fn edit_task(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, id)): Path<(String, String)>,
    body: String,
) -> Response {
    let b: EditBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let input = EditTaskInput {
        id,
        title: b.title,
        spec: b.spec,
        files: b.files,
        done_when: b.done_when,
        depends: b.depends,
        role: b.role,
    };
    act(&store, move |s| {
        let view = s.act_edit_task_risk(&p, input, b.risk, b.risk_reason)?;
        with_risk(s, &p, view)
    })
    .await
}

/// A task as the task routes answer it: with its rating when it has a level.
fn with_risk(s: &dyn Store, project: &str, view: TaskView) -> Result<Listed, ActionError> {
    Ok(Listed::new(view, &mut Default::default()).with_risk(&s.risks(project)?))
}

#[derive(Debug, Deserialize)]
pub struct ReturnBody {
    #[serde(default)]
    pub note: Option<String>,
}

/// `POST /api/projects/{p}/decisions/{event}/return` `{note?}`: the person sends back the
/// organiser's decision, as you. The decision, now `returned`.
pub async fn return_decision(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, event)): Path<(String, i64)>,
    body: String,
) -> Response {
    let b: ReturnBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    act(&store, move |s| s.act_return_decision(&p, event, b.note)).await
}

/// `DELETE /api/projects/{p}/tasks/{id}`: the task as it was.
pub async fn remove_task(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, id)): Path<(String, String)>,
) -> Response {
    act(&store, move |s| s.act_remove_task(&p, &id)).await
}

#[derive(Debug, Deserialize)]
pub struct MoveBody {
    pub to: Stage,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TickBody {
    pub item: u32,
    #[serde(default = "yes")]
    pub done: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct ApproveBody {
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AnswerBody {
    pub text: String,
}

#[derive(Debug, Deserialize)]
pub struct SettingsBody {
    /// `section.key` → value: a string, or a number.
    pub values: BTreeMap<String, Value>,
    pub etag: String,
}

/// `POST /api/projects/{p}/tasks/{id}/move` `{to, reason?}`: `move_task` as you. Planned →
/// building records `start.requested` and answers `{requested: true, task}` (T13).
pub async fn move_task(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, id)): Path<(String, String)>,
    body: String,
) -> Response {
    let b: MoveBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    act(&store, move |s| {
        if let Some(requested) = s.act_start(&p, &id, b.to)? {
            return Ok(requested);
        }
        let view = s.act_move(&p, &id, b.to, b.reason)?;
        Ok(serde_json::to_value(view).map_err(anyhow::Error::from)?)
    })
    .await
}

/// `POST /api/projects/{p}/tasks/{id}/tick` `{item, done?}`: `tick` as you.
pub async fn tick(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, id)): Path<(String, String)>,
    body: String,
) -> Response {
    let b: TickBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    act(&store, move |s| s.act_tick(&p, &id, b.item, b.done)).await
}

/// `POST /api/projects/{p}/tasks/{id}/release`: `release_task` as you.
pub async fn release(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, id)): Path<(String, String)>,
) -> Response {
    act(&store, move |s| s.act_release(&p, &id)).await
}

/// `POST /api/projects/{p}/tasks/{id}/approve` `{note?}`: approves the merge.
pub async fn approve(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, id)): Path<(String, String)>,
    body: String,
) -> Response {
    let b: ApproveBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let note = b.note.filter(|n| !n.trim().is_empty());
    act(&store, move |s| s.act_approve(&p, &id, note)).await
}

/// `POST /api/projects/{p}/questions/{id}/answer` `{text}`: `answer` as you.
pub async fn answer(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, id)): Path<(String, String)>,
    body: String,
) -> Response {
    let b: AnswerBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if b.text.trim().is_empty() {
        return error(StatusCode::BAD_REQUEST, "`text` is empty");
    }
    act(&store, move |s| s.act_answer(&p, &id, b.text)).await
}

#[derive(Debug, Deserialize)]
pub struct DeliverBody {
    pub session: String,
}

/// `GET /api/projects/{p}/deliveries`: `[Delivery]`, the actions waiting for a session.
pub async fn list_deliveries(State(store): State<SharedStore>, Path(p): Path<String>) -> Response {
    let name = p.clone();
    match blocking(&store, move |s| s.deliveries(&name)).await {
        Ok(Some(d)) => Json(d).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, format!("no project {p}")),
        Err(e) => internal(e),
    }
}

/// `POST /api/projects/{p}/deliveries/{event}` `{session}`: that session takes the action.
pub async fn deliver(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, event)): Path<(String, i64)>,
    body: String,
) -> Response {
    let b: DeliverBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let session = b.session.trim().to_string();
    if session.is_empty() {
        return error(StatusCode::BAD_REQUEST, "`session` is empty");
    }
    act(&store, move |s| s.act_deliver(&p, event, session)).await
}

/// `POST /api/projects/{p}/deliveries/{event}/return` `{session}`: the session that took the
/// action couldn't hand it in; it's pending again. `{"returned": event}`.
pub async fn give_back(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, event)): Path<(String, i64)>,
    body: String,
) -> Response {
    let b: DeliverBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let session = b.session.trim().to_string();
    if session.is_empty() {
        return error(StatusCode::BAD_REQUEST, "`session` is empty");
    }
    act(&store, move |s| {
        s.act_give_back(&p, event, session)
            .map(|()| json!({ "returned": event }))
    })
    .await
}

/// The events route's query, checked: `after` and `limit` numbers, `kind` a comma list of
/// known kinds, `limit` 1… (at most [`EVENTS_LIMIT_MAX`]).
pub fn event_filter(q: &BTreeMap<String, String>) -> Result<EventFilter, String> {
    let mut f = EventFilter::default();
    if let Some(a) = q.get("after").filter(|a| !a.is_empty()) {
        f.after = a
            .parse()
            .map_err(|_| format!("`after` must be an event id, got `{a}`"))?;
    }
    f.task = q.get("task").filter(|t| !t.is_empty()).cloned();
    if let Some(kinds) = q.get("kind") {
        for k in kinds.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            f.kinds.push(k.parse().map_err(|e| format!("{e}"))?);
        }
    }
    if let Some(l) = q.get("limit").filter(|l| !l.is_empty()) {
        let n: usize = l
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("`limit` must be a number from 1, got `{l}`"))?;
        f.limit = n.min(EVENTS_LIMIT_MAX);
    }
    Ok(f)
}

/// `GET /api/projects/{p}/events?after=&task=&kind=&limit=`: events, oldest first.
pub async fn list_events(
    State(store): State<SharedStore>,
    Path(p): Path<String>,
    Query(q): Query<BTreeMap<String, String>>,
) -> Response {
    let filter = match event_filter(&q) {
        Ok(f) => f,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    act(&store, move |s| {
        s.events_matching(&p, &filter)?
            .ok_or_else(|| ActionError::no_project(&p))
    })
    .await
}

/// The project's `hive.toml` path, from its registered root.
fn settings_file(s: &dyn Store, p: &str) -> Result<PathBuf, ActionError> {
    let root = s
        .project_root(p)?
        .ok_or_else(|| ActionError::no_project(p))?;
    Ok(settings::file(std::path::Path::new(&root)))
}

#[derive(Debug, Default, Deserialize)]
pub struct PauseBody {
    #[serde(default)]
    pub by: Option<String>,
}

/// `POST /api/projects/{p}/pause` `{by?}`: writes the pause marker and sends `project.paused`
/// (once: pausing a paused project changes nothing). Answers `{paused: {since, by}}`.
pub async fn pause(
    _: Authorized,
    State(store): State<SharedStore>,
    Path(p): Path<String>,
    body: String,
) -> Response {
    let b: PauseBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let by = pause_by(b.by);
    act(&store, move |s| -> Result<Value, ActionError> {
        let root = project_root(s, &p)?;
        let _one = PAUSE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (state, changed) =
            crate::pause::pause(std::path::Path::new(&root), &by).map_err(|e| match e {
                crate::pause::PauseError::NoGit => ActionError::BadInput(e.to_string()),
                crate::pause::PauseError::Other(e) => ActionError::Other(e),
            })?;
        if changed {
            s.append_event(&pause_event(&p, EventKind::ProjectPaused, &state.by))?;
        }
        Ok(json!({ "paused": state }))
    })
    .await
}

/// `POST /api/projects/{p}/resume`: removes the marker and sends `project.resumed`. Idempotent.
pub async fn resume(
    _: Authorized,
    State(store): State<SharedStore>,
    Path(p): Path<String>,
    body: String,
) -> Response {
    let b: PauseBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let by = pause_by(b.by);
    act(&store, move |s| -> Result<Value, ActionError> {
        let root = project_root(s, &p)?;
        let _one = PAUSE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if crate::pause::resume(std::path::Path::new(&root))? {
            s.append_event(&pause_event(&p, EventKind::ProjectResumed, &by))?;
        }
        Ok(json!({ "paused": null }))
    })
    .await
}

/// Holds a pause or resume and its event together, so concurrent calls send events in the
/// order the marker changed.
static PAUSE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Who paused or resumed: up to 40 of `[A-Za-z0-9 ._-]`, `dashboard` when empty.
fn pause_by(by: Option<String>) -> String {
    by.map(|s| {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric() || "-_ .".contains(*c))
            .take(40)
            .collect::<String>()
    })
    .filter(|s| !s.trim().is_empty())
    .unwrap_or_else(|| "dashboard".into())
}

fn project_root(s: &dyn Store, p: &str) -> Result<String, ActionError> {
    s.project_root(p)?.ok_or_else(|| ActionError::no_project(p))
}

fn pause_event(project: &str, kind: EventKind, by: &str) -> Event {
    Event {
        id: None,
        ts: crate::store::time::now(),
        project: project.to_string(),
        kind,
        task: None,
        agent: Some(YOU.into()),
        level: None,
        session: None,
        branch: None,
        data: json!({ "by": by }),
    }
}

/// `GET /api/projects/{p}/settings`: `{toml, values, etag}` of the main checkout's `hive.toml`.
pub async fn get_settings(State(store): State<SharedStore>, Path(p): Path<String>) -> Response {
    act(&store, move |s| -> Result<Settings, ActionError> {
        Ok(settings::load(&settings_file(s, &p)?)?)
    })
    .await
}

/// `PUT /api/projects/{p}/settings` `{values, etag}`: sets those keys, keeping the rest of the
/// file as it is. `409` if it changed since `etag`. Sends `settings.changed {keys}` for the
/// keys whose value changed. Answers like `GET`.
pub async fn put_settings(
    _: Authorized,
    State(store): State<SharedStore>,
    Path(p): Path<String>,
    body: String,
) -> Response {
    let b: SettingsBody = match parse_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let mut values = BTreeMap::new();
    for (k, v) in b.values {
        let text = match v {
            Value::String(s) => s,
            Value::Number(n) => n.to_string(),
            other => {
                return error(
                    StatusCode::BAD_REQUEST,
                    format!("`{k}` must be a string or a number, got {other}"),
                );
            }
        };
        values.insert(k, text);
    }
    act(&store, move |s| -> Result<Settings, ActionError> {
        let path = settings_file(s, &p)?;
        let (now, changed) = settings::save(&path, &values, &b.etag)?;
        if !changed.is_empty() {
            s.append_event(&Event {
                id: None,
                ts: crate::store::time::now(),
                project: p.clone(),
                kind: EventKind::SettingsChanged,
                task: None,
                agent: Some(YOU.into()),
                level: None,
                session: None,
                branch: None,
                data: json!({ "keys": changed }),
            })?;
        }
        Ok(now)
    })
    .await
}

/// `GET /api/presets`: `[{name, title, summary, toml}]` from `templates/presets/`.
pub async fn list_presets() -> Response {
    Json(settings::presets()).into_response()
}

/// The agent name actions from the dashboard or app are recorded under.
pub const YOU: &str = "you";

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
        let _ = router(
            store(),
            Guard {
                token: "t".into(),
                port: None,
            },
        );
    }

    #[test]
    fn hosts() {
        assert!(host_allowed("127.0.0.1:7473", Some(7473)));
        assert!(host_allowed("localhost:7473", Some(7473)));
        assert!(host_allowed("LOCALHOST", Some(7473)));
        assert!(!host_allowed("localhost:7474", Some(7473)));
        assert!(!host_allowed("evil.example:7473", Some(7473)));
        assert!(!host_allowed("127.0.0.1.evil.example", None));
        assert!(!host_allowed("localhost:x", None));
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
