use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};

use crate::domain::ActorContext;
use crate::security::{ActorRole, OidcError, OidcVerifier};

pub type ApiErrorResponse = (StatusCode, Json<Value>);

/// Extrait et vérifie l'identité et le rôle (`human` vs `agent`) de la requête HTTP/MCP (D010).
/// - Lorsque OIDC est actif : valide cryptographiquement le jeton Bearer JWT via JWKS.
/// - Lorsque OIDC est inactif (mode local) : moindre privilège strict (`agent` par défaut).
pub async fn extract_actor(
    headers: &HeaderMap,
    verifier: &OidcVerifier,
) -> Result<ActorContext, ApiErrorResponse> {
    if verifier.is_enabled() {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let Some(token) = auth.strip_prefix("Bearer ").map(str::trim) else {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "error": "unauthorized",
                    "message": "jeton Bearer OIDC requis lorsque TRIMTAB_OIDC_ISSUER est actif"
                })),
            ));
        };
        if token.is_empty() {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "error": "unauthorized",
                    "message": "jeton Bearer OIDC vide"
                })),
            ));
        }

        let verified = verifier
            .verify_bearer_token(token)
            .await
            .map_err(oidc_error_to_response)?;

        let header_session = headers
            .get("x-trimtab-session")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        return Ok(ActorContext {
            actor: verified.actor,
            role: verified.role,
            session_id: verified.session_id.or(header_session),
        });
    }

    let actor = headers
        .get("x-trimtab-actor")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("agent-local")
        .to_string();

    let role = headers
        .get("x-trimtab-role")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .and_then(ActorRole::from_str_slug)
        .unwrap_or(ActorRole::Agent);

    let session_id = headers
        .get("x-trimtab-session")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    Ok(ActorContext {
        actor,
        role,
        session_id,
    })
}

fn oidc_error_to_response(err: OidcError) -> ApiErrorResponse {
    let (status, code) = match err {
        OidcError::Http(_) | OidcError::InvalidJwks(_) => {
            (StatusCode::SERVICE_UNAVAILABLE, "oidc_provider_unavailable")
        }
        OidcError::UnsupportedAlgorithm => (StatusCode::UNAUTHORIZED, "oidc_unsupported_algorithm"),
        OidcError::KeyNotFound => (StatusCode::UNAUTHORIZED, "oidc_key_not_found"),
        _ => (StatusCode::UNAUTHORIZED, "oidc_invalid_token"),
    };
    (
        status,
        Json(json!({
            "error": code,
            "message": err.to_string()
        })),
    )
}
