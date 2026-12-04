use axum::http::HeaderMap;
use serde_json::json;

use trimtab::forge::{
    adapter_for, compute_hmac_sha256_hex, CanonicalForgeEventKind, GitProviderKind,
};

#[test]
fn all_nine_git_providers_have_active_adapters() {
    for provider in [
        GitProviderKind::Forgejo,
        GitProviderKind::Gitea,
        GitProviderKind::Codeberg,
        GitProviderKind::Gitlab,
        GitProviderKind::Github,
        GitProviderKind::Bitbucket,
        GitProviderKind::AzureDevops,
        GitProviderKind::Gogs,
        GitProviderKind::GenericGit,
    ] {
        let adapter = adapter_for(provider).expect("adapter actif");
        assert_eq!(adapter.provider(), provider);
    }
}

#[test]
fn gitlab_verifies_token_and_normalizes_pipeline_and_release() {
    let adapter = adapter_for(GitProviderKind::Gitlab).expect("gitlab");
    let pipeline_body = json!({
        "object_kind": "pipeline",
        "project": { "path_with_namespace": "org/service-a" },
        "object_attributes": {
            "status": "success",
            "ref": "main",
            "tag": false,
            "sha": "111222333"
        }
    })
    .to_string();

    let mut headers = HeaderMap::new();
    headers.insert("x-gitlab-token", "gl-secret".parse().expect("hdr"));
    headers.insert("x-gitlab-event-uuid", "uuid-1".parse().expect("hdr"));

    adapter
        .verify_webhook(&headers, pipeline_body.as_bytes(), "gl-secret")
        .expect("valid gitlab token");
    assert!(adapter
        .verify_webhook(&headers, pipeline_body.as_bytes(), "wrong")
        .is_err());

    let ev = adapter
        .parse_webhook(&headers, pipeline_body.as_bytes())
        .expect("parse pipeline");
    assert_eq!(ev.repo_full_name, "org/service-a");
    assert_eq!(ev.kind, CanonicalForgeEventKind::PipelineFinished);
    assert_eq!(ev.ci_passed, Some(true));
    assert_eq!(ev.ref_name, "refs/heads/main");
    assert_eq!(ev.commit_sha, "111222333");

    let release_body = json!({
        "object_kind": "release",
        "project": { "path_with_namespace": "org/service-a" },
        "tag": "v1.2.0",
        "name": "v1.2.0",
        "description": "Notes",
        "commit": { "id": "aaa999" }
    })
    .to_string();
    let rel_ev = adapter
        .parse_webhook(&headers, release_body.as_bytes())
        .expect("parse release");
    assert_eq!(rel_ev.kind, CanonicalForgeEventKind::ReleasePublished);
    assert_eq!(rel_ev.ref_name, "refs/tags/v1.2.0");
    assert_eq!(rel_ev.release_tag.as_deref(), Some("v1.2.0"));
}

#[test]
fn bitbucket_verifies_hmac_and_normalizes_push_and_ci() {
    let adapter = adapter_for(GitProviderKind::Bitbucket).expect("bitbucket");
    let push_body = json!({
        "repository": { "full_name": "team/web-app" },
        "push": {
            "changes": [{
                "new": {
                    "type": "branch",
                    "name": "main",
                    "target": { "hash": "bb4455" }
                }
            }]
        }
    })
    .to_string();

    let sig = format!(
        "sha256={}",
        compute_hmac_sha256_hex("bb-secret", push_body.as_bytes()).expect("sig")
    );
    let mut headers = HeaderMap::new();
    headers.insert("x-hub-signature", sig.parse().expect("hdr"));
    headers.insert("x-event-key", "repo:push".parse().expect("hdr"));
    headers.insert("x-request-uuid", "req-42".parse().expect("hdr"));

    adapter
        .verify_webhook(&headers, push_body.as_bytes(), "bb-secret")
        .expect("valid bitbucket hmac");
    assert!(adapter
        .verify_webhook(&headers, push_body.as_bytes(), "bad")
        .is_err());

    let ev = adapter
        .parse_webhook(&headers, push_body.as_bytes())
        .expect("parse bb push");
    assert_eq!(ev.repo_full_name, "team/web-app");
    assert_eq!(ev.kind, CanonicalForgeEventKind::Push);
    assert_eq!(ev.ref_name, "refs/heads/main");
    assert_eq!(ev.commit_sha, "bb4455");
}

#[test]
fn azure_devops_verifies_bearer_and_normalizes_push_and_build() {
    let adapter = adapter_for(GitProviderKind::AzureDevops).expect("azure");
    let build_body = json!({
        "id": "az-evt-7",
        "eventType": "build.complete",
        "resource": {
            "result": "succeeded",
            "sourceBranch": "refs/heads/main",
            "sourceVersion": "az9988",
            "repository": {
                "name": "core-lib",
                "project": { "name": "Platform" }
            }
        }
    })
    .to_string();

    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer az-token".parse().expect("hdr"));
    adapter
        .verify_webhook(&headers, build_body.as_bytes(), "az-token")
        .expect("valid azure bearer");
    assert!(adapter
        .verify_webhook(&headers, build_body.as_bytes(), "wrong")
        .is_err());

    let ev = adapter
        .parse_webhook(&headers, build_body.as_bytes())
        .expect("parse azure build");
    assert_eq!(ev.repo_full_name, "Platform/core-lib");
    assert_eq!(ev.kind, CanonicalForgeEventKind::PipelineFinished);
    assert_eq!(ev.ci_passed, Some(true));
    assert_eq!(ev.commit_sha, "az9988");
}

#[test]
fn gitea_codeberg_and_gogs_verify_hmac_and_parse_push() {
    let payload = json!({
        "repository": { "full_name": "user/repo" },
        "ref": "refs/tags/v0.2.0",
        "after": "cc7788"
    })
    .to_string();
    let sig = compute_hmac_sha256_hex("sec", payload.as_bytes()).expect("sig");

    for (provider, sig_hdr, evt_hdr) in [
        (GitProviderKind::Gitea, "x-gitea-signature", "x-gitea-event"),
        (
            GitProviderKind::Codeberg,
            "x-forgejo-signature",
            "x-forgejo-event",
        ),
        (GitProviderKind::Gogs, "x-gogs-signature", "x-gogs-event"),
    ] {
        let adapter = adapter_for(provider).expect("adapter");
        let mut headers = HeaderMap::new();
        headers.insert(sig_hdr, sig.parse().expect("sig hdr"));
        headers.insert(evt_hdr, "push".parse().expect("evt hdr"));

        adapter
            .verify_webhook(&headers, payload.as_bytes(), "sec")
            .expect("verify");
        let ev = adapter
            .parse_webhook(&headers, payload.as_bytes())
            .expect("parse");
        assert_eq!(ev.provider, provider);
        assert_eq!(ev.kind, CanonicalForgeEventKind::TagCreated);
        assert_eq!(ev.ref_name, "refs/tags/v0.2.0");
    }
}
