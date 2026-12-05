use clap::Subcommand;

use crate::codegraph::{CodeGraphEngine, ReindexRepoCmd};
use crate::domain::ActorContext;

#[derive(Debug, Subcommand)]
pub enum GraphSubcommand {
    /// Clone éphémère (`fetch -> travail -> clean`) et indexe incrémentalement un ou tous les dépôts.
    Reindex {
        #[arg(long, default_value = "default")]
        project: String,
        /// Identifiant du dépôt (résolu depuis repos.yaml si `--url` est omis).
        #[arg(long)]
        repo: Option<String>,
        /// URL de clone explicite (optionnelle si le dépôt est déclaré dans repos.yaml).
        #[arg(long)]
        url: Option<String>,
        /// Ré-indexe tous les dépôts du projet ayant `codegraph.enabled: true` dans repos.yaml.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        token_env: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Recherche des symboles dans le graphe de code.
    Search {
        #[arg(long, default_value = "default")]
        project: String,
        query: String,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Affiche la définition exacte d'un symbole.
    Symbol {
        #[arg(long, default_value = "default")]
        project: String,
        name: String,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Liste les appelants d'un symbole.
    Callers {
        #[arg(long, default_value = "default")]
        project: String,
        symbol: String,
        #[arg(long, default_value_t = 40)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Liste les cibles appelées par un symbole.
    Callees {
        #[arg(long, default_value = "default")]
        project: String,
        symbol: String,
        #[arg(long, default_value_t = 40)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Analyse l'impact et les tests liés à un symbole ou fichier.
    Impact {
        #[arg(long, default_value = "default")]
        project: String,
        target: String,
        #[arg(long, default_value_t = 2)]
        depth: usize,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
}

pub fn handle_graph_cmd(
    codegraph: &CodeGraphEngine,
    actor: &ActorContext,
    sub: GraphSubcommand,
) -> Result<(), Box<dyn std::error::Error>> {
    match sub {
        GraphSubcommand::Reindex {
            project,
            repo,
            url,
            all,
            branch,
            token_env,
            json,
        } => {
            if all {
                let batch = codegraph.reindex_all_enabled(actor, &project)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&batch)?);
                } else {
                    println!(
                        "Graphe {} (batch --all) : {}/{} dépôt(s) indexé(s), {} erreur(s)",
                        batch.project_id, batch.succeeded, batch.total_repos, batch.failed
                    );
                }
                return Ok(());
            }
            let repo_id = repo
                .ok_or("spécifiez --repo <id> (résolu dans repos.yaml ou avec --url) ou --all")?;
            let report = codegraph.reindex_configured_repo(
                actor,
                ReindexRepoCmd {
                    project_id: project,
                    repo_id,
                    clone_url: url,
                    branch,
                    auth_token_env: token_env,
                },
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Graphe {} / {} : {} scannés, {} indexés, {} inchangés, {} supprimés ({} symboles, {} arêtes)",
                    report.project_id,
                    report.repo_id,
                    report.files_scanned,
                    report.files_indexed,
                    report.files_skipped,
                    report.files_removed,
                    report.symbols_indexed,
                    report.edges_indexed
                );
            }
            Ok(())
        }
        GraphSubcommand::Search {
            project,
            query,
            repo,
            limit,
            json,
        } => {
            let symbols = codegraph.search_symbols(&project, &query, repo.as_deref(), limit)?;
            print_symbols(&symbols, json)
        }
        GraphSubcommand::Symbol {
            project,
            name,
            repo,
            json,
        } => {
            let symbols = codegraph.get_symbol(&project, &name, repo.as_deref(), 20)?;
            print_symbols(&symbols, json)
        }
        GraphSubcommand::Callers {
            project,
            symbol,
            limit,
            json,
        } => {
            let rels = codegraph.callers(&project, &symbol, limit)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rels)?);
            } else {
                for r in rels {
                    let src = r
                        .symbol
                        .as_ref()
                        .map(|s| format!("{} ({}:{})", s.qualified_name, s.file_path, r.line))
                        .unwrap_or_else(|| r.target_name.clone());
                    println!("[{}] {}", r.edge_kind.as_str(), src);
                }
            }
            Ok(())
        }
        GraphSubcommand::Callees {
            project,
            symbol,
            limit,
            json,
        } => {
            let rels = codegraph.callees(&project, &symbol, limit)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rels)?);
            } else {
                for r in rels {
                    println!("[{}] {} (L{})", r.edge_kind.as_str(), r.target_name, r.line);
                }
            }
            Ok(())
        }
        GraphSubcommand::Impact {
            project,
            target,
            depth,
            limit,
            json,
        } => {
            let report = codegraph.impact(&project, &target, depth, limit)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Impact '{}' (profondeur {}) : {} direct(s), {} impacté(s), {} test(s) lié(s)",
                    report.target,
                    report.max_depth,
                    report.direct_symbols.len(),
                    report.impacted_symbols.len(),
                    report.related_tests.len()
                );
            }
            Ok(())
        }
    }
}

fn print_symbols(
    symbols: &[crate::codegraph::CodeSymbol],
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if json {
        println!("{}", serde_json::to_string_pretty(symbols)?);
    } else if symbols.is_empty() {
        println!("Aucun symbole trouvé.");
    } else {
        for s in symbols {
            println!(
                "[{}] {} ({}:{}-{})",
                s.kind.as_str(),
                s.qualified_name,
                s.file_path,
                s.start_line,
                s.end_line
            );
        }
    }
    Ok(())
}
