//! Extraction bornée et multi-dépôts du graphe de code pour la visualisation 2D/3D (V1.3, D007, D015).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::codegraph::{CodeGraphEngine, CodeGraphError, EdgeKind, SymbolKind};
use crate::pack::qdrant_collection_alias;
use crate::storage::StorageError;

pub const DEFAULT_NETWORK_LIMIT_NODES: usize = 800;
pub const MAX_NETWORK_LIMIT_NODES: usize = 3000;
const MAX_NETWORK_EDGES: usize = 15_000;

/// Paramètres de filtrage pour `GET /v1/projects/{id}/graph/network`.
#[derive(Debug, Clone)]
pub struct GraphNetworkFilter {
    pub repo_ids: Vec<String>,
    pub languages: Vec<String>,
    pub kinds: Vec<String>,
    pub include_orphans: bool,
    pub limit_nodes: usize,
    pub query: Option<String>,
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

/// Nœud de symbole renvoyé pour la visualisation 2D/3D.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNetworkResponse {
    pub project_id: String,
    pub repos: Vec<NetworkRepoSummary>,
    pub kinds: BTreeMap<String, usize>,
    pub languages: BTreeMap<String, usize>,
    pub nodes: Vec<NetworkNode>,
    pub edges: Vec<NetworkEdge>,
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
    /// Construit le graphe réseau multi-dépôts borné en priorisant les nœuds à plus fort degré (D015).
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
        let query_trimmed = filter
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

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
            // 1. Volumétrie globale par projet (requêtes indexées SQLite WAL).
            let total_files = count_table(conn, "SELECT COUNT(*) FROM code_files WHERE project_id = ?1", project_id)?;
            let total_symbols = count_table(conn, "SELECT COUNT(*) FROM code_symbols WHERE project_id = ?1", project_id)?;
            let total_edges = count_table(conn, "SELECT COUNT(*) FROM code_edges WHERE project_id = ?1", project_id)?;

            // 2. Compteurs globaux par dépôt, type de symbole et langage.
            let mut repo_files: BTreeMap<String, usize> = BTreeMap::new();
            {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT repo_id, COUNT(*) FROM code_files WHERE project_id = ?1 GROUP BY repo_id",
                    )
                    .map_err(StorageError::from)?;
                let rows = stmt
                    .query_map(params![project_id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })
                    .map_err(StorageError::from)?;
                for row in rows {
                    let (repo_id, cnt) = row.map_err(StorageError::from)?;
                    repo_files.insert(repo_id, usize::try_from(cnt).unwrap_or(0));
                }
            }

            let mut repo_nodes: BTreeMap<String, usize> = BTreeMap::new();
            {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT repo_id, COUNT(*) FROM code_symbols WHERE project_id = ?1 GROUP BY repo_id",
                    )
                    .map_err(StorageError::from)?;
                let rows = stmt
                    .query_map(params![project_id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })
                    .map_err(StorageError::from)?;
                for row in rows {
                    let (repo_id, cnt) = row.map_err(StorageError::from)?;
                    repo_nodes.insert(repo_id, usize::try_from(cnt).unwrap_or(0));
                }
            }

            let mut repo_commits: BTreeMap<String, String> = BTreeMap::new();
            let mut active_collection: Option<String> = None;
            {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT source_id, active_collection, last_fingerprint
                         FROM index_cursors
                         WHERE project_id = ?1 AND source_kind = 'code'
                         ORDER BY indexed_at DESC",
                    )
                    .map_err(StorageError::from)?;
                let rows = stmt
                    .query_map(params![project_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(StorageError::from)?;
                for row in rows {
                    let (source_id, col, last_fp) = row.map_err(StorageError::from)?;
                    if source_id.starts_with("codevec:") {
                        if active_collection.is_none() && !col.is_empty() {
                            active_collection = Some(col);
                        }
                    } else if !last_fp.is_empty() && last_fp != "directory" {
                        repo_commits.entry(source_id).or_insert(last_fp);
                    }
                }
            }

            let mut all_repo_ids: BTreeSet<String> = BTreeSet::new();
            for id in configured_repo_ids {
                all_repo_ids.insert(id);
            }
            for id in repo_files.keys() {
                all_repo_ids.insert(id.clone());
            }
            for id in repo_nodes.keys() {
                all_repo_ids.insert(id.clone());
            }

            let repos: Vec<NetworkRepoSummary> = all_repo_ids
                .into_iter()
                .map(|id| NetworkRepoSummary {
                    nodes_count: repo_nodes.get(&id).copied().unwrap_or(0),
                    files_count: repo_files.get(&id).copied().unwrap_or(0),
                    last_commit: repo_commits.get(&id).cloned(),
                    id,
                })
                .collect();

            let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
            {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT kind, COUNT(*) FROM code_symbols WHERE project_id = ?1 GROUP BY kind",
                    )
                    .map_err(StorageError::from)?;
                let rows = stmt
                    .query_map(params![project_id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })
                    .map_err(StorageError::from)?;
                for row in rows {
                    let (kind, cnt) = row.map_err(StorageError::from)?;
                    kinds.insert(kind, usize::try_from(cnt).unwrap_or(0));
                }
            }

            let mut languages: BTreeMap<String, usize> = BTreeMap::new();
            {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT LOWER(f.language), COUNT(*)
                         FROM code_symbols s
                         JOIN code_files f ON f.id = s.file_id
                         WHERE s.project_id = ?1
                         GROUP BY LOWER(f.language)",
                    )
                    .map_err(StorageError::from)?;
                let rows = stmt
                    .query_map(params![project_id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })
                    .map_err(StorageError::from)?;
                for row in rows {
                    let (lang, cnt) = row.map_err(StorageError::from)?;
                    languages.insert(lang, usize::try_from(cnt).unwrap_or(0));
                }
            }

            // 3. Sélection bornée des nœuds priorisés par degré (CTE SQLite sans chargement complet).
            let mut sql = String::from(
                "WITH deg AS (
                    SELECT sym_id, SUM(cnt) AS degree FROM (
                        SELECT src_symbol_id AS sym_id, COUNT(*) AS cnt
                        FROM code_edges
                        WHERE project_id = ?1 AND dst_symbol_id IS NOT NULL AND src_symbol_id != dst_symbol_id
                        GROUP BY src_symbol_id
                        UNION ALL
                        SELECT dst_symbol_id AS sym_id, COUNT(*) AS cnt
                        FROM code_edges
                        WHERE project_id = ?1 AND dst_symbol_id IS NOT NULL AND src_symbol_id != dst_symbol_id
                        GROUP BY dst_symbol_id
                    )
                    GROUP BY sym_id
                )
                SELECT s.id, s.repo_id, s.name, s.qualified_name, s.kind,
                       LOWER(f.language), f.path, s.start_line, s.end_line,
                       s.signature, COALESCE(deg.degree, 0) AS degree
                FROM code_symbols s
                JOIN code_files f ON f.id = s.file_id
                LEFT JOIN deg ON deg.sym_id = s.id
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
            if !filter.include_orphans {
                sql.push_str(" AND COALESCE(deg.degree, 0) > 0");
            }
            if let Some(q) = query_trimmed {
                let p_like = bind_vals.len() + 1;
                bind_vals.push(SqlValue::Text(format!("%{q}%")));
                sql.push_str(&format!(
                    " AND (s.name LIKE ?{p_like} OR s.qualified_name LIKE ?{p_like} OR f.path LIKE ?{p_like} OR s.signature LIKE ?{p_like})"
                ));
            }

            let fetch_limit = i64::try_from(limit_nodes.saturating_add(1)).unwrap_or(i64::MAX);
            let p_lim = bind_vals.len() + 1;
            bind_vals.push(SqlValue::Integer(fetch_limit));
            sql.push_str(&format!(
                " ORDER BY COALESCE(deg.degree, 0) DESC, (s.kind != 'module') DESC, s.id ASC LIMIT ?{p_lim}"
            ));

            let mut nodes = Vec::with_capacity(limit_nodes.min(1024));
            let mut stmt = conn.prepare(&sql).map_err(StorageError::from)?;
            let rows = stmt
                .query_map(params_from_iter(bind_vals.iter()), |row| {
                    let kind_raw: String = row.get(4)?;
                    let kind = SymbolKind::from_str_slug(&kind_raw).unwrap_or(SymbolKind::Function);
                    let deg_i64: i64 = row.get(10)?;
                    Ok(NetworkNode {
                        id: row.get(0)?,
                        repo_id: row.get(1)?,
                        name: row.get(2)?,
                        qualified_name: row.get(3)?,
                        kind,
                        language: row.get(5)?,
                        file_path: row.get(6)?,
                        start_line: row.get(7)?,
                        end_line: row.get(8)?,
                        signature: row.get(9)?,
                        degree: usize::try_from(deg_i64).unwrap_or(0),
                    })
                })
                .map_err(StorageError::from)?;

            let mut truncated = false;
            for row in rows {
                let node = row.map_err(StorageError::from)?;
                if nodes.len() < limit_nodes {
                    nodes.push(node);
                } else {
                    truncated = true;
                    break;
                }
            }

            // 4. Collecte en flux des arêtes internes à l'échantillon (empreinte RAM maîtrisée D015).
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

            Ok(GraphNetworkResponse {
                project_id: project_id.to_string(),
                repos,
                kinds,
                languages,
                nodes,
                edges,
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
