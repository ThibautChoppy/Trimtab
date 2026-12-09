use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use http_body_util::BodyExt;
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::net::TcpListener;
use tower::ServiceExt;

use trimtab::api::{router, AppState};
use trimtab::config::AppConfig;
use trimtab::pack::PackRegistry;
use trimtab::security::{OidcConfig, OidcVerifier};
use trimtab::storage::Database;

struct KeyMaterial {
    kid: String,
    pkcs8: Vec<u8>,
    jwk: Value,
}

fn generate_ed25519_key(kid: &str) -> Result<KeyMaterial, Box<dyn std::error::Error>> {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| std::io::Error::other("echec generation cle Ed25519"))?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|_| std::io::Error::other("echec lecture pkcs8 Ed25519"))?;
    let pub_x = URL_SAFE_NO_PAD.encode(pair.public_key().as_ref());
    let jwk = json!({
        "kty": "OKP",
        "crv": "Ed25519",
        "alg": "EdDSA",
        "use": "sig",
        "kid": kid,
        "x": pub_x,
    });
    Ok(KeyMaterial {
        kid: kid.to_string(),
        pkcs8: pkcs8.as_ref().to_vec(),
        jwk,
    })
}

fn sign_jwt(key: &KeyMaterial, claims: &Value) -> Result<String, Box<dyn std::error::Error>> {
    let mut header = Header::new(Algorithm::EdDSA);
    header.kid = Some(key.kid.clone());
    let enc = EncodingKey::from_ed_der(&key.pkcs8);
    Ok(encode(&header, claims, &enc)?)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone)]
struct MockIdpState {
    issuer: String,
    keys: Arc<RwLock<Vec<Value>>>,
}

async fn start_mock_idp(
    initial_jwk: Value,
) -> Result<(String, Arc<RwLock<Vec<Value>>>), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let issuer = format!("http://{addr}");
    let keys = Arc::new(RwLock::new(vec![initial_jwk]));
    let state = MockIdpState {
        issuer: issuer.clone(),
        keys: Arc::clone(&keys),
    };

    let app = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(|State(st): State<MockIdpState>| async move {
                Json(json!({
                    "issuer": st.issuer,
                    "jwks_uri": format!("{}/oauth/v2/keys", st.issuer),
                }))
            }),
        )
        .route(
            "/oauth/v2/keys",
            get(|State(st): State<MockIdpState>| async move {
                let list = st.keys.read().map(|g| g.clone()).unwrap_or_default();
                Json(json!({ "keys": list }))
            }),
        )
        .with_state(state);

    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok((issuer, keys))
}

async fn send_json(
    app: &Router,
    method: &str,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = bearer {
        builder = builder.header("authorization", format!("Bearer {tok}"));
    }
    let req = if let Some(payload) = body {
        builder
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))?
    } else {
        builder.body(Body::empty())?
    };

    let resp = app.clone().oneshot(req).await?;
    let status = resp.status();
    let bytes = resp.into_body().collect().await?.to_bytes();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    Ok((status, val))
}

#[tokio::test]
async fn verifies_zitadel_oidc_jwks_roles_and_key_rotation() {
    let key1 = generate_ed25519_key("key-1").expect("key1");
    let key2 = generate_ed25519_key("key-2").expect("key2");
    let rogue = generate_ed25519_key("key-1").expect("rogue key");

    let (issuer, jwks_store) = start_mock_idp(key1.jwk.clone()).await.expect("mock idp");

    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("trimtab.db")).expect("open db");
    let packs_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("packs");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("load packs"));
    db.sync_projects(&packs).expect("sync projects");

    let oidc_cfg = OidcConfig {
        enabled: true,
        issuer_url: Some(issuer.clone()),
        jwks_url: None, // teste aussi la découverte `.well-known/openid-configuration`
        audience: Some("trimtab-api".to_string()),
        role_claim: "urn:zitadel:iam:org:project:roles".to_string(),
        human_role_value: "human".to_string(),
        agent_role_value: "agent".to_string(),
        ..OidcConfig::default()
    };
    let config = Arc::new(AppConfig {
        bind: "127.0.0.1:0".parse::<SocketAddr>().expect("addr"),
        db_path: dir.path().join("trimtab.db"),
        packs_dir,
        work_dir: dir.path().join("work"),
        qdrant_url: "http://127.0.0.1:6333".to_string(),
        llm_mode: "off".to_string(),
        oidc: oidc_cfg.clone(),
    });

    let mut state = AppState::new(config, db, packs).expect("state");
    // Cooldown nul en test pour vérifier la rotation immédiate de clé.
    state.oidc = OidcVerifier::new(oidc_cfg)
        .expect("verifier")
        .with_refresh_cooldown(Duration::from_secs(0));
    let app = router(state);

    let now = unix_now();

    // 1. Requête sans jeton Bearer -> 401
    let (status, _) = send_json(
        &app,
        "POST",
        "/v1/projects/default/tasks",
        None,
        Some(json!({ "title": "Sans jeton" })),
    )
    .await
    .expect("req");
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 2. Jeton forgé (mauvaise clé privée pour le même kid) -> 401
    let forged = sign_jwt(
        &rogue,
        &json!({
            "iss": issuer,
            "aud": "trimtab-api",
            "sub": "forged",
            "exp": now + 600,
            "urn:zitadel:iam:org:project:roles": { "human": {} }
        }),
    )
    .expect("sign forged");
    let (status, _) = send_json(
        &app,
        "POST",
        "/v1/projects/default/tasks",
        Some(&forged),
        Some(json!({ "title": "Forge" })),
    )
    .await
    .expect("req");
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 3. Jeton expiré -> 401
    let expired = sign_jwt(
        &key1,
        &json!({
            "iss": issuer,
            "aud": "trimtab-api",
            "sub": "expired-user",
            "exp": now.saturating_sub(120),
            "urn:zitadel:iam:org:project:roles": { "agent": {} }
        }),
    )
    .expect("sign expired");
    let (status, _) = send_json(
        &app,
        "POST",
        "/v1/projects/default/tasks",
        Some(&expired),
        Some(json!({ "title": "Expire" })),
    )
    .await
    .expect("req");
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 4. Jeton avec mauvaise audience -> 401
    let wrong_aud = sign_jwt(
        &key1,
        &json!({
            "iss": issuer,
            "aud": "autre-service",
            "sub": "agent-1",
            "exp": now + 600,
            "urn:zitadel:iam:org:project:roles": { "agent": {} }
        }),
    )
    .expect("sign wrong aud");
    let (status, _) = send_json(
        &app,
        "POST",
        "/v1/projects/default/tasks",
        Some(&wrong_aud),
        Some(json!({ "title": "Wrong aud" })),
    )
    .await
    .expect("req");
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 5. Jeton valide rôle `agent` (format objet Zitadel) -> crée tâche et ouvre une user_wait bloquante
    let agent_jwt = sign_jwt(
        &key1,
        &json!({
            "iss": issuer,
            "aud": "trimtab-api",
            "sub": "svc-agent-1",
            "preferred_username": "agent-zitadel",
            "sid": "sess-oidc-1",
            "exp": now + 600,
            "urn:zitadel:iam:org:project:roles": {
                "agent": { "org-1": "trimtab.local" }
            }
        }),
    )
    .expect("sign agent");
    let (status, task_val) = send_json(
        &app,
        "POST",
        "/v1/projects/default/tasks",
        Some(&agent_jwt),
        Some(json!({ "title": "Tache OIDC" })),
    )
    .await
    .expect("create task");
    assert_eq!(status, StatusCode::CREATED);
    let task_id = task_val
        .get("id")
        .and_then(Value::as_str)
        .expect("task id")
        .to_string();

    let (status, wait_val) = send_json(
        &app,
        "POST",
        "/v1/projects/default/waits",
        Some(&agent_jwt),
        Some(json!({
            "task_id": task_id,
            "kind": "validation",
            "blocking": true,
            "prompt": "Validation humaine requise via Zitadel ?"
        })),
    )
    .await
    .expect("open wait");
    assert_eq!(status, StatusCode::CREATED);
    let wait_id = wait_val
        .get("id")
        .and_then(Value::as_str)
        .expect("wait id")
        .to_string();

    // 6. L'agent OIDC ne peut PAS résoudre une user_wait bloquante (D010) -> 403
    let (status, _) = send_json(
        &app,
        "POST",
        &format!("/v1/projects/default/waits/{wait_id}/resolve"),
        Some(&agent_jwt),
        Some(json!({ "resolution_note": "tentative auto-validation" })),
    )
    .await
    .expect("agent resolve");
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 7. Rotation de clé côté IdP (`key-2`) + jeton `human` -> rafraîchit JWKS et résout la wait (200)
    {
        let mut guard = jwks_store.write().expect("lock jwks");
        *guard = vec![key1.jwk.clone(), key2.jwk.clone()];
    }
    let human_jwt = sign_jwt(
        &key2,
        &json!({
            "iss": issuer,
            "aud": "trimtab-api",
            "sub": "usr-thibaut",
            "preferred_username": "thibaut",
            "exp": now + 600,
            "urn:zitadel:iam:org:project:roles": {
                "human": { "org-1": "trimtab.local" }
            }
        }),
    )
    .expect("sign human");
    let (status, resolved) = send_json(
        &app,
        "POST",
        &format!("/v1/projects/default/waits/{wait_id}/resolve"),
        Some(&human_jwt),
        Some(json!({ "resolution_note": "Validé par Thibaut" })),
    )
    .await
    .expect("human resolve");
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        resolved.get("status").and_then(Value::as_str),
        Some("resolved")
    );
    assert_eq!(
        resolved.get("resolved_by_actor").and_then(Value::as_str),
        Some("thibaut")
    );
    assert_eq!(
        resolved.get("resolved_by_role").and_then(Value::as_str),
        Some("human")
    );
}

#[tokio::test]
async fn enriches_opaque_oidc_sub_via_userinfo_cache_without_elevating_role() {
    let key = generate_ed25519_key("ui-key-1").expect("key");
    let userinfo_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&userinfo_hits);

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let issuer = format!("http://{addr}");
    let issuer_disc = issuer.clone();
    let jwk_val = key.jwk.clone();

    let idp = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(move || {
                let iss = issuer_disc.clone();
                async move {
                    Json(json!({
                        "issuer": iss,
                        "jwks_uri": format!("{iss}/oauth/v2/keys"),
                        "userinfo_endpoint": format!("{iss}/oidc/v1/userinfo"),
                    }))
                }
            }),
        )
        .route(
            "/oauth/v2/keys",
            get(move || {
                let k = jwk_val.clone();
                async move { Json(json!({ "keys": [k] })) }
            }),
        )
        .route(
            "/oidc/v1/userinfo",
            get(move |headers: axum::http::HeaderMap| {
                let hits = Arc::clone(&hits_clone);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth.contains("sub-mismatch") {
                        return Json(json!({
                            "sub": "autre-utilisateur",
                            "preferred_username": "usurpateur"
                        }));
                    }
                    Json(json!({
                        "sub": "401359126745776134",
                        "preferred_username": "thibaut",
                        "given_name": "Thibaut",
                        "name": "Thibaut D.",
                        "urn:zitadel:iam:org:project:roles": { "human": {} }
                    }))
                }
            }),
        );

    tokio::spawn(async move {
        let _ = axum::serve(listener, idp).await;
    });

    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("trimtab.db")).expect("open db");
    let packs_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("packs");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("load packs"));
    db.sync_projects(&packs).expect("sync projects");

    let oidc_cfg = OidcConfig {
        enabled: true,
        issuer_url: Some(issuer.clone()),
        jwks_url: None,
        audience: Some("trimtab-api".to_string()),
        role_claim: "urn:zitadel:iam:org:project:roles".to_string(),
        human_role_value: "human".to_string(),
        agent_role_value: "agent".to_string(),
        ..OidcConfig::default()
    };
    let config = Arc::new(AppConfig {
        bind: "127.0.0.1:0".parse::<SocketAddr>().expect("addr"),
        db_path: dir.path().join("trimtab.db"),
        packs_dir,
        work_dir: dir.path().join("work"),
        qdrant_url: "http://127.0.0.1:6333".to_string(),
        llm_mode: "off".to_string(),
        oidc: oidc_cfg,
    });
    let state = AppState::new(config, db, packs).expect("state");
    let app = router(state);

    let now = unix_now();

    // 1. Access token Zitadel réaliste : uniquement `sub` numérique + rôle `human` (aucun username dans l'access token)
    let zitadel_human_jwt = sign_jwt(
        &key,
        &json!({
            "iss": issuer,
            "aud": "trimtab-api",
            "sub": "401359126745776134",
            "exp": now + 600,
            "urn:zitadel:iam:org:project:roles": {
                "human": { "org-1": "trimtab.local" }
            }
        }),
    )
    .expect("sign zitadel human");

    let (st1, ov1) = send_json(
        &app,
        "GET",
        "/v1/admin/overview",
        Some(&zitadel_human_jwt),
        None,
    )
    .await
    .expect("overview 1");
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(ov1["viewer"]["actor"].as_str(), Some("thibaut"));
    assert_eq!(ov1["viewer"]["role"].as_str(), Some("human"));
    assert_eq!(userinfo_hits.load(Ordering::SeqCst), 1);

    // 2. Second appel : servi depuis le cache mémoire sans nouvel appel réseau à userinfo_endpoint
    let (st2, ov2) = send_json(
        &app,
        "GET",
        "/v1/admin/overview",
        Some(&zitadel_human_jwt),
        None,
    )
    .await
    .expect("overview 2");
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(ov2["viewer"]["actor"].as_str(), Some("thibaut"));
    assert_eq!(userinfo_hits.load(Ordering::SeqCst), 1);

    // 3. Moindre privilège D010 : un JWT `agent` ne peut jamais être élevé en `human` via userinfo
    let agent_jwt = sign_jwt(
        &key,
        &json!({
            "iss": issuer,
            "aud": "trimtab-api",
            "sub": "401359126745776134",
            "exp": now + 600,
            "urn:zitadel:iam:org:project:roles": {
                "agent": { "org-1": "trimtab.local" }
            }
        }),
    )
    .expect("sign agent");
    let (st3, ov3) = send_json(&app, "GET", "/v1/admin/overview", Some(&agent_jwt), None)
        .await
        .expect("overview 3");
    assert_eq!(st3, StatusCode::OK);
    assert_eq!(ov3["viewer"]["actor"].as_str(), Some("thibaut"));
    assert_eq!(ov3["viewer"]["role"].as_str(), Some("agent"));

    // 4. Vérification anti-substitution OIDC Core §5.3.4 : si userinfo renvoie un autre `sub`, on le rejette
    let mismatch_jwt = sign_jwt(
        &key,
        &json!({
            "iss": issuer,
            "aud": "trimtab-api",
            "sub": "999999999999999999",
            "exp": now + 600,
            "urn:zitadel:iam:org:project:roles": { "human": {} }
        }),
    )
    .expect("sign mismatch");
    let (st4, ov4) = send_json(&app, "GET", "/v1/admin/overview", Some(&mismatch_jwt), None)
        .await
        .expect("overview 4");
    assert_eq!(st4, StatusCode::OK);
    assert_eq!(ov4["viewer"]["actor"].as_str(), Some("999999999999999999"));
}
