use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::auth::{extract_actor, ApiErrorResponse};
use crate::api::AppState;
use crate::forge::{ForgeError, GitProviderKind};

pub fn map_forge_error(err: ForgeError) -> ApiErrorResponse {
    let (status, code) = match &err {
        ForgeError::InvalidWebhookSignature => (StatusCode::UNAUTHORIZED, "invalid_signature"),
        ForgeError::ProjectNotFound(_) | ForgeError::RepoNotFound { .. } => {
            (StatusCode::NOT_FOUND, "not_found")
        }
        ForgeError::InvalidPayload(_) | ForgeError::UnsupportedProvider(_) => {
            (StatusCode::BAD_REQUEST, "bad_request")
        }
        ForgeError::IgnoredEvent(_) => (StatusCode::ACCEPTED, "ignored"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "forge_error"),
    };
    (
        status,
        Json(json!({
            "error": code,
            "message": err.to_string()
        })),
    )
}

#[derive(Debug, Deserialize)]
pub struct WebhookQuery {
    #[serde(default = "default_true")]
    pub auto_process: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct RepoStatusQuery {
    #[serde(default = "default_limit")]
    pub limit: usize,
}

const fn default_limit() -> usize {
    50
}

#[derive(Debug, Deserialize)]
pub struct ManualSyncBody {
    #[serde(default = "default_ref")]
    pub ref_name: String,
    #[serde(default)]
    pub commit_sha: String,
    #[serde(default = "default_true")]
    pub auto_process: bool,
}

fn default_ref() -> String {
    "refs/heads/main".to_string()
}

#[derive(Debug, Deserialize)]
pub struct ProcessJobsBody {
    #[serde(default = "default_max_jobs")]
    pub max_jobs: usize,
}

const fn default_max_jobs() -> usize {
    20
}

pub async fn receive_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project_id, provider_slug)): Path<(String, String)>,
    Query(q): Query<WebhookQuery>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiErrorResponse> {
    let provider = GitProviderKind::from_str_slug(&provider_slug).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "unknown_provider",
                "message": format!("provider Git inconnu : '{provider_slug}'")
            })),
        )
    })?;

    let ingest = state
        .forge
        .ingest_webhook(&project_id, provider, &headers, &body)
        .map_err(map_forge_error)?;

    let process = if q.auto_process && ingest.jobs_enqueued > 0 {
        Some(
            state
                .forge
                .process_pending_jobs(&project_id, 10)
                .await
                .map_err(map_forge_error)?,
        )
    } else {
        None
    };

    state.emit_event(
        project_id,
        "repo",
        "webhook_received",
        Some(&provider_slug),
        "webhook",
    );
    Ok((
        StatusCode::OK,
        Json(json!({
            "ingest": ingest,
            "process": process
        })),
    ))
}

pub async fn repos_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<RepoStatusQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let sync_states = state
        .forge
        .list_sync_states(&project_id, q.limit)
        .map_err(map_forge_error)?;
    let jobs = state
        .forge
        .list_replication_jobs(&project_id, q.limit)
        .map_err(map_forge_error)?;
    Ok(Json(json!({
        "sync_states": sync_states,
        "jobs": jobs
    })))
}

pub async fn trigger_manual_sync(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project_id, repo_id)): Path<(String, String)>,
    Json(body): Json<ManualSyncBody>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let enqueued = state
        .forge
        .enqueue_manual_sync(
            &actor,
            &project_id,
            &repo_id,
            &body.ref_name,
            &body.commit_sha,
        )
        .map_err(map_forge_error)?;

    let process = if body.auto_process && enqueued > 0 {
        Some(
            state
                .forge
                .process_pending_jobs(&project_id, 10)
                .await
                .map_err(map_forge_error)?,
        )
    } else {
        None
    };

    state.emit_event(
        project_id,
        "repo",
        "repo_sync_triggered",
        Some(&repo_id),
        &actor.actor,
    );
    Ok(Json(json!({
        "enqueued": enqueued,
        "process": process
    })))
}

pub async fn process_jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(body): Json<ProcessJobsBody>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let report = state
        .forge
        .process_pending_jobs(&project_id, body.max_jobs)
        .await
        .map_err(map_forge_error)?;
    state.emit_event(
        project_id,
        "repo",
        "replication_jobs_processed",
        None,
        &actor.actor,
    );
    Ok(Json(json!(report)))
}
