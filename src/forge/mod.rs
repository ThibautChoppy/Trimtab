use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;

static EPHEMERAL_SEQ: AtomicU64 = AtomicU64::new(1);

/// Providers Git supportés par la couche `ForgeAdapter` et le transport universel (D008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitProviderKind {
    Forgejo,
    Gitea,
    Codeberg,
    Gitlab,
    Github,
    Bitbucket,
    AzureDevops,
    Gogs,
    GenericGit,
}

impl GitProviderKind {
    /// Providers livrés en priorité au Lot 4a avant extension (D014).
    pub fn is_priority_v1(self) -> bool {
        matches!(self, Self::Forgejo | Self::Github | Self::GenericGit)
    }
}

/// Événements Git normalisés (indépendants de la forge source, D005 & D008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanonicalForgeEventKind {
    Push,
    PipelineFinished,
    TagCreated,
    ReleasePublished,
    PullRequestMerged,
}

/// Comportement imposé en cas de divergence détectée sur un miroir distant (D013).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DivergencePolicy {
    /// Aucun force-push automatique : blocage de la synchro et ouverture d'une `user_wait` bloquante.
    BlockWithUserWait,
}

#[derive(Debug, Error)]
pub enum EphemeralWorkspaceError {
    #[error("impossible de créer l'espace temporaire Git dans {path} : {source}")]
    CreateDir {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Espace de travail Git éphémère (`fetch -> travail -> clean`, D012).
/// Le répertoire est garanti supprimé au `Drop`, y compris en cas d'erreur ou de panic.
#[derive(Debug)]
pub struct EphemeralWorkspace {
    path: PathBuf,
}

impl EphemeralWorkspace {
    pub fn create(
        base_dir: &Path,
        project_id: &str,
        repo_id: &str,
    ) -> Result<Self, EphemeralWorkspaceError> {
        std::fs::create_dir_all(base_dir).map_err(|source| EphemeralWorkspaceError::CreateDir {
            path: base_dir.to_path_buf(),
            source,
        })?;

        let seq = EPHEMERAL_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let safe_project = sanitize_segment(project_id);
        let safe_repo = sanitize_segment(repo_id);
        let path = base_dir.join(format!("{safe_project}_{safe_repo}_{pid}_{seq}"));

        std::fs::create_dir_all(&path).map_err(|source| EphemeralWorkspaceError::CreateDir {
            path: path.clone(),
            source,
        })?;

        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for EphemeralWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn sanitize_segment(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::{CanonicalForgeEventKind, EphemeralWorkspace, GitProviderKind};

    #[test]
    fn forge_enums_roundtrip_and_priority() {
        let p: GitProviderKind = serde_json::from_str("\"azure_devops\"").expect("de");
        assert_eq!(p, GitProviderKind::AzureDevops);
        assert!(!p.is_priority_v1());
        assert!(GitProviderKind::Forgejo.is_priority_v1());
        assert!(GitProviderKind::Github.is_priority_v1());
        assert!(GitProviderKind::GenericGit.is_priority_v1());

        let e: CanonicalForgeEventKind = serde_json::from_str("\"release_published\"").expect("de");
        assert_eq!(e, CanonicalForgeEventKind::ReleasePublished);
    }

    #[test]
    fn ephemeral_workspace_cleans_up_on_drop() {
        let base = tempdir().expect("tempdir");
        let created_path;
        {
            let ws = EphemeralWorkspace::create(base.path(), "proj-a", "repo/1").expect("create");
            created_path = ws.path().to_path_buf();
            std::fs::write(created_path.join("marker.txt"), "ok").expect("write");
            assert!(created_path.exists());
        }
        assert!(
            !created_path.exists(),
            "l'espace éphémère doit être nettoyé au Drop (D012)"
        );
    }
}
