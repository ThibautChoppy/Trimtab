use std::path::PathBuf;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::auth::{extract_actor, ApiErrorResponse};
use crate::api::AppState;
use crate::codegraph::MemoryError;

pub fn map_memory_error(err: MemoryError) -> ApiErrorResponse {
    let (status, code) = match &err {
        MemoryError::ProjectNotFound(_) | MemoryError::MissingVaultDir(_) => {
            (StatusCode::NOT_FOUND, "not_found")
        }
        MemoryError::VaultDirNotConfigured(_) | MemoryError::InvalidVaultPath(_) => {
            (StatusCode::BAD_REQUEST, "invalid_vault_dir")
        }
        MemoryError::Inference(_) => (StatusCode::BAD_REQUEST, "inference_error"),
        MemoryError::Qdrant(_) => (StatusCode::BAD_GATEWAY, "qdrant_error"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "memory_error"),
    };
    (
        status,
        Json(json!({
            "error": code,
            "message": err.to_string()
        })),
    )
}

#[derive(Debug, Default, Deserialize)]
pub struct IndexVaultBody {
    #[serde(default)]
    pub vault_dir: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
pub struct SyncCodeBody {
    pub repo_id: String,
}

#[derive(Debug, Deserialize)]
pub struct MemorySearchQuery {
    pub q: String,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

const fn default_limit() -> usize {
    8
}

pub async fn index_vault(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    body: Option<Json<IndexVaultBody>>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let requested = body.and_then(|Json(b)| b.vault_dir);
    let report = state
        .memory
        .index_vault_resolved(&actor, &project_id, requested.as_deref())
        .await
        .map_err(map_memory_error)?;
    Ok(Json(json!(report)))
}

pub async fn sync_code_vectors(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(body): Json<SyncCodeBody>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let report = state
        .memory
        .sync_code_vectors(&actor, &project_id, &body.repo_id)
        .await
        .map_err(map_memory_error)?;
    Ok(Json(json!(report)))
}

pub async fn memory_search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<MemorySearchQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let res = state
        .memory
        .hybrid_search(&project_id, &q.q, q.limit)
        .await
        .map_err(map_memory_error)?;
    Ok(Json(json!(res)))
}
