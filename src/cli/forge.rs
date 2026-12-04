use clap::Subcommand;

use crate::domain::ActorContext;
use crate::forge::ForgeEngine;

#[derive(Debug, Subcommand)]
pub enum RepoSubcommand {
    /// Affiche l'état de synchronisation des dépôts et les derniers jobs de réplication.
    Status {
        #[arg(long, default_value = "default")]
        project: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Déclenche une réplication éphémère ciblée vers les miroirs d'un dépôt.
    Sync {
        #[arg(long, default_value = "default")]
        project: String,
        #[arg(long)]
        repo: String,
        #[arg(long, default_value = "refs/heads/main")]
        ref_name: String,
        #[arg(long, default_value = "")]
        sha: String,
        #[arg(long)]
        json: bool,
    },
    /// Traite les jobs de réplication en attente ou en retry.
    ProcessJobs {
        #[arg(long, default_value = "default")]
        project: String,
        #[arg(long, default_value_t = 20)]
        max_jobs: usize,
        #[arg(long)]
        json: bool,
    },
}

pub async fn handle_repo_cmd(
    forge: &ForgeEngine,
    actor: &ActorContext,
    sub: RepoSubcommand,
) -> Result<(), Box<dyn std::error::Error>> {
    match sub {
        RepoSubcommand::Status {
            project,
            limit,
            json,
        } => {
            let states = forge.list_sync_states(&project, limit)?;
            let jobs = forge.list_replication_jobs(&project, limit)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "sync_states": states,
                        "jobs": jobs
                    }))?
                );
            } else if states.is_empty() {
                println!("Aucun état de réplication enregistré pour '{project}'.");
            } else {
                for s in states {
                    println!(
                        "{} ({} -> {}) : status={} synced={:?} wait={:?}",
                        s.repo_id,
                        s.local_provider,
                        s.mirror_target,
                        s.sync_status,
                        s.last_synced_sha,
                        s.blocking_wait_id
                    );
                }
            }
            Ok(())
        }
        RepoSubcommand::Sync {
            project,
            repo,
            ref_name,
            sha,
            json,
        } => {
            let enqueued = forge.enqueue_manual_sync(actor, &project, &repo, &ref_name, &sha)?;
            let report = forge.process_pending_jobs(&project, 10).await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "enqueued": enqueued,
                        "process": report
                    }))?
                );
            } else {
                println!(
                    "Synchro {}/{} : {} enfilé(s), {} réussi(s), {} bloqué(s) divergence, {} erreur(s)",
                    project,
                    repo,
                    enqueued,
                    report.succeeded,
                    report.blocked_diverged,
                    report.failed
                );
            }
            Ok(())
        }
        RepoSubcommand::ProcessJobs {
            project,
            max_jobs,
            json,
        } => {
            let report = forge.process_pending_jobs(&project, max_jobs).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Jobs {} : {} traités ({} OK, {} divergence bloquée, {} échec)",
                    project,
                    report.processed,
                    report.succeeded,
                    report.blocked_diverged,
                    report.failed
                );
            }
            Ok(())
        }
    }
}
