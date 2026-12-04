use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};

use crate::advisor::AdvisorError;
use crate::api::auth::ApiErrorResponse;
use crate::api::AppState;

pub fn map_advisor_error(err: AdvisorError) -> ApiErrorResponse {
    match err {
        AdvisorError::ProjectNotFound(_) => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": "not_found",
                "message": err.to_string()
            })),
        ),
        AdvisorError::Domain(d) => crate::api::handlers::map_domain_error(d),
        AdvisorError::Inference(_) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "advisor_inference_error",
                "message": err.to_string()
            })),
        ),
    }
}

pub async fn triage_inbox(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let report = state
        .advisor
        .triage_inbox(&project_id)
        .await
        .map_err(map_advisor_error)?;
    Ok(Json(json!(report)))
}

pub async fn check_contradictions(
    State(state): State<AppState>,
    Path((project_id, task_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let report = state
        .advisor
        .check_contradictions(&project_id, &task_id)
        .await
        .map_err(map_advisor_error)?;
    Ok(Json(json!(report)))
}

pub async fn devils_advocate_review(
    State(state): State<AppState>,
    Path((project_id, task_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let report = state
        .advisor
        .devils_advocate_review(&project_id, &task_id)
        .await
        .map_err(map_advisor_error)?;
    Ok(Json(json!(report)))
}

pub async fn resume_brief(
    State(state): State<AppState>,
    Path((project_id, task_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let report = state
        .advisor
        .resume_brief(&project_id, &task_id)
        .await
        .map_err(map_advisor_error)?;
    Ok(Json(json!(report)))
}
