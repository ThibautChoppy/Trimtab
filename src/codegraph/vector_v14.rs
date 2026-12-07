//! Moteur V1.4 de cartes vectorielles UMAP/PCA 2D/3D, Télescope Sémantique (*Live Query Beacon*),
//! Radar Code <-> Doc (*Semantic Twins & Drift*) et nommage LLM des territoires (D003, D006, D015).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::codegraph::bridges::{
    detect_lexical_code_doc_drift, OrphanDocEntry, SemanticDriftReport, SemanticTwin,
    UndocumentedIsland,
};
use crate::codegraph::community::{detect_louvain_communities, label_communities_tfidf};
use crate::codegraph::manifold::{
    build_cosine_knn, fit_umap_2d_3d, project_out_of_sample_umap, FuzzyEdge,
};
use crate::codegraph::memory::{MemoryEngine, MemoryError};
use crate::codegraph::pca::{
    fit_spectral_manifold_pca, l2_normalize_f32, normalize_coords_isotropic_3d,
    project_out_of_sample_pca, QuantizedUnitVectors,
};
use crate::codegraph::qdrant::ScrolledPointMeta;
use crate::codegraph::viz_cache::{
    build_cache_key, load_community_labels, load_manifold_from_db, store_manifold_in_db,
    upsert_community_label, CachedCommunityInfo, CachedManifold, CachedVectorPoint,
    CommunityLabelRow,
};
use crate::codegraph::{CodeSymbol, SymbolSearchFilter};
use crate::inference::{ChatClient, ChatProvider, ChatRequest, EmbeddingClient, EmbeddingProvider};
use crate::pack::{qdrant_collection_alias, LoadedPack};
use crate::storage::StorageError;

pub const MAX_VECTOR_MAP_SAMPLE: usize = 35_000;
const DEFAULT_KNN_K: usize = 12;
const MAX_RETURNED_KNN_EDGES: usize = 45_000;
const MAX_VEC_COMMUNITIES: usize = 24;

/// Paramètres de requête pour `GET /v1/projects/{id}/vectors/map` (rétrocompatible V1.3 + V1.4).
#[derive(Debug, Clone)]
pub struct VectorMapQuery {
    pub scope: String,
    pub repo_id: Option<String>,
    pub vault_id: Option<String>,
    pub sample_limit: usize,
    pub projection: String,
    pub dims: usize,
    pub k: usize,
    pub include_edges: bool,
    pub include_both: bool,
}

impl Default for VectorMapQuery {
    fn default() -> Self {
        Self {
            scope: "code".to_string(),
            repo_id: None,
            vault_id: None,
            sample_limit: 600,
            projection: "pca".to_string(),
            dims: 2,
            k: DEFAULT_KNN_K,
            include_edges: false,
            include_both: false,
        }
    }
}

/// Résumé d'un cluster/groupe (dépôt ou vault) dans la carte vectorielle.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VectorMapGroup {
    pub id: String,
    pub count: usize,
}

/// Point projeté en 2D/3D (PCA et/ou UMAP) avec communauté Louvain et score de couplage bi-espace.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VectorMapPoint {
    pub id: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub z: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_z: Option<f64>,
    pub label: String,
    pub group: String,
    pub repo_id: Option<String>,
    pub vault_id: Option<String>,
    pub file_path: String,
    pub language: Option<String>,
    pub kind: Option<String>,
    pub start_line: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_id: Option<i64>,
    #[serde(default)]
    pub is_doc: bool,
    #[serde(default)]
    pub community_id: usize,
    #[serde(default)]
    pub degree_knn: usize,
    #[serde(default)]
    pub twin_score: f32,
}

/// Arête k-NN cosinus ou jumeau bi-espace retournée pour le rendu vectoriel.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VectorMapEdge {
    pub source_idx: usize,
    pub target_idx: usize,
    pub weight: f32,
}

/// Réponse structurée de `GET /v1/projects/{id}/vectors/map`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VectorMapResponse {
    pub project_id: String,
    pub scope: String,
    pub projection: String,
    pub dims: usize,
    pub collection: String,
    pub model: String,
    pub revision: String,
    pub dimensions: usize,
    pub sample_count: usize,
    pub explained_variance: [f64; 2],
    #[serde(default)]
    pub explained_variance_3d: [f64; 3],
    pub groups: Vec<VectorMapGroup>,
    #[serde(default)]
    pub communities: Vec<CachedCommunityInfo>,
    pub points: Vec<VectorMapPoint>,
    #[serde(default)]
    pub knn_edges: Vec<VectorMapEdge>,
    #[serde(default)]
    pub bi_links: Vec<VectorMapEdge>,
    #[serde(default)]
    pub undocumented_count: usize,
    #[serde(default)]
    pub orphan_doc_count: usize,
}

/// Résultat accompagné du statut de cache (pour en-tête HTTP sans briser le déterminisme JSON).
pub struct VectorMapOutcome {
    pub response: VectorMapResponse,
    pub cache_hit: bool,
}

/// Requête du Télescope Sémantique en direct (`POST /v1/projects/{id}/vectors/beacon`).
#[derive(Debug, Clone, Deserialize)]
pub struct BeaconQuery {
    pub query: String,
    #[serde(default = "default_beacon_scope")]
    pub scope: String,
    #[serde(default = "default_beacon_proj")]
    pub projection: String,
    #[serde(default = "default_beacon_dims")]
    pub dims: usize,
    #[serde(default = "default_beacon_limit")]
    pub limit: usize,
    #[serde(default)]
    pub sample_limit: Option<usize>,
}

fn default_beacon_scope() -> String {
    "code".to_string()
}
fn default_beacon_proj() -> String {
    "umap".to_string()
}
const fn default_beacon_dims() -> usize {
    2
}
const fn default_beacon_limit() -> usize {
    12
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BeaconNeighborHit {
    pub point_id: Option<String>,
    pub kind: String, // "code" | "doc"
    pub label: String,
    pub group: String,
    pub file_path: String,
    pub score: f32,
    pub start_line: Option<i64>,
    pub symbol_id: Option<i64>,
    pub vault_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BeaconResponse {
    pub project_id: String,
    pub query: String,
    pub source: String,
    pub scope: String,
    pub projection: String,
    pub dims: usize,
    pub pca_pos: [f64; 3],
    pub umap_pos: [f64; 3],
    pub coherence: f32,
    pub similarity_rings: [f32; 3],
    pub code_hits: Vec<BeaconNeighborHit>,
    pub doc_hits: Vec<BeaconNeighborHit>,
}

/// Rapport d'enrichissement LLM des communautés (`POST /v1/projects/{id}/graph/communities/enrich`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommunityEnrichResponse {
    pub project_id: String,
    pub scope: String,
    pub revision: String,
    pub advisor_enabled: bool,
    pub model: String,
    pub enriched_count: usize,
    pub communities: Vec<CommunityLabelRow>,
}

impl MemoryEngine {
    /// Construit ou restitue depuis le cache mémoire/SQLite la carte vectorielle V1.4 (PCA/UMAP 2D/3D).
    pub async fn vector_map_v14(
        &self,
        project_id: &str,
        query: &VectorMapQuery,
    ) -> Result<VectorMapOutcome, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let scope_norm = normalize_scope(&query.scope)?;
        let projection = normalize_projection(&query.projection)?;
        let dims = if query.dims == 3 { 3 } else { 2 };
        let sample_limit = query.sample_limit.clamp(1, MAX_VECTOR_MAP_SAMPLE);
        let k_knn = query.k.clamp(4, 24);

        let repo_filter = query
            .repo_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let vault_filter = query
            .vault_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (alias, active_collection, model, model_fp, revision) =
            self.resolve_vector_context(&pack, &scope_norm).await?;

        let filter_tag = format!(
            "r={}|v={}|lim={sample_limit}|k={k_knn}",
            repo_filter.unwrap_or("*"),
            vault_filter.unwrap_or("*")
        );
        let cache_key = build_cache_key(&[
            "vec_manifold_v14",
            project_id,
            &scope_norm,
            &model_fp,
            &revision,
            &filter_tag,
        ]);

        let (manifold, cache_hit) = if let Some(mem) = self.viz_cache.get_manifold(&cache_key) {
            (mem, true)
        } else if let Some(db_hit) = load_manifold_from_db(&self.db, &cache_key)? {
            let arc = Arc::new(db_hit);
            self.viz_cache
                .put_manifold(cache_key.clone(), Arc::clone(&arc));
            (arc, true)
        } else {
            let built = self
                .compute_manifold(
                    &pack,
                    &scope_norm,
                    repo_filter,
                    vault_filter,
                    sample_limit,
                    k_knn,
                    &alias,
                    &active_collection,
                    &model,
                    &model_fp,
                    &revision,
                )
                .await?;
            let _ = store_manifold_in_db(&self.db, &cache_key, &built);
            let label_scope = scope_to_label_scope(&scope_norm);
            for comm in &built.communities {
                let _ = upsert_community_label(
                    &self.db,
                    project_id,
                    label_scope,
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
            let arc = Arc::new(built);
            self.viz_cache
                .put_manifold(cache_key.clone(), Arc::clone(&arc));
            (arc, false)
        };

        let label_scope = scope_to_label_scope(&scope_norm);
        let cached_labels =
            load_community_labels(&self.db, project_id, label_scope, &manifold.revision)
                .unwrap_or_default();

        let response = assemble_vector_map_response(
            &manifold,
            &cached_labels,
            &projection,
            dims,
            query.include_edges,
            query.include_both,
        );

        Ok(VectorMapOutcome {
            response,
            cache_hit,
        })
    }

    /// Télescope Sémantique en direct (`POST /v1/projects/{id}/vectors/beacon`) :
    /// embed la requête live, cherche les voisins code + docs dans Qdrant et projette un phare
    /// *out-of-sample* sur les cartes PCA et UMAP.
    pub async fn query_beacon(
        &self,
        project_id: &str,
        req: &BeaconQuery,
    ) -> Result<BeaconResponse, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let q_trimmed = req.query.trim();
        if q_trimmed.is_empty() {
            return Err(MemoryError::InvalidInput(
                "le champ 'query' est obligatoire".to_string(),
            ));
        }

        let scope_norm = normalize_scope(&req.scope)?;
        let projection = normalize_projection(&req.projection)?;
        let dims = if req.dims == 3 { 3 } else { 2 };
        let limit = req.limit.clamp(1, 25);

        let emb_profile = if scope_norm == "docs" {
            &pack.inference.docs_embeddings
        } else {
            &pack.inference.code_embeddings
        };

        // Charge ou calcule le manifold correspondant (pour la projection out-of-sample).
        let map_outcome = self
            .vector_map_v14(
                project_id,
                &VectorMapQuery {
                    scope: scope_norm.clone(),
                    repo_id: None,
                    vault_id: None,
                    sample_limit: req.sample_limit.unwrap_or(1500),
                    projection: projection.clone(),
                    dims,
                    k: DEFAULT_KNN_K,
                    include_edges: false,
                    include_both: true,
                },
            )
            .await
            .ok();

        if emb_profile.is_enabled() {
            if let Ok(embedder) = EmbeddingClient::from_profile(emb_profile.clone()) {
                if let Ok(vecs) = embedder.embed_batch(&[q_trimmed.to_string()]).await {
                    if let Some(qvec) = vecs.first() {
                        let code_alias = qdrant_collection_alias(project_id, "code");
                        let docs_alias = qdrant_collection_alias(project_id, "docs");
                        let code_filter = json!({ "must": [{ "key": "project_id", "match": { "value": project_id } }] });
                        let docs_filter = code_filter.clone();

                        let (raw_code, raw_docs) = tokio::join!(
                            self.qdrant
                                .search(&code_alias, qvec, limit, Some(code_filter)),
                            self.qdrant
                                .search(&docs_alias, qvec, limit.min(10), Some(docs_filter)),
                        );

                        let code_hits: Vec<BeaconNeighborHit> = raw_code
                            .unwrap_or_default()
                            .into_iter()
                            .map(|h| hit_to_beacon_code(&h))
                            .collect();
                        let doc_hits: Vec<BeaconNeighborHit> = raw_docs
                            .unwrap_or_default()
                            .into_iter()
                            .map(|h| hit_to_beacon_doc(&h))
                            .collect();

                        let (pca_pos, umap_pos, coherence) = compute_beacon_positions(
                            project_id,
                            &scope_norm,
                            qvec,
                            &code_hits,
                            &doc_hits,
                            map_outcome.as_ref().map(|m| &m.response),
                            &self.viz_cache,
                            &self.db,
                        );

                        return Ok(BeaconResponse {
                            project_id: project_id.to_string(),
                            query: q_trimmed.to_string(),
                            source: "qdrant_live".to_string(),
                            scope: scope_norm,
                            projection,
                            dims,
                            pca_pos,
                            umap_pos,
                            coherence,
                            similarity_rings: [0.85, 0.72, 0.58],
                            code_hits,
                            doc_hits,
                        });
                    }
                }
            }
        }

        // Repli déterministe SQLite si embeddings `off` ou serveur d'embeddings indisponible.
        let code_syms = self
            .codegraph
            .search_symbols_filtered(project_id, q_trimmed, SymbolSearchFilter::default(), limit)
            .unwrap_or_default();
        let code_hits: Vec<BeaconNeighborHit> = code_syms
            .into_iter()
            .map(|s| BeaconNeighborHit {
                point_id: None,
                kind: "code".to_string(),
                label: s.qualified_name,
                group: s.repo_id,
                file_path: s.file_path,
                score: 0.75,
                start_line: Some(s.start_line),
                symbol_id: Some(s.id),
                vault_id: None,
            })
            .collect();

        let (pca_pos, umap_pos) =
            fallback_centroid_from_hits(&code_hits, map_outcome.as_ref().map(|m| &m.response));

        Ok(BeaconResponse {
            project_id: project_id.to_string(),
            query: q_trimmed.to_string(),
            source: "sqlite_fallback".to_string(),
            scope: scope_norm,
            projection,
            dims,
            pca_pos,
            umap_pos,
            coherence: if code_hits.is_empty() { 0.0 } else { 0.5 },
            similarity_rings: [0.85, 0.72, 0.58],
            code_hits,
            doc_hits: Vec::new(),
        })
    }

    /// Radar Code <-> Doc (`GET /v1/projects/{id}/graph/semantic-drift`) :
    /// rapproche symboles de code et notes Obsidian (mode vectoriel bi-espace ou repli lexical).
    pub async fn semantic_drift(
        &self,
        project_id: &str,
    ) -> Result<SemanticDriftReport, MemoryError> {
        let pack = self.require_pack(project_id)?;

        // Tente d'abord le couplage bi-espace vectoriel si code & docs ont des vecteurs compatibles.
        if pack.inference.code_embeddings.is_enabled()
            && pack.inference.docs_embeddings.is_enabled()
        {
            if let Ok(Some(report)) = self.compute_vector_bi_drift(&pack).await {
                return Ok(report);
            }
        }

        // Repli lexical déterministe : charge les symboles principaux SQLite + les notes Markdown locales.
        let syms = self.load_top_symbols_for_drift(project_id, 600)?;
        let notes = self.load_vault_excerpts_for_drift(&pack, 300);
        let refs: Vec<(&CodeSymbol, usize)> = syms.iter().map(|(s, d)| (s, *d)).collect();
        Ok(detect_lexical_code_doc_drift(project_id, &refs, &notes))
    }

    /// Enrichit les étiquettes des territoires/communautés via le LLM `advisor` (lecture seule)
    /// avec mise en cache SQLite persistante dans `community_labels_cache`.
    pub async fn enrich_communities_with_advisor(
        &self,
        project_id: &str,
        scope_req: &str,
    ) -> Result<CommunityEnrichResponse, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let scope_norm = match scope_req.trim().to_ascii_lowercase().as_str() {
            "" | "ast" => "ast",
            "vec_code" | "code" => "vec_code",
            "vec_docs" | "docs" => "vec_docs",
            "vec_bi" | "bi" => "vec_bi",
            other => {
                return Err(MemoryError::InvalidInput(format!(
                    "scope '{other}' invalide pour enrichissement (attendu : ast, vec_code, vec_docs, vec_bi)"
                )));
            }
        };

        let (revision, comm_inputs): (String, Vec<CommLabelSeed>) = if scope_norm == "ast" {
            let (rev, comms) = self
                .codegraph
                .list_ast_communities_with_labels(project_id)
                .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
            let items = comms
                .into_iter()
                .map(|c| CommLabelSeed {
                    id: c.id,
                    auto_label: c.auto_label,
                    keywords: c.keywords,
                    size: c.size,
                })
                .collect();
            (rev, items)
        } else {
            let vscope = scope_norm.trim_start_matches("vec_");
            let out = self
                .vector_map_v14(
                    project_id,
                    &VectorMapQuery {
                        scope: vscope.to_string(),
                        sample_limit: 2500,
                        ..Default::default()
                    },
                )
                .await?;
            let items = out
                .response
                .communities
                .into_iter()
                .map(|c| CommLabelSeed {
                    id: c.id,
                    auto_label: c.auto_label,
                    keywords: c.keywords,
                    size: c.size,
                })
                .collect();
            (out.response.revision, items)
        };

        let existing = load_community_labels(&self.db, project_id, scope_norm, &revision)?;
        let missing: Vec<&CommLabelSeed> = comm_inputs
            .iter()
            .filter(|c| {
                existing
                    .get(&c.id)
                    .and_then(|r| r.llm_label.as_ref())
                    .is_none()
            })
            .collect();

        let advisor_enabled = pack.inference.advisor.is_enabled();
        let mut model_used = pack
            .inference
            .advisor
            .model
            .clone()
            .unwrap_or_else(|| "off".to_string());
        let mut enriched_count = 0usize;

        if advisor_enabled && !missing.is_empty() {
            if let Ok(client) = ChatClient::from_profile(pack.inference.advisor.clone()) {
                let mut prompt = String::from(
                    "Donne un nom architectural court en français (2 à 5 mots) et un résumé d'une phrase pour chaque territoire logiciel ci-dessous.\nRéponds STRICTEMENT en JSON : {\"items\":[{\"id\":0,\"label\":\"...\",\"summary\":\"...\"}]}\n\n",
                );
                for c in missing.iter().take(24) {
                    prompt.push_str(&format!(
                        "- id={} (taille={}, auto='{}', mots-clés={})\n",
                        c.id,
                        c.size,
                        c.auto_label,
                        c.keywords.join(", ")
                    ));
                }
                let req = ChatRequest {
                    system_prompt: "Tu es l'architecte Trimtab en lecture seule. Nomme les territoires logiciels avec précision et sobriété en français.".to_string(),
                    user_prompt: prompt,
                };
                if let Ok(resp) = client.complete(&req).await {
                    model_used = resp.model;
                    let parsed = parse_llm_community_json(&resp.content);
                    for c in &missing {
                        if let Some((lbl, sum)) = parsed.get(&c.id) {
                            let _ = upsert_community_label(
                                &self.db,
                                project_id,
                                scope_norm,
                                &revision,
                                &CommunityLabelRow {
                                    community_id: c.id,
                                    auto_label: c.auto_label.clone(),
                                    llm_label: Some(lbl.clone()),
                                    llm_summary: sum.clone(),
                                    model: Some(model_used.clone()),
                                },
                            );
                            enriched_count += 1;
                        }
                    }
                }
            }
        } else if !advisor_enabled {
            model_used = "off".to_string();
        }

        // S'assure que toutes les entrées auto sont bien enregistrées et retournées.
        for c in &comm_inputs {
            if !existing.contains_key(&c.id) {
                let _ = upsert_community_label(
                    &self.db,
                    project_id,
                    scope_norm,
                    &revision,
                    &CommunityLabelRow {
                        community_id: c.id,
                        auto_label: c.auto_label.clone(),
                        llm_label: None,
                        llm_summary: None,
                        model: None,
                    },
                );
            }
        }
        let final_map = load_community_labels(&self.db, project_id, scope_norm, &revision)?;
        let mut communities: Vec<CommunityLabelRow> = final_map.into_values().collect();
        communities.sort_by_key(|c| c.community_id);

        Ok(CommunityEnrichResponse {
            project_id: project_id.to_string(),
            scope: scope_norm.to_string(),
            revision,
            advisor_enabled,
            model: model_used,
            enriched_count,
            communities,
        })
    }

    async fn resolve_vector_context(
        &self,
        pack: &LoadedPack,
        scope: &str,
    ) -> Result<(String, String, String, String, String), MemoryError> {
        let pid = pack.project_id.as_str();
        let code_alias = qdrant_collection_alias(pid, "code");
        let docs_alias = qdrant_collection_alias(pid, "docs");

        let (alias, profile, cursor_like) = match scope {
            "docs" => (docs_alias, &pack.inference.docs_embeddings, "vault%"),
            _ => (code_alias, &pack.inference.code_embeddings, "codevec:%"),
        };

        let active_col = self
            .read_latest_collection_name(pid, cursor_like)?
            .unwrap_or_else(|| alias.clone());
        let model = if profile.is_enabled() {
            profile
                .model
                .clone()
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| profile.preset.as_str().to_string())
        } else {
            "off".to_string()
        };
        let fp = profile.model_fingerprint();

        let (cursor_ts, q_cnt) = if scope == "bi" {
            let c1 = self
                .qdrant
                .collection_info(&qdrant_collection_alias(pid, "code"))
                .await
                .ok()
                .flatten()
                .map_or(0, |s| s.points_count);
            let c2 = self
                .qdrant
                .collection_info(&qdrant_collection_alias(pid, "docs"))
                .await
                .ok()
                .flatten()
                .map_or(0, |s| s.points_count);
            let ts = self.read_latest_indexed_at(pid)?;
            (ts, c1 + c2)
        } else {
            let cnt = self
                .qdrant
                .collection_info(&alias)
                .await
                .ok()
                .flatten()
                .map_or(0, |s| s.points_count);
            let ts = self.read_latest_indexed_at(pid)?;
            (ts, cnt)
        };

        let revision = format!("vec:{scope}:{active_col}:{fp}:{q_cnt}:{cursor_ts}");
        Ok((alias, active_col, model, fp, revision))
    }

    #[allow(clippy::too_many_arguments)]
    async fn compute_manifold(
        &self,
        pack: &LoadedPack,
        scope: &str,
        repo_filter: Option<&str>,
        vault_filter: Option<&str>,
        sample_limit: usize,
        k_knn: usize,
        alias: &str,
        active_collection: &str,
        model: &str,
        model_fp: &str,
        revision: &str,
    ) -> Result<CachedManifold, MemoryError> {
        let project_id = pack.project_id.as_str();
        let must_base = json!({
            "must": [{ "key": "project_id", "match": { "value": project_id } }]
        });

        let (metas, is_doc_flags, qvecs) = if scope == "bi" {
            let code_cap = ((sample_limit * 3) / 4).max(100);
            let docs_cap = (sample_limit / 2).max(100);
            let code_alias = qdrant_collection_alias(project_id, "code");
            let docs_alias = qdrant_collection_alias(project_id, "docs");

            let (c_metas, c_vecs) = self
                .qdrant
                .scroll_vectors_quantized(&code_alias, code_cap, Some(must_base.clone()))
                .await?;
            let (d_metas, d_vecs) = self
                .qdrant
                .scroll_vectors_quantized(&docs_alias, docs_cap, Some(must_base))
                .await?;

            if c_vecs.is_empty() && d_vecs.is_empty() {
                return Ok(empty_cached_manifold(EmptyManifoldMeta {
                    project_id,
                    scope,
                    collection: active_collection,
                    model,
                    model_fp,
                    revision,
                    dimensions: pack.inference.code_embeddings.dimensions.unwrap_or(0),
                }));
            }
            if !c_vecs.is_empty() && !d_vecs.is_empty() && c_vecs.dim() != d_vecs.dim() {
                return Err(MemoryError::InvalidInput(format!(
                    "mode bi-espace impossible : dimensions incompatibles (code={} vs docs={})",
                    c_vecs.dim(),
                    d_vecs.dim()
                )));
            }

            let dim = if c_vecs.dim() > 0 {
                c_vecs.dim()
            } else {
                d_vecs.dim()
            };
            let total = c_metas.len() + d_metas.len();
            let mut merged_vecs = QuantizedUnitVectors::new(dim, total);
            let mut merged_metas = Vec::with_capacity(total);
            let mut doc_flags = Vec::with_capacity(total);

            let mut row_tmp = vec![0.0_f32; dim];
            for (idx, m) in c_metas.into_iter().enumerate() {
                if c_vecs.decode_into(idx, &mut row_tmp) {
                    merged_vecs.push_f32(&row_tmp);
                    merged_metas.push(m);
                    doc_flags.push(false);
                }
            }
            for (idx, m) in d_metas.into_iter().enumerate() {
                if d_vecs.decode_into(idx, &mut row_tmp) {
                    merged_vecs.push_f32(&row_tmp);
                    merged_metas.push(m);
                    doc_flags.push(true);
                }
            }
            (merged_metas, doc_flags, merged_vecs)
        } else {
            let mut must = vec![json!({
                "key": "project_id",
                "match": { "value": project_id }
            })];
            if scope == "code" {
                if let Some(r) = repo_filter {
                    must.push(json!({ "key": "repo_id", "match": { "value": r } }));
                }
            } else if let Some(v) = vault_filter {
                must.push(json!({ "key": "vault_id", "match": { "value": v } }));
            }
            let (metas, qvecs) = self
                .qdrant
                .scroll_vectors_quantized(alias, sample_limit, Some(json!({ "must": must })))
                .await?;
            let flag = scope == "docs";
            let flags = vec![flag; metas.len()];
            (metas, flags, qvecs)
        };

        if metas.is_empty() || qvecs.is_empty() {
            let fallback_dim = if scope == "docs" {
                pack.inference.docs_embeddings.dimensions.unwrap_or(0)
            } else {
                pack.inference.code_embeddings.dimensions.unwrap_or(0)
            };
            return Ok(empty_cached_manifold(EmptyManifoldMeta {
                project_id,
                scope,
                collection: active_collection,
                model,
                model_fp,
                revision,
                dimensions: fallback_dim,
            }));
        }

        let n = metas.len();
        let dim = qvecs.dim();

        // 1. PCA 3D + sous-espace spectral (48d) pour accélération IVF sur grands jeux.
        let spectral = fit_spectral_manifold_pca(&qvecs, 48);
        let pca_norm = normalize_coords_isotropic_3d(&spectral.coords_3d);

        // 2. Graphe k-NN cosinus (exact ou IVF + rerank cosinus 4096d).
        let knn = build_cosine_knn(&qvecs, &spectral.subspace_z, spectral.subspace_dim, k_knn);
        drop(qvecs); // Libère immédiatement les vecteurs quantifiés dès que le k-NN est construit (D015).

        // 3. UMAP 2D & 3D initialisé sur PCA pour morphing fluide.
        let umap = fit_umap_2d_3d(&knn, &spectral.coords_3d, 0x5452_494D_5441_4234);

        // 4. Communautés Louvain sur les arêtes floues k-NN.
        let louvain_edges: Vec<(usize, usize, f64)> = umap
            .fuzzy_edges
            .iter()
            .map(|e| (e.u, e.v, e.weight))
            .collect();
        let louvain = detect_louvain_communities(n, &louvain_edges, MAX_VEC_COMMUNITIES);

        // 5. Enrichissement SQLite `start_line` ciblé si absent des payloads Qdrant.
        let missing_sids: Vec<i64> = metas
            .iter()
            .zip(is_doc_flags.iter())
            .filter(|(m, &is_doc)| {
                !is_doc
                    && m.payload
                        .get("start_line")
                        .and_then(Value::as_i64)
                        .is_none()
            })
            .filter_map(|(m, _)| m.payload.get("symbol_id").and_then(Value::as_i64))
            .collect();
        let line_lookup = if missing_sids.is_empty() {
            HashMap::new()
        } else {
            self.load_start_lines_batch(project_id, &missing_sids)
                .unwrap_or_default()
        };

        // 6. Liens Bi-Espace (si `scope == "bi"`) + score jumeau par point.
        let mut twin_scores = vec![0.0_f32; n];
        let mut bi_links: Vec<(u32, u32, f32)> = Vec::new();
        let mut undocumented_count = 0usize;
        let mut orphan_doc_count = 0usize;

        if scope == "bi" {
            let mut seen_bi = HashSet::new();
            for (i, nbs) in knn.iter().enumerate() {
                let i_doc = is_doc_flags.get(i).copied().unwrap_or(false);
                let mut best_cross = 0.0_f32;
                let mut best_j: Option<usize> = None;
                for nb in nbs {
                    let j_doc = is_doc_flags.get(nb.idx).copied().unwrap_or(false);
                    if i_doc != j_doc && nb.sim > best_cross {
                        best_cross = nb.sim;
                        best_j = Some(nb.idx);
                    }
                }
                if let Some(slot) = twin_scores.get_mut(i) {
                    *slot = best_cross;
                }
                if best_cross < 0.48 {
                    if i_doc {
                        orphan_doc_count += 1;
                    } else {
                        undocumented_count += 1;
                    }
                } else if let Some(j) = best_j {
                    let (u, v) = if i < j { (i, j) } else { (j, i) };
                    if seen_bi.insert((u, v)) && bi_links.len() < 4000 {
                        bi_links.push((u as u32, v as u32, best_cross));
                    }
                }
            }
        }

        // 7. Construction des points + TF-IDF par communauté.
        let mut comm_texts: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        let mut comm_acc: BTreeMap<usize, ([f64; 3], [f64; 3], usize)> = BTreeMap::new();
        let mut points = Vec::with_capacity(n);

        for (idx, meta) in metas.into_iter().enumerate() {
            let is_doc = is_doc_flags.get(idx).copied().unwrap_or(false);
            let cid = louvain.assignments.get(idx).copied().unwrap_or(0);
            let p_pca = pca_norm.get(idx).copied().unwrap_or([0.0, 0.0, 0.0]);
            let u2 = umap.coords_2d.get(idx).copied().unwrap_or([0.0, 0.0]);
            let u3 = umap.coords_3d.get(idx).copied().unwrap_or([0.0, 0.0, 0.0]);
            let p_umap = [u2[0] as f32, u2[1] as f32, u3[2] as f32];
            let p_pca_f32 = [p_pca[0] as f32, p_pca[1] as f32, p_pca[2] as f32];

            let deg_knn = knn.get(idx).map_or(0, Vec::len);
            let twin_score = twin_scores.get(idx).copied().unwrap_or(0.0);

            let pt = build_cached_point(
                meta,
                is_doc,
                &line_lookup,
                p_pca_f32,
                p_umap,
                cid,
                deg_knn,
                twin_score,
            );

            let texts_bucket = comm_texts.entry(cid).or_default();
            if texts_bucket.len() < 160 {
                texts_bucket.push(format!("{} {}", pt.label, pt.file_path));
            }
            let acc = comm_acc.entry(cid).or_insert(([0.0; 3], [0.0; 3], 0));
            acc.0[0] += f64::from(p_pca_f32[0]);
            acc.0[1] += f64::from(p_pca_f32[1]);
            acc.0[2] += f64::from(p_pca_f32[2]);
            acc.1[0] += f64::from(p_umap[0]);
            acc.1[1] += f64::from(p_umap[1]);
            acc.1[2] += f64::from(p_umap[2]);
            acc.2 += 1;

            points.push(pt);
        }

        let auto_labels = label_communities_tfidf(&comm_texts);
        let lbl_map: HashMap<usize, (String, Vec<String>)> = auto_labels
            .into_iter()
            .map(|l| (l.community_id, (l.label, l.keywords)))
            .collect();

        let mut communities = Vec::with_capacity(comm_acc.len());
        for (cid, (sp, su, cnt)) in comm_acc {
            let inv = 1.0 / (cnt.max(1) as f64);
            let (auto_label, keywords) = lbl_map
                .get(&cid)
                .cloned()
                .unwrap_or_else(|| (format!("Territoire #{cid}"), Vec::new()));
            communities.push(CachedCommunityInfo {
                id: cid,
                size: cnt,
                auto_label,
                llm_label: None,
                llm_summary: None,
                keywords,
                centroid_pca: [
                    (sp[0] * inv) as f32,
                    (sp[1] * inv) as f32,
                    (sp[2] * inv) as f32,
                ],
                centroid_umap: [
                    (su[0] * inv) as f32,
                    (su[1] * inv) as f32,
                    (su[2] * inv) as f32,
                ],
            });
        }
        communities.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.id.cmp(&b.id)));

        // Arêtes k-NN compactées pour le cache et l'affichage (top-4 par point, triées par force).
        let knn_edges = compact_knn_edges(&umap.fuzzy_edges, MAX_RETURNED_KNN_EDGES);

        Ok(CachedManifold {
            project_id: project_id.to_string(),
            scope: scope.to_string(),
            collection: active_collection.to_string(),
            model: model.to_string(),
            model_fingerprint: model_fp.to_string(),
            revision: revision.to_string(),
            dimensions: dim,
            explained_variance: spectral.basis.explained_variance,
            basis: spectral.basis,
            points,
            communities,
            knn_edges,
            bi_links,
            undocumented_count,
            orphan_doc_count,
        })
    }

    async fn compute_vector_bi_drift(
        &self,
        pack: &LoadedPack,
    ) -> Result<Option<SemanticDriftReport>, MemoryError> {
        let project_id = pack.project_id.as_str();
        let code_alias = qdrant_collection_alias(project_id, "code");
        let docs_alias = qdrant_collection_alias(project_id, "docs");
        let must = json!({
            "must": [{ "key": "project_id", "match": { "value": project_id } }]
        });

        let (c_metas, c_vecs) = self
            .qdrant
            .scroll_vectors_quantized(&code_alias, 3000, Some(must.clone()))
            .await?;
        let (d_metas, d_vecs) = self
            .qdrant
            .scroll_vectors_quantized(&docs_alias, 1500, Some(must))
            .await?;

        if c_vecs.is_empty() || d_vecs.is_empty() || c_vecs.dim() != d_vecs.dim() {
            return Ok(None);
        }

        let dim = c_vecs.dim();
        let mut doc_row = vec![0.0_f32; dim];
        let mut code_best = vec![0.0_f32; c_metas.len()];
        let mut twins = Vec::new();
        let mut orphan_docs = Vec::new();
        let mut linked_docs = 0usize;

        // Prépare l'ensemble des noms connus pour repérer aussi les backticks périmés dans les docs.
        let mut known_names = HashSet::new();
        for cm in &c_metas {
            if let Some(n) = cm.payload.get("name").and_then(Value::as_str) {
                known_names.insert(n.to_ascii_lowercase());
            }
            if let Some(qn) = cm.payload.get("qualified_name").and_then(Value::as_str) {
                known_names.insert(qn.to_ascii_lowercase());
            }
            if let Some(p) = cm.payload.get("path").and_then(Value::as_str) {
                if let Some(f) = std::path::Path::new(p).file_name().and_then(|s| s.to_str()) {
                    known_names.insert(f.to_ascii_lowercase());
                }
            }
        }

        for (d_idx, dm) in d_metas.iter().enumerate() {
            if !d_vecs.decode_into(d_idx, &mut doc_row) {
                continue;
            }
            let mut best_c_idx: Option<usize> = None;
            let mut best_sim = 0.0_f32;
            for c_idx in 0..c_metas.len() {
                let sim = c_vecs.cosine_with_unit_f32(c_idx, &doc_row);
                if sim > best_sim {
                    best_sim = sim;
                    best_c_idx = Some(c_idx);
                }
                if let Some(slot) = code_best.get_mut(c_idx) {
                    if sim > *slot {
                        *slot = sim;
                    }
                }
            }

            let vault_id = dm
                .payload
                .get("vault_id")
                .and_then(Value::as_str)
                .unwrap_or("default")
                .to_string();
            let note_path = dm
                .payload
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let heading = dm
                .payload
                .get("heading")
                .and_then(Value::as_str)
                .unwrap_or(&note_path)
                .to_string();
            let excerpt = dm
                .payload
                .get("excerpt")
                .and_then(Value::as_str)
                .unwrap_or("");
            let stale_refs =
                crate::codegraph::bridges::extract_backtick_code_refs(excerpt, &known_names);

            if best_sim >= 0.50 {
                linked_docs += 1;
                if let Some(c_idx) = best_c_idx {
                    if let Some(cm) = c_metas.get(c_idx) {
                        twins.push(SemanticTwin {
                            symbol_id: cm
                                .payload
                                .get("symbol_id")
                                .and_then(Value::as_i64)
                                .unwrap_or(0),
                            repo_id: cm
                                .payload
                                .get("repo_id")
                                .and_then(Value::as_str)
                                .unwrap_or("default")
                                .to_string(),
                            qualified_name: cm
                                .payload
                                .get("qualified_name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            file_path: cm
                                .payload
                                .get("path")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            vault_id,
                            note_path,
                            heading,
                            similarity: (best_sim * 1000.0).round() / 1000.0,
                            match_kind: "vector".to_string(),
                        });
                    }
                }
            } else if best_sim < 0.46 || !stale_refs.is_empty() {
                orphan_docs.push(OrphanDocEntry {
                    vault_id,
                    note_path,
                    heading,
                    best_code_similarity: (best_sim * 1000.0).round() / 1000.0,
                    stale_refs,
                });
            }
        }

        twins.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));
        twins.truncate(60);
        orphan_docs.truncate(50);

        let mut undocumented_islands = Vec::new();
        let mut doc_covered = 0usize;
        for (c_idx, cm) in c_metas.iter().enumerate() {
            let best_sim = code_best.get(c_idx).copied().unwrap_or(0.0);
            if best_sim >= 0.48 {
                doc_covered += 1;
            } else {
                let sid = cm
                    .payload
                    .get("symbol_id")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                undocumented_islands.push(UndocumentedIsland {
                    symbol_id: sid,
                    repo_id: cm
                        .payload
                        .get("repo_id")
                        .and_then(Value::as_str)
                        .unwrap_or("default")
                        .to_string(),
                    name: cm
                        .payload
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    qualified_name: cm
                        .payload
                        .get("qualified_name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    file_path: cm
                        .payload
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    degree: 1,
                    best_doc_similarity: (best_sim * 1000.0).round() / 1000.0,
                });
            }
        }
        undocumented_islands
            .sort_by(|a, b| a.best_doc_similarity.total_cmp(&b.best_doc_similarity));
        undocumented_islands.truncate(50);

        let code_pct = if c_metas.is_empty() {
            0.0
        } else {
            ((doc_covered as f32) * 100.0 / (c_metas.len() as f32) * 10.0).round() / 10.0
        };
        let docs_pct = if d_metas.is_empty() {
            0.0
        } else {
            ((linked_docs as f32) * 100.0 / (d_metas.len() as f32) * 10.0).round() / 10.0
        };

        Ok(Some(SemanticDriftReport {
            project_id: project_id.to_string(),
            source: "qdrant_bi_space".to_string(),
            total_code_sampled: c_metas.len(),
            total_docs_sampled: d_metas.len(),
            code_documented_pct: code_pct,
            docs_linked_pct: docs_pct,
            twins,
            undocumented_islands,
            orphan_docs,
        }))
    }

    fn read_latest_collection_name(
        &self,
        project_id: &str,
        source_like: &str,
    ) -> Result<Option<String>, MemoryError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT active_collection
                     FROM index_cursors
                     WHERE project_id = ?1 AND source_id LIKE ?2
                     ORDER BY indexed_at DESC
                     LIMIT 1",
                )
                .map_err(StorageError::from)?;
            let mut rows = stmt
                .query_map(rusqlite::params![project_id, source_like], |r| {
                    r.get::<_, String>(0)
                })
                .map_err(StorageError::from)?;
            if let Some(first) = rows.next() {
                let s = first.map_err(StorageError::from)?;
                if !s.is_empty() {
                    return Ok(Some(s));
                }
            }
            Ok(None)
        })
    }

    fn read_latest_indexed_at(&self, project_id: &str) -> Result<String, MemoryError> {
        self.db.with_conn(|conn| {
            let ts: Option<String> = conn
                .query_row(
                    "SELECT MAX(indexed_at) FROM index_cursors WHERE project_id = ?1",
                    rusqlite::params![project_id],
                    |r| r.get(0),
                )
                .map_err(StorageError::from)?;
            Ok(ts.unwrap_or_default())
        })
    }

    fn load_start_lines_batch(
        &self,
        project_id: &str,
        symbol_ids: &[i64],
    ) -> Result<HashMap<i64, i64>, MemoryError> {
        self.db.with_conn(|conn| {
            let mut map = HashMap::with_capacity(symbol_ids.len());
            let mut stmt = conn
                .prepare_cached(
                    "SELECT start_line FROM code_symbols WHERE project_id = ?1 AND id = ?2 LIMIT 1",
                )
                .map_err(StorageError::from)?;
            for &sid in symbol_ids {
                let mut rows = stmt
                    .query_map(rusqlite::params![project_id, sid], |r| r.get::<_, i64>(0))
                    .map_err(StorageError::from)?;
                if let Some(first) = rows.next() {
                    map.insert(sid, first.map_err(StorageError::from)?);
                }
            }
            Ok(map)
        })
    }

    fn load_top_symbols_for_drift(
        &self,
        project_id: &str,
        limit: usize,
    ) -> Result<Vec<(CodeSymbol, usize)>, MemoryError> {
        let cap = i64::try_from(limit.clamp(1, 2000)).unwrap_or(600);
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT s.id, s.project_id, s.repo_id, f.path, f.language, s.kind,
                            s.name, s.qualified_name, s.signature, s.visibility,
                            s.start_line, s.end_line, s.doc_comment,
                            (SELECT COUNT(*) FROM code_edges e WHERE e.project_id = s.project_id AND (e.src_symbol_id = s.id OR e.dst_symbol_id = s.id)) AS deg
                     FROM code_symbols s
                     JOIN code_files f ON f.id = s.file_id
                     WHERE s.project_id = ?1 AND s.kind != 'module'
                     ORDER BY deg DESC, s.id ASC
                     LIMIT ?2",
                )
                .map_err(StorageError::from)?;
            let rows = stmt
                .query_map(rusqlite::params![project_id, cap], |row| {
                    let kind_raw: String = row.get(5)?;
                    let kind = crate::codegraph::SymbolKind::from_str_slug(&kind_raw)
                        .unwrap_or(crate::codegraph::SymbolKind::Function);
                    let deg: i64 = row.get(13)?;
                    Ok((
                        CodeSymbol {
                            id: row.get(0)?,
                            project_id: row.get(1)?,
                            repo_id: row.get(2)?,
                            file_path: row.get(3)?,
                            language: row.get(4)?,
                            kind,
                            name: row.get(6)?,
                            qualified_name: row.get(7)?,
                            signature: row.get(8)?,
                            visibility: row.get(9)?,
                            start_line: row.get(10)?,
                            end_line: row.get(11)?,
                            doc_comment: row.get(12)?,
                        },
                        usize::try_from(deg).unwrap_or(0),
                    ))
                })
                .map_err(StorageError::from)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(StorageError::from)?);
            }
            Ok(out)
        })
    }

    fn load_vault_excerpts_for_drift(
        &self,
        pack: &LoadedPack,
        limit: usize,
    ) -> Vec<(String, String, String, String)> {
        let mut notes = Vec::new();
        let Ok(list) = self.list_vault_notes(&pack.project_id, None, None, limit) else {
            return notes;
        };
        for item in list.notes {
            if let Ok(content) = self.read_vault_note(
                &pack.project_id,
                Some(&item.vault_id),
                &item.path,
                Some(16_384),
            ) {
                notes.push((item.vault_id, item.path, item.title, content.content));
            }
        }
        notes
    }
}

fn normalize_scope(raw: &str) -> Result<String, MemoryError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "code" => Ok("code".to_string()),
        "docs" => Ok("docs".to_string()),
        "bi" => Ok("bi".to_string()),
        other => Err(MemoryError::InvalidInput(format!(
            "scope '{other}' invalide (attendu : 'code', 'docs' ou 'bi')"
        ))),
    }
}

fn normalize_projection(raw: &str) -> Result<String, MemoryError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "pca" => Ok("pca".to_string()),
        "umap" => Ok("umap".to_string()),
        other => Err(MemoryError::InvalidInput(format!(
            "projection '{other}' invalide (attendu : 'pca' ou 'umap')"
        ))),
    }
}

fn scope_to_label_scope(scope: &str) -> &'static str {
    match scope {
        "docs" => "vec_docs",
        "bi" => "vec_bi",
        _ => "vec_code",
    }
}

struct CommLabelSeed {
    id: usize,
    auto_label: String,
    keywords: Vec<String>,
    size: usize,
}

struct EmptyManifoldMeta<'a> {
    project_id: &'a str,
    scope: &'a str,
    collection: &'a str,
    model: &'a str,
    model_fp: &'a str,
    revision: &'a str,
    dimensions: usize,
}

fn empty_cached_manifold(meta: EmptyManifoldMeta<'_>) -> CachedManifold {
    CachedManifold {
        project_id: meta.project_id.to_string(),
        scope: meta.scope.to_string(),
        collection: meta.collection.to_string(),
        model: meta.model.to_string(),
        model_fingerprint: meta.model_fp.to_string(),
        revision: meta.revision.to_string(),
        dimensions: meta.dimensions,
        explained_variance: [0.0, 0.0, 0.0],
        basis: crate::codegraph::pca::PcaBasis3d {
            dimensions: meta.dimensions,
            normalize_l2: true,
            mean: Vec::new(),
            components: [Vec::new(), Vec::new(), Vec::new()],
            explained_variance: [0.0, 0.0, 0.0],
        },
        points: Vec::new(),
        communities: Vec::new(),
        knn_edges: Vec::new(),
        bi_links: Vec::new(),
        undocumented_count: 0,
        orphan_doc_count: 0,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_cached_point(
    meta: ScrolledPointMeta,
    is_doc: bool,
    line_lookup: &HashMap<i64, i64>,
    pca: [f32; 3],
    umap: [f32; 3],
    community_id: usize,
    degree_knn: usize,
    twin_score: f32,
) -> CachedVectorPoint {
    let p = &meta.payload;
    let file_path = p
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    if is_doc {
        let vault = p
            .get("vault_id")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string();
        let heading = p
            .get("heading")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&file_path)
            .to_string();
        let role = p
            .get("vault_role")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| Some("note".to_string()));
        CachedVectorPoint {
            id: meta.id,
            label: heading,
            group: vault.clone(),
            repo_id: None,
            vault_id: Some(vault),
            file_path,
            language: Some("markdown".to_string()),
            kind: role,
            start_line: None,
            symbol_id: None,
            is_doc: true,
            pca,
            umap,
            community_id: u32::try_from(community_id).unwrap_or(0),
            degree_knn: u16::try_from(degree_knn).unwrap_or(u16::MAX),
            twin_score,
        }
    } else {
        let repo = p
            .get("repo_id")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string();
        let qname = p
            .get("qualified_name")
            .and_then(Value::as_str)
            .or_else(|| p.get("name").and_then(Value::as_str))
            .unwrap_or(&file_path)
            .to_string();
        let lang = p
            .get("language")
            .and_then(Value::as_str)
            .map(str::to_string);
        let sym_kind = p.get("kind").and_then(Value::as_str).map(str::to_string);
        let symbol_id = p.get("symbol_id").and_then(Value::as_i64);
        let start_line = p
            .get("start_line")
            .and_then(Value::as_i64)
            .or_else(|| symbol_id.and_then(|sid| line_lookup.get(&sid).copied()));
        CachedVectorPoint {
            id: meta.id,
            label: qname,
            group: repo.clone(),
            repo_id: Some(repo),
            vault_id: None,
            file_path,
            language: lang,
            kind: sym_kind,
            start_line,
            symbol_id,
            is_doc: false,
            pca,
            umap,
            community_id: u32::try_from(community_id).unwrap_or(0),
            degree_knn: u16::try_from(degree_knn).unwrap_or(u16::MAX),
            twin_score,
        }
    }
}

fn compact_knn_edges(fuzzy: &[FuzzyEdge], cap: usize) -> Vec<(u32, u32, f32)> {
    let mut sorted: Vec<&FuzzyEdge> = fuzzy
        .iter()
        .filter(|e| e.cosine_sim >= 0.35 && e.u != e.v)
        .collect();
    sorted.sort_by(|a, b| b.cosine_sim.total_cmp(&a.cosine_sim));
    sorted
        .into_iter()
        .take(cap)
        .map(|e| {
            (
                e.u as u32,
                e.v as u32,
                (e.cosine_sim * 1000.0).round() / 1000.0,
            )
        })
        .collect()
}

fn assemble_vector_map_response(
    manifold: &CachedManifold,
    cached_labels: &HashMap<usize, CommunityLabelRow>,
    projection: &str,
    dims: usize,
    include_edges: bool,
    include_both: bool,
) -> VectorMapResponse {
    let use_umap = projection == "umap";
    let mut group_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut points = Vec::with_capacity(manifold.points.len());

    for pt in &manifold.points {
        *group_counts.entry(pt.group.clone()).or_insert(0) += 1;
        let (primary, alt) = if use_umap {
            (pt.umap, pt.pca)
        } else {
            (pt.pca, pt.umap)
        };
        let (alt_x, alt_y, alt_z) = if include_both {
            (
                Some(round_4_f32(alt[0])),
                Some(round_4_f32(alt[1])),
                Some(if dims == 3 { round_4_f32(alt[2]) } else { 0.0 }),
            )
        } else {
            (None, None, None)
        };

        points.push(VectorMapPoint {
            id: pt.id.clone(),
            x: round_4_f32(primary[0]),
            y: round_4_f32(primary[1]),
            z: if dims == 3 {
                round_4_f32(primary[2])
            } else {
                0.0
            },
            alt_x,
            alt_y,
            alt_z,
            label: pt.label.clone(),
            group: pt.group.clone(),
            repo_id: pt.repo_id.clone(),
            vault_id: pt.vault_id.clone(),
            file_path: pt.file_path.clone(),
            language: pt.language.clone(),
            kind: pt.kind.clone(),
            start_line: pt.start_line,
            symbol_id: pt.symbol_id,
            is_doc: pt.is_doc,
            community_id: pt.community_id as usize,
            degree_knn: pt.degree_knn as usize,
            twin_score: pt.twin_score,
        });
    }

    let mut groups: Vec<VectorMapGroup> = group_counts
        .into_iter()
        .map(|(id, count)| VectorMapGroup { id, count })
        .collect();
    groups.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.id.cmp(&b.id)));

    let communities: Vec<CachedCommunityInfo> = manifold
        .communities
        .iter()
        .map(|c| {
            let mut copy = c.clone();
            if let Some(lbl) = cached_labels.get(&c.id) {
                copy.llm_label = lbl.llm_label.clone();
                copy.llm_summary = lbl.llm_summary.clone();
            }
            copy
        })
        .collect();

    let knn_edges = if include_edges {
        manifold
            .knn_edges
            .iter()
            .map(|&(u, v, w)| VectorMapEdge {
                source_idx: u as usize,
                target_idx: v as usize,
                weight: w,
            })
            .collect()
    } else {
        Vec::new()
    };

    let bi_links = manifold
        .bi_links
        .iter()
        .map(|&(u, v, w)| VectorMapEdge {
            source_idx: u as usize,
            target_idx: v as usize,
            weight: w,
        })
        .collect();

    VectorMapResponse {
        project_id: manifold.project_id.clone(),
        scope: manifold.scope.clone(),
        projection: projection.to_string(),
        dims,
        collection: manifold.collection.clone(),
        model: manifold.model.clone(),
        revision: manifold.revision.clone(),
        dimensions: manifold.dimensions,
        sample_count: points.len(),
        explained_variance: [
            manifold.explained_variance[0],
            manifold.explained_variance[1],
        ],
        explained_variance_3d: manifold.explained_variance,
        groups,
        communities,
        points,
        knn_edges,
        bi_links,
        undocumented_count: manifold.undocumented_count,
        orphan_doc_count: manifold.orphan_doc_count,
    }
}

fn hit_to_beacon_code(h: &crate::codegraph::qdrant::VectorHit) -> BeaconNeighborHit {
    let pid = match &h.id {
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    };
    BeaconNeighborHit {
        point_id: pid,
        kind: "code".to_string(),
        label: h
            .payload
            .get("qualified_name")
            .and_then(Value::as_str)
            .or_else(|| h.payload.get("name").and_then(Value::as_str))
            .unwrap_or("")
            .to_string(),
        group: h
            .payload
            .get("repo_id")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string(),
        file_path: h
            .payload
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        score: h.score,
        start_line: h.payload.get("start_line").and_then(Value::as_i64),
        symbol_id: h.payload.get("symbol_id").and_then(Value::as_i64),
        vault_id: None,
    }
}

fn hit_to_beacon_doc(h: &crate::codegraph::qdrant::VectorHit) -> BeaconNeighborHit {
    let pid = match &h.id {
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    };
    let path = h
        .payload
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let heading = h
        .payload
        .get("heading")
        .and_then(Value::as_str)
        .unwrap_or(&path)
        .to_string();
    BeaconNeighborHit {
        point_id: pid,
        kind: "doc".to_string(),
        label: heading,
        group: h
            .payload
            .get("vault_id")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string(),
        file_path: path,
        score: h.score,
        start_line: None,
        symbol_id: None,
        vault_id: h
            .payload
            .get("vault_id")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_beacon_positions(
    project_id: &str,
    scope: &str,
    qvec: &[f32],
    code_hits: &[BeaconNeighborHit],
    doc_hits: &[BeaconNeighborHit],
    map_resp: Option<&VectorMapResponse>,
    viz_cache: &crate::codegraph::viz_cache::VizMemoryCache,
    db: &crate::storage::Database,
) -> ([f64; 3], [f64; 3], f32) {
    let Some(resp) = map_resp else {
        return ([0.0; 3], [0.0; 3], 0.0);
    };
    let mut point_idx_by_id: HashMap<&str, usize> = HashMap::with_capacity(resp.points.len());
    for (idx, pt) in resp.points.iter().enumerate() {
        point_idx_by_id.insert(pt.id.as_str(), idx);
    }

    let mut umap_neighbors: Vec<(usize, f32)> = Vec::new();
    let mut umap_3d_all: Vec<[f64; 3]> = Vec::with_capacity(resp.points.len());
    for pt in &resp.points {
        if resp.projection == "umap" {
            umap_3d_all.push([pt.x, pt.y, pt.z]);
        } else {
            umap_3d_all.push([
                pt.alt_x.unwrap_or(pt.x),
                pt.alt_y.unwrap_or(pt.y),
                pt.alt_z.unwrap_or(pt.z),
            ]);
        }
    }

    let primary_hits = if scope == "docs" { doc_hits } else { code_hits };
    for hit in primary_hits {
        if let Some(pid) = hit.point_id.as_deref() {
            if let Some(&idx) = point_idx_by_id.get(pid) {
                umap_neighbors.push((idx, hit.score));
            }
        }
    }
    if umap_neighbors.is_empty() && scope == "bi" {
        for hit in code_hits.iter().chain(doc_hits.iter()) {
            if let Some(pid) = hit.point_id.as_deref() {
                if let Some(&idx) = point_idx_by_id.get(pid) {
                    umap_neighbors.push((idx, hit.score));
                }
            }
        }
    }

    let umap_pos = project_out_of_sample_umap(&umap_neighbors, &umap_3d_all);

    // PCA out-of-sample via le basis stocké en cache SQLite/mémoire si disponible, sinon barycentre k-NN.
    let mut pca_pos = [0.0; 3];
    let _ = (project_id, viz_cache);
    let q_norm = l2_normalize_f32(qvec);
    if let Ok(Some(basis_loaded)) = load_basis_for_revision(db, project_id, scope, &resp.revision) {
        let raw_p = project_out_of_sample_pca(&basis_loaded, &q_norm);
        // Aligne sur l'échelle normalisée des points PCA de la carte.
        if !resp.points.is_empty() {
            let mut max_raw = 0.0_f64;
            for v in raw_p {
                max_raw = max_raw.max(v.abs());
            }
            if max_raw > 1.25 {
                let s = 1.0 / max_raw;
                pca_pos = [
                    round_4_f64(raw_p[0] * s),
                    round_4_f64(raw_p[1] * s),
                    round_4_f64(raw_p[2] * s),
                ];
            } else {
                pca_pos = raw_p;
            }
        }
    } else if !umap_neighbors.is_empty() {
        let mut pca_3d_all: Vec<[f64; 3]> = Vec::with_capacity(resp.points.len());
        for pt in &resp.points {
            if resp.projection == "pca" {
                pca_3d_all.push([pt.x, pt.y, pt.z]);
            } else {
                pca_3d_all.push([
                    pt.alt_x.unwrap_or(pt.x),
                    pt.alt_y.unwrap_or(pt.y),
                    pt.alt_z.unwrap_or(pt.z),
                ]);
            }
        }
        pca_pos = project_out_of_sample_umap(&umap_neighbors, &pca_3d_all);
    }

    let coherence = primary_hits
        .first()
        .map_or(0.0, |h| (h.score.clamp(0.0, 1.0) * 1000.0).round() / 1000.0);
    (pca_pos, umap_pos, coherence)
}

fn load_basis_for_revision(
    db: &crate::storage::Database,
    project_id: &str,
    scope: &str,
    revision: &str,
) -> Result<Option<crate::codegraph::pca::PcaBasis3d>, StorageError> {
    let key_prefix = db.with_conn(|conn| {
        let mut stmt = conn.prepare_cached(
            "SELECT cache_key FROM vector_manifold_cache
             WHERE project_id = ?1 AND scope = ?2 AND revision = ?3
             ORDER BY created_at DESC LIMIT 1",
        )?;
        let mut rows = stmt.query_map(rusqlite::params![project_id, scope, revision], |r| {
            r.get::<_, String>(0)
        })?;
        if let Some(first) = rows.next() {
            Ok::<_, StorageError>(Some(first?))
        } else {
            Ok::<_, StorageError>(None)
        }
    })?;
    if let Some(k) = key_prefix {
        if let Some(m) = load_manifold_from_db(db, &k)? {
            return Ok(Some(m.basis));
        }
    }
    Ok(None)
}

fn fallback_centroid_from_hits(
    hits: &[BeaconNeighborHit],
    map_resp: Option<&VectorMapResponse>,
) -> ([f64; 3], [f64; 3]) {
    let Some(resp) = map_resp else {
        return ([0.0; 3], [0.0; 3]);
    };
    let mut acc_pca = [0.0; 3];
    let mut acc_umap = [0.0; 3];
    let mut count = 0.0_f64;
    for h in hits {
        if let Some(pt) = resp
            .points
            .iter()
            .find(|p| p.symbol_id.is_some() && p.symbol_id == h.symbol_id)
        {
            if resp.projection == "umap" {
                acc_umap[0] += pt.x;
                acc_umap[1] += pt.y;
                acc_umap[2] += pt.z;
                acc_pca[0] += pt.alt_x.unwrap_or(pt.x);
                acc_pca[1] += pt.alt_y.unwrap_or(pt.y);
                acc_pca[2] += pt.alt_z.unwrap_or(pt.z);
            } else {
                acc_pca[0] += pt.x;
                acc_pca[1] += pt.y;
                acc_pca[2] += pt.z;
                acc_umap[0] += pt.alt_x.unwrap_or(pt.x);
                acc_umap[1] += pt.alt_y.unwrap_or(pt.y);
                acc_umap[2] += pt.alt_z.unwrap_or(pt.z);
            }
            count += 1.0;
        }
    }
    if count <= 0.0 {
        return ([0.0; 3], [0.0; 3]);
    }
    (
        [
            round_4_f64(acc_pca[0] / count),
            round_4_f64(acc_pca[1] / count),
            round_4_f64(acc_pca[2] / count),
        ],
        [
            round_4_f64(acc_umap[0] / count),
            round_4_f64(acc_umap[1] / count),
            round_4_f64(acc_umap[2] / count),
        ],
    )
}

fn parse_llm_community_json(content: &str) -> HashMap<usize, (String, Option<String>)> {
    let mut out = HashMap::new();
    let trimmed = content.trim();
    let json_slice = if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        trimmed.get(start..=end).unwrap_or(trimmed)
    } else {
        trimmed
    };
    if let Ok(val) = serde_json::from_str::<Value>(json_slice) {
        if let Some(items) = val.get("items").and_then(Value::as_array) {
            for item in items {
                let Some(id) = item
                    .get("id")
                    .and_then(Value::as_u64)
                    .and_then(|v| usize::try_from(v).ok())
                else {
                    continue;
                };
                let Some(label) = item
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let summary = item
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                out.insert(id, (label.to_string(), summary));
            }
        }
    }
    out
}

fn round_4_f32(v: f32) -> f64 {
    round_4_f64(f64::from(v))
}

fn round_4_f64(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() / 10_000.0
    } else {
        0.0
    }
}
