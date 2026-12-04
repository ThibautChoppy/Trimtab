use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};

use crate::domain::ActorContext;
use crate::security::{ActorRole, OidcConfig};

pub type ApiErrorResponse = (StatusCode, Json<Value>);

/// Extrait l'identité et le rôle (`human` vs `agent`) de la requête HTTP (D010).
/// Par principe de moindre privilège, toute requête locale sans rôle explicite vaut `agent`.
pub fn extract_actor(
    headers: &HeaderMap,
    oidc: &OidcConfig,
) -> Result<ActorContext, ApiErrorResponse> {
    if oidc.enabled {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !auth.starts_with("Bearer ") || auth.len() <= 7 {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "error": "unauthorized",
                    "message": "jeton Bearer OIDC requis lorsque TRIMTAB_OIDC_ISSUER est actif"
                })),
            ));
        }
        // Fail-closed tant que la validation cryptographique JWKS complète n'est pas configurée.
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": "oidc_jwks_unverified",
                "message": "validation cryptographique JWKS requise avant d'accepter un jeton OIDC"
            })),
        ));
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
