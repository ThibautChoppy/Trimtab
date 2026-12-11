use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::net::TcpListener;
use tower::ServiceExt;

use trimtab::api::{router, AppState};
use trimtab::config::AppConfig;
use trimtab::domain::{
    ActorContext, CaptureInboxCmd, CreateTaskCmd, DomainError, RigourProfile, TaskState,
    TransitionTaskCmd,
};
use trimtab::inference::{ChatClient, ChatProvider, ChatRequest, InferenceProtocol, InferenceRole};
use trimtab::pack::inference::ResolvedModelProfile;
use trimtab::pack::PackRegistry;
use trimtab::security::OidcConfig;
use trimtab::storage::Database;

async fn spawn_mock_llm_server() -> Result<SocketAddr, Box<dyn std::error::Error>> {
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_openai_chat))
        .route("/v1/responses", post(mock_openai_responses))
        .route("/api/chat", post(mock_ollama_chat))
        .route("/v1/messages", post(mock_anthropic_chat))
        .route(
            "/v1beta/models/gemini-2.5-flash:generateContent",
            post(mock_gemini_chat),
        )
        .route("/v2/chat", post(mock_cohere_chat));

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(addr)
}

async fn mock_openai_chat() -> Json<Value> {
    Json(json!({
        "choices": [{ "message": { "content": "Avis openai_compat OK (lecture seule)" } }],
        "usage": { "prompt_tokens": 42, "completion_tokens": 12 }
    }))
}

async fn mock_openai_responses() -> Json<Value> {
    Json(json!({
        "output_text": "Avis openai_responses OK",
        "usage": { "input_tokens": 30, "output_tokens": 10 }
    }))
}

async fn mock_ollama_chat() -> Json<Value> {
    Json(json!({
        "message": { "content": "Avis ollama OK" },
        "prompt_eval_count": 25,
        "eval_count": 9
    }))
}

async fn mock_anthropic_chat() -> Json<Value> {
    Json(json!({
        "content": [{ "type": "text", "text": "Avis anthropic OK" }],
        "usage": { "input_tokens": 33, "output_tokens": 11 }
    }))
}

async fn mock_gemini_chat() -> Json<Value> {
    Json(json!({
        "candidates": [{ "content": { "parts": [{ "text": "Avis gemini OK" }] } }],
        "usageMetadata": { "promptTokenCount": 20, "candidatesTokenCount": 8 }
    }))
}

async fn mock_cohere_chat() -> Json<Value> {
    Json(json!({
        "message": { "content": [{ "type": "text", "text": "Avis cohere OK" }] },
        "usage": { "tokens": { "input_tokens": 18, "output_tokens": 7 } }
    }))
}

fn make_profile(
    protocol: InferenceProtocol,
    base_url: String,
    model: &str,
) -> ResolvedModelProfile {
    ResolvedModelProfile {
        role: InferenceRole::Advisor,
        preset: protocol.as_str().to_string(),
        protocol,
        base_url: Some(base_url),
        model: Some(model.to_string()),
        dimensions: None,
        api_key_env: None,
        timeout_ms: 5000,
        temperature: Some(0.1),
        max_tokens: Some(256),
        model_dir: None,
        auto_manage_models: false,
        exclusive_vram: false,
        context_length: None,
        flash_attention: None,
    }
}

#[tokio::test]
async fn chat_client_supports_all_major_community_protocols() {
    let addr = spawn_mock_llm_server().await.expect("mock llm");
    let req = ChatRequest {
        system_prompt: "Système".to_string(),
        user_prompt: "Test".to_string(),
    };

    let cases = [
        (
            InferenceProtocol::OpenaiCompat,
            format!("http://{addr}/v1"),
            "gpt-4o-mini",
            "openai_compat",
        ),
        (
            InferenceProtocol::OpenaiResponses,
            format!("http://{addr}/v1"),
            "gpt-5-mini",
            "openai_responses",
        ),
        (
            InferenceProtocol::Ollama,
            format!("http://{addr}"),
            "qwen2.5-coder",
            "ollama",
        ),
        (
            InferenceProtocol::Anthropic,
            format!("http://{addr}"),
            "claude-sonnet-4-5",
            "anthropic",
        ),
        (
            InferenceProtocol::Gemini,
            format!("http://{addr}/v1beta"),
            "gemini-2.5-flash",
            "gemini",
        ),
        (
            InferenceProtocol::Cohere,
            format!("http://{addr}/v2"),
            "command-a",
            "cohere",
        ),
        (
            InferenceProtocol::Huggingface,
            format!("http://{addr}"),
            "hf-model",
            "openai_compat",
        ),
        (
            InferenceProtocol::AzureOpenai,
            format!("http://{addr}/v1/chat/completions"),
            "azure-deploy",
            "openai_compat",
        ),
    ];

    for (proto, url, model, expected_substr) in cases {
        let client =
            ChatClient::from_profile(make_profile(proto, url, model)).expect("chat client");
        let resp = client.complete(&req).await.expect("complete");
        assert!(
            resp.content.contains(expected_substr),
            "proto={proto:?}, got={}",
            resp.content
        );
        assert!(resp.usage.prompt_tokens.is_some());
    }
}

fn setup_advisor_state(
    root: &Path,
    inference_yaml: &str,
) -> Result<AppState, Box<dyn std::error::Error>> {
    let packs_dir = root.join("packs");
    let proj_dir = packs_dir.join("advproj");
    std::fs::create_dir_all(&proj_dir)?;
    let default_proto = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/default/protocols.yaml");
    let default_rules = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/default/rules.yaml");
    std::fs::copy(default_proto, proj_dir.join("protocols.yaml"))?;
    std::fs::copy(default_rules, proj_dir.join("rules.yaml"))?;
    std::fs::write(
        proj_dir.join("pack.yaml"),
        "version: 1\nid: adv-v1\nproject_id: advproj\nname: Advisor Demo\nfiles:\n  protocols: protocols.yaml\n  rules: rules.yaml\n  inference: inference.yaml\n",
    )?;
    std::fs::write(proj_dir.join("inference.yaml"), inference_yaml)?;

    let db_path = root.join("trimtab.db");
    let db = Database::open(&db_path)?;
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir)?);
    db.sync_projects(&packs)?;

    let config = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path,
        packs_dir,
        work_dir: root.join("work"),
        qdrant_url: "http://qdrant:6333".to_string(),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });
    Ok(AppState::new(config, db, packs)?)
}

#[tokio::test]
async fn advisor_works_in_off_and_connected_modes_and_never_bypasses_gates() {
    let addr = spawn_mock_llm_server().await.expect("mock llm");
    let tmp = tempdir().expect("tempdir");

    // 1. Mode `off` : zéro appel réseau, repli déterministe propre
    let state_off = setup_advisor_state(
        &tmp.path().join("off"),
        "version: 1\ninference:\n  advisor:\n    preset: off\n",
    )
    .expect("state off");
    let actor = ActorContext::agent("dev", "s1");
    let task_off = state_off
        .engine
        .create_task(
            &actor,
            CreateTaskCmd {
                project_id: "advproj".to_string(),
                title: "Tâche mode off".to_string(),
                description: String::new(),
                profile: RigourProfile::Standard,
                domains: vec![],
                parent_task_id: None,
                git_branch: Some("feat/off".to_string()),
                base_commit: None,
                next_action: Some("Continuer".to_string()),
            },
        )
        .expect("task off");

    let rep_off = state_off
        .advisor
        .resume_brief("advproj", &task_off.id)
        .await
        .expect("resume off");
    assert!(rep_off.advisory_only);
    assert!(!rep_off.enabled);
    assert!(rep_off.summary.contains("Branche : feat/off"));
    assert!(rep_off.summary.contains("commit de base : non renseigné"));
    assert!(rep_off.summary.contains("Prochaine action : Continuer"));
    // La synthèse est lue par des humains : aucun formatage Debug de Rust ne doit y fuir.
    assert!(!rep_off.summary.contains("Some(") && !rep_off.summary.contains("None"));

    let review_off = state_off
        .advisor
        .devils_advocate_review("advproj", &task_off.id)
        .await
        .expect("review off");
    assert!(!review_off.enabled);
    assert!(review_off.summary.contains("Clôture prête : non"));
    assert!(!review_off.summary.contains("(s)"));

    state_off
        .engine
        .capture_inbox(
            &actor,
            CaptureInboxCmd {
                project_id: "advproj".to_string(),
                title: "Idée à trier".to_string(),
                body: String::new(),
                source: "test".to_string(),
            },
        )
        .expect("capture inbox");
    let triage_off = state_off
        .advisor
        .triage_inbox("advproj")
        .await
        .expect("triage off");
    assert!(!triage_off.enabled);
    assert!(triage_off
        .summary
        .contains("1 élément Inbox ouvert à trier manuellement :"));
    assert!(triage_off.summary.contains("] Idée à trier"));

    // 2. Mode connecté (`anthropic`) via HTTP, JIT `?include_advisor=true` et MCP
    let inf_on = format!(
        "version: 1\ninference:\n  advisor:\n    preset: anthropic\n    protocol: anthropic\n    base_url: \"http://{addr}\"\n    model: \"claude-sonnet-4-5\"\n"
    );
    let state_on = setup_advisor_state(&tmp.path().join("on"), &inf_on).expect("state on");
    state_on
        .engine
        .capture_inbox(
            &actor,
            CaptureInboxCmd {
                project_id: "advproj".to_string(),
                title: "Optimiser cache".to_string(),
                body: "Doublon possible".to_string(),
                source: "user".to_string(),
            },
        )
        .expect("inbox");
    let task_on = state_on
        .engine
        .create_task(
            &actor,
            CreateTaskCmd {
                project_id: "advproj".to_string(),
                title: "Sécuriser webhook".to_string(),
                description: String::new(),
                profile: RigourProfile::Standard,
                domains: vec!["rust".to_string()],
                parent_task_id: None,
                git_branch: None,
                base_commit: None,
                next_action: None,
            },
        )
        .expect("task on");

    let app = router(state_on.clone());

    // HTTP triage Inbox
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/projects/advproj/advisor/triage-inbox")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("b").to_bytes();
    let tri: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(tri["advisory_only"], true);
    assert_eq!(tri["enabled"], true);
    assert!(tri["summary"].as_str().expect("s").contains("anthropic"));

    // Paquet JIT avec `?include_advisor=true`
    let jit_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!(
                    "/v1/projects/advproj/tasks/{}/context?include_advisor=true",
                    task_on.id
                ))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(jit_resp.status(), StatusCode::OK);
    let jbytes = jit_resp.into_body().collect().await.expect("b").to_bytes();
    let jit: Value = serde_json::from_slice(&jbytes).expect("json");
    assert_eq!(jit["advisor"]["advisory_only"], true);
    assert_eq!(jit["advisor"]["enabled"], true);

    // MCP `advisor_review`
    let mcp_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 99,
                        "method": "tools/call",
                        "params": {
                            "name": "advisor_review",
                            "arguments": {
                                "project_id": "advproj",
                                "task_id": task_on.id,
                                "mode": "review"
                            }
                        }
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("mcp");
    assert_eq!(mcp_resp.status(), StatusCode::OK);

    // Invariant D002 : le conseiller ne permet JAMAIS de contourner une porte ou la machine à états !
    let bypass_attempt = state_on.engine.transition_task(
        &actor,
        TransitionTaskCmd {
            project_id: "advproj".to_string(),
            task_id: task_on.id,
            expected_version: task_on.version,
            target_state: TaskState::Clos,
            next_action: None,
        },
    );
    assert!(matches!(
        bypass_attempt,
        Err(DomainError::InvalidTransition { .. })
    ));
}
