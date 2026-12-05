//! Tests d'intégration — durcissement multi-forges, OIDC PKCE, CLI D010, /metrics Prometheus,
//! worker de réplication, ergonomie multi-dépôts et `vault_dir` (zéro couplage métier, D001).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::Router;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use tempfile::tempdir;

use trimtab::codegraph::{CodeGraphEngine, ReindexRequest};
use trimtab::domain::ActorContext;
use trimtab::forge::transport::replicate_ref_ephemeral;
use trimtab::forge::GitProviderKind;
use trimtab::pack::repos::{ForgeEndpointDef, MirrorDef, RepoCodegraphDef, RepoDef};
use trimtab::pack::PackRegistry;
use trimtab::storage::Database;

fn setup_default_pack(root: &Path) -> Arc<PackRegistry> {
    let packs_dir = root.join("packs");
    let proj_dir = packs_dir.join("default");
    std::fs::create_dir_all(&proj_dir).expect("mkdir pack");
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::copy(
        manifest_dir.join("packs/default/protocols.yaml"),
        proj_dir.join("protocols.yaml"),
    )
    .expect("copy proto");
    std::fs::copy(
        manifest_dir.join("packs/default/rules.yaml"),
        proj_dir.join("rules.yaml"),
    )
    .expect("copy rules");
    std::fs::write(
        proj_dir.join("pack.yaml"),
        "version: 1\nid: default-v1\nproject_id: default\nname: Demo\nfiles:\n  protocols: protocols.yaml\n  rules: rules.yaml\n",
    )
    .expect("write pack");
    Arc::new(PackRegistry::load_from_path(&packs_dir).expect("load pack"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn git_https_uses_basic_auth_and_never_bearer_or_leaks_secret() {
    let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    async fn capture_auth(
        State(captured): State<Arc<Mutex<Vec<String>>>>,
        headers: HeaderMap,
    ) -> StatusCode {
        if let Some(val) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
            captured.lock().expect("lock").push(val.to_string());
        }
        StatusCode::UNAUTHORIZED
    }

    let app = Router::new()
        .route("/org/private.git/info/refs", get(capture_auth))
        .route("/gitlab/private.git/info/refs", get(capture_auth))
        .with_state(Arc::clone(&captured));

    let listener =
        tokio::net::TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
            .await
            .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tmp = tempdir().expect("tempdir");
    let packs = setup_default_pack(tmp.path());
    let db = Database::open(&tmp.path().join("trimtab.db")).expect("db");
    db.sync_projects(&packs).expect("sync");
    let cg = CodeGraphEngine::new(db, packs, tmp.path().join("work"));

    let secret_tok = "pat_secret_git_basic_999";
    let env_name = "TRIMTAB_TEST_GIT_BASIC_TOK";
    std::env::set_var(env_name, secret_tok);

    // 1. CodeGraph shallow clone vers serveur HTTP (Forgejo / GitHub -> x-access-token:<tok>)
    let err = cg
        .reindex_remote(
            &ActorContext::agent("tester", "s1"),
            &ReindexRequest {
                project_id: "default".to_string(),
                repo_id: "private".to_string(),
                clone_url: format!("http://{addr}/org/private.git"),
                branch: None,
                auth_token_env: Some(env_name.to_string()),
            },
        )
        .expect_err("mock returns 401");
    let err_msg = err.to_string();
    assert!(
        !err_msg.contains(secret_tok),
        "le secret ne doit jamais fuiter dans l'erreur Git : {err_msg}"
    );

    // 2. Replicator fetch vers serveur HTTP GitLab -> oauth2:<tok>
    let repo = RepoDef {
        id: "gl-repo".to_string(),
        source: ForgeEndpointDef {
            provider: GitProviderKind::Gitlab,
            base_url: None,
            clone_url: format!("http://{addr}/gitlab/private.git"),
            repo: "gitlab/private".to_string(),
            webhook_secret_env: None,
            token_env: Some(env_name.to_string()),
        },
        mirrors: vec![],
        codegraph: RepoCodegraphDef::default(),
    };
    let mirror = MirrorDef {
        id: "m1".to_string(),
        provider: GitProviderKind::Github,
        base_url: None,
        clone_url: format!("http://{addr}/org/private.git"),
        repo: "org/private".to_string(),
        token_env: None,
        triggers: vec![],
        branches: vec![],
        tags: vec![],
        sync_releases: false,
        on_diverged: trimtab::forge::DivergencePolicy::BlockWithUserWait,
        retry_max_attempts: 1,
    };
    let _ = replicate_ref_ephemeral(
        &tmp.path().join("work"),
        "default",
        &repo,
        &mirror,
        "refs/heads/main",
    )
    .expect("outcome");

    std::env::remove_var(env_name);
    srv.abort();

    let seen = captured.lock().expect("lock").clone();
    assert!(
        seen.len() >= 2,
        "git doit avoir envoyé les en-têtes Authorization : {seen:?}"
    );
    let expected_default = format!(
        "Basic {}",
        BASE64_STANDARD.encode(format!("x-access-token:{secret_tok}"))
    );
    let expected_gitlab = format!(
        "Basic {}",
        BASE64_STANDARD.encode(format!("oauth2:{secret_tok}"))
    );
    assert!(
        seen.iter().any(|h| h == &expected_default),
        "attendu Authorization Basic x-access-token, reçu : {seen:?}"
    );
    assert!(
        seen.iter().any(|h| h == &expected_gitlab),
        "attendu Authorization Basic oauth2 pour GitLab, reçu : {seen:?}"
    );
    assert!(
        seen.iter()
            .all(|h| !h.to_ascii_lowercase().starts_with("bearer")),
        "aucun en-tête bearer ne doit être envoyé à Git Smart HTTP : {seen:?}"
    );
}
