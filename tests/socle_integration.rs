use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tempfile::tempdir;
use tower::ServiceExt;

use trimtab::api::{router, AppState};
use trimtab::config::AppConfig;
use trimtab::pack::PackRegistry;
use trimtab::security::OidcConfig;
use trimtab::storage::Database;

#[tokio::test]
async fn healthz_returns_ok_with_wal_and_multi_project_registry() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("trimtab.db");
    let packs_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs");

    let db = Database::open(&db_path).expect("open db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("load packs"));
    db.sync_projects(&packs).expect("sync projects");

    let default_pack = packs.get("default").expect("default project");
    assert_eq!(default_pack.manifest.id, "default-v1");
    assert_eq!(default_pack.qdrant_prefix, "trimtab_default");
    assert_eq!(db.list_project_ids().expect("project ids"), vec!["default"]);

    let config = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7420),
        db_path,
        packs_dir,
        work_dir: dir.path().join("work"),
        qdrant_url: "http://qdrant:6334".to_string(),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });

    let app = router(AppState {
        config,
        db,
        packs: Arc::clone(&packs),
    });

    let response = app
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = response
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes();
    let json: Value = serde_json::from_slice(&body).expect("json");

    assert_eq!(json["status"], "ok");
    assert_eq!(json["db_journal_mode"], "wal");
    assert_eq!(json["oidc_enabled"], false);
    assert_eq!(json["projects_count"], 1);
    assert_eq!(json["projects"][0]["project_id"], "default");
    assert_eq!(json["projects"][0]["qdrant_prefix"], "trimtab_default");
    assert_eq!(json["onnx_feature_enabled"], false);
}

#[test]
fn multi_project_pack_registry_loads_multiple_projects() {
    let dir = tempdir().expect("tempdir");
    let p1 = dir.path().join("alpha");
    let p2 = dir.path().join("beta");
    std::fs::create_dir_all(&p1).expect("mkdir p1");
    std::fs::create_dir_all(&p2).expect("mkdir p2");

    std::fs::write(
        p1.join("pack.yaml"),
        "version: 1\nid: alpha-v1\nproject_id: alpha\nname: Projet Alpha\n",
    )
    .expect("write p1");
    std::fs::write(
        p2.join("pack.yaml"),
        "version: 1\nid: beta-v1\nproject_id: beta\nname: Projet Beta\n",
    )
    .expect("write p2");

    let registry = PackRegistry::load_from_path(dir.path()).expect("load registry");
    assert_eq!(registry.len(), 2);
    assert_eq!(
        registry.get("alpha").expect("alpha").qdrant_prefix,
        "trimtab_alpha"
    );
    assert_eq!(
        registry.get("beta").expect("beta").qdrant_prefix,
        "trimtab_beta"
    );
}
