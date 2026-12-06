//! Tests d'intégration V1.2.1 — Gestionnaire natif du cycle de vie des modèles locaux
//! (LM Studio REST API v1 & Ollama, verrou async anti-concurrence, `auto_manage_models`,
//! `exclusive_vram`, API Admin `/inference/models` + `/inference/sync` et `trimtab doctor`).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{Method, Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::net::TcpListener;
use tower::ServiceExt;

use trimtab::api::{router, AppState};
use trimtab::cli::doctor::{run_doctor, CheckStatus, DoctorArgs};
use trimtab::config::AppConfig;
use trimtab::inference::{
    ChatClient, ChatProvider, ChatRequest, EmbeddingClient, EmbeddingProvider, InferenceError,
};
use trimtab::pack::{InferenceSpec, PackRegistry};
use trimtab::security::OidcConfig;
use trimtab::storage::Database;

// ============================================================================
// Mock LM Studio REST API v1 + OpenAI-compat (/v1/embeddings, /v1/chat/completions)
// ============================================================================

#[derive(Default)]
struct MockLmStudioState {
    installed: Vec<(String, String)>, // (key, type)
    loaded: Vec<(String, String)>,    // (instance_id, model_key)
    unload_calls: Vec<String>,
    load_calls: Vec<Value>,
    list_calls: usize,
}

async fn spawn_mock_lmstudio(
    installed: Vec<(&str, &str)>,
    initial_loaded: Vec<(&str, &str)>,
) -> (SocketAddr, Arc<Mutex<MockLmStudioState>>) {
    let st = Arc::new(Mutex::new(MockLmStudioState {
        installed: installed
            .into_iter()
            .map(|(k, t)| (k.to_string(), t.to_string()))
            .collect(),
        loaded: initial_loaded
            .into_iter()
            .map(|(i, m)| (i.to_string(), m.to_string()))
            .collect(),
        ..MockLmStudioState::default()
    }));

    let app = Router::new()
        .route(
            "/api/v1/models",
            get(|State(st): State<Arc<Mutex<MockLmStudioState>>>| async move {
                let mut g = st.lock().expect("lock");
                g.list_calls += 1;
                let models: Vec<Value> = g
                    .installed
                    .iter()
                    .map(|(key, mtype)| {
                        let insts: Vec<Value> = g
                            .loaded
                            .iter()
                            .filter(|(_, mk)| mk == key)
                            .map(|(iid, _)| json!({ "id": iid, "config": { "context_length": 4096 } }))
                            .collect();
                        json!({
                            "type": mtype,
                            "key": key,
                            "display_name": key,
                            "max_context_length": 32768,
                            "loaded_instances": insts
                        })
                    })
                    .collect();
                Json(json!({ "models": models }))
            }),
        )
        .route(
            "/api/v1/models/unload",
            post(
                |State(st): State<Arc<Mutex<MockLmStudioState>>>, Json(body): Json<Value>| async move {
                    let iid = body
                        .get("instance_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let mut g = st.lock().expect("lock");
                    g.unload_calls.push(iid.clone());
                    g.loaded.retain(|(id, _)| id != &iid);
                    Json(json!({ "unloaded": iid }))
                },
            ),
        )
        .route(
            "/api/v1/models/load",
            post(
                |State(st): State<Arc<Mutex<MockLmStudioState>>>, Json(body): Json<Value>| async move {
                    // Simule une latence de chargement disque -> VRAM pour tester la sérialisation par verrou async
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    let model = body
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let mut g = st.lock().expect("lock");
                    g.load_calls.push(body);
                    let iid = format!("{model}:inst");
                    if !g.loaded.iter().any(|(_, m)| m == &model) {
                        g.loaded.push((iid.clone(), model));
                    }
                    Json(json!({ "instance_id": iid, "status": "loaded" }))
                },
            ),
        )
        .route(
            "/v1/embeddings",
            post(|Json(body): Json<Value>| async move {
                let n = body
                    .get("input")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(1);
                let data: Vec<Value> = (0..n)
                    .map(|i| json!({ "index": i, "embedding": [0.1f32, 0.2, 0.3, 0.4] }))
                    .collect();
                Json(json!({ "data": data }))
            }),
        )
        .route(
            "/v1/chat/completions",
            post(|| async {
                Json(json!({
                    "choices": [{ "message": { "content": "Réponse OK après switch VRAM." } }],
                    "usage": { "prompt_tokens": 12, "completion_tokens": 8 }
                }))
            }),
        )
        .with_state(Arc::clone(&st));

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind lms");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, st)
}

// ============================================================================
// Mock Ollama (/api/tags, /api/ps, /api/generate, /api/embed)
// ============================================================================

#[derive(Default)]
struct MockOllamaState {
    installed: Vec<String>,
    loaded: Vec<String>,
    unloaded_calls: Vec<String>,
    warmup_calls: Vec<String>,
}

async fn spawn_mock_ollama(
    installed: Vec<&str>,
    initial_loaded: Vec<&str>,
) -> (SocketAddr, Arc<Mutex<MockOllamaState>>) {
    let st = Arc::new(Mutex::new(MockOllamaState {
        installed: installed.into_iter().map(str::to_string).collect(),
        loaded: initial_loaded.into_iter().map(str::to_string).collect(),
        ..MockOllamaState::default()
    }));

    let app = Router::new()
        .route(
            "/api/tags",
            get(|State(st): State<Arc<Mutex<MockOllamaState>>>| async move {
                let g = st.lock().expect("lock");
                let models: Vec<Value> = g
                    .installed
                    .iter()
                    .map(|n| json!({ "name": n, "size": 1024000 }))
                    .collect();
                Json(json!({ "models": models }))
            }),
        )
        .route(
            "/api/ps",
            get(|State(st): State<Arc<Mutex<MockOllamaState>>>| async move {
                let g = st.lock().expect("lock");
                let models: Vec<Value> = g
                    .loaded
                    .iter()
                    .map(|n| json!({ "name": n, "context_length": 4096 }))
                    .collect();
                Json(json!({ "models": models }))
            }),
        )
        .route(
            "/api/generate",
            post(
                |State(st): State<Arc<Mutex<MockOllamaState>>>, Json(body): Json<Value>| async move {
                    let model = body
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let keep_alive = body.get("keep_alive").and_then(Value::as_i64);
                    let mut g = st.lock().expect("lock");
                    if keep_alive == Some(0) {
                        g.unloaded_calls.push(model.clone());
                        g.loaded.retain(|m| m != &model);
                    } else {
                        g.warmup_calls.push(model.clone());
                        if !g.loaded.contains(&model) {
                            g.loaded.push(model);
                        }
                    }
                    Json(json!({ "response": "", "done": true }))
                },
            ),
        )
        .route(
            "/api/embed",
            post(
                |State(st): State<Arc<Mutex<MockOllamaState>>>, Json(body): Json<Value>| async move {
                    let model = body
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let keep_alive = body.get("keep_alive").and_then(Value::as_i64);
                    let mut g = st.lock().expect("lock");
                    if keep_alive == Some(0) {
                        g.unloaded_calls.push(model.clone());
                        g.loaded.retain(|m| m != &model);
                        return Json(json!({ "embeddings": [] }));
                    }
                    if body.get("input").and_then(Value::as_str) == Some("warmup") {
                        g.warmup_calls.push(model.clone());
                        if !g.loaded.contains(&model) {
                            g.loaded.push(model);
                        }
                    }
                    let count = body
                        .get("input")
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(1);
                    let embs: Vec<Vec<f32>> = (0..count).map(|_| vec![0.5f32; 4]).collect();
                    Json(json!({ "embeddings": embs }))
                },
            ),
        )
        .with_state(Arc::clone(&st));

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind oll");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, st)
}

#[tokio::test]
async fn lmstudio_auto_manage_exclusive_vram_concurrency_and_opt_in() {
    let (addr, st) = spawn_mock_lmstudio(
        vec![
            ("nomic-embed-code", "embedding"),
            ("qwen2.5-coder-14b", "llm"),
            ("stale-old-llm", "llm"),
        ],
        vec![("stale-old-llm:1", "stale-old-llm")],
    )
    .await;

    // 1. Opt-in strict : avec auto_manage_models: false (défaut), aucun appel /api/v1/models
    let yaml_opt_out = format!(
        r#"version: 1
inference:
  code_embeddings:
    preset: lmstudio
    base_url: "http://{addr}/v1"
    model: "nomic-embed-code"
"#
    );
    let spec_out = InferenceSpec::parse_str(&yaml_opt_out, Path::new("inference.yaml")).expect("p");
    assert!(!spec_out.code_embeddings.auto_manage_models);
    assert!(!spec_out.code_embeddings.exclusive_vram);
    let client_out = EmbeddingClient::from_profile(spec_out.code_embeddings).expect("client");
    let vecs = client_out
        .embed_batch(&["hello".to_string()])
        .await
        .expect("embed");
    assert_eq!(vecs.len(), 1);
    assert_eq!(st.lock().expect("lock").list_calls, 0);

    // 2. Avec auto_manage_models: true + exclusive_vram: true + context_length + flash_attention
    let yaml_managed = format!(
        r#"version: 1
inference:
  code_embeddings:
    preset: lmstudio
    base_url: "http://{addr}/v1"
    model: "nomic-embed-code"
    auto_manage_models: true
    exclusive_vram: true
    context_length: 8192
    flash_attention: true
  advisor:
    preset: lmstudio
    base_url: "http://{addr}/v1"
    model: "qwen2.5-coder-14b"
    auto_manage_models: true
    exclusive_vram: true
    context_length: 16384
"#
    );
    let spec = InferenceSpec::parse_str(&yaml_managed, Path::new("inference.yaml")).expect("parse");
    let emb_c1 = EmbeddingClient::from_profile(spec.code_embeddings.clone()).expect("c1");
    let emb_c2 = EmbeddingClient::from_profile(spec.code_embeddings.clone()).expect("c2");

    // Appels concurrents sur le même endpoint : le verrou async empêche le double chargement !
    let t1 = ["chunk 1".to_string()];
    let t2 = ["chunk 2".to_string()];
    let (r1, r2) = tokio::join!(emb_c1.embed_batch(&t1), emb_c2.embed_batch(&t2));
    assert!(r1.is_ok());
    assert!(r2.is_ok());
    {
        let g = st.lock().expect("lock");
        assert_eq!(g.unload_calls, vec!["stale-old-llm:1".to_string()]);
        assert_eq!(
            g.load_calls.len(),
            1,
            "le verrou async doit empêcher deux chargements concurrents : {:?}",
            g.load_calls
        );
        assert_eq!(g.load_calls[0]["model"], "nomic-embed-code");
        assert_eq!(g.load_calls[0]["context_length"], 8192);
        assert_eq!(g.load_calls[0]["flash_attention"], true);
    }

    // 3. Switch VRAM vers le Conseiller : décharge nomic-embed-code:inst et charge qwen2.5-coder-14b
    let chat = ChatClient::from_profile(spec.advisor).expect("chat");
    let resp = chat
        .complete(&ChatRequest {
            system_prompt: "sys".to_string(),
            user_prompt: "ping".to_string(),
        })
        .await
        .expect("complete");
    assert!(resp.content.contains("OK"));
    {
        let g = st.lock().expect("lock");
        assert!(g
            .unload_calls
            .contains(&"nomic-embed-code:inst".to_string()));
        assert_eq!(g.load_calls.len(), 2);
        assert_eq!(g.load_calls[1]["model"], "qwen2.5-coder-14b");
        assert_eq!(g.load_calls[1]["context_length"], 16384);
    }

    // 4. Modèle non installé -> erreur explicite ModelNotInstalled
    let yaml_missing = format!(
        r#"version: 1
inference:
  advisor:
    preset: lmstudio
    base_url: "http://{addr}/v1"
    model: "modele-fantome-99b"
    auto_manage_models: true
"#
    );
    let spec_miss =
        InferenceSpec::parse_str(&yaml_missing, Path::new("inference.yaml")).expect("p");
    let chat_miss = ChatClient::from_profile(spec_miss.advisor).expect("chat");
    let err = chat_miss
        .complete(&ChatRequest {
            system_prompt: "s".to_string(),
            user_prompt: "u".to_string(),
        })
        .await
        .expect_err("must fail on missing model");
    assert!(matches!(err, InferenceError::ModelNotInstalled { .. }));
    assert!(err.to_string().contains("nomic-embed-code"));
}

#[tokio::test]
async fn ollama_auto_manage_unloads_with_keep_alive_zero_and_warms_target() {
    let (addr, st) = spawn_mock_ollama(
        vec!["nomic-embed-text:latest", "qwen2.5-coder:14b"],
        vec!["qwen2.5-coder:14b"],
    )
    .await;

    let yaml = format!(
        r#"version: 1
inference:
  code_embeddings:
    preset: ollama
    base_url: "http://{addr}"
    model: "nomic-embed-text"
    auto_manage_models: true
    exclusive_vram: true
    context_length: 4096
"#
    );
    let spec = InferenceSpec::parse_str(&yaml, Path::new("inference.yaml")).expect("parse");
    let emb = EmbeddingClient::from_profile(spec.code_embeddings).expect("client");
    let vecs = emb.embed_batch(&["test".to_string()]).await.expect("embed");
    assert_eq!(vecs.len(), 1);

    let g = st.lock().expect("lock");
    assert_eq!(g.unloaded_calls, vec!["qwen2.5-coder:14b".to_string()]);
    assert_eq!(g.warmup_calls, vec!["nomic-embed-text:latest".to_string()]);
}

#[tokio::test]
async fn admin_inference_endpoints_and_doctor_verify_models_and_vram_conflicts() {
    let (lms_addr, _st) = spawn_mock_lmstudio(
        vec![
            ("nomic-embed-code", "embedding"),
            ("qwen2.5-coder-14b", "llm"),
        ],
        vec![("qwen2.5-coder-14b:1", "qwen2.5-coder-14b")],
    )
    .await;

    let tmp = tempdir().expect("tempdir");
    let packs_dir = tmp.path().join("packs");
    let proj_dir = packs_dir.join("vram-demo");
    std::fs::create_dir_all(&proj_dir).expect("mkdir");
    std::fs::write(
        proj_dir.join("pack.yaml"),
        "version: 1\nid: vram-v1\nproject_id: vram-demo\nname: VRAM\nfiles:\n  inference: inference.yaml\n",
    )
    .expect("pack");
    std::fs::write(
        proj_dir.join("inference.yaml"),
        format!(
            r#"version: 1
inference:
  code_embeddings:
    preset: lmstudio
    base_url: "http://{lms_addr}/v1"
    model: "nomic-embed-code"
    auto_manage_models: true
    exclusive_vram: false
  advisor:
    preset: lmstudio
    base_url: "http://{lms_addr}/v1"
    model: "qwen2.5-coder-14b"
"#
        ),
    )
    .expect("inf");

    let db_path = tmp.path().join("data/trimtab.db");
    let db = Database::open(&db_path).expect("db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("load"));
    db.sync_projects(&packs).expect("sync");

    let cfg = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        db_path: db_path.clone(),
        packs_dir: packs_dir.clone(),
        work_dir: tmp.path().join("work"),
        qdrant_url: "http://127.0.0.1:1".to_string(),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });
    let app = router(AppState::new(Arc::clone(&cfg), db, packs).expect("state"));

    // 1. GET /v1/admin/projects/vram-demo/inference/models détecte conflit VRAM sur code_embeddings
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/admin/projects/vram-demo/inference/models")
                .header("x-trimtab-role", "human")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("b").to_bytes();
    let body: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(body["servers"][0]["reachable"], true);
    assert_eq!(
        body["servers"][0]["models"].as_array().map(Vec::len),
        Some(2)
    );
    let emb_role = body["roles"]
        .as_array()
        .expect("roles")
        .iter()
        .find(|r| r["role"] == "code_embeddings")
        .expect("emb role");
    assert_eq!(emb_role["installed"], true);
    assert_eq!(emb_role["loaded"], false);
    assert_eq!(emb_role["vram_conflict"], true);

    // 2. POST /v1/admin/projects/vram-demo/inference/sync refusé à un agent (403, D010)
    let forbidden = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/admin/projects/vram-demo/inference/sync")
                .header("content-type", "application/json")
                .header("x-trimtab-role", "agent")
                .body(Body::from(json!({ "role": "code_embeddings" }).to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // 3. POST /v1/admin/projects/vram-demo/inference/sync réussi par un humain (avec exclusive_vram: true)
    let sync_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/admin/projects/vram-demo/inference/sync")
                .header("content-type", "application/json")
                .header("x-trimtab-role", "human")
                .body(Body::from(
                    json!({ "role": "code_embeddings", "exclusive_vram": true }).to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(sync_resp.status(), StatusCode::OK);
    let sbytes = sync_resp.into_body().collect().await.expect("b").to_bytes();
    let sbody: Value = serde_json::from_slice(&sbytes).expect("json");
    assert_eq!(sbody["synced"], true);
    assert_eq!(sbody["report"]["loaded_now"], true);
    assert_eq!(
        sbody["report"]["unloaded_instances"],
        json!(["qwen2.5-coder-14b:1"])
    );

    // 4. `trimtab doctor` signale un conflit VRAM en Warn (et un modèle absent en Fail)
    let doc1 = run_doctor(
        &cfg,
        &DoctorArgs {
            json: false,
            check_git: None,
            git_url: None,
            git_token_env: None,
        },
    )
    .await;
    let inf_chk1 = doc1
        .checks
        .iter()
        .find(|c| c.name == "inference")
        .expect("inf chk");
    assert_eq!(inf_chk1.status, CheckStatus::Warn);
    assert!(inf_chk1.details.contains("conflit(s) VRAM"));

    // Remplace par un modèle inexistant -> doctor doit signaler Fail
    std::fs::write(
        proj_dir.join("inference.yaml"),
        format!(
            "version: 1\ninference:\n  advisor:\n    preset: lmstudio\n    base_url: \"http://{lms_addr}/v1\"\n    model: \"inexistant-70b\"\n"
        ),
    )
    .expect("write missing");
    let doc2 = run_doctor(
        &cfg,
        &DoctorArgs {
            json: false,
            check_git: None,
            git_url: None,
            git_token_env: None,
        },
    )
    .await;
    let inf_chk2 = doc2
        .checks
        .iter()
        .find(|c| c.name == "inference")
        .expect("inf chk2");
    assert_eq!(inf_chk2.status, CheckStatus::Fail);
    assert!(inf_chk2.details.contains("inexistant-70b"));
}
