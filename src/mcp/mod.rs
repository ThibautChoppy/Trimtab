//! Adaptateur MCP mince JSON-RPC 2.0 (`POST /mcp`) branché sur `ProtocolEngine`.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::auth::{extract_actor, ApiErrorResponse};
use crate::api::AppState;
use crate::domain::{
    ActorContext, AmendTaskCmd, CaptureInboxCmd, ClaimTaskCmd, CreateTaskCmd, EvidenceKind,
    EvidenceSource, EvidenceStatus, OpenWaitCmd, PushUrgentCmd, RecordEvidenceCmd, ReleaseTaskCmd,
    RigourProfile, TaskState, TransitionTaskCmd, WaitKind,
};

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

pub async fn handle_mcp_http(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<JsonRpcRequest>,
) -> Result<Json<Value>, ApiErrorResponse> {
    let actor = extract_actor(&headers, &state.oidc).await?;
    let id = req.id.unwrap_or(Value::Null);

    let response = match req.method.as_str() {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2025-03-26",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "trimtab",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "notifications/initialized" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": tools_catalog() }
        }),
        "tools/call" => dispatch_tool_call(&state, &actor, id, &req.params).await,
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("méthode MCP inconnue : {}", req.method) }
        }),
    };

    Ok(Json(response))
}

async fn dispatch_tool_call(
    state: &AppState,
    actor: &ActorContext,
    id: Value,
    params: &Value,
) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return rpc_error(id, -32602, "champ 'name' manquant dans tools/call");
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match execute_tool(state, actor, name, &args).await {
        Ok(payload) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "isError": false,
                "content": [{ "type": "text", "text": payload.to_string() }]
            }
        }),
        Err(msg) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "isError": true,
                "content": [{ "type": "text", "text": msg }]
            }
        }),
    }
}

async fn execute_tool(
    state: &AppState,
    actor: &ActorContext,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    match name {
        "list_projects" => {
            let registry = state.packs.snapshot();
            let list: Vec<Value> = registry
                .projects
                .values()
                .map(|p| {
                    json!({
                        "project_id": p.project_id,
                        "pack_id": p.manifest.id,
                        "qdrant_prefix": p.qdrant_prefix
                    })
                })
                .collect();
            Ok(json!({ "projects": list }))
        }
        "list_tasks" => {
            let project_id = req_str(args, "project_id")?;
            let state_filter = args
                .get("state")
                .and_then(Value::as_str)
                .and_then(TaskState::from_str_slug);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(50);
            let tasks = state
                .engine
                .list_tasks(project_id, state_filter, limit)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "tasks": tasks }))
        }
        "get_task_context" => {
            let project_id = req_str(args, "project_id")?;
            let task_id = req_str(args, "task_id")?;
            let mut packet = state
                .engine
                .build_task_context(project_id, task_id)
                .map_err(|e| e.to_string())?;
            state.memory.enrich_task_context(&mut packet).await;
            Ok(json!(packet))
        }
        "create_task" => tool_create_task(state, actor, args),
        "claim_task" => tool_claim_task(state, actor, args),
        "release_task" => tool_release_task(state, actor, args),
        "amend_task" => tool_amend_task(state, actor, args),
        "push_urgent_task" => tool_push_urgent(state, actor, args),
        "record_evidence" => tool_record_evidence(state, actor, args),
        "transition_task" => tool_transition_task(state, actor, args),
        "open_wait" => tool_open_wait(state, actor, args),
        "list_open_waits" => {
            let project_id = req_str(args, "project_id")?;
            let task_id = args.get("task_id").and_then(Value::as_str);
            let waits = state
                .engine
                .list_open_waits(project_id, task_id, 50)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "waits": waits }))
        }
        "capture_inbox" => {
            let eff = effective_actor(actor, args);
            let project_id = req_str(args, "project_id")?.to_string();
            let item = state
                .engine
                .capture_inbox(
                    &eff,
                    CaptureInboxCmd {
                        project_id: project_id.clone(),
                        title: req_str(args, "title")?.to_string(),
                        body: opt_str(args, "body").unwrap_or_default().to_string(),
                        source: "mcp".to_string(),
                    },
                )
                .map_err(|e| e.to_string())?;
            state.emit_event(
                project_id,
                "inbox",
                "inbox_captured",
                Some(&item.id),
                &eff.actor,
            );
            Ok(json!(item))
        }
        "list_inbox" => {
            let project_id = req_str(args, "project_id")?;
            let items = state
                .engine
                .list_inbox(project_id, None, 50)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "items": items }))
        }
        "graph_reindex" => {
            let project_id = req_str(args, "project_id")?.to_string();
            let all = args.get("all").and_then(Value::as_bool).unwrap_or(false);
            let cg = state.codegraph.clone();
            let actor_owned = actor.clone();
            if all {
                let project_id_cl = project_id.clone();
                let mut batch = tokio::task::spawn_blocking(move || {
                    cg.reindex_all_enabled(&actor_owned, &project_id_cl)
                })
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
                for rep in &mut batch.reports {
                    let (sync_rep, sync_warn) = state
                        .memory
                        .sync_code_vectors_if_enabled(actor, &project_id, &rep.repo_id)
                        .await;
                    rep.vector_sync = sync_rep;
                    rep.vector_sync_warning = sync_warn;
                }
                state.emit_event(
                    project_id,
                    "codegraph",
                    "codegraph_reindexed_all",
                    None,
                    &actor.actor,
                );
                Ok(json!(batch))
            } else {
                let repo_id = req_str(args, "repo_id")?.to_string();
                let clone_url = opt_str(args, "clone_url").map(str::to_string);
                let branch = opt_str(args, "branch").map(str::to_string);
                let token_env = opt_str(args, "auth_token_env").map(str::to_string);
                let project_id_cl = project_id.clone();
                let repo_id_cl = repo_id.clone();
                let mut report = tokio::task::spawn_blocking(move || {
                    cg.reindex_configured_repo(
                        &actor_owned,
                        crate::codegraph::ReindexRepoCmd {
                            project_id: project_id_cl,
                            repo_id: repo_id_cl,
                            clone_url,
                            branch,
                            auth_token_env: token_env,
                        },
                    )
                })
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
                let (sync_rep, sync_warn) = state
                    .memory
                    .sync_code_vectors_if_enabled(actor, &project_id, &repo_id)
                    .await;
                report.vector_sync = sync_rep;
                report.vector_sync_warning = sync_warn;
                state.emit_event(
                    project_id,
                    "codegraph",
                    "codegraph_reindexed",
                    Some(&repo_id),
                    &actor.actor,
                );
                Ok(json!(report))
            }
        }
        "graph_search" => {
            let project_id = req_str(args, "project_id")?;
            let query = req_str(args, "query")?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(30);
            let symbols = state
                .codegraph
                .search_symbols_filtered(
                    project_id,
                    query,
                    crate::codegraph::SymbolSearchFilter {
                        repo_id: opt_str(args, "repo_id"),
                        language: opt_str(args, "language"),
                        path_prefix: opt_str(args, "path_prefix"),
                    },
                    limit,
                )
                .map_err(|e| e.to_string())?;
            Ok(json!({ "symbols": symbols }))
        }
        "graph_semantic_search" => {
            let project_id = req_str(args, "project_id")?;
            let query = req_str(args, "query")?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(15);
            let res = state
                .memory
                .semantic_code_search(
                    project_id,
                    query,
                    crate::codegraph::SymbolSearchFilter {
                        repo_id: opt_str(args, "repo_id"),
                        language: opt_str(args, "language"),
                        path_prefix: opt_str(args, "path_prefix"),
                    },
                    limit,
                )
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!(res))
        }
        "graph_symbol" => {
            let project_id = req_str(args, "project_id")?;
            let name = req_str(args, "name")?;
            let repo_id = opt_str(args, "repo_id");
            let symbols = state
                .codegraph
                .get_symbol(project_id, name, repo_id, 20)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "symbols": symbols }))
        }
        "graph_callers" => {
            let project_id = req_str(args, "project_id")?;
            let symbol = req_str(args, "symbol")?;
            let callers = state
                .codegraph
                .callers(project_id, symbol, 40)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "callers": callers }))
        }
        "graph_callees" => {
            let project_id = req_str(args, "project_id")?;
            let symbol = req_str(args, "symbol")?;
            let callees = state
                .codegraph
                .callees(project_id, symbol, 40)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "callees": callees }))
        }
        "graph_impact" => {
            let project_id = req_str(args, "project_id")?;
            let target = req_str(args, "target")?;
            let depth = args
                .get("depth")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(2);
            let report = state
                .codegraph
                .impact(project_id, target, depth, 50)
                .map_err(|e| e.to_string())?;
            Ok(json!(report))
        }
        "memory_search" => {
            let project_id = req_str(args, "project_id")?;
            let query = req_str(args, "query")?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(8);
            let res = state
                .memory
                .hybrid_search(project_id, query, limit)
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!(res))
        }
        "vault_list" => {
            let project_id = req_str(args, "project_id")?;
            let vault_id = opt_str(args, "vault_id");
            let prefix = opt_str(args, "prefix");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(100);
            let res = state
                .memory
                .list_vault_notes(project_id, vault_id, prefix, limit)
                .map_err(|e| e.to_string())?;
            Ok(json!(res))
        }
        "vault_read" => {
            let project_id = req_str(args, "project_id")?;
            let vault_id = opt_str(args, "vault_id");
            let path = req_str(args, "path")?;
            let max_bytes = args
                .get("max_bytes")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok());
            let note = state
                .memory
                .read_vault_note(project_id, vault_id, path, max_bytes)
                .map_err(|e| e.to_string())?;
            Ok(json!(note))
        }
        "advisor_review" => {
            let project_id = req_str(args, "project_id")?;
            let mode = opt_str(args, "mode").unwrap_or("review");
            let report = match mode {
                "triage_inbox" => state.advisor.triage_inbox(project_id).await,
                "contradictions" => {
                    let task_id = req_str(args, "task_id")?;
                    state
                        .advisor
                        .check_contradictions(project_id, task_id)
                        .await
                }
                "resume_brief" => {
                    let task_id = req_str(args, "task_id")?;
                    state.advisor.resume_brief(project_id, task_id).await
                }
                "jit_tests" => {
                    let task_id = req_str(args, "task_id")?;
                    state
                        .advisor
                        .generate_jit_catching_tests(project_id, task_id)
                        .await
                }
                _ => {
                    let task_id = req_str(args, "task_id")?;
                    state
                        .advisor
                        .devils_advocate_review(project_id, task_id)
                        .await
                }
            }
            .map_err(|e| e.to_string())?;
            Ok(json!(report))
        }
        "resources_list" => {
            let project_id = req_str(args, "project_id")?;
            let pack = state
                .packs
                .get(project_id)
                .ok_or_else(|| format!("projet introuvable : '{project_id}'"))?;
            let status =
                opt_str(args, "status").and_then(crate::pack::ResourceStatus::from_str_slug);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(50);
            let list = pack.resources.search(&crate::pack::ResourceFilter {
                query: None,
                category: opt_str(args, "category"),
                status,
                tag: opt_str(args, "tag"),
                limit,
            });
            Ok(json!({
                "project_id": project_id,
                "categories": pack.resources.categories,
                "resources": list
            }))
        }
        "resources_search" => {
            let project_id = req_str(args, "project_id")?;
            let query = req_str(args, "query")?;
            let pack = state
                .packs
                .get(project_id)
                .ok_or_else(|| format!("projet introuvable : '{project_id}'"))?;
            let status =
                opt_str(args, "status").and_then(crate::pack::ResourceStatus::from_str_slug);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(30);
            let list = pack.resources.search(&crate::pack::ResourceFilter {
                query: Some(query),
                category: opt_str(args, "category"),
                status,
                tag: opt_str(args, "tag"),
                limit,
            });
            Ok(json!({
                "project_id": project_id,
                "query": query,
                "resources": list
            }))
        }
        "radar_list" => {
            let project_id = req_str(args, "project_id")?;
            let status =
                opt_str(args, "status").and_then(crate::radar::RadarFindingStatus::from_str_slug);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(30);
            let findings = state
                .radar
                .list_findings(project_id, status, limit)
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "advisory_only": true,
                "project_id": project_id,
                "findings": findings
            }))
        }
        "radar_scan" => {
            if !actor.role.can_modify_config() {
                return Err(
                    "accès refusé (D010) : le déclenchement d'un scan Tech Radar est réservé au rôle 'human'"
                        .to_string(),
                );
            }
            let project_id = req_str(args, "project_id")?;
            let opts = crate::radar::RadarScanOptions {
                queries: opt_str_vec(args, "queries"),
                min_stars: args.get("min_stars").and_then(Value::as_u64).unwrap_or(10),
                max_stars: args
                    .get("max_stars")
                    .and_then(Value::as_u64)
                    .unwrap_or(5_000),
                max_findings: args
                    .get("max_findings")
                    .and_then(Value::as_u64)
                    .and_then(|v| usize::try_from(v).ok())
                    .unwrap_or(15),
                dry_run: args
                    .get("dry_run")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                include_gitlab_discovery: args
                    .get("include_gitlab_discovery")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            let report = state
                .radar
                .scan_project(actor, project_id, &opts)
                .await
                .map_err(|e| e.to_string())?;
            state.emit_event(project_id, "radar", "radar_scanned", None, &actor.actor);
            Ok(json!(report))
        }
        _ => Err(format!("outil MCP inconnu ou non autorisé : '{name}'")),
    }
}

/// Aligne `session_id` entre l'en-tête HTTP `X-Trimtab-Session` et l'argument MCP `session_id`
/// sans jamais modifier le rôle `human`/`agent` (D010 / D013 / trimtab-I-0003).
fn effective_actor(actor: &ActorContext, args: &Value) -> ActorContext {
    let mut resolved = actor.clone();
    if let Some(sid) = opt_str(args, "session_id")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        resolved.session_id = Some(sid.to_string());
    }
    resolved
}

fn tool_create_task(state: &AppState, actor: &ActorContext, args: &Value) -> Result<Value, String> {
    let eff = effective_actor(actor, args);
    let project_id = req_str(args, "project_id")?.to_string();
    let profile = opt_str(args, "profile")
        .and_then(RigourProfile::from_str_slug)
        .unwrap_or(RigourProfile::Standard);
    let task = state
        .engine
        .create_task(
            &eff,
            CreateTaskCmd {
                project_id: project_id.clone(),
                title: req_str(args, "title")?.to_string(),
                description: opt_str(args, "description").unwrap_or_default().to_string(),
                profile,
                domains: opt_str_vec(args, "domains"),
                parent_task_id: opt_str(args, "parent_task_id").map(str::to_string),
                git_branch: opt_str(args, "git_branch").map(str::to_string),
                base_commit: opt_str(args, "base_commit").map(str::to_string),
                next_action: opt_str(args, "next_action").map(str::to_string),
            },
        )
        .map_err(|e| e.to_string())?;
    state.emit_event(
        project_id,
        "task",
        "task_created",
        Some(&task.id),
        &eff.actor,
    );
    Ok(json!(task))
}

fn tool_claim_task(state: &AppState, actor: &ActorContext, args: &Value) -> Result<Value, String> {
    let project_id = req_str(args, "project_id")?.to_string();
    let session_id = opt_str(args, "session_id")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| actor.session_id.clone())
        .ok_or_else(|| {
            "argument requis manquant ou vide : 'session_id' (ou en-tête X-Trimtab-Session)"
                .to_string()
        })?;
    let mut eff = actor.clone();
    eff.session_id = Some(session_id.clone());
    let task = state
        .engine
        .claim_task(
            &eff,
            ClaimTaskCmd {
                project_id: project_id.clone(),
                task_id: req_str(args, "task_id")?.to_string(),
                expected_version: req_i64(args, "expected_version")?,
                session_id,
            },
        )
        .map_err(|e| e.to_string())?;
    state.emit_event(
        project_id,
        "task",
        "task_claimed",
        Some(&task.id),
        &eff.actor,
    );
    Ok(json!(task))
}

fn tool_release_task(
    state: &AppState,
    actor: &ActorContext,
    args: &Value,
) -> Result<Value, String> {
    let eff = effective_actor(actor, args);
    let project_id = req_str(args, "project_id")?.to_string();
    let task = state
        .engine
        .release_task(
            &eff,
            ReleaseTaskCmd {
                project_id: project_id.clone(),
                task_id: req_str(args, "task_id")?.to_string(),
                expected_version: req_i64(args, "expected_version")?,
            },
        )
        .map_err(|e| e.to_string())?;
    state.emit_event(
        project_id,
        "task",
        "task_released",
        Some(&task.id),
        &eff.actor,
    );
    Ok(json!(task))
}

fn tool_amend_task(state: &AppState, actor: &ActorContext, args: &Value) -> Result<Value, String> {
    let eff = effective_actor(actor, args);
    let project_id = req_str(args, "project_id")?.to_string();
    let domains = args.get("domains").map(|_| opt_str_vec(args, "domains"));
    let task = state
        .engine
        .amend_task(
            &eff,
            AmendTaskCmd {
                project_id: project_id.clone(),
                task_id: req_str(args, "task_id")?.to_string(),
                expected_version: req_i64(args, "expected_version")?,
                title: opt_str(args, "title").map(str::to_string),
                description_append: opt_str(args, "description_append").map(str::to_string),
                domains,
                git_branch: opt_str(args, "git_branch").map(str::to_string),
                base_commit: opt_str(args, "base_commit").map(str::to_string),
                next_action: opt_str(args, "next_action").map(str::to_string),
            },
        )
        .map_err(|e| e.to_string())?;
    state.emit_event(
        project_id,
        "task",
        "task_amended",
        Some(&task.id),
        &eff.actor,
    );
    Ok(json!(task))
}

fn tool_push_urgent(state: &AppState, actor: &ActorContext, args: &Value) -> Result<Value, String> {
    let eff = effective_actor(actor, args);
    let project_id = req_str(args, "project_id")?.to_string();
    let urgent_profile = opt_str(args, "urgent_profile")
        .and_then(RigourProfile::from_str_slug)
        .unwrap_or(RigourProfile::Standard);
    let (parent, urgent) = state
        .engine
        .push_urgent_task(
            &eff,
            PushUrgentCmd {
                project_id: project_id.clone(),
                parent_task_id: req_str(args, "parent_task_id")?.to_string(),
                parent_expected_version: req_i64(args, "parent_expected_version")?,
                parent_git_branch: opt_str(args, "parent_git_branch").map(str::to_string),
                parent_base_commit: opt_str(args, "parent_base_commit").map(str::to_string),
                parent_next_action: opt_str(args, "parent_next_action").map(str::to_string),
                urgent_title: req_str(args, "urgent_title")?.to_string(),
                urgent_description: opt_str(args, "urgent_description")
                    .unwrap_or_default()
                    .to_string(),
                urgent_profile,
                urgent_domains: opt_str_vec(args, "urgent_domains"),
            },
        )
        .map_err(|e| e.to_string())?;
    state.emit_event(
        project_id,
        "task",
        "task_urgent_pushed",
        Some(&urgent.id),
        &eff.actor,
    );
    Ok(json!({ "suspended_parent": parent, "urgent_task": urgent }))
}

fn tool_record_evidence(
    state: &AppState,
    actor: &ActorContext,
    args: &Value,
) -> Result<Value, String> {
    let eff = effective_actor(actor, args);
    let project_id = req_str(args, "project_id")?.to_string();
    let task_id = req_str(args, "task_id")?.to_string();
    let kind = EvidenceKind::from_str_slug(req_str(args, "kind")?)
        .ok_or_else(|| "champ 'kind' invalide".to_string())?;
    let status = EvidenceStatus::from_str_slug(req_str(args, "status")?)
        .ok_or_else(|| "champ 'status' invalide".to_string())?;
    let ev = state
        .engine
        .record_evidence(
            &eff,
            RecordEvidenceCmd {
                project_id: project_id.clone(),
                task_id: task_id.clone(),
                gate_id: req_str(args, "gate_id")?.to_string(),
                kind,
                status,
                summary: opt_str(args, "summary").unwrap_or_default().to_string(),
                payload_json: opt_str(args, "payload_json").unwrap_or("{}").to_string(),
                source: EvidenceSource::Mcp,
            },
        )
        .map_err(|e| e.to_string())?;
    state.emit_event(
        project_id,
        "evidence",
        "evidence_recorded",
        Some(&task_id),
        &eff.actor,
    );
    Ok(json!(ev))
}

fn tool_transition_task(
    state: &AppState,
    actor: &ActorContext,
    args: &Value,
) -> Result<Value, String> {
    let eff = effective_actor(actor, args);
    let project_id = req_str(args, "project_id")?.to_string();
    let target_state = TaskState::from_str_slug(req_str(args, "target_state")?)
        .ok_or_else(|| "champ 'target_state' invalide".to_string())?;
    let task = state
        .engine
        .transition_task(
            &eff,
            TransitionTaskCmd {
                project_id: project_id.clone(),
                task_id: req_str(args, "task_id")?.to_string(),
                expected_version: req_i64(args, "expected_version")?,
                target_state,
                next_action: opt_str(args, "next_action").map(str::to_string),
            },
        )
        .map_err(|e| e.to_string())?;
    state.emit_event(
        project_id,
        "task",
        "task_transitioned",
        Some(&task.id),
        &eff.actor,
    );
    Ok(json!(task))
}

fn tool_open_wait(state: &AppState, actor: &ActorContext, args: &Value) -> Result<Value, String> {
    let eff = effective_actor(actor, args);
    let project_id = req_str(args, "project_id")?.to_string();
    let kind = WaitKind::from_str_slug(req_str(args, "kind")?)
        .ok_or_else(|| "champ 'kind' invalide".to_string())?;
    let blocking = args
        .get("blocking")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let wait = state
        .engine
        .open_wait(
            &eff,
            OpenWaitCmd {
                project_id: project_id.clone(),
                task_id: opt_str(args, "task_id").map(str::to_string),
                kind,
                blocking,
                prompt: req_str(args, "prompt")?.to_string(),
                options_json: opt_str(args, "options_json").map(str::to_string),
            },
        )
        .map_err(|e| e.to_string())?;
    state.emit_event(
        project_id,
        "wait",
        "wait_opened",
        Some(&wait.id),
        &eff.actor,
    );
    Ok(json!(wait))
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("argument requis manquant ou vide : '{key}'"))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn req_i64(args: &Value, key: &str) -> Result<i64, String> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("argument entier requis manquant : '{key}'"))
}

fn opt_str_vec(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

pub(crate) fn tools_catalog() -> Value {
    json!([
        {
            "name": "list_projects",
            "description": "Liste les projets configurés dans cette instance Trimtab.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "get_task_context",
            "description": "Retourne le paquet JSON Just-In-Time (règles actives, portes suivantes, attentes bloquantes).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "task_id"],
                "properties": {
                    "project_id": { "type": "string" },
                    "task_id": { "type": "string" }
                }
            }
        },
        {
            "name": "list_tasks",
            "description": "Liste les tâches d'un projet.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id"],
                "properties": {
                    "project_id": { "type": "string" },
                    "state": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "create_task",
            "description": "Crée une tâche dans l'état initial triage.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "title"],
                "properties": {
                    "project_id": { "type": "string" },
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "profile": { "type": "string", "enum": ["leger", "standard", "critique"] },
                    "domains": { "type": "array", "items": { "type": "string" } },
                    "session_id": { "type": "string", "description": "Identifiant de session propriétaire optionnel (sinon en-tête X-Trimtab-Session)." }
                }
            }
        },
        {
            "name": "claim_task",
            "description": "Revendique une tâche pour une session agent avec verrou optimiste (aligné sur session_id ou X-Trimtab-Session).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "task_id", "expected_version"],
                "properties": {
                    "project_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "expected_version": { "type": "integer" },
                    "session_id": { "type": "string", "description": "Identifiant de session (optionnel si l'en-tête X-Trimtab-Session est défini)." }
                }
            }
        },
        {
            "name": "release_task",
            "description": "Libère la propriété owner_session d'une tâche détenue par la session appelante.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "task_id", "expected_version"],
                "properties": {
                    "project_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "expected_version": { "type": "integer" },
                    "session_id": { "type": "string", "description": "Session propriétaire de la tâche (optionnel si X-Trimtab-Session correspond)." }
                }
            }
        },
        {
            "name": "amend_task",
            "description": "Amende une tâche active.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "task_id", "expected_version"],
                "properties": {
                    "project_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "expected_version": { "type": "integer" },
                    "title": { "type": "string" },
                    "description_append": { "type": "string" },
                    "next_action": { "type": "string" },
                    "session_id": { "type": "string", "description": "Session propriétaire de la tâche (optionnel si X-Trimtab-Session correspond)." }
                }
            }
        },
        {
            "name": "push_urgent_task",
            "description": "Suspend la tâche parent avec instantané de reprise et crée une tâche urgente liée.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "parent_task_id", "parent_expected_version", "urgent_title"],
                "properties": {
                    "project_id": { "type": "string" },
                    "parent_task_id": { "type": "string" },
                    "parent_expected_version": { "type": "integer" },
                    "urgent_title": { "type": "string" },
                    "urgent_profile": { "type": "string" },
                    "session_id": { "type": "string", "description": "Session propriétaire de la tâche parent (optionnel si X-Trimtab-Session correspond)." }
                }
            }
        },
        {
            "name": "record_evidence",
            "description": "Enregistre une preuve vérifiée sur une porte du protocole.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "task_id", "gate_id", "kind", "status"],
                "properties": {
                    "project_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "gate_id": { "type": "string" },
                    "kind": { "type": "string", "enum": ["test", "ci", "diff", "probe", "manual"] },
                    "status": { "type": "string", "enum": ["passed", "failed", "pending"] },
                    "summary": { "type": "string" },
                    "session_id": { "type": "string" }
                }
            }
        },
        {
            "name": "transition_task",
            "description": "Fait évoluer l'état d'une tâche si toutes les portes et attentes sont satisfaites.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "task_id", "expected_version", "target_state"],
                "properties": {
                    "project_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "expected_version": { "type": "integer" },
                    "target_state": { "type": "string" },
                    "next_action": { "type": "string" },
                    "session_id": { "type": "string", "description": "Session propriétaire de la tâche (optionnel si X-Trimtab-Session correspond)." }
                }
            }
        },
        {
            "name": "open_wait",
            "description": "Ouvre une attente utilisateur bloquante ou informative (seul un humain peut résoudre une attente bloquante).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "kind", "prompt"],
                "properties": {
                    "project_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "kind": { "type": "string", "enum": ["validation", "secret", "revue_visuelle", "choix"] },
                    "blocking": { "type": "boolean" },
                    "prompt": { "type": "string" },
                    "session_id": { "type": "string" }
                }
            }
        },
        {
            "name": "list_open_waits",
            "description": "Liste les attentes utilisateur ouvertes d'un projet.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id"],
                "properties": {
                    "project_id": { "type": "string" },
                    "task_id": { "type": "string" }
                }
            }
        },
        {
            "name": "capture_inbox",
            "description": "Capture rapidement une demande annexe dans l'Inbox sans dériver de la tâche active.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "title"],
                "properties": {
                    "project_id": { "type": "string" },
                    "title": { "type": "string" },
                    "body": { "type": "string" }
                }
            }
        },
        {
            "name": "list_inbox",
            "description": "Liste les éléments de l'Inbox d'un projet.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id"],
                "properties": {
                    "project_id": { "type": "string" }
                }
            }
        },
        {
            "name": "graph_reindex",
            "description": "Ré-indexe le graphe AST d'un dépôt déclaré dans repos.yaml (`repo_id`) ou de tous les dépôts activés (`all: true`).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id"],
                "properties": {
                    "project_id": { "type": "string" },
                    "repo_id": { "type": "string" },
                    "all": { "type": "boolean" },
                    "clone_url": { "type": "string" },
                    "branch": { "type": "string" },
                    "auth_token_env": { "type": "string" }
                }
            }
        },
        {
            "name": "graph_search",
            "description": "Recherche des symboles dans le graphe de code managé par Trimtab (filtrable par repo_id, language et path_prefix).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "query"],
                "properties": {
                    "project_id": { "type": "string" },
                    "query": { "type": "string" },
                    "repo_id": { "type": "string" },
                    "language": { "type": "string" },
                    "path_prefix": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "graph_semantic_search",
            "description": "Recherche sémantique vectorielle (Qdrant) sur les symboles du graphe de code avec filtres repo_id/language/path_prefix et repli SQLite si embeddings off.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "query"],
                "properties": {
                    "project_id": { "type": "string" },
                    "query": { "type": "string" },
                    "repo_id": { "type": "string" },
                    "language": { "type": "string" },
                    "path_prefix": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "graph_symbol",
            "description": "Retourne la définition exacte d'un symbole dans le graphe de code.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "name"],
                "properties": {
                    "project_id": { "type": "string" },
                    "name": { "type": "string" },
                    "repo_id": { "type": "string" }
                }
            }
        },
        {
            "name": "graph_callers",
            "description": "Liste les appelants et tests liés à un symbole.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "symbol"],
                "properties": {
                    "project_id": { "type": "string" },
                    "symbol": { "type": "string" }
                }
            }
        },
        {
            "name": "graph_callees",
            "description": "Liste les symboles appelés par un symbole donné.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "symbol"],
                "properties": {
                    "project_id": { "type": "string" },
                    "symbol": { "type": "string" }
                }
            }
        },
        {
            "name": "graph_impact",
            "description": "Analyse d'impact multi-sauts sur un fichier ou symbole (dépendants et tests à relancer).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "target"],
                "properties": {
                    "project_id": { "type": "string" },
                    "target": { "type": "string" },
                    "depth": { "type": "integer" }
                }
            }
        },
        {
            "name": "memory_search",
            "description": "Recherche hybride Qdrant (vault Obsidian + code) complétée par le graphe SQLite.",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "query"],
                "properties": {
                    "project_id": { "type": "string" },
                    "query": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "vault_list",
            "description": "Liste les vaults Obsidian déclarés d'un projet et l'arborescence de leurs notes Markdown (filtrable par vault_id et prefix).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id"],
                "properties": {
                    "project_id": { "type": "string" },
                    "vault_id": { "type": "string" },
                    "prefix": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "vault_read",
            "description": "Lit en toute sécurité une note Markdown d'un vault Obsidian déclaré (anti-path-traversal).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "path"],
                "properties": {
                    "project_id": { "type": "string" },
                    "vault_id": { "type": "string" },
                    "path": { "type": "string" },
                    "max_bytes": { "type": "integer" }
                }
            }
        },
        {
            "name": "advisor_review",
            "description": "Sollicite le conseiller cognitif en lecture seule (advisory_only: true, aucun droit de bypass).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id"],
                "properties": {
                    "project_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "mode": { "type": "string", "enum": ["review", "resume_brief", "contradictions", "triage_inbox", "jit_tests"] }
                }
            }
        },
        {
            "name": "resources_list",
            "description": "Liste le catalogue de ressources techniques approuvées ou suivies d'un projet (resources.yaml).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id"],
                "properties": {
                    "project_id": { "type": "string" },
                    "category": { "type": "string" },
                    "status": { "type": "string", "enum": ["radar", "evaluation", "adopte", "archive"] },
                    "tag": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "resources_search",
            "description": "Recherche dans le catalogue de ressources approuvées d'un projet (état de l'art, tags, pourquoi).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id", "query"],
                "properties": {
                    "project_id": { "type": "string" },
                    "query": { "type": "string" },
                    "category": { "type": "string" },
                    "status": { "type": "string", "enum": ["radar", "evaluation", "adopte", "archive"] },
                    "tag": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "radar_list",
            "description": "Liste les fiches de veille technologique Tech Radar (advisory_only: true).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id"],
                "properties": {
                    "project_id": { "type": "string" },
                    "status": { "type": "string", "enum": ["new", "promoted_resource", "promoted_task", "dismissed"] },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "radar_scan",
            "description": "Déclenche un scan Tech Radar (releases suivies + découverte émergente, advisory_only: true, rôle human requis).",
            "inputSchema": {
                "type": "object",
                "required": ["project_id"],
                "properties": {
                    "project_id": { "type": "string" },
                    "queries": { "type": "array", "items": { "type": "string" } },
                    "min_stars": { "type": "integer" },
                    "max_stars": { "type": "integer" },
                    "dry_run": { "type": "boolean" }
                }
            }
        }
    ])
}
