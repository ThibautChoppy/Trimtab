//! API complète de la page d'Administration (D010, D011, D015).
//! - Lecture (`/overview`, `/projects/{id}/pack`, `/bootstrap`) : authentifiée via OIDC si actif, zéro secret exposé.
//! - Mutations (`/packs/reload`, `/db/checkpoint`) : strictement réservées au rôle `human` (403 pour tout `agent`).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::auth::{extract_actor, require_human_admin, ApiErrorResponse};
use crate::api::AppState;
use crate::cli::bootstrap::render_bootstrap_markdown;
use crate::config::AppConfig;
use crate::mcp::tools_catalog;
use crate::pack::PackRegistry;
use crate::storage::protocol::{insert_audit, AuditEntry};
use crate::storage::{ProjectMetrics, StorageError};

#[derive(Debug, Serialize)]
struct AdminProjectOverview {
    project_id: String,
    name: String,
    description: String,
    pack_id: String,
    pack_sha256: String,
    qdrant_prefix: String,
    yaml_files: Vec<String>,
    rules_count: usize,
    gates_count: usize,
    repos_count: usize,
    advisor_protocol: String,
    embeddings_protocol: String,
    metrics: ProjectMetrics,
}

/// `GET /v1/admin/overview` : vue consolidée moteur, SQLite WAL, Qdrant, OIDC et métriques projets.
pub async fn admin_overview(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let storage = state
        .db
        .storage_stats(&state.config.db_path)
        .map_err(map_storage_error)?;

    let registry = state.packs.snapshot();
    let mut projects = Vec::with_capacity(registry.projects.len());
    for pack in registry.projects.values() {
        let metrics = state
            .db
            .project_metrics(&pack.project_id)
            .map_err(map_storage_error)?;
        projects.push(AdminProjectOverview {
            project_id: pack.project_id.clone(),
            name: pack.manifest.name.clone(),
            description: pack.manifest.description.clone(),
            pack_id: pack.manifest.id.clone(),
            pack_sha256: pack.sha256.clone(),
            qdrant_prefix: pack.qdrant_prefix.clone(),
            yaml_files: pack.yaml_files.clone(),
            rules_count: pack.rules.as_ref().map_or(0, |r| r.rules.len()),
            gates_count: pack.protocol.as_ref().map_or(0, |p| p.gates.len()),
            repos_count: pack.repos.repositories.len(),
            advisor_protocol: pack.inference.advisor.protocol.as_str().to_string(),
            embeddings_protocol: pack.inference.code_embeddings.protocol.as_str().to_string(),
            metrics,
        });
    }

    let qdrant_reachable = probe_qdrant(&state.config.qdrant_url).await;
    let oidc = &state.config.oidc;

    Ok(Json(json!({
        "engine": {
            "name": "trimtab",
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_seconds": state.started_at.elapsed().as_secs(),
            "bind": state.config.bind.to_string(),
            "packs_dir": state.config.packs_dir.display().to_string(),
            "work_dir": state.config.work_dir.display().to_string(),
            "db_path": state.config.db_path.display().to_string(),
            "qdrant_url": state.config.qdrant_url,
            "qdrant_reachable": qdrant_reachable,
            "llm_mode": state.config.llm_mode,
            "onnx_feature_enabled": AppConfig::onnx_feature_enabled(),
            "ast_languages": ["rust", "javascript", "typescript", "python", "go", "c", "cpp", "java", "c_sharp"],
            "git_providers": ["forgejo", "github", "generic_git", "gitea", "codeberg", "gogs", "gitlab", "bitbucket", "azure_devops"]
        },
        "viewer": {
            "actor": actor.actor,
            "role": actor.role.as_str(),
            "can_admin": actor.role.can_modify_config(),
            "can_resolve_blocking_wait": actor.role.can_resolve_wait(true)
        },
        "security": {
            "oidc_enabled": oidc.enabled,
            "issuer_url": oidc.issuer_url,
            "jwks_url": oidc.jwks_url,
            "client_id": oidc.client_id,
            "audience": oidc.audience,
            "scopes": oidc.effective_scopes(),
            "role_claim": oidc.role_claim,
            "human_role_value": oidc.human_role_value,
            "agent_role_value": oidc.agent_role_value,
            "secrets_file_priority": true,
            "permissions_matrix": [
                { "capability": "Résoudre une user_wait bloquante (D010)", "human": true, "agent": false },
                { "capability": "Recharger les packs / maintenance WAL (D010)", "human": true, "agent": false },
                { "capability": "Valider une porte user_wait", "human": true, "agent": false },
                { "capability": "Créer / revendiquer / transitionner une tâche", "human": true, "agent": true },
                { "capability": "Interroger le graphe AST / mémoire / conseiller", "human": true, "agent": true }
            ]
        },
        "storage": storage,
        "projects": projects
    })))
}

/// `GET /v1/admin/projects/{project_id}/pack` : inspection complète du pack déclaratif actif (zéro secret).
pub async fn inspect_project_pack(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let Some(pack) = state.packs.get(&project_id) else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": "not_found",
                "message": format!("projet introuvable : '{project_id}'")
            })),
        ));
    };
    let metrics = state
        .db
        .project_metrics(&project_id)
        .map_err(map_storage_error)?;

    let protocol_json = pack.protocol.as_ref().map(|proto| {
        let gates_list: Vec<&crate::pack::GateDef> = proto.gates.values().collect();
        let profiles_map: serde_json::Map<String, Value> = proto
            .profiles_matrix()
            .into_iter()
            .map(|(prof, req)| (prof, json!({ "required_gates": req })))
            .collect();
        json!({
            "id": proto.id,
            "states": proto.states,
            "gates": gates_list,
            "profiles": Value::Object(profiles_map)
        })
    });

    Ok(Json(json!({
        "project_id": pack.project_id,
        "qdrant_prefix": pack.qdrant_prefix,
        "sha256": pack.sha256,
        "yaml_files": pack.yaml_files,
        "manifest": pack.manifest,
        "protocol": protocol_json,
        "rules": pack.rules,
        "inference": {
            "code_embeddings": profile_summary(&pack.inference.code_embeddings),
            "docs_embeddings": profile_summary(&pack.inference.docs_embeddings),
            "code_summarizer": profile_summary(&pack.inference.code_summarizer),
            "advisor": profile_summary(&pack.inference.advisor),
        },
        "repos": pack.repos,
        "metrics": metrics
    })))
}

/// `POST /v1/admin/packs/reload` : recharge atomiquement tous les packs YAML depuis le disque (humain uniquement, D010).
pub async fn reload_packs(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    require_human_admin(&actor)?;

    let reloaded = PackRegistry::load_from_path(&state.config.packs_dir).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_pack",
                "message": e.to_string()
            })),
        )
    })?;

    state
        .db
        .sync_projects(&reloaded)
        .map_err(map_storage_error)?;

    let reloaded_arc = Arc::new(reloaded);
    state.packs.replace(Arc::clone(&reloaded_arc));

    // Journalise l'opération de rechargement sur chaque projet actif dans audit_events.
    let details = json!({
        "projects_count": reloaded_arc.len(),
        "packs_dir": state.config.packs_dir.display().to_string()
    })
    .to_string();
    let _ = state.db.with_conn::<(), StorageError>(|conn| {
        let tx = conn.transaction()?;
        for pack in reloaded_arc.projects.values() {
            let _ = insert_audit(
                &tx,
                &AuditEntry {
                    project_id: &pack.project_id,
                    entity_type: "pack",
                    entity_id: &pack.manifest.id,
                    action: "admin_packs_reloaded",
                    actor: &actor,
                    pack_sha256: Some(&pack.sha256),
                    details_json: &details,
                },
            );
        }
        tx.commit()?;
        Ok(())
    });

    let projects: Vec<Value> = reloaded_arc
        .projects
        .values()
        .map(|p| {
            json!({
                "project_id": p.project_id,
                "pack_id": p.manifest.id,
                "sha256": p.sha256,
                "qdrant_prefix": p.qdrant_prefix
            })
        })
        .collect();

    Ok(Json(json!({
        "reloaded": true,
        "projects_count": projects.len(),
        "projects": projects
    })))
}

/// `POST /v1/admin/db/checkpoint` : exécute `PRAGMA wal_checkpoint(TRUNCATE)` (humain uniquement, D010).
pub async fn checkpoint_wal(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    require_human_admin(&actor)?;

    let report = state
        .db
        .wal_checkpoint_truncate(&state.config.db_path)
        .map_err(map_storage_error)?;

    Ok(Json(json!({
        "checkpoint": report,
        "executed_by": actor.actor
    })))
}

#[derive(Debug, Deserialize)]
pub struct BootstrapQuery {
    #[serde(default = "default_project_id")]
    pub project_id: String,
    #[serde(default = "default_api_url")]
    pub api_url: String,
}

fn default_project_id() -> String {
    "trimtab".to_string()
}

fn default_api_url() -> String {
    "http://127.0.0.1:7420".to_string()
}

/// `GET /v1/admin/bootstrap` : génère en direct `AGENTS.md` + config MCP prête à coller + catalogue outils MCP.
pub async fn admin_bootstrap_kit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<BootstrapQuery>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let _actor = extract_actor(&headers, &state.oidc).await?;
    let api_clean = q.api_url.trim_end_matches('/');
    let agents_md = render_bootstrap_markdown(&q.project_id, api_clean);
    let mcp_config = json!({
        "mcpServers": {
            "trimtab": {
                "url": format!("{api_clean}/mcp")
            }
        }
    });
    let tools = tools_catalog();
    let tools_count = tools.as_array().map_or(0, Vec::len);

    Ok(Json(json!({
        "project_id": q.project_id,
        "api_url": api_clean,
        "agents_md": agents_md,
        "mcp_config_json": serde_json::to_string_pretty(&mcp_config).unwrap_or_default(),
        "mcp_tools_count": tools_count,
        "mcp_tools": tools
    })))
}

fn profile_summary(p: &crate::pack::ResolvedModelProfile) -> Value {
    json!({
        "role": p.role,
        "preset": p.preset,
        "protocol": p.protocol.as_str(),
        "enabled": p.is_enabled(),
        "base_url": p.base_url,
        "model": p.model,
        "dimensions": p.dimensions,
        "api_key_env": p.api_key_env,
        "timeout_ms": p.timeout_ms,
        "model_fingerprint": p.model_fingerprint(),
        "model_dir": p.model_dir
    })
}

pub(crate) async fn probe_qdrant(qdrant_url: &str) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_millis(1_200))
        .build()
    else {
        return false;
    };
    let url = format!("{}/collections", qdrant_url.trim_end_matches('/'));
    client
        .get(&url)
        .send()
        .await
        .is_ok_and(|resp| resp.status().is_success())
}

fn map_storage_error(err: StorageError) -> ApiErrorResponse {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({
            "error": "storage_error",
            "message": err.to_string()
        })),
    )
}
