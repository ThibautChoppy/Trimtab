use clap::Subcommand;

use crate::advisor::AdvisorEngine;

#[derive(Debug, Subcommand)]
pub enum AdvisorSubcommand {
    /// Propose un triage et dédoublonnage de l'Inbox (lecture seule).
    TriageInbox {
        #[arg(long, default_value = "default")]
        project: String,
        #[arg(long)]
        json: bool,
    },
    /// Détecte d'éventuelles contradictions entre une tâche et le vault (lecture seule).
    Contradictions {
        #[arg(long, default_value = "default")]
        project: String,
        task_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Revue « avocat du diable » avant clôture (lecture seule).
    Review {
        #[arg(long, default_value = "default")]
        project: String,
        task_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Synthèse de reprise pour une tâche suspendue ou en attente.
    ResumeBrief {
        #[arg(long, default_value = "default")]
        project: String,
        task_id: String,
        #[arg(long)]
        json: bool,
    },
}

pub async fn handle_advisor_cmd(
    advisor: &AdvisorEngine,
    sub: AdvisorSubcommand,
) -> Result<(), Box<dyn std::error::Error>> {
    let (report, json_out) = match sub {
        AdvisorSubcommand::TriageInbox { project, json } => {
            (advisor.triage_inbox(&project).await?, json)
        }
        AdvisorSubcommand::Contradictions {
            project,
            task_id,
            json,
        } => (
            advisor.check_contradictions(&project, &task_id).await?,
            json,
        ),
        AdvisorSubcommand::Review {
            project,
            task_id,
            json,
        } => (
            advisor.devils_advocate_review(&project, &task_id).await?,
            json,
        ),
        AdvisorSubcommand::ResumeBrief {
            project,
            task_id,
            json,
        } => (advisor.resume_brief(&project, &task_id).await?, json),
    };

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "[advisory_only={} | model={}]\n{}",
            report.advisory_only, report.model, report.summary
        );
    }
    Ok(())
}
