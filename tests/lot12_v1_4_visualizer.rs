use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderValue, Method, Request, StatusCode};
use axum::routing::{post, put};
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::net::TcpListener;
use tower::ServiceExt;

use trimtab::api::{router, AppState};
use trimtab::config::AppConfig;
use trimtab::domain::ActorContext;
use trimtab::pack::PackRegistry;
use trimtab::security::OidcConfig;
use trimtab::storage::Database;

#[derive(Default)]
struct MockQdrantState {
    collections: BTreeMap<String, usize>,
    points: BTreeMap<String, Vec<Value>>,
    aliases: BTreeMap<String, String>,
}

async fn spawn_mock_embedder() -> Result<SocketAddr, Box<dyn std::error::Error>> {
    let app = Router::new().route("/v1/embeddings", post(mock_embeddings_handler));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(addr)
}

/// Génère des vecteurs 8D distincts et géométriquement séparés pour code Rust, TS et notes Vault.
async fn mock_embeddings_handler(Json(body): Json<Value>) -> Json<Value> {
    let inputs = body
        .get("input")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let data: Vec<Value> = inputs
        .iter()
        .enumerate()
        .map(|(i, val)| {
            let txt = val.as_str().unwrap_or("");
            let vec8 = text_to_8d_vector(txt, i);
            json!({
                "index": i,
                "embedding": vec8
            })
        })
        .collect();
    Json(json!({ "data": data }))
}

fn text_to_8d_vector(txt: &str, idx: usize) -> [f32; 8] {
    let low = txt.to_ascii_lowercase();
    let is_dispatch =
        low.contains("dispatch") || low.contains("envelope") || low.contains("pipeline");
    let is_ts = low.contains(".ts") || low.contains("render") || low.contains("widget");
    let is_doc = low.contains("architecture")
        || low.contains("notes")
        || low.contains("vault")
        || low.contains("guide");

    let mut v = if is_dispatch {
        [3.8, 1.1, 2.2, 0.3, 0.1, 0.2, 0.0, 0.1]
    } else if is_ts {
        [-3.2, 2.4, -0.4, 1.1, -0.2, 0.0, 0.3, 0.0]
    } else {
        [-1.0, -3.1, 0.7, -0.9, 1.4, 0.2, -0.1, 0.4]
    };

    if is_doc {
        v[0] += 0.25;
        v[2] += 0.55;
        v[4] += 0.35;
    }
    let jitter = ((idx % 7) as f32) * 0.09;
    v[3] += jitter;
    v[5] -= jitter * 0.5;
    v
}

async fn spawn_mock_qdrant(
) -> Result<(SocketAddr, Arc<Mutex<MockQdrantState>>), Box<dyn std::error::Error>> {
    let store = Arc::new(Mutex::new(MockQdrantState::default()));
    let app = Router::new()
        .route(
            "/collections/{name}",
            put(qdrant_create_collection).get(qdrant_get_collection),
        )
        .route("/collections/{name}/points", put(qdrant_upsert_points))
        .route("/collections/aliases", post(qdrant_update_aliases))
        .route("/collections/{name}/points/scroll", post(qdrant_scroll))
        .route("/collections/{name}/points/search", post(qdrant_search))
        .with_state(Arc::clone(&store));

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((addr, store))
}

async fn qdrant_create_collection(
    State(store): State<Arc<Mutex<MockQdrantState>>>,
    AxumPath(name): AxumPath<String>,
    Json(body): Json<Value>,
) -> StatusCode {
    let size = body
        .get("vectors")
        .and_then(|v| v.get("size"))
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);
    if let Ok(mut guard) = store.lock() {
        guard.collections.insert(name, size);
    }
    StatusCode::OK
}

async fn qdrant_get_collection(
    State(store): State<Arc<Mutex<MockQdrantState>>>,
    AxumPath(name_or_alias): AxumPath<String>,
) -> Result<Json<Value>, StatusCode> {
    let guard = store
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let target = guard
        .aliases
        .get(&name_or_alias)
        .cloned()
        .unwrap_or(name_or_alias);
    let Some(&dim) = guard.collections.get(&target) else {
        return Err(StatusCode::NOT_FOUND);
    };
    let count = guard.points.get(&target).map_or(0, Vec::len);
    Ok(Json(json!({
        "result": {
            "points_count": count,
            "config": {
                "params": {
                    "vectors": {
                        "size": dim
                    }
                }
            }
        }
    })))
}

async fn qdrant_upsert_points(
    State(store): State<Arc<Mutex<MockQdrantState>>>,
    AxumPath(name): AxumPath<String>,
    Json(body): Json<Value>,
) -> StatusCode {
    if let Ok(mut guard) = store.lock() {
        let entry = guard.points.entry(name).or_default();
        if let Some(pts) = body.get("points").and_then(Value::as_array) {
            entry.extend(pts.iter().cloned());
        }
    }
    StatusCode::OK
}

async fn qdrant_update_aliases(
    State(store): State<Arc<Mutex<MockQdrantState>>>,
    Json(body): Json<Value>,
) -> StatusCode {
    if let Ok(mut guard) = store.lock() {
        if let Some(actions) = body.get("actions").and_then(Value::as_array) {
            for act in actions {
                if let Some(del) = act.get("delete_alias") {
                    if let Some(alias) = del.get("alias_name").and_then(Value::as_str) {
                        guard.aliases.remove(alias);
                    }
                }
                if let Some(create) = act.get("create_alias") {
                    if let (Some(alias), Some(col)) = (
                        create.get("alias_name").and_then(Value::as_str),
                        create.get("collection_name").and_then(Value::as_str),
                    ) {
                        guard.aliases.insert(alias.to_string(), col.to_string());
                    }
                }
            }
        }
    }
    StatusCode::OK
}

async fn qdrant_scroll(
    State(store): State<Arc<Mutex<MockQdrantState>>>,
    AxumPath(name_or_alias): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let limit = body
        .get("limit")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(10)
        .min(3);
    let offset = body
        .get("offset")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);
    let must = body
        .get("filter")
        .and_then(|f| f.get("must"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let guard = store
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let target = guard
        .aliases
        .get(&name_or_alias)
        .cloned()
        .unwrap_or(name_or_alias);
    let Some(all_pts) = guard.points.get(&target) else {
        return Err(StatusCode::NOT_FOUND);
    };

    let filtered: Vec<Value> = all_pts
        .iter()
        .filter(|pt| matches_must_filter(pt, &must))
        .cloned()
        .collect();
    let page: Vec<Value> = filtered.iter().skip(offset).take(limit).cloned().collect();
    let next_idx = offset + page.len();
    let next_page_offset = if next_idx < filtered.len() {
        json!(next_idx)
    } else {
        Value::Null
    };

    Ok(Json(json!({
        "result": {
            "points": page,
            "next_page_offset": next_page_offset
        }
    })))
}

async fn qdrant_search(
    State(store): State<Arc<Mutex<MockQdrantState>>>,
    AxumPath(name_or_alias): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let limit = body
        .get("limit")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(10);
    let qvec: Vec<f32> = body
        .get("vector")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_f64().map(|x| x as f32))
                .collect()
        })
        .unwrap_or_default();
    let must = body
        .get("filter")
        .and_then(|f| f.get("must"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let guard = store
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let target = guard
        .aliases
        .get(&name_or_alias)
        .cloned()
        .unwrap_or(name_or_alias);
    let Some(all_pts) = guard.points.get(&target) else {
        return Err(StatusCode::NOT_FOUND);
    };

    let mut scored: Vec<(f32, Value)> = all_pts
        .iter()
        .filter(|pt| matches_must_filter(pt, &must))
        .map(|pt| {
            let pvec: Vec<f32> = pt
                .get("vector")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_f64().map(|x| x as f32))
                        .collect()
                })
                .unwrap_or_default();
            let sim = cosine_sim(&qvec, &pvec);
            (sim, pt.clone())
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.truncate(limit);

    let hits: Vec<Value> = scored
        .into_iter()
        .map(|(score, pt)| {
            json!({
                "id": pt.get("id").cloned().unwrap_or(Value::Null),
                "score": score,
                "payload": pt.get("payload").cloned().unwrap_or(Value::Null)
            })
        })
        .collect();

    Ok(Json(json!({ "result": hits })))
}

fn matches_must_filter(pt: &Value, must: &[Value]) -> bool {
    let payload = pt.get("payload").unwrap_or(&Value::Null);
    must.iter().all(|cond| {
        let key = cond.get("key").and_then(Value::as_str).unwrap_or("");
        let expected = cond
            .get("match")
            .and_then(|m| m.get("value"))
            .and_then(Value::as_str)
            .unwrap_or("");
        payload
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|v| v == expected)
    })
}

fn cosine_sim(a: &[f32], b: &[f32]) -> f32 {
    let mut dot = 0.0_f32;
    let mut na = 0.0_f32;
    let mut nb = 0.0_f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom <= 1e-6 {
        0.0
    } else {
        dot / denom
    }
}

async fn spawn_mock_chat_server(
) -> Result<(SocketAddr, Arc<AtomicUsize>), Box<dyn std::error::Error>> {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);

    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let calls_inner = Arc::clone(&calls_ref);
            async move {
                calls_inner.fetch_add(1, Ordering::SeqCst);
                let user_prompt = body
                    .get("messages")
                    .and_then(Value::as_array)
                    .and_then(|msgs| msgs.iter().rev().find(|m| m.get("role") == Some(&json!("user"))))
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or("");

                let mut items = Vec::new();
                for line in user_prompt.lines() {
                    if let Some(rest) = line.strip_prefix("- id=") {
                        if let Some((id_str, _)) = rest.split_once(' ') {
                            if let Ok(cid) = id_str.parse::<usize>() {
                                items.push(json!({
                                    "id": cid,
                                    "label": format!("Territoire Architecte #{cid}"),
                                    "summary": format!("Module principal regroupant les symboles clés de la communauté {cid}.")
                                }));
                            }
                        }
                    }
                }
                if items.is_empty() {
                    items.push(json!({
                        "id": 0,
                        "label": "Noyau Principal",
                        "summary": "Regroupement déterministe enrichi par LLM."
                    }));
                }

                Json(json!({
                    "choices": [{
                        "message": {
                            "content": json!({ "items": items }).to_string()
                        }
                    }],
                    "usage": {
                        "prompt_tokens": 120,
                        "completion_tokens": 64
                    }
                }))
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((addr, calls))
}

fn write_demo_pack_v14(
    root: &Path,
    inference_yaml: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let demo_dir = root.join("demo");
    std::fs::create_dir_all(&demo_dir)?;
    let default_proto = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/default/protocols.yaml");
    let default_rules = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/default/rules.yaml");
    std::fs::copy(default_proto, demo_dir.join("protocols.yaml"))?;
    std::fs::copy(default_rules, demo_dir.join("rules.yaml"))?;

    std::fs::write(
        demo_dir.join("pack.yaml"),
        "version: 1\nid: demo-v14\nproject_id: demo\nname: Demo V1.4\nfiles:\n  protocols: protocols.yaml\n  rules: rules.yaml\n  inference: inference.yaml\nvaults:\n  - id: principal\n    name: Vault Architecture\n    path: \"vault\"\n    role: docs\n",
    )?;
    std::fs::write(demo_dir.join("inference.yaml"), inference_yaml)?;
    Ok(())
}

async fn get_json_with_headers(
    app: &Router,
    uri: &str,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(uri)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, val)
}

async fn post_json(app: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(uri)
                .header("content-type", HeaderValue::from_static("application/json"))
                .body(Body::from(body.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    let status = resp.status();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val)
}

fn seed_two_repos(
    tmp: &Path,
) -> Result<(std::path::PathBuf, std::path::PathBuf), Box<dyn std::error::Error>> {
    let repo_sdk = tmp.join("core-sdk");
    let repo_edge = tmp.join("web-edge");
    std::fs::create_dir_all(repo_sdk.join("src"))?;
    std::fs::create_dir_all(repo_edge.join("src"))?;

    std::fs::write(
        repo_sdk.join("src/dispatcher.rs"),
        r#"
/// Contrat partagé pour le bus événementiel.
pub struct SharedEnvelope {
    pub event_id: u64,
}

/// Point d'entrée principal de diffusion d'événements.
pub fn dispatch_event(env: SharedEnvelope) -> u64 {
    normalize_payload(env.event_id) + audit_trail(env.event_id)
}

pub fn normalize_payload(raw: u64) -> u64 {
    raw.saturating_mul(2)
}

pub fn audit_trail(raw: u64) -> u64 {
    raw + 1
}

pub fn undocumented_internal_cron() -> u64 {
    normalize_payload(1) + audit_trail(2)
}
"#,
    )?;

    std::fs::write(
        repo_edge.join("src/gateway.rs"),
        r#"
use core_sdk::dispatcher::{dispatch_event, SharedEnvelope};

pub struct SharedEnvelope {
    pub event_id: u64,
}

pub fn handle_http_ingress(id: u64) -> u64 {
    dispatch_event(SharedEnvelope { event_id: id })
}

#[test]
pub fn test_dispatch_flow() {
    let _ = handle_http_ingress(7);
}
"#,
    )?;

    Ok((repo_sdk, repo_edge))
}

fn seed_vault(vault_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(vault_dir.join("03-Architecture"))?;
    std::fs::write(
        vault_dir.join("03-Architecture/Bus-Evenements.md"),
        "# Bus Evenements\n## Architecture Dispatch Pipeline\nLa fonction `dispatch_event` orchestre le `SharedEnvelope` et normalise le flux.\n",
    )?;
    std::fs::write(
        vault_dir.join("03-Architecture/Notes-Obsolescence.md"),
        "# Notes Obsolescence\n## Ancien Pipeline Supprime\nCette section décrit `deleted_ghost_api` qui n'existe plus dans les dépôts.\n",
    )?;
    Ok(())
}

#[tokio::test]
async fn ast_network_v14_communities_bridges_and_blast_radius() {
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let vault_dir = packs_dir.join("demo/vault");
    let (repo_sdk, repo_edge) = seed_two_repos(tmp.path()).expect("repos");
    seed_vault(&vault_dir).expect("vault");

    let inf = "version: 1\ninference:\n  code_embeddings:\n    preset: off\n  docs_embeddings:\n    preset: off\n";
    write_demo_pack_v14(&packs_dir, inf).expect("pack");

    let db = Database::open(&db_path).expect("db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("packs"));
    db.sync_projects(&packs).expect("sync");
    let cfg = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path,
        packs_dir,
        work_dir: tmp.path().join("work"),
        qdrant_url: "http://127.0.0.1:1".to_string(),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });
    let state = AppState::new(cfg, db, packs).expect("state");
    let actor = ActorContext::human("thibaut");

    state
        .codegraph
        .reindex_directory(
            &actor,
            "demo",
            "core-sdk",
            &repo_sdk,
            Some("rev-sdk-1".into()),
        )
        .expect("reindex sdk");
    state
        .codegraph
        .reindex_directory(
            &actor,
            "demo",
            "web-edge",
            &repo_edge,
            Some("rev-edge-1".into()),
        )
        .expect("reindex edge");

    let app = router(state);

    // 1. Carte réseau V1.4 : communautés Louvain, PageRank, ponts inter-dépôts
    let (st, _, net) = get_json_with_headers(
        &app,
        "/v1/projects/demo/graph/network?limit_nodes=5000&include_cross_edges=true",
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !net["revision"].as_str().unwrap_or("").is_empty(),
        "révision AST attendue"
    );

    let comms = net["communities"].as_array().expect("communities");
    assert!(!comms.is_empty(), "au moins 1 communauté Louvain attendue");
    assert!(
        comms
            .iter()
            .all(|c| !c["auto_label"].as_str().unwrap_or("").is_empty()),
        "chaque communauté doit avoir un nom TF-IDF non vide"
    );

    let nodes = net["nodes"].as_array().expect("nodes");
    let dispatch_node = nodes
        .iter()
        .find(|n| n["name"] == "dispatch_event")
        .expect("dispatch_event présent");
    assert!(dispatch_node["pagerank"].as_f64().unwrap_or(0.0) > 0.0);
    assert!(dispatch_node["fan_out"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(dispatch_node["doc_covered"], true);

    let bridges = net["bridges"].as_array().expect("bridges");
    assert!(
        !bridges.is_empty(),
        "un pont inter-dépôts web-edge <-> core-sdk (appel cross-repo ou SharedEnvelope) doit être détecté"
    );
    let cross_edges = net["cross_edges"].as_array().expect("cross_edges");
    assert!(!cross_edges.is_empty(), "cross_edges non vide");

    // 2. Onde d'impact (Blast-Radius Wavefront) depuis dispatch_event
    let (st_blast, _, blast) = get_json_with_headers(
        &app,
        "/v1/projects/demo/graph/blast-radius?target=dispatch_event&depth=3&limit=64",
    )
    .await;
    assert_eq!(st_blast, StatusCode::OK);
    assert_eq!(blast["root"]["name"], "dispatch_event");
    let downstream = blast["downstream"].as_array().expect("downstream");
    assert!(
        downstream
            .iter()
            .any(|n| n["symbol"]["name"] == "normalize_payload"),
        "normalize_payload attendu en downstream"
    );
    let upstream = blast["upstream"].as_array().expect("upstream");
    assert!(
        upstream
            .iter()
            .any(|n| n["symbol"]["name"] == "handle_http_ingress"),
        "handle_http_ingress attendu en upstream cross-repo"
    );
    let tests = blast["tests"].as_array().expect("tests");
    assert!(
        tests
            .iter()
            .any(|n| n["symbol"]["name"] == "test_dispatch_flow"),
        "test_dispatch_flow doit être détecté comme test impacté"
    );
    assert!(!blast["wave_edges"]
        .as_array()
        .expect("wave_edges")
        .is_empty());
    assert!(
        blast["summary_by_repo"]
            .as_array()
            .expect("summary_by_repo")
            .len()
            >= 2
    );
}

#[tokio::test]
async fn semantic_drift_detects_twins_undocumented_and_stale_refs() {
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let vault_dir = packs_dir.join("demo/vault");
    let (repo_sdk, repo_edge) = seed_two_repos(tmp.path()).expect("repos");
    seed_vault(&vault_dir).expect("vault");

    let inf = "version: 1\ninference:\n  code_embeddings:\n    preset: off\n  docs_embeddings:\n    preset: off\n";
    write_demo_pack_v14(&packs_dir, inf).expect("pack");

    let db = Database::open(&db_path).expect("db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("packs"));
    db.sync_projects(&packs).expect("sync");
    let cfg = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path,
        packs_dir,
        work_dir: tmp.path().join("work"),
        qdrant_url: "http://127.0.0.1:1".to_string(),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });
    let state = AppState::new(cfg, db, packs).expect("state");
    let actor = ActorContext::human("thibaut");

    state
        .codegraph
        .reindex_directory(&actor, "demo", "core-sdk", &repo_sdk, None)
        .expect("sdk");
    state
        .codegraph
        .reindex_directory(&actor, "demo", "web-edge", &repo_edge, None)
        .expect("edge");

    let app = router(state);
    let (st, _, drift) =
        get_json_with_headers(&app, "/v1/projects/demo/graph/semantic-drift").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(drift["source"], "lexical_fallback");

    let twins = drift["twins"].as_array().expect("twins");
    assert!(
        twins.iter().any(|t| t["qualified_name"]
            .as_str()
            .unwrap_or("")
            .contains("dispatch_event")),
        "dispatch_event doit être détecté comme jumeau de Bus-Evenements.md"
    );

    let islands = drift["undocumented_islands"].as_array().expect("islands");
    assert!(
        islands
            .iter()
            .any(|u| u["name"] == "undocumented_internal_cron"),
        "undocumented_internal_cron doit apparaître en îlot non documenté"
    );

    let orphans = drift["orphan_docs"].as_array().expect("orphan_docs");
    assert!(
        orphans.iter().any(|o| {
            o["stale_refs"]
                .as_array()
                .is_some_and(|refs| refs.iter().any(|r| r == "deleted_ghost_api"))
        }),
        "la référence obsolète `deleted_ghost_api` doit être signalée en dérive"
    );
}

#[tokio::test]
async fn vectors_map_v14_umap_3d_bi_space_cache_and_beacon() {
    let embed_addr = spawn_mock_embedder().await.expect("embedder");
    let (qdrant_addr, _) = spawn_mock_qdrant().await.expect("qdrant");

    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let vault_dir = packs_dir.join("demo/vault");
    let (repo_sdk, repo_edge) = seed_two_repos(tmp.path()).expect("repos");
    seed_vault(&vault_dir).expect("vault");

    // Ajoute quelques symboles TypeScript pour enrichir le manifold
    std::fs::write(
        repo_edge.join("src/widget.ts"),
        "export function renderPipelineWidget(): number { return 1; }\nexport function renderCanvasMesh(): number { return 2; }\nexport function computeBounds(): number { return 3; }\n",
    )
    .expect("write ts");

    let inf = format!(
        "version: 1\ninference:\n  code_embeddings:\n    preset: lmstudio\n    protocol: openai_compat\n    base_url: \"http://{embed_addr}/v1\"\n    model: \"embed-v14\"\n    dimensions: 8\n  docs_embeddings:\n    inherit: code_embeddings\n"
    );
    write_demo_pack_v14(&packs_dir, &inf).expect("pack");

    let db = Database::open(&db_path).expect("db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("packs"));
    db.sync_projects(&packs).expect("sync");
    let cfg = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path,
        packs_dir,
        work_dir: tmp.path().join("work"),
        qdrant_url: format!("http://{qdrant_addr}"),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });
    let state = AppState::new(cfg, db, packs).expect("state");
    let actor = ActorContext::human("thibaut");

    state
        .codegraph
        .reindex_directory(
            &actor,
            "demo",
            "core-sdk",
            &repo_sdk,
            Some("rev-sdk".into()),
        )
        .expect("sdk");
    state
        .codegraph
        .reindex_directory(
            &actor,
            "demo",
            "web-edge",
            &repo_edge,
            Some("rev-edge".into()),
        )
        .expect("edge");
    state
        .memory
        .sync_code_vectors(&actor, "demo", "core-sdk")
        .await
        .expect("sync sdk");
    state
        .memory
        .sync_code_vectors(&actor, "demo", "web-edge")
        .await
        .expect("sync edge");
    state
        .memory
        .index_vault_target(&actor, "demo", Some("principal"), None, false)
        .await
        .expect("sync vault");

    let app = router(state);

    // 1. UMAP 3D avec double jeu PCA + k-NN + cache HIT au 2e appel
    let uri_umap = "/v1/projects/demo/vectors/map?scope=code&projection=umap&dims=3&sample_limit=100&include_edges=true&include_both=true";
    let (st1, h1, map1) = get_json_with_headers(&app, uri_umap).await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(
        h1.get("x-trimtab-cache").and_then(|v| v.to_str().ok()),
        Some("MISS")
    );
    let (st2, h2, map2) = get_json_with_headers(&app, uri_umap).await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(
        h2.get("x-trimtab-cache").and_then(|v| v.to_str().ok()),
        Some("HIT")
    );
    assert_eq!(map1, map2);
    assert_eq!(map1["projection"], "umap");
    assert_eq!(map1["dims"], 3);
    assert!(!map1["communities"]
        .as_array()
        .expect("communities")
        .is_empty());
    assert!(!map1["knn_edges"].as_array().expect("knn_edges").is_empty());

    let pts = map1["points"].as_array().expect("points");
    assert!(pts.len() >= 6);
    assert!(
        pts.iter().all(|p| p["x"].is_f64()
            && p["y"].is_f64()
            && p["z"].is_f64()
            && p["alt_x"].is_f64()
            && p["alt_y"].is_f64()
            && p["alt_z"].is_f64()),
        "chaque point doit contenir coordonnées primaires UMAP + alternatives PCA 3D"
    );

    // 2. Carte Bi-Espace Code + Docs dans le même repère
    let (st_bi, _, bi) = get_json_with_headers(
        &app,
        "/v1/projects/demo/vectors/map?scope=bi&projection=umap&dims=2&include_edges=true&include_both=true",
    )
    .await;
    assert_eq!(st_bi, StatusCode::OK);
    let bi_pts = bi["points"].as_array().expect("bi points");
    assert!(
        bi_pts.iter().any(|p| p["is_doc"] == true),
        "notes docs attendues"
    );
    assert!(
        bi_pts.iter().any(|p| p["is_doc"] == false),
        "symboles code attendus"
    );

    // 3. Télescope Sémantique en direct (Live Query Beacon)
    let (st_beacon, beacon) = post_json(
        &app,
        "/v1/projects/demo/vectors/beacon",
        json!({
            "query": "dispatch event envelope pipeline",
            "scope": "bi",
            "projection": "umap",
            "dims": 3,
            "limit": 6
        }),
    )
    .await;
    assert_eq!(st_beacon, StatusCode::OK);
    assert_eq!(beacon["pca_pos"].as_array().expect("pca_pos").len(), 3);
    assert_eq!(beacon["umap_pos"].as_array().expect("umap_pos").len(), 3);
    assert!(beacon["coherence"].as_f64().unwrap_or(0.0) > 0.0);
    assert!(!beacon["code_hits"]
        .as_array()
        .expect("code_hits")
        .is_empty());
    assert!(!beacon["doc_hits"].as_array().expect("doc_hits").is_empty());

    // 4. Radar Code <-> Doc en mode Qdrant Bi-Espace
    let (st_drift, _, drift) =
        get_json_with_headers(&app, "/v1/projects/demo/graph/semantic-drift").await;
    assert_eq!(st_drift, StatusCode::OK);
    assert_eq!(drift["source"], "qdrant_bi_space");
    assert!(!drift["twins"].as_array().expect("twins").is_empty());
}

#[tokio::test]
async fn advisor_enriches_communities_and_uses_sqlite_cache() {
    let (chat_addr, calls) = spawn_mock_chat_server().await.expect("chat");
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let vault_dir = tmp.path().join("vault");
    let (repo_sdk, repo_edge) = seed_two_repos(tmp.path()).expect("repos");
    seed_vault(&vault_dir).expect("vault");

    let inf = format!(
        "version: 1\ninference:\n  advisor:\n    preset: lmstudio\n    protocol: openai_compat\n    base_url: \"http://{chat_addr}/v1\"\n    model: \"architect-mock\"\n  code_embeddings:\n    preset: off\n  docs_embeddings:\n    preset: off\n"
    );
    write_demo_pack_v14(&packs_dir, &inf).expect("pack");

    let db = Database::open(&db_path).expect("db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("packs"));
    db.sync_projects(&packs).expect("sync");
    let cfg = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path,
        packs_dir,
        work_dir: tmp.path().join("work"),
        qdrant_url: "http://127.0.0.1:1".to_string(),
        llm_mode: "lmstudio".to_string(),
        oidc: OidcConfig::default(),
    });
    let state = AppState::new(cfg, db, packs).expect("state");
    let actor = ActorContext::human("thibaut");

    state
        .codegraph
        .reindex_directory(&actor, "demo", "core-sdk", &repo_sdk, Some("r1".into()))
        .expect("sdk");
    state
        .codegraph
        .reindex_directory(&actor, "demo", "web-edge", &repo_edge, Some("r2".into()))
        .expect("edge");

    let app = router(state);

    let (st1, res1) = post_json(
        &app,
        "/v1/projects/demo/graph/communities/enrich",
        json!({ "scope": "ast" }),
    )
    .await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(res1["advisor_enabled"], true);
    assert!(res1["enriched_count"].as_u64().unwrap_or(0) > 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 2e appel : tout déjà en cache SQLite -> zéro appel LLM supplémentaire !
    let (st2, res2) = post_json(
        &app,
        "/v1/projects/demo/graph/communities/enrich",
        json!({ "scope": "ast" }),
    )
    .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(res2["enriched_count"], 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Le réseau /graph/network expose désormais le llm_label persisté
    let (st_net, _, net) = get_json_with_headers(&app, "/v1/projects/demo/graph/network").await;
    assert_eq!(st_net, StatusCode::OK);
    assert!(
        net["communities"]
            .as_array()
            .expect("communities")
            .iter()
            .any(|c| c["llm_label"]
                .as_str()
                .is_some_and(|s| s.starts_with("Territoire Architecte #"))),
        "llm_label doit être restitué dans /graph/network"
    );
}

#[tokio::test]
async fn v14_endpoints_enforce_oidc_and_declare_openapi_and_offline_assets() {
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let vault_dir = packs_dir.join("demo/vault");
    std::fs::create_dir_all(&vault_dir).expect("vault dir");
    let inf = "version: 1\ninference:\n  code_embeddings:\n    preset: off\n";
    write_demo_pack_v14(&packs_dir, inf).expect("pack");

    // 1. Garde OIDC 401 sur les nouvelles routes V1.4
    let db_sec = Database::open(&db_path).expect("db");
    let packs_sec = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("packs"));
    db_sec.sync_projects(&packs_sec).expect("sync");
    let oidc_cfg = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path: db_path.clone(),
        packs_dir: packs_dir.clone(),
        work_dir: tmp.path().join("work"),
        qdrant_url: "http://127.0.0.1:1".to_string(),
        llm_mode: "off".to_string(),
        oidc: OidcConfig {
            enabled: true,
            issuer_url: Some("https://idp.example.invalid".to_string()),
            jwks_url: Some("https://idp.example.invalid/jwks".to_string()),
            ..Default::default()
        },
    });
    let app_sec = router(AppState::new(oidc_cfg, db_sec, packs_sec).expect("state"));

    for (method, uri) in [
        (Method::GET, "/v1/projects/demo/graph/blast-radius?target=x"),
        (Method::GET, "/v1/projects/demo/graph/semantic-drift"),
        (Method::POST, "/v1/projects/demo/graph/communities/enrich"),
        (Method::POST, "/v1/projects/demo/vectors/beacon"),
    ] {
        let mut req = Request::builder().method(method).uri(uri);
        if uri.ends_with("beacon") || uri.ends_with("enrich") {
            req = req.header("content-type", HeaderValue::from_static("application/json"));
        }
        let body = if uri.ends_with("beacon") {
            Body::from(r#"{"query":"test"}"#)
        } else if uri.ends_with("enrich") {
            Body::from(r#"{"scope":"ast"}"#)
        } else {
            Body::empty()
        };
        let resp = app_sec
            .clone()
            .oneshot(req.body(body).expect("req"))
            .await
            .expect("resp");
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "{uri} doit exiger OIDC"
        );
    }

    // 2. OpenAPI 3.1 + Assets ES modules hors-ligne sans CDN
    let db = Database::open(&db_path).expect("db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("packs"));
    let cfg = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path,
        packs_dir,
        work_dir: tmp.path().join("work"),
        qdrant_url: "http://127.0.0.1:1".to_string(),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });
    let app = router(AppState::new(cfg, db, packs).expect("state"));

    let (st_oa, _, oa) = get_json_with_headers(&app, "/openapi.json").await;
    assert_eq!(st_oa, StatusCode::OK);
    let paths = oa["paths"].as_object().expect("openapi paths");
    for expected in [
        "/v1/projects/{project_id}/graph/network",
        "/v1/projects/{project_id}/graph/blast-radius",
        "/v1/projects/{project_id}/graph/semantic-drift",
        "/v1/projects/{project_id}/graph/communities/enrich",
        "/v1/projects/{project_id}/vectors/map",
        "/v1/projects/{project_id}/vectors/beacon",
    ] {
        assert!(
            paths.contains_key(expected),
            "OpenAPI doit déclarer {expected}"
        );
    }

    for (path, needle) in [
        ("/", "gxOverlayCanvas"),
        ("/", "vmOverlayCanvas"),
        ("/", "gxLensBar"),
        ("/", "vmScopeBi"),
        ("/", "vmProjUmap"),
        ("/assets/math-viz.js", "computeSmoothHull"),
        ("/assets/render-engine.js", "UnifiedVizRenderer"),
        ("/assets/graph-explorer.js", "ObsidianGraphExplorer"),
        ("/assets/vector-map.js", "VectorMapExplorer"),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(path)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(resp.status(), StatusCode::OK, "{path} doit répondre 200");
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(needle), "{path} doit contenir {needle}");
        for forbidden in ["cdn.", "unpkg.com", "jsdelivr.net", "cdnjs.cloudflare.com"] {
            assert!(
                !text.contains(forbidden),
                "{path} ne doit contenir aucun CDN ({forbidden})"
            );
        }
    }
}

/// Test d'échelle reproductible (30 000 vecteurs × 4096 dims + 30 000 nœuds / 270 000 arêtes AST).
/// Lancé explicitement via `cargo test --release --test lot12_v1_4_visualizer scale_benchmark_30k_4096d_270k_edges -- --ignored --nocapture`.
#[test]
#[ignore]
fn scale_benchmark_30k_4096d_270k_edges() {
    use std::time::Instant;
    use trimtab::codegraph::community::{compute_graph_metrics, detect_louvain_communities};
    use trimtab::codegraph::manifold::{build_cosine_knn, fit_umap_2d_3d};
    use trimtab::codegraph::pca::{fit_spectral_manifold_pca, QuantizedUnitVectors};
    use trimtab::codegraph::viz_cache::{
        load_analytics_from_db, load_manifold_from_db, store_analytics_in_db, store_manifold_in_db,
        CachedCommunityInfo, CachedGraphAnalytics, CachedManifold, CachedVectorPoint,
        GraphCommunityMeta, NodeAnalytics,
    };

    const N_VECS: usize = 30_000;
    const DIM: usize = 4096;
    const N_NODES: usize = 30_000;
    const N_EDGES: usize = 270_000;

    // 1. Jeu AST synthétique multi-communautés : 30 000 nœuds / 270 000 arêtes
    let mut directed = Vec::with_capacity(N_EDGES);
    let mut undirected = Vec::with_capacity(N_EDGES);
    let mut state_rng: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_u64 = || {
        state_rng ^= state_rng << 13;
        state_rng ^= state_rng >> 7;
        state_rng ^= state_rng << 17;
        state_rng
    };
    for idx in 0..N_EDGES {
        let u = idx % N_NODES;
        let cluster = u / 1500;
        let intra = (next_u64() % 10) != 0;
        let v = if intra {
            let base = cluster * 1500;
            base + ((next_u64() as usize) % 1500)
        } else {
            (next_u64() as usize) % N_NODES
        };
        let target = if v == u { (u + 1) % N_NODES } else { v };
        directed.push((u, target));
        undirected.push((u, target, if intra { 1.0 } else { 0.35 }));
    }

    let t_ast = Instant::now();
    let louv_ast = detect_louvain_communities(N_NODES, &undirected, 24);
    let metrics = compute_graph_metrics(N_NODES, &directed);
    let ms_ast_compute = t_ast.elapsed().as_millis();
    assert!(louv_ast.community_count >= 4);
    assert_eq!(metrics.pagerank.len(), N_NODES);

    // Cache SQLite TTV4 analytique graphe AST 30k nœuds
    let tmp = tempdir().expect("tempdir");
    let packs_dir = tmp.path().join("packs");
    let vault_dir = packs_dir.join("demo/vault");
    std::fs::create_dir_all(&vault_dir).expect("vault dir");
    write_demo_pack_v14(
        &packs_dir,
        "version: 1\ninference:\n  code_embeddings:\n    preset: off\n",
    )
    .expect("pack");
    let db = Database::open(&tmp.path().join("scale.db")).expect("db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("packs"));
    db.sync_projects(&packs).expect("sync");
    let mut by_symbol = std::collections::HashMap::with_capacity(N_NODES);
    for i in 0..N_NODES {
        by_symbol.insert(
            i as i64 + 1,
            NodeAnalytics {
                symbol_id: i as i64 + 1,
                community_id: louv_ast.assignments[i] as u32,
                pagerank: metrics.pagerank[i] as f32,
                fan_in: metrics.fan_in[i] as u32,
                fan_out: metrics.fan_out[i] as u32,
                bridge_score: 0,
                island_id: metrics.island_id[i] as u32,
                island_size: metrics.island_size[i] as u32,
                doc_covered: false,
                test_covered: false,
            },
        );
    }
    let analytics = CachedGraphAnalytics {
        project_id: "demo".to_string(),
        revision: "ast:rev".to_string(),
        modularity: louv_ast.modularity,
        by_symbol,
        communities: (0..louv_ast.community_count)
            .map(|id| GraphCommunityMeta {
                id,
                size: 1500,
                auto_label: format!("Comm {id}"),
                llm_label: None,
                llm_summary: None,
                keywords: vec!["core".to_string()],
            })
            .collect(),
        bridges: Vec::new(),
        cross_edges: Vec::new(),
    };
    store_analytics_in_db(&db, "scale-ast", &analytics).expect("store ast");
    let t_ast_warm = Instant::now();
    let loaded_ast = load_analytics_from_db(&db, "scale-ast")
        .expect("load ast")
        .expect("hit");
    let ms_ast_warm = t_ast_warm.elapsed().as_millis();
    assert_eq!(loaded_ast.by_symbol.len(), N_NODES);
    assert!(
        ms_ast_warm < 500,
        "chargement chaud AST 30k nœuds doit rester < 500 ms (mesuré: {ms_ast_warm} ms)"
    );

    // 2. Jeu vectoriel quantifié i8 : 30 000 vecteurs × 4096 dimensions (20 clusters cosinus)
    let mut qvecs = QuantizedUnitVectors::new(DIM, N_VECS);
    let mut row = vec![0.0_f32; DIM];
    for i in 0..N_VECS {
        let cluster = i % 20;
        row.fill(0.01);
        let band = cluster * 180;
        for j in 0..180 {
            row[(band + j) % DIM] = 1.0 + (((i + j) % 5) as f32) * 0.05;
        }
        qvecs.push_f32(&row);
    }

    let t_pca = Instant::now();
    let spec = fit_spectral_manifold_pca(&qvecs, 48);
    let ms_pca = t_pca.elapsed().as_millis();
    assert_eq!(spec.coords_3d.len(), N_VECS);

    let t_knn = Instant::now();
    let knn = build_cosine_knn(&qvecs, &spec.subspace_z, spec.subspace_dim, 12);
    let ms_knn = t_knn.elapsed().as_millis();
    assert_eq!(knn.len(), N_VECS);

    let t_umap = Instant::now();
    let umap = fit_umap_2d_3d(&knn, &spec.coords_3d, 42);
    let ms_umap = t_umap.elapsed().as_millis();
    assert_eq!(umap.coords_3d.len(), N_VECS);

    let knn_edges: Vec<(usize, usize, f64)> = umap
        .fuzzy_edges
        .iter()
        .take(45_000)
        .map(|e| (e.u, e.v, e.weight))
        .collect();
    let louv_vec = detect_louvain_communities(N_VECS, &knn_edges, 24);
    assert!(louv_vec.community_count >= 4);

    let cached_points: Vec<CachedVectorPoint> = (0..N_VECS)
        .map(|i| CachedVectorPoint {
            id: format!("p-{i}"),
            label: format!("sym_{i}"),
            group: format!("repo_{}", i % 12),
            repo_id: Some(format!("repo_{}", i % 12)),
            vault_id: None,
            file_path: format!("src/f_{}.rs", i % 200),
            language: Some("rust".to_string()),
            kind: Some("function".to_string()),
            start_line: Some((i % 500) as i64),
            symbol_id: Some(i as i64 + 1),
            is_doc: false,
            pca: [
                spec.coords_3d[i][0] as f32,
                spec.coords_3d[i][1] as f32,
                spec.coords_3d[i][2] as f32,
            ],
            umap: [
                umap.coords_3d[i][0] as f32,
                umap.coords_3d[i][1] as f32,
                umap.coords_3d[i][2] as f32,
            ],
            community_id: louv_vec.assignments[i] as u32,
            degree_knn: 12,
            twin_score: 0.0,
        })
        .collect();

    let manifold = CachedManifold {
        project_id: "demo".to_string(),
        scope: "code".to_string(),
        collection: "scale_col".to_string(),
        model: "scale_model".to_string(),
        model_fingerprint: "fp".to_string(),
        revision: "vec:rev".to_string(),
        dimensions: DIM,
        explained_variance: spec.basis.explained_variance,
        basis: spec.basis,
        points: cached_points,
        communities: (0..louv_vec.community_count)
            .map(|id| CachedCommunityInfo {
                id,
                size: 1500,
                auto_label: format!("Territoire {id}"),
                llm_label: None,
                llm_summary: None,
                keywords: vec!["cluster".to_string()],
                centroid_pca: [0.0; 3],
                centroid_umap: [0.0; 3],
            })
            .collect(),
        knn_edges: umap
            .fuzzy_edges
            .iter()
            .take(45_000)
            .map(|e| (e.u as u32, e.v as u32, e.cosine_sim))
            .collect(),
        bi_links: Vec::new(),
        undocumented_count: 0,
        orphan_doc_count: 0,
    };
    store_manifold_in_db(&db, "scale-vec", &manifold).expect("store vec");
    let t_vec_warm = Instant::now();
    let loaded_vec = load_manifold_from_db(&db, "scale-vec")
        .expect("load vec")
        .expect("hit");
    let ms_vec_warm = t_vec_warm.elapsed().as_millis();
    assert_eq!(loaded_vec.points.len(), N_VECS);
    assert!(
        ms_vec_warm < 500,
        "chargement chaud Manifold 30k × 4096d doit rester < 500 ms (mesuré: {ms_vec_warm} ms)"
    );

    println!(
        "SCALE_BENCH_30K: ast_compute={}ms ast_warm={}ms pca_30k_4096d={}ms ivf_knn={}ms umap_2d_3d={}ms vec_warm={}ms",
        ms_ast_compute, ms_ast_warm, ms_pca, ms_knn, ms_umap, ms_vec_warm
    );
}
