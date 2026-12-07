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
use trimtab::domain::ActorContext;
use trimtab::pack::PackRegistry;
use trimtab::security::OidcConfig;
use trimtab::storage::Database;

#[derive(Default)]
struct MockQdrant {
    collections: BTreeMap<String, usize>,
    points: BTreeMap<String, Vec<Value>>,
    aliases: BTreeMap<String, String>,
}

async fn spawn_mock_embedder() -> Result<SocketAddr, Box<dyn std::error::Error>> {
    let app = Router::new().route("/v1/embeddings", post(mock_varied_embed));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(addr)
}

/// Génère des vecteurs 6D distincts et structurés par texte pour tester la projection PCA 2D.
async fn mock_varied_embed(Json(body): Json<Value>) -> Json<Value> {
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
            let is_ts = txt.contains("typescript") || txt.contains(".ts");
            let is_vault = txt.contains("04-Decisions") || txt.contains("Registre");
            let v0 = if is_ts {
                4.0 + (i as f32) * 0.2
            } else if is_vault {
                -5.0 - (i as f32) * 0.1
            } else {
                -3.0 + (i as f32) * 0.3
            };
            let v1 = ((i as f32) - 2.0) * 1.4;
            let v2 = if txt.contains("hub") || txt.contains("D007") {
                2.5
            } else {
                -0.8
            };
            let v3 = ((i % 3) as f32) * 0.25;
            let v4 = 0.05 * (i as f32);
            let v5 = -0.02 * (i as f32);
            json!({
                "index": i,
                "embedding": [v0, v1, v2, v3, v4, v5]
            })
        })
        .collect();
    Json(json!({ "data": data }))
}

async fn spawn_mock_qdrant(
) -> Result<(SocketAddr, Arc<Mutex<MockQdrant>>), Box<dyn std::error::Error>> {
    let store = Arc::new(Mutex::new(MockQdrant::default()));
    let app = Router::new()
        .route("/collections/{name}", put(qdrant_create_collection))
        .route("/collections/{name}/points", put(qdrant_upsert_points))
        .route("/collections/aliases", post(qdrant_update_aliases))
        .route("/collections/{name}/points/scroll", post(qdrant_scroll))
        .with_state(Arc::clone(&store));

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((addr, store))
}

async fn qdrant_create_collection(
    State(store): State<Arc<Mutex<MockQdrant>>>,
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
    State(store): State<Arc<Mutex<MockQdrant>>>,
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
    State(store): State<Arc<Mutex<MockQdrant>>>,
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

/// Implémente `/points/scroll` avec pagination (max 2 points par page pour forcer le multi-pages) et filtres `must`.
async fn qdrant_scroll(
    State(store): State<Arc<Mutex<MockQdrant>>>,
    AxumPath(name_or_alias): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let limit = body
        .get("limit")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(10)
        .min(2); // Force la pagination côté client Trimtab.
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
        .filter(|pt| {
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
        })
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

fn write_demo_pack(root: &Path, inference_yaml: &str) -> Result<(), Box<dyn std::error::Error>> {
    let demo_dir = root.join("demo");
    std::fs::create_dir_all(&demo_dir)?;
    let default_proto = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/default/protocols.yaml");
    let default_rules = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/default/rules.yaml");
    std::fs::copy(default_proto, demo_dir.join("protocols.yaml"))?;
    std::fs::copy(default_rules, demo_dir.join("rules.yaml"))?;
    std::fs::write(
        demo_dir.join("pack.yaml"),
        "version: 1\nid: demo-v13\nproject_id: demo\nname: Demo V1.3\nfiles:\n  protocols: protocols.yaml\n  rules: rules.yaml\n  inference: inference.yaml\n",
    )?;
    std::fs::write(demo_dir.join("inference.yaml"), inference_yaml)?;
    Ok(())
}

async fn get_json(app: &Router, uri: &str) -> (StatusCode, Value) {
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
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val)
}

#[tokio::test]
async fn graph_network_multi_repo_prioritizes_degree_filters_and_truncates() {
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let repo_alpha = tmp.path().join("repo-alpha");
    let repo_beta = tmp.path().join("repo-beta");

    std::fs::create_dir_all(repo_alpha.join("src")).expect("mkdir alpha");
    std::fs::write(
        repo_alpha.join("src/hub.rs"),
        r#"
pub fn core_hub() -> i32 { leaf_a() + leaf_b() }
pub fn leaf_a() -> i32 { 1 }
pub fn leaf_b() -> i32 { 2 }
pub fn caller_one() -> i32 { core_hub() }
pub fn caller_two() -> i32 { core_hub() }
pub fn isolated_orphan() -> i32 { 42 }
"#,
    )
    .expect("write rust");

    std::fs::create_dir_all(repo_beta.join("src")).expect("mkdir beta");
    std::fs::write(
        repo_beta.join("src/ui.ts"),
        r#"
export function renderGraph(): number { return computeLayout(); }
export function computeLayout(): number { return 7; }
export function lonelyWidget(): number { return 0; }
"#,
    )
    .expect("write ts");

    let inf = "version: 1\ninference:\n  code_embeddings:\n    preset: off\n  docs_embeddings:\n    preset: off\n";
    write_demo_pack(&packs_dir, inf).expect("pack");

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
            "repo-alpha",
            &repo_alpha,
            Some("abc1234567890".to_string()),
        )
        .expect("reindex alpha");
    state
        .codegraph
        .reindex_directory(
            &actor,
            "demo",
            "repo-beta",
            &repo_beta,
            Some("def9876543210".to_string()),
        )
        .expect("reindex beta");

    let app = router(state);

    // 1. Requête complète multi-dépôts
    let (status, full) = get_json(&app, "/v1/projects/demo/graph/network").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(full["project_id"], "demo");
    assert_eq!(full["truncated"], false);
    assert_eq!(full["repos"].as_array().expect("repos").len(), 2);
    assert!(full["languages"]["rust"].as_u64().unwrap_or(0) >= 6);
    assert!(full["languages"]["typescript"].as_u64().unwrap_or(0) >= 3);
    assert_eq!(full["provenance"]["collection_alias"], "trimtab_demo_code");
    assert!(full["provenance"]["total_symbols"].as_u64().unwrap_or(0) >= 9);
    assert!(!full["edges"].as_array().expect("edges").is_empty());

    // Vérifie que `core_hub` a le degré le plus élevé (appelé par 2 + appelle 2 => 4)
    let nodes = full["nodes"].as_array().expect("nodes");
    assert_eq!(nodes[0]["name"], "core_hub");
    assert!(nodes[0]["degree"].as_u64().unwrap_or(0) >= 4);

    // 2. Troncature bornée avec priorisation du degré
    let (status, limited) = get_json(&app, "/v1/projects/demo/graph/network?limit_nodes=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(limited["truncated"], true);
    let lim_nodes = limited["nodes"].as_array().expect("lim nodes");
    assert_eq!(lim_nodes.len(), 2);
    assert_eq!(lim_nodes[0]["name"], "core_hub");

    // 3. Filtres CSV repo_id, language, include_orphans=false et q
    let (status, filtered) = get_json(
        &app,
        "/v1/projects/demo/graph/network?repo_id=repo-alpha&language=rust&include_orphans=false",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let f_nodes = filtered["nodes"].as_array().expect("f_nodes");
    assert!(!f_nodes.is_empty());
    assert!(f_nodes.iter().all(|n| n["repo_id"] == "repo-alpha"));
    assert!(f_nodes
        .iter()
        .all(|n| n["degree"].as_u64().unwrap_or(0) > 0));
    assert!(f_nodes.iter().all(|n| n["name"] != "isolated_orphan"));

    let (status, q_res) = get_json(&app, "/v1/projects/demo/graph/network?q=renderGraph").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(q_res["nodes"].as_array().expect("q nodes").len(), 1);
    assert_eq!(q_res["nodes"][0]["repo_id"], "repo-beta");

    // 4. OpenAPI 3.1 déclare les deux nouvelles routes
    let (status, spec) = get_json(&app, "/openapi.json").await;
    assert_eq!(status, StatusCode::OK);
    assert!(spec["paths"]["/v1/projects/{project_id}/graph/network"]["get"].is_object());
    assert!(spec["paths"]["/v1/projects/{project_id}/vectors/map"]["get"].is_object());
}

#[tokio::test]
async fn vector_map_pca_projects_code_and_docs_deterministically() {
    let embed_addr = spawn_mock_embedder().await.expect("embedder");
    let (qdrant_addr, _store) = spawn_mock_qdrant().await.expect("qdrant");

    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let vault_dir = tmp.path().join("vault");
    let repo_alpha = tmp.path().join("repo-alpha");
    let repo_beta = tmp.path().join("repo-beta");

    std::fs::create_dir_all(vault_dir.join("04-Decisions")).expect("mkdir vault");
    std::fs::write(
        vault_dir.join("04-Decisions/Registre.md"),
        "# Registre\n## D007\nGraphe AST multi-dépôts.\n## D015\nNorme Rust stricte et sobriété.\n",
    )
    .expect("write md");

    std::fs::create_dir_all(repo_alpha.join("src")).expect("mkdir alpha");
    std::fs::write(
        repo_alpha.join("src/hub.rs"),
        "pub fn core_hub() -> i32 { 1 }\npub fn helper_rust() -> i32 { core_hub() }\npub fn extra_rust() -> i32 { 3 }\n",
    )
    .expect("write rs");

    std::fs::create_dir_all(repo_beta.join("src")).expect("mkdir beta");
    std::fs::write(
        repo_beta.join("src/app.ts"),
        "export function drawCanvas(): void {}\nexport function zoomToFit(): void {}\n",
    )
    .expect("write ts");

    let inf = format!(
        "version: 1\ninference:\n  code_embeddings:\n    preset: lmstudio\n    protocol: openai_compat\n    base_url: \"http://{embed_addr}/v1\"\n    model: \"embed-v13\"\n    dimensions: 6\n  docs_embeddings:\n    inherit: code_embeddings\n"
    );
    write_demo_pack(&packs_dir, &inf).expect("pack");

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
        .reindex_directory(&actor, "demo", "repo-alpha", &repo_alpha, None)
        .expect("reindex alpha");
    state
        .codegraph
        .reindex_directory(&actor, "demo", "repo-beta", &repo_beta, None)
        .expect("reindex beta");

    state
        .memory
        .sync_code_vectors(&actor, "demo", "repo-alpha")
        .await
        .expect("sync alpha");
    state
        .memory
        .sync_code_vectors(&actor, "demo", "repo-beta")
        .await
        .expect("sync beta");
    state
        .memory
        .index_vault(&actor, "demo", &vault_dir)
        .await
        .expect("index vault");

    let app = router(state);

    // 1. PCA 2D sur scope=code (multi-pages Qdrant scroll forcé)
    let (status1, map1) = get_json(
        &app,
        "/v1/projects/demo/vectors/map?scope=code&sample_limit=50",
    )
    .await;
    assert_eq!(status1, StatusCode::OK);
    let (status2, map2) = get_json(
        &app,
        "/v1/projects/demo/vectors/map?scope=code&sample_limit=50",
    )
    .await;
    assert_eq!(status2, StatusCode::OK);
    assert_eq!(
        map1, map2,
        "la carte PCA 2D doit être strictement déterministe"
    );

    assert_eq!(map1["scope"], "code");
    assert_eq!(map1["model"], "embed-v13");
    assert_eq!(map1["dimensions"], 6);
    assert_eq!(map1["sample_count"], 5);
    let ev = map1["explained_variance"].as_array().expect("ev");
    assert_eq!(ev.len(), 2);
    let ev0 = ev[0].as_f64().expect("ev0");
    let ev1 = ev[1].as_f64().expect("ev1");
    assert!(ev0 > 0.5 && ev0 <= 1.0);
    assert!(ev1 >= 0.0 && ev0 + ev1 <= 1.001);
    assert_eq!(map1["groups"].as_array().expect("groups").len(), 2);
    let pts = map1["points"].as_array().expect("points");
    assert!(pts.iter().all(|p| p["start_line"].as_i64().is_some()));

    // 2. Filtre par repo_id
    let (status, only_beta) = get_json(
        &app,
        "/v1/projects/demo/vectors/map?scope=code&repo_id=repo-beta",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(only_beta["sample_count"], 2);
    assert!(only_beta["points"]
        .as_array()
        .expect("pts")
        .iter()
        .all(|p| p["repo_id"] == "repo-beta"));

    // 3. PCA 2D sur scope=docs (Vaults Obsidian)
    let (status, docs_map) = get_json(&app, "/v1/projects/demo/vectors/map?scope=docs").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(docs_map["scope"], "docs");
    assert!(docs_map["sample_count"].as_u64().unwrap_or(0) >= 2);
    assert!(docs_map["points"]
        .as_array()
        .expect("doc pts")
        .iter()
        .all(|p| p["vault_id"] == "default"));

    // 4. Scope invalide -> 400
    let (status, err) = get_json(&app, "/v1/projects/demo/vectors/map?scope=invalid").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"], "bad_request");
}

#[tokio::test]
async fn graph_network_and_vector_map_enforce_oidc_when_enabled() {
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let inf = "version: 1\ninference:\n  code_embeddings:\n    preset: off\n";
    write_demo_pack(&packs_dir, inf).expect("pack");

    let db = Database::open(&db_path).expect("db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("packs"));
    db.sync_projects(&packs).expect("sync");

    let oidc = OidcConfig {
        enabled: true,
        issuer_url: Some("https://idp.example.invalid".to_string()),
        jwks_url: Some("https://idp.example.invalid/jwks".to_string()),
        ..Default::default()
    };

    let cfg = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path,
        packs_dir,
        work_dir: tmp.path().join("work"),
        qdrant_url: "http://127.0.0.1:1".to_string(),
        llm_mode: "off".to_string(),
        oidc,
    });
    let state = AppState::new(cfg, db, packs).expect("state");
    let app = router(state);

    let (st1, _) = get_json(&app, "/v1/projects/demo/graph/network").await;
    assert_eq!(st1, StatusCode::UNAUTHORIZED);

    let (st2, _) = get_json(&app, "/v1/projects/demo/vectors/map?scope=code").await;
    assert_eq!(st2, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn embedded_ui_and_visualizer_assets_are_served_offline_without_cdn() {
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("trimtab.db");
    let packs_dir = tmp.path().join("packs");
    let inf = "version: 1\ninference:\n  code_embeddings:\n    preset: off\n";
    write_demo_pack(&packs_dir, inf).expect("pack");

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
    let app = router(state);

    for (path, needle) in [
        ("/", "gxCanvas"),
        ("/", "vmCanvas"),
        ("/assets/graph-explorer.js", "TrimtabGraphExplorer"),
        ("/assets/vector-map.js", "TrimtabVectorMap"),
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
        assert_eq!(resp.status(), StatusCode::OK, "asset {path} manquant");
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(needle), "{path} doit contenir {needle}");
        for forbidden in ["cdn.", "unpkg.com", "jsdelivr.net", "cdnjs.cloudflare.com"] {
            assert!(
                !text.contains(forbidden),
                "{path} ne doit contenir aucun CDN externe ({forbidden})"
            );
        }
    }
}
