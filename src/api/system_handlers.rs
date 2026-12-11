//! Routes d'instance V1.8.1 : licence, feature flags, onboarding et rapports Trimtab.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::auth::{extract_actor, ApiErrorResponse};
use crate::api::AppState;
use crate::licensing::LicensingError;
use crate::reporting::{ReportDraft, ReportError};

fn licensing_error(err: LicensingError) -> ApiErrorResponse {
    let (status, code) = match &err {
        LicensingError::UnknownFlag(_) => (StatusCode::NOT_FOUND, "unknown_flag"),
        LicensingError::Forbidden(_) => (StatusCode::FORBIDDEN, "forbidden"),
        LicensingError::Locked { .. } => (StatusCode::CONFLICT, "flag_locked"),
        LicensingError::NotToggleable(_) => (StatusCode::CONFLICT, "flag_not_toggleable"),
        LicensingError::NotEntitled { .. } => (StatusCode::PAYMENT_REQUIRED, "not_entitled"),
        LicensingError::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
        LicensingError::Storage(_) => (StatusCode::INTERNAL_SERVER_ERROR, "storage_error"),
    };
    (
        status,
        Json(json!({ "error": code, "message": err.to_string() })),
    )
}

pub(crate) fn report_error(err: ReportError) -> ApiErrorResponse {
    let (status, code) = match &err {
        ReportError::Disabled(_) => (StatusCode::FORBIDDEN, "report_disabled"),
        ReportError::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_report"),
        ReportError::NotFound(_) => (StatusCode::NOT_FOUND, "report_not_found"),
        ReportError::Licensing(_) | ReportError::Storage(_) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "storage_error")
        }
    };
    (
        status,
        Json(json!({ "error": code, "message": err.to_string() })),
    )
}

/// `GET /v1/system/licence` : édition, licence, flags effectifs, onboarding et droits du lecteur.
pub async fn licence_overview(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let overview = state.licensing.overview(&actor).map_err(licensing_error)?;
    Ok(Json(json!(overview)))
}

#[derive(Debug, Deserialize)]
pub struct OnboardingBody {
    pub terms_version: String,
}

/// `POST /v1/system/onboarding/accept` : acceptation des conditions (humain uniquement).
pub async fn accept_onboarding(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<OnboardingBody>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let status = state
        .licensing
        .accept_onboarding(&actor, &body.terms_version)
        .map_err(licensing_error)?;
    Ok(Json(json!(status)))
}

#[derive(Debug, Deserialize)]
pub struct FlagBody {
    pub enabled: bool,
    #[serde(default)]
    pub reason: String,
}

/// `PUT /v1/system/flags/{flag_key}` : surcharge d'un flag (groupe administrateur uniquement).
pub async fn set_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(flag_key): Path<String>,
    Json(body): Json<FlagBody>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let flag = state
        .licensing
        .set_flag(&actor, &flag_key, body.enabled, &body.reason)
        .map_err(licensing_error)?;
    Ok(Json(json!(flag)))
}

#[derive(Debug, Deserialize)]
pub struct ReportListQuery {
    #[serde(default = "default_limit")]
    pub limit: usize,
}

const fn default_limit() -> usize {
    50
}

pub async fn list_reports(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ReportListQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let reports = state.reporting.list(q.limit).map_err(report_error)?;
    Ok(Json(json!({ "reports": reports })))
}

pub async fn submit_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(draft): Json<ReportDraft>,
) -> Result<(StatusCode, Json<Value>), ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let outcome = state
        .reporting
        .submit(&actor, draft)
        .map_err(report_error)?;
    Ok((StatusCode::CREATED, Json(json!(outcome))))
}

#[derive(Debug, Deserialize)]
pub struct PublishedBody {
    pub url: String,
}

pub async fn confirm_report_published(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(report_id): Path<String>,
    Json(body): Json<PublishedBody>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let report = state
        .reporting
        .confirm_published(&actor, &report_id, &body.url)
        .map_err(report_error)?;
    Ok(Json(json!(report)))
}
