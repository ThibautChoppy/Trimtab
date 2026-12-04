use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{Method, Request, StatusCode};
use axum::routing::{post, put};
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::net::TcpListener;
use tower::ServiceExt;

use trimtab::api::{router, AppState};
use trimtab::config::AppConfig;
use trimtab::domain::{ActorContext, CreateTaskCmd, RigourProfile};
use trimtab::pack::PackRegistry;
use trimtab::security::OidcConfig;
use trimtab::storage::Database;

#[derive(Default)]
struct MockQdrantStore {
    collections: BTreeMap<String, usize>,
    points: BTreeMap<String, Vec<Value>>,
    aliases: BTreeMap<String, String>,
}

async fn spawn_mock_embedder() -> Result<SocketAddr, Box<dyn std::error::Error>> {
    let app = Router::new()
        .route("/v1/embeddings", post(mock_openai_embed))
        .route("/api/embed", post(mock_ollama_embed));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(addr)
}

async fn mock_openai_embed(Json(body): Json<Value>) -> Json<Value> {
    let dim = if body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .contains("v2")
    {
        8
    } else {
        4
    };
    let inputs = body
        .get("input")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let data: Vec<Value> = inputs
        .iter()
        .enumerate()
        .map(|(i, _)| {
            json!({
                "index": i,
                "embedding": vec![0.25f32; dim]
            })
        })
        .collect();
    Json(json!({ "data": data }))
}

async fn mock_ollama_embed(Json(body): Json<Value>) -> Json<Value> {
    let dim = if body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .contains("v2")
    {
        8
    } else {
        4
    };
    let inputs = body
        .get("input")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let embeddings: Vec<Vec<f32>> = inputs.iter().map(|_| vec![0.5f32; dim]).collect();
    Json(json!({ "embeddings": embeddings }))
}

async fn spawn_mock_qdrant(
) -> Result<(SocketAddr, Arc<Mutex<MockQdrantStore>>), Box<dyn std::error::Error>> {
    let store = Arc::new(Mutex::new(MockQdrantStore::default()));
    let app = Router::new()
        .route("/collections/{name}", put(qdrant_create_collection))
        .route("/collections/{name}/points", put(qdrant_upsert_points))
        .route("/collections/aliases", post(qdrant_update_aliases))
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
    State(store): State<Arc<Mutex<MockQdrantStore>>>,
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

async fn qdrant_upsert_points(
    State(store): State<Arc<Mutex<MockQdrantStore>>>,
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
    State(store): State<Arc<Mutex<MockQdrantStore>>>,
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

async fn qdrant_search(
    State(store): State<Arc<Mutex<MockQdrantStore>>>,
    AxumPath(name_or_alias): AxumPath<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let limit = body
        .get("limit")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(5);
    let mut results = Vec::new();
    if let Ok(guard) = store.lock() {
        let target = guard
            .aliases
            .get(&name_or_alias)
            .cloned()
            .unwrap_or(name_or_alias);
        if let Some(pts) = guard.points.get(&target) {
            for p in pts.iter().take(limit) {
                results.push(json!({
                    "id": p.get("id").cloned().unwrap_or(Value::Null),
                    "score": 0.94,
                    "payload": p.get("payload").cloned().unwrap_or(Value::Null)
                }));
            }
        }
    }
    Json(json!({ "result": results }))
}

fn write_demo_pack(root: &Path, inference_yaml: &str) -> Result<(), Box<dyn std::error::Error>> {
    let demo_dir = root.join("demo");
    std::fs::create_dir_all(&demo_dir)?;
    let default_proto = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/default/protocols.yaml");
    let default_rules = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/default/rules.yaml");
    std::fs::copy(default_proto, demo_dir.join("protocols.yaml"))?;
    std::fs::copy(default_rules, demo_dir.join("rules.yaml"))?;
    std::fs::write(
        demo_dir.join("pack.yaml"),
        "version: 1\nid: demo-v1\nproject_id: demo\nname: Demo\nfiles:\n  protocols: protocols.yaml\n  rules: rules.yaml\n  inference: inference.yaml\n",
    )?;
    std::fs::write(demo_dir.join("inference.yaml"), inference_yaml)?;
    Ok(())
}

#[tokio::test]
async fn vault_indexing_excludes_archives_and_switches_alias_atomically() {
    let embed_addr = spawn_mock_embedder().await.expect("embedder");
    let (qdrant_addr, qdrant_store) = spawn_mock_qdrant().await.expect("qdrant");

    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let vault_dir = tmp.path().join("vault");

    // Mini vault Obsidian avec dossiers exclus D004
    std::fs::create_dir_all(vault_dir.join("04-Decisions")).expect("mkdir");
    std::fs::create_dir_all(vault_dir.join("90-Archives")).expect("mkdir");
    std::fs::create_dir_all(vault_dir.join("99-Pieces-jointes")).expect("mkdir");
    std::fs::write(
        vault_dir.join("04-Decisions/Registre.md"),
        "# Registre\n## D006\nInférence multi-providers avec bascule atomique d'alias.\n",
    )
    .expect("write registre");
    std::fs::write(
        vault_dir.join("90-Archives/obsolete.md"),
        "# Archive\nContenu obsolète qui ne doit jamais être indexé.\n",
    )
    .expect("write archive");
    std::fs::write(
        vault_dir.join("99-Pieces-jointes/ignore.md"),
        "# Pièce jointe\nDoit être ignoré.\n",
    )
    .expect("write pj");

    // 1. Modèle v1 via openai_compat (4D)
    let inf_v1 = format!(
        "version: 1\ninference:\n  code_embeddings:\n    preset: lmstudio\n    protocol: openai_compat\n    base_url: \"http://{embed_addr}/v1\"\n    model: \"embed-v1\"\n    dimensions: 4\n  docs_embeddings:\n    inherit: code_embeddings\n"
    );
    write_demo_pack(&packs_dir, &inf_v1).expect("pack v1");

    let db = Database::open(&db_path).expect("db");
    let packs_v1 = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("load v1"));
    db.sync_projects(&packs_v1).expect("sync");

    let cfg_v1 = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path: db_path.clone(),
        packs_dir: packs_dir.clone(),
        work_dir: tmp.path().join("work"),
        qdrant_url: format!("http://{qdrant_addr}"),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });
    let state_v1 = AppState::new(cfg_v1, db.clone(), packs_v1).expect("state v1");
    let actor = ActorContext::human("thibaut");

    let rep1 = state_v1
        .memory
        .index_vault(&actor, "demo", &vault_dir)
        .await
        .expect("index vault v1");
    assert_eq!(rep1.collection_alias, "trimtab_demo_docs");
    assert_eq!(
        rep1.files_indexed, 1,
        "seul 04-Decisions/Registre.md doit être indexé (D004)"
    );
    assert!(!rep1.model_switched);

    // Vérifie qu'aucun point Qdrant ne provient de 90-Archives ou 99-Pieces-jointes
    {
        let guard = qdrant_store.lock().expect("lock");
        assert_eq!(guard.collections.get(&rep1.active_collection), Some(&4));
        assert_eq!(
            guard.aliases.get("trimtab_demo_docs").map(String::as_str),
            Some(rep1.active_collection.as_str())
        );
        let pts = guard.points.get(&rep1.active_collection).expect("pts");
        assert!(!pts.is_empty());
        assert!(pts.iter().all(|p| {
            let path = p["payload"]["path"].as_str().unwrap_or("");
            !path.starts_with("90-Archives") && !path.starts_with("99-Pieces-jointes")
        }));
    }

    // 2. Changement de modèle -> ollama (embed-v2, 8D) : nouvelle collection + bascule atomique d'alias (D006)
    let inf_v2 = format!(
        "version: 1\ninference:\n  code_embeddings:\n    preset: ollama\n    protocol: ollama\n    base_url: \"http://{embed_addr}\"\n    model: \"embed-v2\"\n    dimensions: 8\n  docs_embeddings:\n    inherit: code_embeddings\n"
    );
    write_demo_pack(&packs_dir, &inf_v2).expect("pack v2");
    let packs_v2 = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("load v2"));
    db.sync_projects(&packs_v2).expect("sync v2");

    let cfg_v2 = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path,
        packs_dir,
        work_dir: tmp.path().join("work"),
        qdrant_url: format!("http://{qdrant_addr}"),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });
    let state_v2 = AppState::new(cfg_v2, db, packs_v2).expect("state v2");

    let rep2 = state_v2
        .memory
        .index_vault(&actor, "demo", &vault_dir)
        .await
        .expect("index vault v2");
    assert!(rep2.model_switched);
    assert_ne!(rep2.active_collection, rep1.active_collection);

    {
        let guard = qdrant_store.lock().expect("lock");
        assert_eq!(guard.collections.get(&rep2.active_collection), Some(&8));
        assert_eq!(
            guard.aliases.get("trimtab_demo_docs").map(String::as_str),
            Some(rep2.active_collection.as_str())
        );
    }
}

#[tokio::test]
async fn code_vector_sync_hybrid_search_and_jit_enrichment() {
    let embed_addr = spawn_mock_embedder().await.expect("embedder");
    let (qdrant_addr, _store) = spawn_mock_qdrant().await.expect("qdrant");

    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let vault_dir = tmp.path().join("vault");
    let repo_dir = tmp.path().join("repo");

    std::fs::create_dir_all(vault_dir.join("04-Decisions")).expect("mkdir");
    std::fs::write(
        vault_dir.join("04-Decisions/Registre.md"),
        "## D007\nTrimtab gère intégralement le graphe de code.\n",
    )
    .expect("write");

    std::fs::create_dir_all(repo_dir.join("src")).expect("mkdir");
    std::fs::create_dir_all(repo_dir.join("tests")).expect("mkdir");
    std::fs::write(
        repo_dir.join("src/engine.rs"),
        "/// Évalue les portes\npub fn check_gates() -> bool { true }\n",
    )
    .expect("write rs");
    std::fs::write(
        repo_dir.join("tests/engine_test.rs"),
        "#[test]\nfn test_check_gates() { let ok = check_gates(); assert!(ok); }\n",
    )
    .expect("write test");

    let inf = format!(
        "version: 1\ninference:\n  code_embeddings:\n    preset: lmstudio\n    protocol: openai_compat\n    base_url: \"http://{embed_addr}/v1\"\n    model: \"embed-v1\"\n    dimensions: 4\n  docs_embeddings:\n    inherit: code_embeddings\n"
    );
    write_demo_pack(&packs_dir, &inf).expect("write pack");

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
        .reindex_directory(&actor, "demo", "core", &repo_dir, None)
        .expect("reindex code");
    let code_sync = state
        .memory
        .sync_code_vectors(&actor, "demo", "core")
        .await
        .expect("sync code vecs");
    assert!(code_sync.symbols_synced >= 2);
    assert_eq!(code_sync.collection_alias, "trimtab_demo_code");

    state
        .memory
        .index_vault(&actor, "demo", &vault_dir)
        .await
        .expect("index vault");

    let task = state
        .engine
        .create_task(
            &actor,
            CreateTaskCmd {
                project_id: "demo".to_string(),
                title: "Améliorer check_gates et le graphe".to_string(),
                description: String::new(),
                profile: RigourProfile::Standard,
                domains: vec!["rust".to_string()],
                parent_task_id: None,
                git_branch: None,
                base_commit: None,
                next_action: None,
            },
        )
        .expect("create task");

    let app = router(state);
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/v1/projects/demo/tasks/{}/context", task.id))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let jit: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(jit["context_bundle"]["source"], "hybrid_qdrant_sqlite");
    assert!(!jit["context_bundle"]["vault_hits"]
        .as_array()
        .expect("vault_hits")
        .is_empty());
    assert!(!jit["context_bundle"]["symbols"]
        .as_array()
        .expect("symbols")
        .is_empty());
    assert!(!jit["context_bundle"]["related_tests"]
        .as_array()
        .expect("related_tests")
        .is_empty());

    // Outil MCP `memory_search`
    let mcp_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 22,
                        "method": "tools/call",
                        "params": {
                            "name": "memory_search",
                            "arguments": { "project_id": "demo", "query": "check_gates", "limit": 5 }
                        }
                    })
                    .to_string(),
                ))
                .expect("mcp req"),
        )
        .await
        .expect("mcp resp");
    assert_eq!(mcp_resp.status(), StatusCode::OK);
    let mbytes = mcp_resp
        .into_body()
        .collect()
        .await
        .expect("mbody")
        .to_bytes();
    let mjson: Value = serde_json::from_slice(&mbytes).expect("mjson");
    assert_eq!(mjson["result"]["isError"], false);
}
