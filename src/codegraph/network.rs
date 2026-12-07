//! Extraction bornée multi-dépôts + analytique Louvain/PageRank/Ponts (V1.3–V1.4, D007, D015).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::codegraph::bridges::{
    analyze_cross_repo_bridges, CompactSymbol, CrossRepoEdge, RepoBridgeSummary,
};
use crate::codegraph::community::{
    compute_graph_metrics, detect_louvain_communities, label_communities_tfidf,
};
use crate::codegraph::viz_cache::{
    build_cache_key, compute_ast_revision, load_analytics_from_db, load_community_labels,
    store_analytics_in_db, upsert_community_label, CachedGraphAnalytics, CommunityLabelRow,
    GraphCommunityMeta, NodeAnalytics,
};
use crate::codegraph::{CodeGraphEngine, CodeGraphError, EdgeKind, SymbolKind};
use crate::pack::qdrant_collection_alias;
use crate::storage::StorageError;

pub const DEFAULT_NETWORK_LIMIT_NODES: usize = 800;
pub const MAX_NETWORK_LIMIT_NODES: usize = 35_000;
const MAX_NETWORK_EDGES: usize = 60_000;
const MAX_AST_COMMUNITIES: usize = 24;

/// Paramètres de filtrage pour `GET /v1/projects/{id}/graph/network`.
#[derive(Debug, Clone)]
pub struct GraphNetworkFilter {
    pub repo_ids: Vec<String>,
    pub languages: Vec<String>,
    pub kinds: Vec<String>,
    pub include_orphans: bool,
    pub limit_nodes: usize,
    pub query: Option<String>,
    pub compact: bool,
    pub include_cross_edges: bool,
}

impl Default for GraphNetworkFilter {
    fn default() -> Self {
        Self {
            repo_ids: Vec::new(),
            languages: Vec::new(),
            kinds: Vec::new(),
            include_orphans: true,
            limit_nodes: DEFAULT_NETWORK_LIMIT_NODES,
            query: None,
            compact: false,
            include_cross_edges: true,
        }
    }
}

/// Résumé d'un dépôt dans le graphe réseau multi-dépôts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkRepoSummary {
    pub id: String,
    pub nodes_count: usize,
    pub files_count: usize,
    pub last_commit: Option<String>,
}

/// Nœud de symbole enrichi (Louvain, PageRank, couplage fan-in/out, ponts, couverture) pour visualisation 2D/3D.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetworkNode {
    pub id: i64,
    pub repo_id: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: SymbolKind,
    pub language: String,
    pub file_path: String,
    pub start_line: i64,
    pub end_line: i64,
    pub signature: String,
    pub degree: usize,
    #[serde(default)]
    pub community_id: usize,
    #[serde(default)]
    pub pagerank: f32,
    #[serde(default)]
    pub fan_in: usize,
    #[serde(default)]
    pub fan_out: usize,
    #[serde(default)]
    pub bridge_score: usize,
    #[serde(default)]
    pub island_id: usize,
    #[serde(default)]
    pub island_size: usize,
    #[serde(default)]
    pub doc_covered: bool,
    #[serde(default)]
    pub test_covered: bool,
}

/// Arête orientée entre deux nœuds présents dans l'échantillon retourné.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkEdge {
    pub source: i64,
    pub target: i64,
    pub kind: EdgeKind,
}

/// Provenance vectorielle et volumétrie réelle du projet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkProvenance {
    pub model: String,
    pub dimensions: Option<usize>,
    pub collection_alias: String,
    pub active_collection: Option<String>,
    pub total_files: usize,
    pub total_symbols: usize,
    pub total_edges: usize,
}

/// Réponse structurée de `GET /v1/projects/{id}/graph/network`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNetworkResponse {
    pub project_id: String,
    pub revision: String,
    pub repos: Vec<NetworkRepoSummary>,
    pub kinds: BTreeMap<String, usize>,
    pub languages: BTreeMap<String, usize>,
    pub nodes: Vec<NetworkNode>,
    pub edges: Vec<NetworkEdge>,
    #[serde(default)]
    pub communities: Vec<GraphCommunityMeta>,
    #[serde(default)]
    pub bridges: Vec<RepoBridgeSummary>,
    #[serde(default)]
    pub cross_edges: Vec<CrossRepoEdge>,
    pub provenance: NetworkProvenance,
    pub truncated: bool,
}

/// Parse un paramètre CSV facultatif en liste dédupliquée et normalisée.
pub fn parse_csv_filter(raw: Option<&str>, lowercase: bool) -> Vec<String> {
    let Some(input) = raw else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for part in input.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let normalized = if lowercase {
            trimmed.to_ascii_lowercase()
        } else {
            trimmed.to_string()
        };
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    out
}

impl CodeGraphEngine {
    /// Calcule ou restitue depuis le cache mémoire/SQLite l'analytique complète du graphe AST
    /// (communautés Louvain, PageRank, degrés, îlots, ponts inter-dépôts et labels TF-IDF).
    pub fn compute_or_load_graph_analytics(
        &self,
        project_id: &str,
    ) -> Result<Arc<CachedGraphAnalytics>, CodeGraphError> {
        let _ = self.require_project(project_id)?;
        let revision = compute_ast_revision(&self.db, project_id)?;
        let cache_key = build_cache_key(&["ast_analytics_v1", project_id, &revision]);

        if let Some(mem_hit) = self.viz_cache.get_analytics(&cache_key) {
            return Ok(mem_hit);
        }
        if let Some(db_hit) = load_analytics_from_db(&self.db, &cache_key)? {
            let arc = Arc::new(db_hit);
            self.viz_cache.put_analytics(cache_key, Arc::clone(&arc));
            return Ok(arc);
        }

        let computed = self.db.with_conn(|conn| {
            // 1. Charge les symboles compacts du projet (empreinte ~4 Mo pour 31k symboles).
            let mut symbols = Vec::new();
            let mut id_to_idx: HashMap<i64, usize> = HashMap::new();
            {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT s.id, s.repo_id, s.kind, s.name, s.qualified_name, f.path,
                                (s.doc_comment IS NOT NULL AND TRIM(s.doc_comment) != '')
                         FROM code_symbols s
                         JOIN code_files f ON f.id = s.file_id
                         WHERE s.project_id = ?1
                         ORDER BY s.id ASC",
                    )
                    .map_err(StorageError::from)?;
                let rows = stmt
                    .query_map(params![project_id], |r| {
                        Ok(CompactSymbol {
                            id: r.get(0)?,
                            repo_id: r.get(1)?,
                            kind: r.get(2)?,
                            name: r.get(3)?,
                            qualified_name: r.get(4)?,
                            file_path: r.get(5)?,
                            has_doc: r.get::<_, i64>(6)? != 0,
                        })
                    })
                    .map_err(StorageError::from)?;
                for row in rows {
                    let sym = row.map_err(StorageError::from)?;
                    id_to_idx.insert(sym.id, symbols.len());
                    symbols.push(sym);
                }
            }

            // 2. Charge les arêtes résolues en flux.
            let mut directed_edges: Vec<(usize, usize)> = Vec::new();
            let mut weighted_edges: Vec<(usize, usize, f64)> = Vec::new();
            let mut test_covered_ids: HashSet<i64> = HashSet::new();
            {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT src_symbol_id, dst_symbol_id, kind
                         FROM code_edges
                         WHERE project_id = ?1 AND dst_symbol_id IS NOT NULL AND src_symbol_id != dst_symbol_id",
                    )
                    .map_err(StorageError::from)?;
                let rows = stmt
                    .query_map(params![project_id], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(StorageError::from)?;
                for row in rows {
                    let (src_id, dst_id, kind) = row.map_err(StorageError::from)?;
                    if kind == EdgeKind::Tests.as_str() {
                        test_covered_ids.insert(dst_id);
                    }
                    if let (Some(&u), Some(&v)) = (id_to_idx.get(&src_id), id_to_idx.get(&dst_id)) {
                        directed_edges.push((u, v));
                        let weight = match kind.as_str() {
                            "calls" | "implements" | "extends" => 1.5,
                            "uses_type" => 1.2,
                            "tests" => 0.8,
                            _ => 1.0,
                        };
                        weighted_edges.push((u, v, weight));
                    }
                }
            }

            // 3. Ponts inter-dépôts + injection dans le graphe Louvain pour cohérence cross-repo.
            let bridge_analysis = analyze_cross_repo_bridges(conn, project_id, &symbols, 2400)?;
            for ce in &bridge_analysis.cross_edges {
                if let (Some(&u), Some(&v)) = (id_to_idx.get(&ce.source), id_to_idx.get(&ce.target)) {
                    weighted_edges.push((u, v, 0.9));
                }
            }

            let metrics = compute_graph_metrics(symbols.len(), &directed_edges);
            let louvain =
                detect_louvain_communities(symbols.len(), &weighted_edges, MAX_AST_COMMUNITIES);

            // 4. Nommage TF-IDF des communautés
            let mut comm_texts: BTreeMap<usize, Vec<String>> = BTreeMap::new();
            let mut comm_sizes: BTreeMap<usize, usize> = BTreeMap::new();
            for (idx, sym) in symbols.iter().enumerate() {
                let cid = louvain.assignments.get(idx).copied().unwrap_or(0);
                *comm_sizes.entry(cid).or_insert(0) += 1;
                let entry = comm_texts.entry(cid).or_default();
                if entry.len() < 160 {
                    entry.push(format!("{} {}", sym.qualified_name, sym.file_path));
                }
            }
            let auto_labels = label_communities_tfidf(&comm_texts);
            let label_by_id: HashMap<usize, (String, Vec<String>)> = auto_labels
                .into_iter()
                .map(|l| (l.community_id, (l.label, l.keywords)))
                .collect();

            let mut communities = Vec::with_capacity(comm_sizes.len());
            for (cid, size) in comm_sizes {
                let (auto_label, keywords) = label_by_id
                    .get(&cid)
                    .cloned()
                    .unwrap_or_else(|| (format!("Territoire #{cid}"), Vec::new()));
                communities.push(GraphCommunityMeta {
                    id: cid,
                    size,
                    auto_label,
                    llm_label: None,
                    llm_summary: None,
                    keywords,
                });
            }
            communities.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.id.cmp(&b.id)));

            let mut by_symbol = HashMap::with_capacity(symbols.len());
            for (idx, sym) in symbols.iter().enumerate() {
                let cid = louvain.assignments.get(idx).copied().unwrap_or(0);
                let fi = metrics.fan_in.get(idx).copied().unwrap_or(0);
                let fo = metrics.fan_out.get(idx).copied().unwrap_or(0);
                let pr = metrics.pagerank.get(idx).copied().unwrap_or(0.0);
                let isl_id = metrics.island_id.get(idx).copied().unwrap_or(0);
                let isl_sz = metrics.island_size.get(idx).copied().unwrap_or(1);
                let b_score = bridge_analysis.bridge_scores.get(&sym.id).copied().unwrap_or(0);
                let is_test_sym = sym.name.starts_with("test_")
                    || sym.name.starts_with("Test")
                    || sym.file_path.contains("/tests/")
                    || sym.file_path.starts_with("tests/");

                by_symbol.insert(
                    sym.id,
                    NodeAnalytics {
                        symbol_id: sym.id,
                        community_id: u32::try_from(cid).unwrap_or(0),
                        pagerank: pr as f32,
                        fan_in: u32::try_from(fi).unwrap_or(u32::MAX),
                        fan_out: u32::try_from(fo).unwrap_or(u32::MAX),
                        bridge_score: u32::try_from(b_score).unwrap_or(u32::MAX),
                        island_id: u32::try_from(isl_id).unwrap_or(0),
                        island_size: u32::try_from(isl_sz).unwrap_or(1),
                        doc_covered: sym.has_doc,
                        test_covered: is_test_sym || test_covered_ids.contains(&sym.id),
                    },
                );
            }

            Ok::<_, CodeGraphError>(CachedGraphAnalytics {
                project_id: project_id.to_string(),
                revision: revision.clone(),
                modularity: louvain.modularity,
                by_symbol,
                communities,
                bridges: bridge_analysis.bridges,
                cross_edges: bridge_analysis.cross_edges,
            })
        })?;

        // Enregistre les labels TF-IDF initiaux et l'analytique dans SQLite + mémoire.
        for comm in &computed.communities {
            let _ = upsert_community_label(
                &self.db,
                project_id,
                "ast",
                &revision,
                &CommunityLabelRow {
                    community_id: comm.id,
                    auto_label: comm.auto_label.clone(),
                    llm_label: None,
                    llm_summary: None,
                    model: None,
                },
            );
        }
        store_analytics_in_db(&self.db, &cache_key, &computed)?;

        let arc = Arc::new(computed);
        self.viz_cache.put_analytics(cache_key, Arc::clone(&arc));
        Ok(arc)
    }

    /// Retourne `(revision, communities)` fusionnées avec les éventuels noms LLM mis en cache.
    pub fn list_ast_communities_with_labels(
        &self,
        project_id: &str,
    ) -> Result<(String, Vec<GraphCommunityMeta>), CodeGraphError> {
        let analytics = self.compute_or_load_graph_analytics(project_id)?;
        let labels = load_community_labels(&self.db, project_id, "ast", &analytics.revision)?;
        let merged = merge_community_labels(&analytics.communities, &labels);
        Ok((analytics.revision.clone(), merged))
    }

    /// Construit le graphe réseau multi-dépôts borné (jusqu'à 35 000 nœuds) enrichi par l'analytique V1.4.
    pub fn graph_network(
        &self,
        project_id: &str,
        filter: &GraphNetworkFilter,
    ) -> Result<GraphNetworkResponse, CodeGraphError> {
        let pack = self
            .packs
            .get(project_id)
            .ok_or_else(|| CodeGraphError::ProjectNotFound(project_id.to_string()))?;

        let limit_nodes = filter.limit_nodes.clamp(1, MAX_NETWORK_LIMIT_NODES);
        let compact_mode = filter.compact || limit_nodes > 3000;
        let query_trimmed = filter
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let analytics = self.compute_or_load_graph_analytics(project_id)?;
        let cached_labels = load_community_labels(&self.db, project_id, "ast", &analytics.revision)
            .unwrap_or_default();
        let communities = merge_community_labels(&analytics.communities, &cached_labels);

        let collection_alias = qdrant_collection_alias(project_id, "code");
        let emb_profile = &pack.inference.code_embeddings;
        let model = if emb_profile.is_enabled() {
            emb_profile
                .model
                .clone()
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| emb_profile.preset.as_str().to_string())
        } else {
            "off".to_string()
        };
        let dimensions = emb_profile.dimensions;
        let configured_repo_ids: Vec<String> = pack
            .repos
            .repositories
            .iter()
            .filter(|r| r.codegraph.enabled)
            .map(|r| r.id.clone())
            .collect();

        self.db.with_conn(|conn| {
            let total_files = count_table(
                conn,
                "SELECT COUNT(*) FROM code_files WHERE project_id = ?1",
                project_id,
            )?;
            let total_symbols = count_table(
                conn,
                "SELECT COUNT(*) FROM code_symbols WHERE project_id = ?1",
                project_id,
            )?;
            let total_edges = count_table(
                conn,
                "SELECT COUNT(*) FROM code_edges WHERE project_id = ?1",
                project_id,
            )?;

            let repos = collect_repo_summaries(conn, project_id, &configured_repo_ids)?;
            let active_collection = read_active_code_collection(conn, project_id)?;
            let kinds = collect_grouped_counts(
                conn,
                "SELECT kind, COUNT(*) FROM code_symbols WHERE project_id = ?1 GROUP BY kind",
                project_id,
            )?;
            let languages = collect_grouped_counts(
                conn,
                "SELECT LOWER(f.language), COUNT(*)
                 FROM code_symbols s
                 JOIN code_files f ON f.id = s.file_id
                 WHERE s.project_id = ?1
                 GROUP BY LOWER(f.language)",
                project_id,
            )?;

            // Requête SQLite légère sans CTE `GROUP BY` sur 270k arêtes : le degré exact vient de `analytics`.
            let mut sql = String::from(
                "SELECT s.id, s.repo_id, s.name, s.qualified_name, s.kind,
                        LOWER(f.language), f.path, s.start_line, s.end_line, s.signature
                 FROM code_symbols s
                 JOIN code_files f ON f.id = s.file_id
                 WHERE s.project_id = ?1",
            );
            let mut bind_vals: Vec<SqlValue> = vec![SqlValue::Text(project_id.to_string())];

            if !filter.repo_ids.is_empty() {
                append_in_clause(&mut sql, &mut bind_vals, "s.repo_id", &filter.repo_ids);
            }
            if !filter.languages.is_empty() {
                append_in_clause(
                    &mut sql,
                    &mut bind_vals,
                    "LOWER(f.language)",
                    &filter.languages,
                );
            }
            if !filter.kinds.is_empty() {
                append_in_clause(&mut sql, &mut bind_vals, "LOWER(s.kind)", &filter.kinds);
            }
            if let Some(q) = query_trimmed {
                let p_like = bind_vals.len() + 1;
                bind_vals.push(SqlValue::Text(format!("%{q}%")));
                sql.push_str(&format!(
                    " AND (s.name LIKE ?{p_like} OR s.qualified_name LIKE ?{p_like} OR f.path LIKE ?{p_like} OR s.signature LIKE ?{p_like})"
                ));
            }

            let mut all_candidates = Vec::with_capacity(total_symbols.min(35_000));
            let mut stmt = conn.prepare(&sql).map_err(StorageError::from)?;
            let rows = stmt
                .query_map(params_from_iter(bind_vals.iter()), |row| {
                    let id: i64 = row.get(0)?;
                    let kind_raw: String = row.get(4)?;
                    let kind = SymbolKind::from_str_slug(&kind_raw).unwrap_or(SymbolKind::Function);
                    let sig: String = row.get(9)?;
                    Ok(NetworkNode {
                        id,
                        repo_id: row.get(1)?,
                        name: row.get(2)?,
                        qualified_name: row.get(3)?,
                        kind,
                        language: row.get(5)?,
                        file_path: row.get(6)?,
                        start_line: row.get(7)?,
                        end_line: row.get(8)?,
                        signature: if compact_mode { String::new() } else { sig },
                        degree: 0,
                        community_id: 0,
                        pagerank: 0.0,
                        fan_in: 0,
                        fan_out: 0,
                        bridge_score: 0,
                        island_id: 0,
                        island_size: 1,
                        doc_covered: false,
                        test_covered: false,
                    })
                })
                .map_err(StorageError::from)?;

            for row in rows {
                let mut node = row.map_err(StorageError::from)?;
                if let Some(meta) = analytics.by_symbol.get(&node.id) {
                    let fi = meta.fan_in as usize;
                    let fo = meta.fan_out as usize;
                    node.degree = fi.saturating_add(fo);
                    node.community_id = meta.community_id as usize;
                    node.pagerank = meta.pagerank;
                    node.fan_in = fi;
                    node.fan_out = fo;
                    node.bridge_score = meta.bridge_score as usize;
                    node.island_id = meta.island_id as usize;
                    node.island_size = meta.island_size as usize;
                    node.doc_covered = meta.doc_covered;
                    node.test_covered = meta.test_covered;
                }
                if !filter.include_orphans && node.degree == 0 {
                    continue;
                }
                all_candidates.push(node);
            }

            // Priorisation déterministe par degré décroissant, puis hors-module, puis id.
            all_candidates.sort_by(|a, b| {
                b.degree
                    .cmp(&a.degree)
                    .then_with(|| (a.kind == SymbolKind::Module).cmp(&(b.kind == SymbolKind::Module)))
                    .then_with(|| a.id.cmp(&b.id))
            });

            let truncated = all_candidates.len() > limit_nodes;
            all_candidates.truncate(limit_nodes);
            let nodes = all_candidates;

            // Collecte en flux des arêtes internes à l'échantillon
            let selected_ids: HashSet<i64> = nodes.iter().map(|n| n.id).collect();
            let mut edges = Vec::new();
            if !selected_ids.is_empty() {
                let mut edge_stmt = conn
                    .prepare_cached(
                        "SELECT src_symbol_id, dst_symbol_id, kind
                         FROM code_edges
                         WHERE project_id = ?1
                           AND dst_symbol_id IS NOT NULL
                           AND src_symbol_id != dst_symbol_id",
                    )
                    .map_err(StorageError::from)?;
                let mut seen_edges: HashSet<(i64, i64, EdgeKind)> = HashSet::new();
                let edge_rows = edge_stmt
                    .query_map(params![project_id], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(StorageError::from)?;
                for row in edge_rows {
                    let (src, dst, kind_raw) = row.map_err(StorageError::from)?;
                    if !selected_ids.contains(&src) || !selected_ids.contains(&dst) {
                        continue;
                    }
                    let kind = EdgeKind::from_str_slug(&kind_raw).unwrap_or(EdgeKind::Calls);
                    if seen_edges.insert((src, dst, kind)) {
                        edges.push(NetworkEdge {
                            source: src,
                            target: dst,
                            kind,
                        });
                        if edges.len() >= MAX_NETWORK_EDGES {
                            break;
                        }
                    }
                }
            }

            let cross_edges: Vec<CrossRepoEdge> = if filter.include_cross_edges {
                analytics
                    .cross_edges
                    .iter()
                    .filter(|ce| selected_ids.contains(&ce.source) && selected_ids.contains(&ce.target))
                    .take(1500)
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };

            Ok(GraphNetworkResponse {
                project_id: project_id.to_string(),
                revision: analytics.revision.clone(),
                repos,
                kinds,
                languages,
                nodes,
                edges,
                communities,
                bridges: analytics.bridges.clone(),
                cross_edges,
                provenance: NetworkProvenance {
                    model,
                    dimensions,
                    collection_alias,
                    active_collection,
                    total_files,
                    total_symbols,
                    total_edges,
                },
                truncated,
            })
        })
    }
}

fn merge_community_labels(
    communities: &[GraphCommunityMeta],
    cached: &HashMap<usize, CommunityLabelRow>,
) -> Vec<GraphCommunityMeta> {
    communities
        .iter()
        .map(|c| {
            let mut copy = c.clone();
            if let Some(row) = cached.get(&c.id) {
                copy.llm_label = row.llm_label.clone();
                copy.llm_summary = row.llm_summary.clone();
            }
            copy
        })
        .collect()
}

fn collect_repo_summaries(
    conn: &rusqlite::Connection,
    project_id: &str,
    configured_repo_ids: &[String],
) -> Result<Vec<NetworkRepoSummary>, CodeGraphError> {
    let repo_files = collect_grouped_counts(
        conn,
        "SELECT repo_id, COUNT(*) FROM code_files WHERE project_id = ?1 GROUP BY repo_id",
        project_id,
    )?;
    let repo_nodes = collect_grouped_counts(
        conn,
        "SELECT repo_id, COUNT(*) FROM code_symbols WHERE project_id = ?1 GROUP BY repo_id",
        project_id,
    )?;
    let mut repo_commits: BTreeMap<String, String> = BTreeMap::new();
    {
        let mut stmt = conn
            .prepare_cached(
                "SELECT source_id, last_fingerprint
                 FROM index_cursors
                 WHERE project_id = ?1 AND source_kind = 'code'
                 ORDER BY indexed_at DESC",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![project_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(StorageError::from)?;
        for row in rows {
            let (source_id, last_fp) = row.map_err(StorageError::from)?;
            if !source_id.starts_with("codevec:") && !last_fp.is_empty() && last_fp != "directory" {
                repo_commits.entry(source_id).or_insert(last_fp);
            }
        }
    }

    let mut all_repo_ids: BTreeSet<String> = BTreeSet::new();
    for id in configured_repo_ids {
        all_repo_ids.insert(id.clone());
    }
    for id in repo_files.keys() {
        all_repo_ids.insert(id.clone());
    }
    for id in repo_nodes.keys() {
        all_repo_ids.insert(id.clone());
    }

    Ok(all_repo_ids
        .into_iter()
        .map(|id| NetworkRepoSummary {
            nodes_count: repo_nodes.get(&id).copied().unwrap_or(0),
            files_count: repo_files.get(&id).copied().unwrap_or(0),
            last_commit: repo_commits.get(&id).cloned(),
            id,
        })
        .collect())
}

fn read_active_code_collection(
    conn: &rusqlite::Connection,
    project_id: &str,
) -> Result<Option<String>, CodeGraphError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT active_collection
             FROM index_cursors
             WHERE project_id = ?1 AND source_kind = 'code' AND source_id LIKE 'codevec:%'
             ORDER BY indexed_at DESC
             LIMIT 1",
        )
        .map_err(StorageError::from)?;
    let mut rows = stmt
        .query_map(params![project_id], |r| r.get::<_, String>(0))
        .map_err(StorageError::from)?;
    if let Some(first) = rows.next() {
        let val = first.map_err(StorageError::from)?;
        if !val.is_empty() {
            return Ok(Some(val));
        }
    }
    Ok(None)
}

fn collect_grouped_counts(
    conn: &rusqlite::Connection,
    sql: &str,
    project_id: &str,
) -> Result<BTreeMap<String, usize>, CodeGraphError> {
    let mut out = BTreeMap::new();
    let mut stmt = conn.prepare_cached(sql).map_err(StorageError::from)?;
    let rows = stmt
        .query_map(params![project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(StorageError::from)?;
    for row in rows {
        let (k, cnt) = row.map_err(StorageError::from)?;
        out.insert(k, usize::try_from(cnt).unwrap_or(0));
    }
    Ok(out)
}

fn count_table(
    conn: &rusqlite::Connection,
    sql: &str,
    project_id: &str,
) -> Result<usize, CodeGraphError> {
    let mut stmt = conn.prepare_cached(sql).map_err(StorageError::from)?;
    let cnt: i64 = stmt
        .query_row(params![project_id], |r| r.get(0))
        .map_err(StorageError::from)?;
    Ok(usize::try_from(cnt).unwrap_or(0))
}

fn append_in_clause(
    sql: &mut String,
    bind_vals: &mut Vec<SqlValue>,
    column: &str,
    values: &[String],
) {
    sql.push_str(" AND ");
    sql.push_str(column);
    sql.push_str(" IN (");
    for (idx, val) in values.iter().enumerate() {
        if idx > 0 {
            sql.push_str(", ");
        }
        let placeholder = bind_vals.len() + 1;
        bind_vals.push(SqlValue::Text(val.clone()));
        sql.push_str(&format!("?{placeholder}"));
    }
    sql.push(')');
}

#[cfg(test)]
mod tests {
    use super::parse_csv_filter;

    #[test]
    fn csv_filter_trims_deduplicates_and_normalizes() {
        let parsed = parse_csv_filter(Some(" Rust, typescript , rust , , PYTHON "), true);
        assert_eq!(parsed, vec!["rust", "typescript", "python"]);
        let raw = parse_csv_filter(Some("repo-A, repo-B, repo-A"), false);
        assert_eq!(raw, vec!["repo-A", "repo-B"]);
        assert!(parse_csv_filter(None, true).is_empty());
    }
}
