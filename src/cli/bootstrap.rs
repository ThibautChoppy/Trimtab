//! Générateur de fichiers bootstrap minimalistes (`AGENTS.md`, `CLAUDE.md`) pointant vers Trimtab.

use std::path::{Path, PathBuf};

/// Cible du générateur bootstrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootstrapTarget {
    Agents,
    Claude,
    All,
}

impl BootstrapTarget {
    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value {
            "agents" => Some(Self::Agents),
            "claude" => Some(Self::Claude),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// Produit le contenu minimaliste d'entrée pour un agent sur un projet piloté par Trimtab.
pub fn render_bootstrap_markdown(project_id: &str, api_url: &str) -> String {
    format!(
        r#"# Protocole d'exécution — Projet `{project_id}` (piloté par Trimtab)

Ce projet est gouverné par le moteur déterministe **Trimtab**. Ne duplique pas les règles ici : demande systématiquement le paquet *Just-In-Time* correspondant à ta tâche active.

## Interfaces

- **MCP HTTP** : `{api_url}/mcp` (`get_task_context`, `claim_task`, `record_evidence`, `transition_task`, `open_wait`, `capture_inbox`, `vault_list`, `vault_read`, `resources_list`, `resources_search`, `graph_search`, `graph_semantic_search`)
- **API HTTP** : `{api_url}/v1/projects/{project_id}/...` (contrat : `{api_url}/openapi.json`)
- **CLI Windows (Docker)** : `.\trimtab.cmd task context --project {project_id} <TASK_ID> --json`

## Boucle de travail obligatoire

1. Récupérer ou créer la tâche, puis la revendiquer (`claim_task` avec ta session et `expected_version`).
2. Charger le paquet *Just-In-Time* (`get_task_context`) à chaque changement d'étape et respecter strictement les `rules` et `gates_next` renvoyés.
3. Enregistrer des preuves vérifiées (`record_evidence`) avant chaque transition.
4. En cas de blocage nécessitant une décision, un secret ou une validation humaine, ouvrir une attente (`open_wait`) — seul un humain peut résoudre une attente bloquante.
5. Capturer toute demande annexe dans l'Inbox (`capture_inbox`) ou utiliser `push_urgent_task` en cas d'urgence réelle.
"#
    )
}

/// Écrit les fichiers demandés dans `dir` et renvoie leurs chemins créés.
pub fn write_bootstrap_files(
    dir: &Path,
    project_id: &str,
    api_url: &str,
    target: BootstrapTarget,
) -> std::io::Result<Vec<PathBuf>> {
    let content = render_bootstrap_markdown(project_id, api_url);
    let filenames: &[&str] = match target {
        BootstrapTarget::Agents => &["AGENTS.md"],
        BootstrapTarget::Claude => &["CLAUDE.md"],
        BootstrapTarget::All => &["AGENTS.md", "CLAUDE.md"],
    };
    let mut written = Vec::with_capacity(filenames.len());
    for name in filenames {
        let path = dir.join(name);
        std::fs::write(&path, &content)?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::{render_bootstrap_markdown, write_bootstrap_files, BootstrapTarget};
    use tempfile::tempdir;

    #[test]
    fn renders_and_writes_minimal_bootstrap_files() {
        let md = render_bootstrap_markdown("trimtab", "http://127.0.0.1:7420");
        assert!(md.contains("get_task_context"));
        assert!(md.contains("http://127.0.0.1:7420/mcp"));
        assert!(md.contains("--project trimtab"));

        let dir = tempdir().expect("tempdir");
        let files = write_bootstrap_files(
            dir.path(),
            "trimtab",
            "http://127.0.0.1:7420",
            BootstrapTarget::All,
        )
        .expect("write");
        assert_eq!(files.len(), 2);
        assert!(dir.path().join("AGENTS.md").is_file());
        assert!(dir.path().join("CLAUDE.md").is_file());
    }
}
