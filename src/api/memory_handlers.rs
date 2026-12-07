use std::path::PathBuf;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::auth::{extract_actor, ApiErrorResponse};
use crate::api::AppState;
use crate::codegraph::{MemoryError, VectorMapQuery};

pub fn map_memory_error(err: MemoryError) -> ApiErrorResponse {
    let (status, code) = match &err {
        MemoryError::ProjectNotFound(_)
        | MemoryError::MissingVaultDir(_)
        | MemoryError::VaultNotFound { .. }
        | MemoryError::NoteNotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
        MemoryError::VaultDirNotConfigured(_) | MemoryError::InvalidVaultPath(_) => {
            (StatusCode::BAD_REQUEST, "invalid_vault_dir")
        }
        MemoryError::InvalidInput(_) => (StatusCode::BAD_REQUEST, "bad_request"),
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
    #[serde(default)]
    pub vault_id: Option<String>,
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct VaultListQuery {
    #[serde(default)]
    pub vault_id: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default = "default_vault_list_limit")]
    pub limit: usize,
}

#[derive(Debug, Deserialize)]
pub struct VaultReadQuery {
    #[serde(default)]
    pub vault_id: Option<String>,
    pub path: String,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

const fn default_vault_list_limit() -> usize {
    100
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

#[derive(Debug, Deserialize)]
pub struct VectorMapHttpQuery {
    #[serde(default = "default_vector_scope")]
    pub scope: String,
    pub repo_id: Option<String>,
    pub vault_id: Option<String>,
    #[serde(default = "default_sample_limit")]
    pub sample_limit: usize,
}

fn default_vector_scope() -> String {
    "code".to_string()
}

const fn default_sample_limit() -> usize {
    600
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
    let opts = body.map(|Json(b)| b).unwrap_or_default();
    let report = state
        .memory
        .index_vault_target(
            &actor,
            &project_id,
            opts.vault_id.as_deref(),
            opts.vault_dir.as_deref(),
            opts.all,
        )
        .await
        .map_err(map_memory_error)?;
    Ok(Json(json!(report)))
}

pub async fn vault_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<VaultListQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let res = state
        .memory
        .list_vault_notes(
            &project_id,
            q.vault_id.as_deref(),
            q.prefix.as_deref(),
            q.limit,
        )
        .map_err(map_memory_error)?;
    Ok(Json(json!(res)))
}

pub async fn vault_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<VaultReadQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let note = state
        .memory
        .read_vault_note(&project_id, q.vault_id.as_deref(), &q.path, q.max_bytes)
        .map_err(map_memory_error)?;
    Ok(Json(json!(note)))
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

pub async fn get_vector_map(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<VectorMapHttpQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let res = state
        .memory
        .vector_map(
            &project_id,
            &VectorMapQuery {
                scope: q.scope,
                repo_id: q.repo_id,
                vault_id: q.vault_id,
                sample_limit: q.sample_limit,
            },
        )
        .await
        .map_err(map_memory_error)?;
    Ok(Json(json!(res)))
}
