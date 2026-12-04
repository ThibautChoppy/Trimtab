//! Adaptateurs forges communautaires complémentaires sur le trait `ForgeAdapter`
//! (Gitea, Codeberg, Gogs, GitLab, Bitbucket, Azure DevOps — D008, Lot 4b).

use axum::http::HeaderMap;
use serde_json::Value;

use crate::forge::adapters::{
    constant_time_token_eq, header_str, json_str, parse_git_forge_json, verify_hmac_sha256,
    ForgeAdapter, NormalizedForgeEvent,
};
use crate::forge::{CanonicalForgeEventKind, ForgeError, GitProviderKind};

// ---------------------------------------------------------------------------
// 1. Gitea / Codeberg / Gogs (HMAC-SHA256 + format Forgejo/Gitea)
// ---------------------------------------------------------------------------

pub struct GiteaLikeAdapter {
    provider: GitProviderKind,
}

impl GiteaLikeAdapter {
    pub const fn new(provider: GitProviderKind) -> Self {
        Self { provider }
    }
}

impl ForgeAdapter for GiteaLikeAdapter {
    fn provider(&self) -> GitProviderKind {
        self.provider
    }

    fn verify_webhook(
        &self,
        headers: &HeaderMap,
        raw_body: &[u8],
        secret: &str,
    ) -> Result<(), ForgeError> {
        let sig = header_str(headers, "x-gitea-signature")
            .or_else(|| header_str(headers, "x-forgejo-signature"))
            .or_else(|| header_str(headers, "x-gogs-signature"))
            .or_else(|| header_str(headers, "x-hub-signature-256"))
            .ok_or(ForgeError::InvalidWebhookSignature)?;
        verify_hmac_sha256(secret, raw_body, sig)
    }

    fn parse_webhook(
        &self,
        headers: &HeaderMap,
        raw_body: &[u8],
    ) -> Result<NormalizedForgeEvent, ForgeError> {
        let event_name = header_str(headers, "x-gitea-event")
            .or_else(|| header_str(headers, "x-forgejo-event"))
            .or_else(|| header_str(headers, "x-gogs-event"))
            .unwrap_or("push");
        let delivery_id = header_str(headers, "x-gitea-delivery")
            .or_else(|| header_str(headers, "x-forgejo-delivery"))
            .or_else(|| header_str(headers, "x-gogs-delivery"))
            .map(str::to_string);
        let body: Value = serde_json::from_slice(raw_body)
            .map_err(|e| ForgeError::InvalidPayload(e.to_string()))?;
        parse_git_forge_json(self.provider, event_name, delivery_id, &body)
    }
}

// ---------------------------------------------------------------------------
// 2. GitLab (self-hosted & SaaS — `X-Gitlab-Token`)
// ---------------------------------------------------------------------------

pub struct GitlabAdapter;

impl ForgeAdapter for GitlabAdapter {
    fn provider(&self) -> GitProviderKind {
        GitProviderKind::Gitlab
    }

    fn verify_webhook(
        &self,
        headers: &HeaderMap,
        _raw_body: &[u8],
        secret: &str,
    ) -> Result<(), ForgeError> {
        let token =
            header_str(headers, "x-gitlab-token").ok_or(ForgeError::InvalidWebhookSignature)?;
        constant_time_token_eq(secret, token)
    }

    fn parse_webhook(
        &self,
        headers: &HeaderMap,
        raw_body: &[u8],
    ) -> Result<NormalizedForgeEvent, ForgeError> {
        let body: Value = serde_json::from_slice(raw_body)
            .map_err(|e| ForgeError::InvalidPayload(e.to_string()))?;
        let repo_full_name = body
            .get("project")
            .and_then(|p| p.get("path_with_namespace"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ForgeError::InvalidPayload("project.path_with_namespace manquant".to_string())
            })?
            .to_string();
        let delivery_id = header_str(headers, "x-gitlab-event-uuid").map(str::to_string);
        let object_kind = json_str(&body, "object_kind").unwrap_or("");

        match object_kind {
            "push" | "tag_push" => {
                let ref_name = json_str(&body, "ref")
                    .unwrap_or("refs/heads/main")
                    .to_string();
                let commit_sha = json_str(&body, "after").unwrap_or("").to_string();
                let kind = if object_kind == "tag_push" || ref_name.starts_with("refs/tags/") {
                    CanonicalForgeEventKind::TagCreated
                } else {
                    CanonicalForgeEventKind::Push
                };
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::Gitlab,
                    repo_full_name,
                    kind,
                    ref_name,
                    commit_sha,
                    ci_passed: None,
                    release_tag: None,
                    release_name: None,
                    release_body: None,
                    delivery_id,
                })
            }
            "pipeline" => {
                let attrs = body.get("object_attributes").unwrap_or(&body);
                let status = json_str(attrs, "status").unwrap_or("pending");
                let raw_ref = json_str(attrs, "ref").unwrap_or("main");
                let is_tag = attrs.get("tag").and_then(Value::as_bool).unwrap_or(false);
                let ref_name = if is_tag {
                    format!("refs/tags/{raw_ref}")
                } else {
                    format!("refs/heads/{raw_ref}")
                };
                let sha = json_str(attrs, "sha").unwrap_or("").to_string();
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::Gitlab,
                    repo_full_name,
                    kind: CanonicalForgeEventKind::PipelineFinished,
                    ref_name,
                    commit_sha: sha,
                    ci_passed: Some(status == "success"),
                    release_tag: None,
                    release_name: None,
                    release_body: None,
                    delivery_id,
                })
            }
            "release" => {
                let tag = json_str(&body, "tag")
                    .ok_or_else(|| {
                        ForgeError::InvalidPayload("champ GitLab 'tag' manquant".to_string())
                    })?
                    .to_string();
                let sha = body
                    .get("commit")
                    .and_then(|c| c.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::Gitlab,
                    repo_full_name,
                    kind: CanonicalForgeEventKind::ReleasePublished,
                    ref_name: format!("refs/tags/{tag}"),
                    commit_sha: sha,
                    ci_passed: None,
                    release_tag: Some(tag),
                    release_name: json_str(&body, "name").map(str::to_string),
                    release_body: json_str(&body, "description").map(str::to_string),
                    delivery_id,
                })
            }
            "merge_request" => {
                let attrs = body.get("object_attributes").unwrap_or(&body);
                let state = json_str(attrs, "state").unwrap_or("");
                if state != "merged" {
                    return Err(ForgeError::IgnoredEvent(
                        "merge_request GitLab non fusionnée".to_string(),
                    ));
                }
                let target_branch = json_str(attrs, "target_branch").unwrap_or("main");
                let sha = json_str(attrs, "merge_commit_sha")
                    .unwrap_or("")
                    .to_string();
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::Gitlab,
                    repo_full_name,
                    kind: CanonicalForgeEventKind::PullRequestMerged,
                    ref_name: format!("refs/heads/{target_branch}"),
                    commit_sha: sha,
                    ci_passed: None,
                    release_tag: None,
                    release_name: None,
                    release_body: None,
                    delivery_id,
                })
            }
            other => Err(ForgeError::IgnoredEvent(format!(
                "object_kind GitLab non géré : '{other}'"
            ))),
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Bitbucket (Cloud & Data Center — HMAC `X-Hub-Signature`)
// ---------------------------------------------------------------------------

pub struct BitbucketAdapter;

impl ForgeAdapter for BitbucketAdapter {
    fn provider(&self) -> GitProviderKind {
        GitProviderKind::Bitbucket
    }

    fn verify_webhook(
        &self,
        headers: &HeaderMap,
        raw_body: &[u8],
        secret: &str,
    ) -> Result<(), ForgeError> {
        let sig = header_str(headers, "x-hub-signature-256")
            .or_else(|| header_str(headers, "x-hub-signature"))
            .ok_or(ForgeError::InvalidWebhookSignature)?;
        verify_hmac_sha256(secret, raw_body, sig)
    }

    fn parse_webhook(
        &self,
        headers: &HeaderMap,
        raw_body: &[u8],
    ) -> Result<NormalizedForgeEvent, ForgeError> {
        let event_key = header_str(headers, "x-event-key").unwrap_or("repo:push");
        let delivery_id = header_str(headers, "x-request-uuid").map(str::to_string);
        let body: Value = serde_json::from_slice(raw_body)
            .map_err(|e| ForgeError::InvalidPayload(e.to_string()))?;
        let repo_full_name = body
            .get("repository")
            .and_then(|r| r.get("full_name"))
            .and_then(Value::as_str)
            .ok_or_else(|| ForgeError::InvalidPayload("repository.full_name manquant".to_string()))?
            .to_string();

        match event_key {
            "repo:push" => {
                let change_new = body
                    .get("push")
                    .and_then(|p| p.get("changes"))
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|c| c.get("new"))
                    .ok_or_else(|| {
                        ForgeError::InvalidPayload("push.changes[0].new manquant".to_string())
                    })?;
                let ref_type = json_str(change_new, "type").unwrap_or("branch");
                let name = json_str(change_new, "name").unwrap_or("main");
                let sha = change_new
                    .get("target")
                    .and_then(|t| t.get("hash"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let (kind, ref_name) = if ref_type == "tag" {
                    (
                        CanonicalForgeEventKind::TagCreated,
                        format!("refs/tags/{name}"),
                    )
                } else {
                    (CanonicalForgeEventKind::Push, format!("refs/heads/{name}"))
                };
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::Bitbucket,
                    repo_full_name,
                    kind,
                    ref_name,
                    commit_sha: sha,
                    ci_passed: None,
                    release_tag: None,
                    release_name: None,
                    release_body: None,
                    delivery_id,
                })
            }
            "repo:commit_status_updated" => {
                let cs = body.get("commit_status").unwrap_or(&body);
                let state = json_str(cs, "state").unwrap_or("");
                let branch = json_str(cs, "refname").unwrap_or("main");
                let sha = cs
                    .get("commit")
                    .and_then(|c| c.get("hash"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::Bitbucket,
                    repo_full_name,
                    kind: CanonicalForgeEventKind::PipelineFinished,
                    ref_name: format!("refs/heads/{branch}"),
                    commit_sha: sha,
                    ci_passed: Some(state.eq_ignore_ascii_case("SUCCESSFUL")),
                    release_tag: None,
                    release_name: None,
                    release_body: None,
                    delivery_id,
                })
            }
            "pullrequest:fulfilled" => {
                let pr = body.get("pullrequest").unwrap_or(&body);
                let branch = pr
                    .get("destination")
                    .and_then(|d| d.get("branch"))
                    .and_then(|b| b.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("main");
                let sha = pr
                    .get("merge_commit")
                    .and_then(|m| m.get("hash"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::Bitbucket,
                    repo_full_name,
                    kind: CanonicalForgeEventKind::PullRequestMerged,
                    ref_name: format!("refs/heads/{branch}"),
                    commit_sha: sha,
                    ci_passed: None,
                    release_tag: None,
                    release_name: None,
                    release_body: None,
                    delivery_id,
                })
            }
            other => Err(ForgeError::IgnoredEvent(format!(
                "événement Bitbucket non géré : '{other}'"
            ))),
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Azure DevOps Repos (Service Hooks)
// ---------------------------------------------------------------------------

pub struct AzureDevopsAdapter;

impl ForgeAdapter for AzureDevopsAdapter {
    fn provider(&self) -> GitProviderKind {
        GitProviderKind::AzureDevops
    }

    fn verify_webhook(
        &self,
        headers: &HeaderMap,
        raw_body: &[u8],
        secret: &str,
    ) -> Result<(), ForgeError> {
        if let Some(sig) = header_str(headers, "x-hub-signature-256") {
            return verify_hmac_sha256(secret, raw_body, sig);
        }
        if let Some(tok) = header_str(headers, "x-trimtab-webhook-secret") {
            return constant_time_token_eq(secret, tok);
        }
        if let Some(auth) = header_str(headers, "authorization") {
            if let Some(bearer) = auth.strip_prefix("Bearer ") {
                return constant_time_token_eq(secret, bearer.trim());
            }
        }
        Err(ForgeError::InvalidWebhookSignature)
    }

    fn parse_webhook(
        &self,
        _headers: &HeaderMap,
        raw_body: &[u8],
    ) -> Result<NormalizedForgeEvent, ForgeError> {
        let body: Value = serde_json::from_slice(raw_body)
            .map_err(|e| ForgeError::InvalidPayload(e.to_string()))?;
        let event_type = json_str(&body, "eventType").ok_or_else(|| {
            ForgeError::InvalidPayload("eventType Azure DevOps manquant".to_string())
        })?;
        let delivery_id = json_str(&body, "id").map(str::to_string);
        let res = body.get("resource").unwrap_or(&body);

        let repo_full_name = extract_azure_repo_name(res).ok_or_else(|| {
            ForgeError::InvalidPayload("resource.repository.name manquant".to_string())
        })?;

        match event_type {
            "git.push" => {
                let ref_upd = res
                    .get("refUpdates")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .ok_or_else(|| {
                        ForgeError::InvalidPayload("resource.refUpdates[0] manquant".to_string())
                    })?;
                let ref_name = json_str(ref_upd, "name")
                    .unwrap_or("refs/heads/main")
                    .to_string();
                let sha = json_str(ref_upd, "newObjectId").unwrap_or("").to_string();
                let kind = if ref_name.starts_with("refs/tags/") {
                    CanonicalForgeEventKind::TagCreated
                } else {
                    CanonicalForgeEventKind::Push
                };
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::AzureDevops,
                    repo_full_name,
                    kind,
                    ref_name,
                    commit_sha: sha,
                    ci_passed: None,
                    release_tag: None,
                    release_name: None,
                    release_body: None,
                    delivery_id,
                })
            }
            "build.complete" => {
                let result = json_str(res, "result")
                    .or_else(|| json_str(res, "status"))
                    .unwrap_or("");
                let ref_name = json_str(res, "sourceBranch")
                    .unwrap_or("refs/heads/main")
                    .to_string();
                let sha = json_str(res, "sourceVersion").unwrap_or("").to_string();
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::AzureDevops,
                    repo_full_name,
                    kind: CanonicalForgeEventKind::PipelineFinished,
                    ref_name,
                    commit_sha: sha,
                    ci_passed: Some(result.eq_ignore_ascii_case("succeeded")),
                    release_tag: None,
                    release_name: None,
                    release_body: None,
                    delivery_id,
                })
            }
            "git.pullrequest.merged" => {
                let ref_name = json_str(res, "targetRefName")
                    .unwrap_or("refs/heads/main")
                    .to_string();
                let sha = res
                    .get("lastMergeCommit")
                    .and_then(|c| c.get("commitId"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Ok(NormalizedForgeEvent {
                    provider: GitProviderKind::AzureDevops,
                    repo_full_name,
                    kind: CanonicalForgeEventKind::PullRequestMerged,
                    ref_name,
                    commit_sha: sha,
                    ci_passed: None,
                    release_tag: None,
                    release_name: None,
                    release_body: None,
                    delivery_id,
                })
            }
            other => Err(ForgeError::IgnoredEvent(format!(
                "événement Azure DevOps non géré : '{other}'"
            ))),
        }
    }
}

fn extract_azure_repo_name(res: &Value) -> Option<String> {
    let repo = res.get("repository")?;
    let name = repo.get("name").and_then(Value::as_str)?;
    if let Some(proj) = repo
        .get("project")
        .and_then(|p| p.get("name"))
        .and_then(Value::as_str)
    {
        Some(format!("{proj}/{name}"))
    } else {
        Some(name.to_string())
    }
}
