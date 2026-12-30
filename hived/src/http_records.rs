//! The task records' routes (T49, docs/hived-contract.md#http). Hooks post records with no
//! token, as they post events; reading and deleting them needs the token, since they hold the
//! full text of sessions. No answer to a post and no error carries a record's text.

use crate::http::{AppState, Authorized, SharedStore, Store, error};
use crate::store::records::{NewRecord, RecordFilter, RecordStore, SaveOutcome, is_task_id};
use axum::Json;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The largest body `POST /records` reads.
const BODY_MAX: usize = 4 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/records",
            post(post_record).layer(DefaultBodyLimit::max(BODY_MAX)),
        )
        .route("/api/records", get(search_all))
        .route("/api/projects/{p}/records", get(search_project))
        .route("/api/projects/{p}/records/{id}", get(read_record))
        .route(
            "/api/projects/{p}/tasks/{id}/records",
            delete(delete_records),
        )
}

#[derive(Debug, Default, Deserialize)]
pub struct SearchQuery {
    task: Option<String>,
    kind: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
}

/// Why a records call failed, with no word of what was in it.
enum Failed {
    NoProject,
    NoRecord,
    NoRecords,
    Storage,
}

impl IntoResponse for Failed {
    fn into_response(self) -> Response {
        match self {
            Failed::NoProject => error(StatusCode::NOT_FOUND, "no such project"),
            Failed::NoRecord => error(StatusCode::NOT_FOUND, "no such record in this project"),
            Failed::NoRecords => error(StatusCode::NOT_FOUND, "this hived keeps no records"),
            Failed::Storage => error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "hived couldn't use its records",
            ),
        }
    }
}

/// Runs one call on the records, on the blocking pool.
async fn with<T, F>(store: SharedStore, f: F) -> Result<T, Failed>
where
    T: Send + 'static,
    F: FnOnce(&dyn Store, &dyn RecordStore) -> Result<T, Failed> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let records = store.records().ok_or(Failed::NoRecords)?;
        f(&*store, records)
    })
    .await
    .unwrap_or(Err(Failed::Storage))
}

/// A read's answer: never kept by the browser.
fn private<T: Serialize>(value: Result<T, Failed>) -> Response {
    match value {
        Ok(v) => ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `POST /records`: one record. `202 {"id"}`, or `200 {"saved": false, "why"}`. No token, so
/// the content type must be JSON: a page on another site can't send that without asking first.
async fn post_record(
    State(store): State<SharedStore>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let json_body = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
        });
    if !json_body {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "send the record as application/json",
        );
    }
    // serde's own message can quote the text back.
    let Ok(record) = serde_json::from_str::<NewRecord>(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "not a record: it needs `project`, `kind` (brief, report, review or check) and `text`",
        );
    };
    let outcome = with(store, move |_, r| {
        r.save_record(record).map_err(|_| Failed::Storage)
    })
    .await;
    match outcome {
        Ok(SaveOutcome::Saved(id)) => {
            (StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response()
        }
        Ok(SaveOutcome::NotSaved(why)) => {
            Json(json!({ "saved": false, "why": why })).into_response()
        }
        Err(e) => e.into_response(),
    }
}

async fn search(store: SharedStore, project: Option<String>, q: SearchQuery) -> Response {
    let found = with(store, move |s, r| {
        if let Some(p) = &project
            && s.project_root(p).map_err(|_| Failed::Storage)?.is_none()
        {
            return Err(Failed::NoProject);
        }
        r.find_records(&RecordFilter {
            project,
            task: q.task,
            kind: q.kind,
            words: q.q,
            limit: q.limit,
        })
        .map_err(|_| Failed::Storage)
    })
    .await;
    private(found)
}

/// `GET /api/records?task=&kind=&q=&limit=` (token): every project's.
async fn search_all(
    _: Authorized,
    State(store): State<SharedStore>,
    Query(q): Query<SearchQuery>,
) -> Response {
    search(store, None, q).await
}

/// `GET /api/projects/{p}/records` (token).
async fn search_project(
    _: Authorized,
    State(store): State<SharedStore>,
    Path(p): Path<String>,
    Query(q): Query<SearchQuery>,
) -> Response {
    search(store, Some(p), q).await
}

/// `GET /api/projects/{p}/records/{id}` (token): the whole text.
async fn read_record(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, id)): Path<(String, i64)>,
) -> Response {
    let record = with(store, move |_, r| {
        r.record(&p, id)
            .map_err(|_| Failed::Storage)?
            .ok_or(Failed::NoRecord)
    })
    .await;
    private(record)
}

/// `DELETE /api/projects/{p}/tasks/{id}/records` (token): `{"deleted": n}`. The only way to
/// delete a record; no tool does.
async fn delete_records(
    _: Authorized,
    State(store): State<SharedStore>,
    Path((p, id)): Path<(String, String)>,
) -> Response {
    if !is_task_id(&id) {
        return error(StatusCode::BAD_REQUEST, "not a task id");
    }
    let deleted = with(store, move |s, r| {
        if s.project_root(&p).map_err(|_| Failed::Storage)?.is_none() {
            return Err(Failed::NoProject);
        }
        r.delete_task_records(&p, &id).map_err(|_| Failed::Storage)
    })
    .await;
    private(deleted.map(|n| json!({ "deleted": n })))
}
