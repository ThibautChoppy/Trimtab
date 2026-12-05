use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::auth::{extract_actor, ApiErrorResponse};
use crate::api::AppState;
use crate::codegraph::{CodeGraphError, ReindexRepoCmd};

pub fn map_codegraph_error(err: CodeGraphError) -> ApiErrorResponse {
    let (status, code) = match &err {
        CodeGraphError::ProjectNotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
        CodeGraphError::InvalidInput(_) => (StatusCode::BAD_REQUEST, "bad_request"),
        CodeGraphError::GitFetch(_) => (StatusCode::BAD_GATEWAY, "git_fetch_error"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "codegraph_error"),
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
pub struct ReindexBody {
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub repo_id: Option<String>,
    #[serde(default)]
    pub clone_url: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub auth_token_env: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GraphSearchQuery {
    pub q: String,
    pub repo_id: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Deserialize)]
pub struct GraphSymbolQuery {
    pub name: String,
    pub repo_id: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Deserialize)]
pub struct GraphEdgeQuery {
    pub symbol: String,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Deserialize)]
pub struct GraphImpactQuery {
    pub target: String,
    #[serde(default = "default_depth")]
    pub depth: usize,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

const fn default_limit() -> usize {
    50
}

const fn default_depth() -> usize {
    2
}

pub async fn reindex_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(body): Json<ReindexBody>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let cg = state.codegraph.clone();

    if body.all {
        let report =
            tokio::task::spawn_blocking(move || cg.reindex_all_enabled(&actor, &project_id))
                .await
                .map_err(|e| {
                    map_codegraph_error(CodeGraphError::Io(std::io::Error::other(e.to_string())))
                })?
                .map_err(map_codegraph_error)?;
        return Ok(Json(json!(report)));
    }

    let Some(repo_id) = body.repo_id.filter(|s| !s.trim().is_empty()) else {
        return Err(map_codegraph_error(CodeGraphError::InvalidInput(
            "fournissez 'repo_id' ou 'all: true'".to_string(),
        )));
    };

    let report = tokio::task::spawn_blocking(move || {
        cg.reindex_configured_repo(
            &actor,
            ReindexRepoCmd {
                project_id,
                repo_id,
                clone_url: body.clone_url,
                branch: body.branch,
                auth_token_env: body.auth_token_env,
            },
        )
    })
    .await
    .map_err(|e| map_codegraph_error(CodeGraphError::Io(std::io::Error::other(e.to_string()))))?
    .map_err(map_codegraph_error)?;
    Ok(Json(json!(report)))
}

pub async fn search_symbols(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<GraphSearchQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let symbols = state
        .codegraph
        .search_symbols(&project_id, &q.q, q.repo_id.as_deref(), q.limit)
        .map_err(map_codegraph_error)?;
    Ok(Json(json!({ "symbols": symbols })))
}

pub async fn get_symbol(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<GraphSymbolQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let symbols = state
        .codegraph
        .get_symbol(&project_id, &q.name, q.repo_id.as_deref(), q.limit)
        .map_err(map_codegraph_error)?;
    Ok(Json(json!({ "symbols": symbols })))
}

pub async fn get_callers(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<GraphEdgeQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let callers = state
        .codegraph
        .callers(&project_id, &q.symbol, q.limit)
        .map_err(map_codegraph_error)?;
    Ok(Json(json!({ "callers": callers })))
}

pub async fn get_callees(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<GraphEdgeQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let callees = state
        .codegraph
        .callees(&project_id, &q.symbol, q.limit)
        .map_err(map_codegraph_error)?;
    Ok(Json(json!({ "callees": callees })))
}

pub async fn get_impact(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<GraphImpactQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let report = state
        .codegraph
        .impact(&project_id, &q.target, q.depth, q.limit)
        .map_err(map_codegraph_error)?;
    Ok(Json(json!(report)))
}
