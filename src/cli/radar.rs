use clap::Subcommand;

use crate::domain::ActorContext;
use crate::pack::{PackStore, ResourceFilter, ResourceStatus};
use crate::radar::{RadarEngine, RadarFindingStatus, RadarScanOptions};

#[derive(Debug, Subcommand)]
pub enum ResourcesSubcommand {
    /// Liste les ressources déclarées dans `resources.yaml`.
    List {
        #[arg(long, default_value = "default")]
        project: String,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Recherche dans le catalogue de ressources approuvées du projet.
    Search {
        #[arg(long, default_value = "default")]
        project: String,
        query: String,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum RadarSubcommand {
    /// Liste les fiches de veille technologique persistées en SQLite (`radar_findings`).
    List {
        #[arg(long, default_value = "default")]
        project: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Lance un scan Tech Radar (releases suivies + découverte émergente, advisory_only: true).
    Scan {
        #[arg(long, default_value = "default")]
        project: String,
        #[arg(long = "query")]
        queries: Vec<String>,
        #[arg(long, default_value_t = 10)]
        min_stars: u64,
        #[arg(long, default_value_t = 5000)]
        max_stars: u64,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
}

pub fn handle_resources_cmd(
    packs: &PackStore,
    sub: ResourcesSubcommand,
) -> Result<(), Box<dyn std::error::Error>> {
    match sub {
        ResourcesSubcommand::List {
            project,
            category,
            status,
            tag,
            limit,
            json,
        } => {
            let pack = packs
                .get(&project)
                .ok_or_else(|| format!("projet introuvable : '{project}'"))?;
            let st = status.as_deref().and_then(ResourceStatus::from_str_slug);
            let list = pack.resources.search(&ResourceFilter {
                query: None,
                category: category.as_deref(),
                status: st,
                tag: tag.as_deref(),
                limit,
            });
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "project_id": project,
                        "categories": pack.resources.categories,
                        "resources": list
                    }))?
                );
            } else if list.is_empty() {
                println!("Aucune ressource trouvée pour le projet '{project}'.");
            } else {
                for r in list {
                    println!(
                        "[{}] {} ({}) — {} | {}",
                        r.status.as_str(),
                        r.name,
                        r.category,
                        r.url,
                        r.why
                    );
                }
            }
            Ok(())
        }
        ResourcesSubcommand::Search {
            project,
            query,
            category,
            status,
            tag,
            limit,
            json,
        } => {
            let pack = packs
                .get(&project)
                .ok_or_else(|| format!("projet introuvable : '{project}'"))?;
            let st = status.as_deref().and_then(ResourceStatus::from_str_slug);
            let list = pack.resources.search(&ResourceFilter {
                query: Some(&query),
                category: category.as_deref(),
                status: st,
                tag: tag.as_deref(),
                limit,
            });
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "project_id": project,
                        "query": query,
                        "resources": list
                    }))?
                );
            } else if list.is_empty() {
                println!("Aucune ressource ne correspond à '{query}'.");
            } else {
                for r in list {
                    println!("[{}] {} ({}) — {}", r.status.as_str(), r.name, r.id, r.url);
                }
            }
            Ok(())
        }
    }
}

pub async fn handle_radar_cmd(
    radar: &RadarEngine,
    actor: &ActorContext,
    sub: RadarSubcommand,
) -> Result<(), Box<dyn std::error::Error>> {
    match sub {
        RadarSubcommand::List {
            project,
            status,
            limit,
            json,
        } => {
            let st = status
                .as_deref()
                .and_then(RadarFindingStatus::from_str_slug);
            let findings = radar.list_findings(&project, st, limit)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "advisory_only": true,
                        "project_id": project,
                        "findings": findings
                    }))?
                );
            } else if findings.is_empty() {
                println!("Aucune fiche de veille pour le projet '{project}'.");
            } else {
                for f in findings {
                    println!(
                        "[{} | {}] {} ({}) — {}",
                        f.id,
                        f.status.as_str(),
                        f.title,
                        f.kind.as_str(),
                        f.url
                    );
                }
            }
            Ok(())
        }
        RadarSubcommand::Scan {
            project,
            queries,
            min_stars,
            max_stars,
            dry_run,
            json,
        } => {
            let opts = RadarScanOptions {
                queries,
                min_stars,
                max_stars,
                dry_run,
                ..RadarScanOptions::default()
            };
            let report = radar.scan_project(actor, &project, &opts).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Tech Radar [{}] (advisory_only=true, advisor={}) : {} ressource(s) vérifiée(s), {} requête(s), {} nouvelle(s) fiche(s), {} doublon(s)",
                    report.project_id,
                    report.advisor_enabled,
                    report.resources_checked,
                    report.queries_executed,
                    report.findings_created,
                    report.findings_skipped_duplicate
                );
            }
            Ok(())
        }
    }
}
