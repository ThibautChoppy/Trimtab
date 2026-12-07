-- Migration 0003 : Caches persistants & analytique graphe/vecteurs V1.4 (UMAP, Louvain, Ponts, Drift)
-- Aligné sur D003, D011, D015 (requêtes indexées, empreinte RAM et latence chaude < 500 ms).

-- Index complémentaire pour résolution rapide des ponts inter-dépôts sur dst_target.
CREATE INDEX IF NOT EXISTS idx_code_edges_project_dst_target
    ON code_edges(project_id, dst_target);

-- Cache binaire compact des projections vectorielles (PCA 2D/3D, UMAP 2D/3D, base spectrale, k-NN cosinus).
CREATE TABLE IF NOT EXISTS vector_manifold_cache (
    cache_key TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    scope TEXT NOT NULL CHECK (scope IN ('code', 'docs', 'bi')),
    model_fingerprint TEXT NOT NULL,
    revision TEXT NOT NULL,
    dimensions INTEGER NOT NULL,
    point_count INTEGER NOT NULL,
    payload_blob BLOB NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_vector_manifold_cache_lookup
    ON vector_manifold_cache(project_id, scope, revision);

-- Cache analytique du graphe AST (communautés Louvain, PageRank, fan-in/out, ponts inter-dépôts).
CREATE TABLE IF NOT EXISTS graph_analytics_cache (
    cache_key TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    revision TEXT NOT NULL,
    payload_blob BLOB NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_graph_analytics_cache_project_rev
    ON graph_analytics_cache(project_id, revision);

-- Cache des étiquettes de territoires/communautés (TF-IDF déterministe + enrichissement LLM optionnel).
CREATE TABLE IF NOT EXISTS community_labels_cache (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    scope TEXT NOT NULL CHECK (scope IN ('ast', 'vec_code', 'vec_docs', 'vec_bi')),
    revision TEXT NOT NULL,
    community_id INTEGER NOT NULL,
    auto_label TEXT NOT NULL,
    llm_label TEXT,
    llm_summary TEXT,
    model TEXT,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (project_id, scope, revision, community_id)
);

CREATE INDEX IF NOT EXISTS idx_community_labels_lookup
    ON community_labels_cache(project_id, scope, revision);
