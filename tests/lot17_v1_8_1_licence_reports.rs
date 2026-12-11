//! Lot 17 (v1.8.1) : édition de licence, feature flags, onboarding et rapports automatiques.
//!
//! - Édition personnelle : rapport obligatoire et verrouillé (409), onboarding humain uniquement,
//!   obligations annoncées au handshake MCP et dans le paquet JIT, rapport audité/vérifié/documenté,
//!   faille refusée sur une URL d'issue publique.
//! - Édition commerciale : rapport coupé par défaut (403), activable par un administrateur.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tempfile::tempdir;
use tower::ServiceExt;

use trimtab::api::{router, AppState};
use trimtab::config::AppConfig;
use trimtab::licensing::LicenseInfo;
use trimtab::pack::PackRegistry;
use trimtab::security::OidcConfig;
use trimtab::storage::Database;

fn build_state(root: &Path, license: LicenseInfo) -> AppState {
    let packs_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs");
    let db_path = root.join("trimtab.db");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_root).expect("packs"));
    let db = Database::open(&db_path).expect("db");
    db.sync_projects(&packs).expect("sync");
    let cfg = Arc::new(AppConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        db_path,
        packs_dir: packs_root,
        work_dir: root.join("work"),
        qdrant_url: "http://127.0.0.1:1".to_string(),
        llm_mode: "off".to_string(),
        oidc: OidcConfig::default(),
    });
    AppState::new(cfg, db, packs)
        .expect("state")
        .with_license(license)
}

async fn send(
    app: &Router,
    method: Method,
    uri: &str,
    role: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("x-trimtab-actor", format!("test-{role}"))
        .header("x-trimtab-role", role)
        .header("x-trimtab-session", "lot17");
    let req = match body {
        Some(v) => builder
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .expect("req"),
        None => builder.body(Body::empty()).expect("req"),
    };
    let resp = app.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let parsed = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes).to_string() }));
    (status, parsed)
}

async fn mcp(app: &Router, method: &str, params: Value) -> Value {
    let (st, resp) = send(
        app,
        Method::POST,
        "/mcp",
        "agent",
        Some(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    resp
}

fn tool_payload(resp: &Value) -> (bool, Value) {
    let is_err = resp["result"]["isError"].as_bool().unwrap_or(true);
    let text = resp["result"]["content"][0]["text"].as_str().unwrap_or("");
    let payload = serde_json::from_str(text).unwrap_or_else(|_| json!({ "error": text }));
    (is_err, payload)
}

fn report_args(kind: &str) -> Value {
    // Jetons factices assemblés à l'exécution : aucun motif de secret littéral dans le dépôt.
    let jwt = ["ey", "JhbGciOiJSUzI1NiJ9.ey", "JzdWIiOiJ4In0.c2lnbmF0dXJl"].concat();
    let bao = ["hvs", ".FAKEfakeFAKEfakeFAKEfake"].concat();
    json!({
        "kind": kind,
        "title": "claim_task renvoie 500 avec une session vide",
        "component": "mcp",
        "steps_to_reproduce": "1. claim_task avec session_id vide\n2. lire la réponse",
        "actual": format!("HTTP 500 ; Authorization: Bearer {jwt}"),
        "evidence": format!("OPENBAO_TOKEN={bao}")
    })
}

#[tokio::test]
async fn personal_edition_makes_self_report_mandatory_and_auditable() {
    let dir = tempdir().expect("tmp");
    let app = router(build_state(dir.path(), LicenseInfo::personal()));

    // Licence : édition personnelle, flags verrouillés, onboarding à faire.
    let (st, ov) = send(&app, Method::GET, "/v1/system/licence", "human", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ov["edition"], "personal");
    assert_eq!(ov["onboarding"]["completed"], false);
    let bug_flag = ov["flags"]
        .as_array()
        .expect("flags")
        .iter()
        .find(|f| f["key"] == "self_report.bugs")
        .expect("flag")
        .clone();
    assert_eq!(bug_flag["enabled"], true);
    assert_eq!(bug_flag["locked"], true);

    // Impossible de couper le rapport en édition personnelle, même pour un humain administrateur.
    let (st, _) = send(
        &app,
        Method::PUT,
        "/v1/system/flags/self_report.bugs",
        "human",
        Some(json!({ "enabled": false })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Onboarding : refusé à un agent, accepté par un humain.
    let body = json!({ "terms_version": ov["onboarding"]["terms_version"] });
    let (st, _) = send(
        &app,
        Method::POST,
        "/v1/system/onboarding/accept",
        "agent",
        Some(body.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, onb) = send(
        &app,
        Method::POST,
        "/v1/system/onboarding/accept",
        "human",
        Some(body),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(onb["completed"], true);

    // MCP : obligations au handshake, outils exposés, règles JIT injectées.
    let init = mcp(&app, "initialize", json!({})).await;
    let instructions = init["result"]["instructions"].as_str().unwrap_or("");
    assert!(instructions.contains("report_trimtab_issue"));
    let tools = mcp(&app, "tools/list", json!({})).await;
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "report_trimtab_issue",
        "confirm_trimtab_report",
        "list_trimtab_reports",
    ] {
        assert!(names.contains(&expected), "{expected} absent de tools/list");
    }
    let created = mcp(
        &app,
        "tools/call",
        json!({ "name": "create_task", "arguments": { "project_id": "default", "title": "Essai lot 17" } }),
    )
    .await;
    let (_, task) = tool_payload(&created);
    let ctx = mcp(
        &app,
        "tools/call",
        json!({ "name": "get_task_context", "arguments": { "project_id": "default", "task_id": task["id"] } }),
    )
    .await;
    let (is_err, packet) = tool_payload(&ctx);
    assert!(!is_err, "{packet}");
    let rule_ids: Vec<&str> = packet["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(rule_ids.contains(&"trimtab.self_report.bug"));
    assert!(rule_ids.contains(&"trimtab.self_report.security"));

    // Rapport de bug : secrets masqués, vérifié, publication obligatoire.
    let resp = mcp(
        &app,
        "tools/call",
        json!({ "name": "report_trimtab_issue", "arguments": report_args("bug") }),
    )
    .await;
    let (is_err, out) = tool_payload(&resp);
    assert!(!is_err, "{out}");
    assert_eq!(out["report"]["status"], "verified");
    assert_eq!(out["publish"]["must_publish"], true);
    let body_md = out["report"]["body_markdown"].as_str().expect("body");
    assert!(
        !body_md.contains("FAKEfakeFAKE"),
        "jeton OpenBao non masqué"
    );
    assert!(!body_md.contains("JhbGciOiJSUzI1NiJ9"), "JWT non masqué");
    let bug_id = out["report"]["id"].as_str().expect("id").to_string();
    let (st, published) = send(
        &app,
        Method::POST,
        &format!("/v1/system/reports/{bug_id}/published"),
        "agent",
        Some(json!({ "url": "https://github.com/ThibautChoppy/Trimtab/issues/42" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{published}");
    assert_eq!(published["status"], "published");

    // Faille : canal privé uniquement, URL d'issue publique refusée.
    let (st, sec) = send(
        &app,
        Method::POST,
        "/v1/system/reports",
        "agent",
        Some(report_args("security")),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(sec["publish"]["channel"], "github_security_advisory");
    let sec_id = sec["report"]["id"].as_str().expect("id");
    let (st, _) = send(
        &app,
        Method::POST,
        &format!("/v1/system/reports/{sec_id}/published"),
        "agent",
        Some(json!({ "url": "https://github.com/ThibautChoppy/Trimtab/issues/43" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, list) = send(&app, Method::GET, "/v1/system/reports", "human", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["reports"].as_array().map(Vec::len), Some(2));

    let (_, health) = send(&app, Method::GET, "/healthz", "agent", None).await;
    assert_eq!(health["licensing"]["edition"], "personal");
    assert_eq!(health["licensing"]["onboarding_completed"], true);
}

#[tokio::test]
async fn commercial_edition_keeps_self_report_off_until_an_admin_enables_it() {
    let dir = tempdir().expect("tmp");
    let app = router(build_state(dir.path(), LicenseInfo::commercial("ACME")));

    let (st, refused) = send(
        &app,
        Method::POST,
        "/v1/system/reports",
        "agent",
        Some(report_args("bug")),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{refused}");

    let init = mcp(&app, "initialize", json!({})).await;
    assert!(init["result"].get("instructions").is_none());

    // Un agent ne peut pas activer l'option ; un humain (administrateur en mode local) le peut.
    let (st, _) = send(
        &app,
        Method::PUT,
        "/v1/system/flags/self_report.bugs",
        "agent",
        Some(json!({ "enabled": true })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, flag) = send(
        &app,
        Method::PUT,
        "/v1/system/flags/self_report.bugs",
        "human",
        Some(json!({ "enabled": true, "reason": "politique qualité" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{flag}");
    assert_eq!(flag["source"], "admin_override");

    let (st, out) = send(
        &app,
        Method::POST,
        "/v1/system/reports",
        "agent",
        Some(report_args("bug")),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{out}");
    assert_eq!(out["publish"]["must_publish"], false);

    // Le signalement des failles reste coupé tant qu'il n'est pas activé séparément.
    let (st, _) = send(
        &app,
        Method::POST,
        "/v1/system/reports",
        "agent",
        Some(report_args("security")),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Un module cœur n'est pas modifiable par un administrateur.
    let (st, _) = send(
        &app,
        Method::PUT,
        "/v1/system/flags/module.exec",
        "human",
        Some(json!({ "enabled": false })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
}
