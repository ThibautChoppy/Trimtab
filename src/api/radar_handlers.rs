//! Endpoints HTTP du Catalogue de Ressources & Agent de Veille Technologique (Pilier 3, `advisory_only: true`).
//! - Consultation (`resources`, `resources/search`, `radar/findings`) : accessible aux humains et agents.
//! - Mutations (`radar/scan`, `promote-resource`, `promote-task`, `dismiss`, `export-markdown`) :
//!   strictement réservées au rôle `human` lorsque OIDC est actif (D010).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::admin_handlers::reload_merged_into_state;
use crate::api::auth::{extract_actor, require_human_admin, ApiErrorResponse};
use crate::api::AppState;
use crate::domain::RigourProfile;
use crate::pack::{ResourceFilter, ResourceStatus};
use crate::radar::{RadarError, RadarFindingStatus, RadarScanOptions};

pub fn map_radar_error(err: RadarError) -> ApiErrorResponse {
    let msg = err.to_string();
    let (status, code) = match err {
        RadarError::ProjectNotFound(_) | RadarError::FindingNotFound(_) => {
            (StatusCode::NOT_FOUND, "not_found")
        }
        RadarError::InvalidInput(_) => (StatusCode::BAD_REQUEST, "bad_request"),
        RadarError::Domain(d) => return crate::api::handlers::map_domain_error(d),
        RadarError::Http(_) => (StatusCode::BAD_GATEWAY, "radar_upstream_error"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "radar_error"),
    };
    (
        status,
        Json(json!({
            "error": code,
            "message": msg
        })),
    )
}

#[derive(Debug, Default, Deserialize)]
pub struct ResourceQuery {
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Default, Deserialize)]
pub struct RadarListQuery {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Default, Deserialize)]
pub struct PromoteResourceBody {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct PromoteTaskBody {
    #[serde(default)]
    pub profile: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ExportMarkdownBody {
    #[serde(default)]
    pub vault_id: Option<String>,
}

const fn default_limit() -> usize {
    50
}

pub async fn list_resources(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<ResourceQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let Some(pack) = state.packs.get(&project_id) else {
        return Err(map_radar_error(RadarError::ProjectNotFound(project_id)));
    };
    let status_filter = q.status.as_deref().and_then(ResourceStatus::from_str_slug);
    let matches = pack.resources.search(&ResourceFilter {
        query: q.q.as_deref(),
        category: q.category.as_deref(),
        status: status_filter,
        tag: q.tag.as_deref(),
        limit: q.limit,
    });
    Ok(Json(json!({
        "project_id": project_id,
        "categories": pack.resources.categories,
        "total": matches.len(),
        "resources": matches
    })))
}

pub async fn search_resources(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<ResourceQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    list_resources(State(state), headers, Path(project_id), Query(q)).await
}

pub async fn list_radar_findings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(q): Query<RadarListQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let status = q
        .status
        .as_deref()
        .and_then(RadarFindingStatus::from_str_slug);
    let findings = state
        .radar
        .list_findings(&project_id, status, q.limit)
        .map_err(map_radar_error)?;
    Ok(Json(json!({
        "advisory_only": true,
        "project_id": project_id,
        "findings": findings
    })))
}

pub async fn scan_radar(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    body: Option<Json<RadarScanOptions>>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    require_human_admin(&actor)?;
    let opts = body.map(|Json(b)| b).unwrap_or_default();
    let report = state
        .radar
        .scan_project(&actor, &project_id, &opts)
        .await
        .map_err(map_radar_error)?;
    state.emit_event(project_id, "radar", "radar_scanned", None, &actor.actor);
    Ok(Json(json!(report)))
}

pub async fn promote_finding_resource(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project_id, finding_id)): Path<(String, String)>,
    body: Option<Json<PromoteResourceBody>>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    require_human_admin(&actor)?;
    let opts = body.map(|Json(b)| b).unwrap_or_default();
    let st = opts
        .status
        .as_deref()
        .and_then(ResourceStatus::from_str_slug);
    let res = state
        .radar
        .promote_to_resource(&actor, &project_id, &finding_id, st, opts.category)
        .map_err(map_radar_error)?;

    if res.persisted_to_pack {
        let _ = reload_merged_into_state(&state, &actor, "radar_resource_reloaded", &project_id);
    }
    state.emit_event(
        project_id,
        "radar",
        "radar_promoted_resource",
        Some(&finding_id),
        &actor.actor,
    );
    Ok(Json(json!(res)))
}

pub async fn promote_finding_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project_id, finding_id)): Path<(String, String)>,
    body: Option<Json<PromoteTaskBody>>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    require_human_admin(&actor)?;
    let profile = body
        .and_then(|Json(b)| b.profile)
        .as_deref()
        .and_then(RigourProfile::from_str_slug)
        .unwrap_or(RigourProfile::Leger);
    let (finding, task) = state
        .radar
        .promote_to_task(&actor, &project_id, &finding_id, profile)
        .map_err(map_radar_error)?;
    state.emit_event(
        project_id,
        "task",
        "radar_promoted_task",
        Some(&task.id),
        &actor.actor,
    );
    Ok(Json(json!({
        "finding": finding,
        "task": task
    })))
}

pub async fn dismiss_finding(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project_id, finding_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    require_human_admin(&actor)?;
    let finding = state
        .radar
        .dismiss_finding(&actor, &project_id, &finding_id)
        .map_err(map_radar_error)?;
    state.emit_event(
        project_id,
        "radar",
        "radar_dismissed",
        Some(&finding_id),
        &actor.actor,
    );
    Ok(Json(json!({ "finding": finding })))
}

pub async fn export_finding_markdown(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project_id, finding_id)): Path<(String, String)>,
    body: Option<Json<ExportMarkdownBody>>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    require_human_admin(&actor)?;
    let vault_id = body.and_then(|Json(b)| b.vault_id);
    let res = state
        .radar
        .export_finding_markdown(&actor, &project_id, &finding_id, vault_id.as_deref())
        .map_err(map_radar_error)?;
    state.emit_event(
        project_id,
        "vault",
        "radar_exported_markdown",
        Some(&finding_id),
        &actor.actor,
    );
    Ok(Json(json!(res)))
}
