use clap::Subcommand;

use crate::codegraph::{CodeGraphEngine, MemoryEngine, ReindexRepoCmd, SymbolSearchFilter};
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
    /// Recherche des symboles dans le graphe de code (filtrable par repo, langage et préfixe de chemin).
    Search {
        #[arg(long, default_value = "default")]
        project: String,
        query: String,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long)]
        path_prefix: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Recherche sémantique vectorielle sur les symboles du graphe de code (Qdrant + repli SQLite).
    SemanticSearch {
        #[arg(long, default_value = "default")]
        project: String,
        query: String,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long)]
        path_prefix: Option<String>,
        #[arg(long, default_value_t = 15)]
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

pub async fn handle_graph_cmd(
    codegraph: &CodeGraphEngine,
    memory: &MemoryEngine,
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
                let mut batch = codegraph.reindex_all_enabled(actor, &project)?;
                for rep in &mut batch.reports {
                    let (sync_rep, sync_warn) = memory
                        .sync_code_vectors_if_enabled(actor, &project, &rep.repo_id)
                        .await;
                    rep.vector_sync = sync_rep;
                    rep.vector_sync_warning = sync_warn;
                }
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
            let mut report = codegraph.reindex_configured_repo(
                actor,
                ReindexRepoCmd {
                    project_id: project.clone(),
                    repo_id: repo_id.clone(),
                    clone_url: url,
                    branch,
                    auth_token_env: token_env,
                },
            )?;
            let (sync_rep, sync_warn) = memory
                .sync_code_vectors_if_enabled(actor, &project, &repo_id)
                .await;
            report.vector_sync = sync_rep;
            report.vector_sync_warning = sync_warn;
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
            language,
            path_prefix,
            limit,
            json,
        } => {
            let symbols = codegraph.search_symbols_filtered(
                &project,
                &query,
                SymbolSearchFilter {
                    repo_id: repo.as_deref(),
                    language: language.as_deref(),
                    path_prefix: path_prefix.as_deref(),
                },
                limit,
            )?;
            print_symbols(&symbols, json)
        }
        GraphSubcommand::SemanticSearch {
            project,
            query,
            repo,
            language,
            path_prefix,
            limit,
            json,
        } => {
            let res = memory
                .semantic_code_search(
                    &project,
                    &query,
                    SymbolSearchFilter {
                        repo_id: repo.as_deref(),
                        language: language.as_deref(),
                        path_prefix: path_prefix.as_deref(),
                    },
                    limit,
                )
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else if res.hits.is_empty() {
                println!("Aucun symbole trouvé (source={}).", res.source);
            } else {
                println!("Source={} ({} résultat(s)) :", res.source, res.hits.len());
                for h in &res.hits {
                    println!(
                        "  [{:.2}] [{}] {} ({}:{}-{})",
                        h.score,
                        h.symbol.kind.as_str(),
                        h.symbol.qualified_name,
                        h.symbol.file_path,
                        h.symbol.start_line,
                        h.symbol.end_line
                    );
                }
            }
            Ok(())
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
