use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

use crate::config::AppConfig;
use crate::pack::PackRegistry;
use crate::storage::Database;

/// État partagé de l'application HTTP.
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: Database,
    pub packs: Arc<PackRegistry>,
}

#[derive(Debug, Serialize)]
pub struct ProjectSummary {
    pub project_id: String,
    pub pack_id: String,
    pub pack_sha256: String,
    pub qdrant_prefix: String,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub version: &'static str,
    pub db_journal_mode: String,
    pub oidc_enabled: bool,
    pub projects_count: usize,
    pub projects: Vec<ProjectSummary>,
    pub qdrant_url: String,
    pub llm_mode: String,
    pub onnx_feature_enabled: bool,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .with_state(state)
}

async fn healthz(State(state): State<AppState>) -> Result<Json<HealthResponse>, StatusCode> {
    state
        .db
        .health_check()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let db_journal_mode = state
        .db
        .journal_mode()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let projects: Vec<ProjectSummary> = state
        .packs
        .projects
        .values()
        .map(|p| ProjectSummary {
            project_id: p.project_id.clone(),
            pack_id: p.manifest.id.clone(),
            pack_sha256: p.sha256.clone(),
            qdrant_prefix: p.qdrant_prefix.clone(),
        })
        .collect();

    Ok(Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        db_journal_mode,
        oidc_enabled: state.config.oidc.enabled,
        projects_count: projects.len(),
        projects,
        qdrant_url: state.config.qdrant_url.clone(),
        llm_mode: state.config.llm_mode.clone(),
        onnx_feature_enabled: AppConfig::onnx_feature_enabled(),
    }))
}
