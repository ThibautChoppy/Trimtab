//! Transport Git 100 % éphémère (`fetch -> push ciblé -> clean`, D012)
//! avec garde-fou strict anti-force-push sur divergence miroir (D013).

use std::path::Path;
use std::process::Command;

use reqwest::Client;
use serde_json::json;

use crate::forge::{EphemeralWorkspace, ForgeError, GitProviderKind};
use crate::pack::repos::{MirrorDef, RepoDef};
use crate::security::resolve_secret;

/// Résultat typé d'une tentative de réplication Git vers un miroir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportOutcome {
    Synced {
        synced_sha: String,
    },
    /// Divergence détectée (`non-fast-forward` / `rejected`) : aucun force-push autorisé (D013).
    Diverged {
        details: String,
    },
    /// Erreur transitoire (réseau, auth, timeout) : éligible aux retries.
    TransientError {
        details: String,
    },
}

/// Exécute `fetch -> push ciblé (sans --force) -> clean` dans un `EphemeralWorkspace` (D012/D013).
pub fn replicate_ref_ephemeral(
    work_dir: &Path,
    project_id: &str,
    repo: &RepoDef,
    mirror: &MirrorDef,
    ref_name: &str,
) -> Result<TransportOutcome, ForgeError> {
    let ws =
        EphemeralWorkspace::create(work_dir, project_id, &format!("{}_{}", repo.id, mirror.id))?;
    let source_token = resolve_opt_secret(repo.source.token_env.as_deref())?;
    let mirror_token = resolve_opt_secret(mirror.token_env.as_deref())?;

    // 1. Initialise un dépôt bare temporaire dans l'espace éphémère.
    let init_out = git_base(ws.path(), None)
        .arg("init")
        .arg("--bare")
        .output()?;
    if !init_out.status.success() {
        return Ok(TransportOutcome::TransientError {
            details: compact_stderr(&init_out.stderr),
        });
    }

    // 2. Fetch ciblé de la seule référence concernée depuis la forge source.
    let refspec = format!("{ref_name}:{ref_name}");
    let fetch_out = git_base(ws.path(), source_token.as_deref())
        .arg("fetch")
        .arg("--no-tags")
        .arg(&repo.source.clone_url)
        .arg(&refspec)
        .output()?;
    if !fetch_out.status.success() {
        return Ok(TransportOutcome::TransientError {
            details: format!(
                "fetch source échoué : {}",
                compact_stderr(&fetch_out.stderr)
            ),
        });
    }

    let synced_sha = resolve_local_ref_sha(ws.path(), ref_name).unwrap_or_default();

    // 3. Push strictement fast-forward vers le miroir (JAMAIS `--force` — D013).
    let push_out = git_base(ws.path(), mirror_token.as_deref())
        .arg("push")
        .arg(&mirror.clone_url)
        .arg(&refspec)
        .output()?;

    if push_out.status.success() {
        return Ok(TransportOutcome::Synced { synced_sha });
    }

    let stderr = compact_stderr(&push_out.stderr);
    if is_divergence_stderr(&stderr) {
        return Ok(TransportOutcome::Diverged { details: stderr });
    }

    Ok(TransportOutcome::TransientError { details: stderr })
    // `ws` est garanti nettoyé au Drop ici (D012).
}

/// Synchronise optionnellement une release vers l'API GitHub après réplication du tag.
pub async fn sync_github_release(
    http: &Client,
    mirror: &MirrorDef,
    tag: &str,
    name: Option<&str>,
    body: Option<&str>,
) -> Result<(), String> {
    if !mirror.sync_releases || mirror.provider != GitProviderKind::Github {
        return Ok(());
    }
    let token = resolve_opt_secret(mirror.token_env.as_deref())
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "jeton GitHub manquant pour la synchronisation de release".to_string())?;

    let api_base = mirror
        .base_url
        .as_deref()
        .unwrap_or("https://api.github.com")
        .trim_end_matches('/');
    let url = format!("{api_base}/repos/{}/releases", mirror.repo);

    let resp = http
        .post(&url)
        .bearer_auth(token)
        .header("user-agent", "trimtab")
        .header("accept", "application/vnd.github+json")
        .json(&json!({
            "tag_name": tag,
            "name": name.unwrap_or(tag),
            "body": body.unwrap_or("")
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;

    let status = resp.status();
    // 201 Created ou 422 (release déjà existante sur ce tag) sont considérés idempotents.
    if status.is_success() || status.as_u16() == 422 {
        return Ok(());
    }
    let text = resp.text().await.unwrap_or_default();
    let short: String = text.chars().take(200).collect();
    Err(format!(
        "API GitHub release HTTP {} : {}",
        status.as_u16(),
        short
    ))
}

fn git_base(repo_dir: &Path, token: Option<&str>) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo_dir);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if let Some(tok) = token {
        if !tok.is_empty() {
            cmd.arg("-c")
                .arg(format!("http.extraHeader=AUTHORIZATION: bearer {tok}"));
        }
    }
    cmd
}

fn resolve_local_ref_sha(repo_dir: &Path, ref_name: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_dir)
        .arg("rev-parse")
        .arg(ref_name)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sha.is_empty() {
        None
    } else {
        Some(sha)
    }
}

fn resolve_opt_secret(env_name: Option<&str>) -> Result<Option<String>, ForgeError> {
    match env_name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(var) => Ok(resolve_secret(var)?),
        None => Ok(None),
    }
}

fn compact_stderr(bytes: &[u8]) -> String {
    let raw = String::from_utf8_lossy(bytes);
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Détecte les rejets Git liés à un historique miroir divergent (D013).
pub fn is_divergence_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("non-fast-forward")
        || lower.contains("fetch first")
        || lower.contains("cannot lock ref")
        || (lower.contains("rejected") && lower.contains("updates were rejected"))
}
