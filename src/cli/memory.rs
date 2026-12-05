use std::path::PathBuf;

use clap::Subcommand;

use crate::codegraph::MemoryEngine;
use crate::domain::ActorContext;

#[derive(Debug, Subcommand)]
pub enum MemorySubcommand {
    /// Indexe un vault Obsidian dans Qdrant (hors 90-Archives et 99-Pieces-jointes).
    IndexVault {
        #[arg(long, default_value = "default")]
        project: String,
        /// Chemin du vault (optionnel si `vault_dir` est défini dans `pack.yaml`).
        #[arg(long)]
        vault_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Synchronise les vecteurs des symboles code vers Qdrant (bascule atomique d'alias).
    SyncCode {
        #[arg(long, default_value = "default")]
        project: String,
        #[arg(long)]
        repo: String,
        #[arg(long)]
        json: bool,
    },
    /// Recherche hybride (Qdrant vault/code + graphe SQLite).
    Search {
        #[arg(long, default_value = "default")]
        project: String,
        query: String,
        #[arg(long, default_value_t = 8)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
}

pub async fn handle_memory_cmd(
    memory: &MemoryEngine,
    actor: &ActorContext,
    sub: MemorySubcommand,
) -> Result<(), Box<dyn std::error::Error>> {
    match sub {
        MemorySubcommand::IndexVault {
            project,
            vault_dir,
            json,
        } => {
            let report = memory
                .index_vault_resolved(actor, &project, vault_dir.as_deref())
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Vault {} -> alias {} (collection={}, bascule={}) : {} fichier(s), {} chunk(s)",
                    report.project_id,
                    report.collection_alias,
                    report.active_collection,
                    report.model_switched,
                    report.files_indexed,
                    report.chunks_upserted
                );
            }
            Ok(())
        }
        MemorySubcommand::SyncCode {
            project,
            repo,
            json,
        } => {
            let report = memory.sync_code_vectors(actor, &project, &repo).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Code {}/{} -> alias {} (collection={}, bascule={}) : {} symbole(s)",
                    report.project_id,
                    report.repo_id,
                    report.collection_alias,
                    report.active_collection,
                    report.model_switched,
                    report.symbols_synced
                );
            }
            Ok(())
        }
        MemorySubcommand::Search {
            project,
            query,
            limit,
            json,
        } => {
            let res = memory.hybrid_search(&project, &query, limit).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!(
                    "Source={} | {} note(s) vault | {} symbole(s) code | {} test(s) lié(s)",
                    res.source,
                    res.vault_hits.len(),
                    res.symbols.len(),
                    res.related_tests.len()
                );
            }
            Ok(())
        }
    }
}
