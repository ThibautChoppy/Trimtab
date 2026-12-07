//! Cache binaire compact & persistance SQLite/mémoire pour projections UMAP/PCA et analytique graphe (V1.4, D015).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::codegraph::bridges::{CrossRepoEdge, RepoBridgeSummary};
use crate::codegraph::pca::PcaBasis3d;
use crate::storage::{Database, StorageError};

const MAGIC: &[u8; 4] = b"TTV4";
const FORMAT_VERSION: u16 = 1;
const MEMORY_CACHE_CAP: usize = 4;

/// Cache mémoire LRU borné (D015) évitant même la désérialisation SQLite sur appels rapprochés.
#[derive(Clone, Default)]
pub struct VizMemoryCache {
    inner: Arc<Mutex<VizCacheInner>>,
}

#[derive(Default)]
struct VizCacheInner {
    manifolds: VecDeque<(String, Arc<CachedManifold>)>,
    analytics: VecDeque<(String, Arc<CachedGraphAnalytics>)>,
}

impl VizMemoryCache {
    pub fn get_manifold(&self, key: &str) -> Option<Arc<CachedManifold>> {
        let mut guard = self.inner.lock().ok()?;
        let pos = guard.manifolds.iter().position(|(k, _)| k == key)?;
        let item = guard.manifolds.remove(pos)?;
        let val = Arc::clone(&item.1);
        guard.manifolds.push_back(item);
        Some(val)
    }

    pub fn put_manifold(&self, key: String, val: Arc<CachedManifold>) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(pos) = guard.manifolds.iter().position(|(k, _)| k == &key) {
                guard.manifolds.remove(pos);
            }
            while guard.manifolds.len() >= MEMORY_CACHE_CAP {
                guard.manifolds.pop_front();
            }
            guard.manifolds.push_back((key, val));
        }
    }

    pub fn get_analytics(&self, key: &str) -> Option<Arc<CachedGraphAnalytics>> {
        let mut guard = self.inner.lock().ok()?;
        let pos = guard.analytics.iter().position(|(k, _)| k == key)?;
        let item = guard.analytics.remove(pos)?;
        let val = Arc::clone(&item.1);
        guard.analytics.push_back(item);
        Some(val)
    }

    pub fn put_analytics(&self, key: String, val: Arc<CachedGraphAnalytics>) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(pos) = guard.analytics.iter().position(|(k, _)| k == &key) {
                guard.analytics.remove(pos);
            }
            while guard.analytics.len() >= MEMORY_CACHE_CAP {
                guard.analytics.pop_front();
            }
            guard.analytics.push_back((key, val));
        }
    }
}

/// Point vectoriel mis en cache avec ses 2 projections (PCA 3D + UMAP 3D) et sa communauté.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedVectorPoint {
    pub id: String,
    pub label: String,
    pub group: String,
    pub repo_id: Option<String>,
    pub vault_id: Option<String>,
    pub file_path: String,
    pub language: Option<String>,
    pub kind: Option<String>,
    pub start_line: Option<i64>,
    pub symbol_id: Option<i64>,
    pub is_doc: bool,
    pub pca: [f32; 3],
    pub umap: [f32; 3],
    pub community_id: u32,
    pub degree_knn: u16,
    pub twin_score: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedCommunityInfo {
    pub id: usize,
    pub size: usize,
    pub auto_label: String,
    pub llm_label: Option<String>,
    pub llm_summary: Option<String>,
    pub keywords: Vec<String>,
    pub centroid_pca: [f32; 3],
    pub centroid_umap: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ManifoldHeader {
    project_id: String,
    scope: String,
    collection: String,
    model: String,
    model_fingerprint: String,
    revision: String,
    dimensions: usize,
    explained_variance: [f64; 3],
    communities: Vec<CachedCommunityInfo>,
    undocumented_count: usize,
    orphan_doc_count: usize,
}

/// Instantané complet de carte vectorielle PCA + UMAP + k-NN + communautés en cache.
#[derive(Debug, Clone)]
pub struct CachedManifold {
    pub project_id: String,
    pub scope: String,
    pub collection: String,
    pub model: String,
    pub model_fingerprint: String,
    pub revision: String,
    pub dimensions: usize,
    pub explained_variance: [f64; 3],
    pub basis: PcaBasis3d,
    pub points: Vec<CachedVectorPoint>,
    pub communities: Vec<CachedCommunityInfo>,
    pub knn_edges: Vec<(u32, u32, f32)>,
    pub bi_links: Vec<(u32, u32, f32)>,
    pub undocumented_count: usize,
    pub orphan_doc_count: usize,
}

/// Métriques analytiques d'un nœud du graphe AST.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeAnalytics {
    pub symbol_id: i64,
    pub community_id: u32,
    pub pagerank: f32,
    pub fan_in: u32,
    pub fan_out: u32,
    pub bridge_score: u32,
    pub island_id: u32,
    pub island_size: u32,
    pub doc_covered: bool,
    pub test_covered: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphCommunityMeta {
    pub id: usize,
    pub size: usize,
    pub auto_label: String,
    pub llm_label: Option<String>,
    pub llm_summary: Option<String>,
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GraphAnalyticsHeader {
    project_id: String,
    revision: String,
    modularity: f64,
    communities: Vec<GraphCommunityMeta>,
    bridges: Vec<RepoBridgeSummary>,
    cross_edges: Vec<CrossRepoEdge>,
}

/// Cache analytique du graphe AST complet d'un projet (30 000+ nœuds, 270 000+ arêtes).
#[derive(Debug, Clone)]
pub struct CachedGraphAnalytics {
    pub project_id: String,
    pub revision: String,
    pub modularity: f64,
    pub by_symbol: HashMap<i64, NodeAnalytics>,
    pub communities: Vec<GraphCommunityMeta>,
    pub bridges: Vec<RepoBridgeSummary>,
    pub cross_edges: Vec<CrossRepoEdge>,
}

/// Étiquette de communauté persistée (TF-IDF + enrichissement LLM optionnel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunityLabelRow {
    pub community_id: usize,
    pub auto_label: String,
    pub llm_label: Option<String>,
    pub llm_summary: Option<String>,
    pub model: Option<String>,
}

/// Calcule une clé de cache SHA-256 canonique.
pub fn build_cache_key(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for (idx, p) in parts.iter().enumerate() {
        if idx > 0 {
            hasher.update(b"\0");
        }
        hasher.update(p.as_bytes());
    }
    hex::encode(hasher.finalize())
}

/// Calcule rapidement la révision courante du graphe AST SQLite pour `project_id`.
pub fn compute_ast_revision(db: &Database, project_id: &str) -> Result<String, StorageError> {
    db.with_conn(|conn| {
        let (files_cnt, max_idx): (i64, Option<String>) = conn.query_row(
            "SELECT COUNT(*), MAX(indexed_at) FROM code_files WHERE project_id = ?1",
            params![project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let syms_cnt: i64 = conn.query_row(
            "SELECT COUNT(*) FROM code_symbols WHERE project_id = ?1",
            params![project_id],
            |r| r.get(0),
        )?;
        let edges_cnt: i64 = conn.query_row(
            "SELECT COUNT(*) FROM code_edges WHERE project_id = ?1",
            params![project_id],
            |r| r.get(0),
        )?;
        Ok(format!(
            "ast:{files_cnt}:{syms_cnt}:{edges_cnt}:{}",
            max_idx.unwrap_or_default()
        ))
    })
}

/// Charge un manifold vectoriel depuis SQLite.
pub fn load_manifold_from_db(
    db: &Database,
    cache_key: &str,
) -> Result<Option<CachedManifold>, StorageError> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare_cached(
            "SELECT payload_blob FROM vector_manifold_cache WHERE cache_key = ?1 LIMIT 1",
        )?;
        let blob: Option<Vec<u8>> = stmt
            .query_row(params![cache_key], |r| r.get(0))
            .optional()?;
        match blob {
            Some(bytes) => Ok(decode_manifold(&bytes)),
            None => Ok(None),
        }
    })
}

/// Persiste un manifold vectoriel compacté dans SQLite.
pub fn store_manifold_in_db(
    db: &Database,
    cache_key: &str,
    manifold: &CachedManifold,
) -> Result<(), StorageError> {
    let blob = encode_manifold(manifold);
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO vector_manifold_cache
                (cache_key, project_id, scope, model_fingerprint, revision, dimensions, point_count, payload_blob)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(cache_key) DO UPDATE SET
                revision = excluded.revision,
                dimensions = excluded.dimensions,
                point_count = excluded.point_count,
                payload_blob = excluded.payload_blob,
                created_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![
                cache_key,
                manifold.project_id,
                manifold.scope,
                manifold.model_fingerprint,
                manifold.revision,
                i64::try_from(manifold.dimensions).unwrap_or(0),
                i64::try_from(manifold.points.len()).unwrap_or(0),
                blob,
            ],
        )?;
        Ok(())
    })
}

/// Charge l'analytique graphe AST depuis SQLite.
pub fn load_analytics_from_db(
    db: &Database,
    cache_key: &str,
) -> Result<Option<CachedGraphAnalytics>, StorageError> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare_cached(
            "SELECT payload_blob FROM graph_analytics_cache WHERE cache_key = ?1 LIMIT 1",
        )?;
        let blob: Option<Vec<u8>> = stmt
            .query_row(params![cache_key], |r| r.get(0))
            .optional()?;
        match blob {
            Some(bytes) => Ok(decode_analytics(&bytes)),
            None => Ok(None),
        }
    })
}

/// Persiste l'analytique graphe AST dans SQLite.
pub fn store_analytics_in_db(
    db: &Database,
    cache_key: &str,
    analytics: &CachedGraphAnalytics,
) -> Result<(), StorageError> {
    let blob = encode_analytics(analytics);
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO graph_analytics_cache
                (cache_key, project_id, revision, payload_blob)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(cache_key) DO UPDATE SET
                revision = excluded.revision,
                payload_blob = excluded.payload_blob,
                created_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![cache_key, analytics.project_id, analytics.revision, blob],
        )?;
        Ok(())
    })
}

/// Lit les étiquettes de communautés en cache SQLite (TF-IDF + éventuel nommage LLM).
pub fn load_community_labels(
    db: &Database,
    project_id: &str,
    scope: &str,
    revision: &str,
) -> Result<HashMap<usize, CommunityLabelRow>, StorageError> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare_cached(
            "SELECT community_id, auto_label, llm_label, llm_summary, model
             FROM community_labels_cache
             WHERE project_id = ?1 AND scope = ?2 AND revision = ?3",
        )?;
        let rows = stmt.query_map(params![project_id, scope, revision], |r| {
            let cid: i64 = r.get(0)?;
            Ok(CommunityLabelRow {
                community_id: usize::try_from(cid).unwrap_or(0),
                auto_label: r.get(1)?,
                llm_label: r.get(2)?,
                llm_summary: r.get(3)?,
                model: r.get(4)?,
            })
        })?;
        let mut map = HashMap::new();
        for row in rows {
            let item = row?;
            map.insert(item.community_id, item);
        }
        Ok(map)
    })
}

/// Insère ou met à jour une étiquette de communauté (ex. après enrichissement LLM).
pub fn upsert_community_label(
    db: &Database,
    project_id: &str,
    scope: &str,
    revision: &str,
    row: &CommunityLabelRow,
) -> Result<(), StorageError> {
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO community_labels_cache
                (project_id, scope, revision, community_id, auto_label, llm_label, llm_summary, model)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(project_id, scope, revision, community_id) DO UPDATE SET
                auto_label = excluded.auto_label,
                llm_label = COALESCE(excluded.llm_label, community_labels_cache.llm_label),
                llm_summary = COALESCE(excluded.llm_summary, community_labels_cache.llm_summary),
                model = COALESCE(excluded.model, community_labels_cache.model),
                updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![
                project_id,
                scope,
                revision,
                i64::try_from(row.community_id).unwrap_or(0),
                row.auto_label,
                row.llm_label,
                row.llm_summary,
                row.model,
            ],
        )?;
        Ok(())
    })
}

/* ---------------- Sérialisation binaire compacte sans crate externe ---------------- */

struct BinWriter {
    buf: Vec<u8>,
}

impl BinWriter {
    fn new(cap: usize) -> Self {
        let mut buf = Vec::with_capacity(cap);
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        Self { buf }
    }

    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn bytes(&mut self, b: &[u8]) {
        self.u32(u32::try_from(b.len()).unwrap_or(0));
        self.buf.extend_from_slice(b);
    }

    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    fn opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(v) => {
                self.u8(1);
                self.str(v);
            }
            None => self.u8(0),
        }
    }

    fn opt_i64(&mut self, v: Option<i64>) {
        match v {
            Some(x) => {
                self.u8(1);
                self.i64(x);
            }
            None => self.u8(0),
        }
    }

    fn f32_slice(&mut self, s: &[f32]) {
        self.u32(u32::try_from(s.len()).unwrap_or(0));
        for &v in s {
            self.f32(v);
        }
    }
}

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let head = data.get(0..4)?;
        if head != MAGIC {
            return None;
        }
        let ver_bytes: [u8; 2] = data.get(4..6)?.try_into().ok()?;
        let ver = u16::from_le_bytes(ver_bytes);
        if ver != FORMAT_VERSION {
            return None;
        }
        Some(Self { data, pos: 6 })
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).and_then(|s| s.first().copied())
    }

    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
    }

    fn u32(&mut self) -> Option<u32> {
        let b = self.take(4)?;
        Some(u32::from_le_bytes([
            *b.first()?,
            *b.get(1)?,
            *b.get(2)?,
            *b.get(3)?,
        ]))
    }

    fn i64(&mut self) -> Option<i64> {
        let b = self.take(8)?;
        let arr: [u8; 8] = b.try_into().ok()?;
        Some(i64::from_le_bytes(arr))
    }

    fn f32(&mut self) -> Option<f32> {
        let b = self.take(4)?;
        let arr: [u8; 4] = b.try_into().ok()?;
        Some(f32::from_le_bytes(arr))
    }

    fn f64(&mut self) -> Option<f64> {
        let b = self.take(8)?;
        let arr: [u8; 8] = b.try_into().ok()?;
        Some(f64::from_le_bytes(arr))
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()? as usize;
        self.take(len)
    }

    fn string(&mut self) -> Option<String> {
        let b = self.bytes()?;
        std::str::from_utf8(b).ok().map(str::to_string)
    }

    fn opt_string(&mut self) -> Option<Option<String>> {
        let flag = self.u8()?;
        if flag == 0 {
            Ok_opt_none()
        } else {
            Some(Some(self.string()?))
        }
    }

    fn opt_i64(&mut self) -> Option<Option<i64>> {
        let flag = self.u8()?;
        if flag == 0 {
            Some(None)
        } else {
            Some(Some(self.i64()?))
        }
    }

    fn f32_vec(&mut self) -> Option<Vec<f32>> {
        let len = self.u32()? as usize;
        let mut out = Vec::with_capacity(len.min(65_536));
        for _ in 0..len {
            out.push(self.f32()?);
        }
        Some(out)
    }
}

#[allow(non_snake_case)]
fn Ok_opt_none() -> Option<Option<String>> {
    Some(None)
}

fn encode_manifold(m: &CachedManifold) -> Vec<u8> {
    let header = ManifoldHeader {
        project_id: m.project_id.clone(),
        scope: m.scope.clone(),
        collection: m.collection.clone(),
        model: m.model.clone(),
        model_fingerprint: m.model_fingerprint.clone(),
        revision: m.revision.clone(),
        dimensions: m.dimensions,
        explained_variance: m.explained_variance,
        communities: m.communities.clone(),
        undocumented_count: m.undocumented_count,
        orphan_doc_count: m.orphan_doc_count,
    };
    let header_bytes = serde_json::to_vec(&header).unwrap_or_default();
    let est = header_bytes.len() + m.points.len() * 96 + m.knn_edges.len() * 12 + 65_536;
    let mut w = BinWriter::new(est);
    w.bytes(&header_bytes);

    // Base PCA 3D
    w.u32(u32::try_from(m.basis.dimensions).unwrap_or(0));
    w.u8(u8::from(m.basis.normalize_l2));
    w.f32_slice(&m.basis.mean);
    for c in &m.basis.components {
        w.f32_slice(c);
    }
    for &ev in &m.basis.explained_variance {
        w.f64(ev);
    }

    // Points
    w.u32(u32::try_from(m.points.len()).unwrap_or(0));
    for p in &m.points {
        w.str(&p.id);
        w.str(&p.label);
        w.str(&p.group);
        w.opt_str(p.repo_id.as_deref());
        w.opt_str(p.vault_id.as_deref());
        w.str(&p.file_path);
        w.opt_str(p.language.as_deref());
        w.opt_str(p.kind.as_deref());
        w.opt_i64(p.start_line);
        w.opt_i64(p.symbol_id);
        w.u8(u8::from(p.is_doc));
        for &v in &p.pca {
            w.f32(v);
        }
        for &v in &p.umap {
            w.f32(v);
        }
        w.u32(p.community_id);
        w.u16(p.degree_knn);
        w.f32(p.twin_score);
    }

    // Arêtes k-NN
    w.u32(u32::try_from(m.knn_edges.len()).unwrap_or(0));
    for &(u, v, sim) in &m.knn_edges {
        w.u32(u);
        w.u32(v);
        w.f32(sim);
    }

    // Liens Bi-Espace
    w.u32(u32::try_from(m.bi_links.len()).unwrap_or(0));
    for &(u, v, sim) in &m.bi_links {
        w.u32(u);
        w.u32(v);
        w.f32(sim);
    }

    w.buf
}

fn decode_manifold(bytes: &[u8]) -> Option<CachedManifold> {
    let mut r = BinReader::new(bytes)?;
    let header_bytes = r.bytes()?;
    let header: ManifoldHeader = serde_json::from_slice(header_bytes).ok()?;

    let b_dim = r.u32()? as usize;
    let norm_l2 = r.u8()? != 0;
    let mean = r.f32_vec()?;
    let c0 = r.f32_vec()?;
    let c1 = r.f32_vec()?;
    let c2 = r.f32_vec()?;
    let ev0 = r.f64()?;
    let ev1 = r.f64()?;
    let ev2 = r.f64()?;

    let pt_count = r.u32()? as usize;
    let mut points = Vec::with_capacity(pt_count.min(40_000));
    for _ in 0..pt_count {
        let id = r.string()?;
        let label = r.string()?;
        let group = r.string()?;
        let repo_id = r.opt_string()?;
        let vault_id = r.opt_string()?;
        let file_path = r.string()?;
        let language = r.opt_string()?;
        let kind = r.opt_string()?;
        let start_line = r.opt_i64()?;
        let symbol_id = r.opt_i64()?;
        let is_doc = r.u8()? != 0;
        let pca = [r.f32()?, r.f32()?, r.f32()?];
        let umap = [r.f32()?, r.f32()?, r.f32()?];
        let community_id = r.u32()?;
        let degree_knn = r.u16()?;
        let twin_score = r.f32()?;
        points.push(CachedVectorPoint {
            id,
            label,
            group,
            repo_id,
            vault_id,
            file_path,
            language,
            kind,
            start_line,
            symbol_id,
            is_doc,
            pca,
            umap,
            community_id,
            degree_knn,
            twin_score,
        });
    }

    let edge_count = r.u32()? as usize;
    let mut knn_edges = Vec::with_capacity(edge_count.min(200_000));
    for _ in 0..edge_count {
        knn_edges.push((r.u32()?, r.u32()?, r.f32()?));
    }

    let bi_count = r.u32()? as usize;
    let mut bi_links = Vec::with_capacity(bi_count.min(50_000));
    for _ in 0..bi_count {
        bi_links.push((r.u32()?, r.u32()?, r.f32()?));
    }

    Some(CachedManifold {
        project_id: header.project_id,
        scope: header.scope,
        collection: header.collection,
        model: header.model,
        model_fingerprint: header.model_fingerprint,
        revision: header.revision,
        dimensions: header.dimensions,
        explained_variance: header.explained_variance,
        basis: PcaBasis3d {
            dimensions: b_dim,
            normalize_l2: norm_l2,
            mean,
            components: [c0, c1, c2],
            explained_variance: [ev0, ev1, ev2],
        },
        points,
        communities: header.communities,
        knn_edges,
        bi_links,
        undocumented_count: header.undocumented_count,
        orphan_doc_count: header.orphan_doc_count,
    })
}

fn encode_analytics(a: &CachedGraphAnalytics) -> Vec<u8> {
    let header = GraphAnalyticsHeader {
        project_id: a.project_id.clone(),
        revision: a.revision.clone(),
        modularity: a.modularity,
        communities: a.communities.clone(),
        bridges: a.bridges.clone(),
        cross_edges: a.cross_edges.clone(),
    };
    let header_bytes = serde_json::to_vec(&header).unwrap_or_default();
    let mut w = BinWriter::new(header_bytes.len() + a.by_symbol.len() * 36 + 64);
    w.bytes(&header_bytes);
    w.u32(u32::try_from(a.by_symbol.len()).unwrap_or(0));
    for item in a.by_symbol.values() {
        w.i64(item.symbol_id);
        w.u32(item.community_id);
        w.f32(item.pagerank);
        w.u32(item.fan_in);
        w.u32(item.fan_out);
        w.u32(item.bridge_score);
        w.u32(item.island_id);
        w.u32(item.island_size);
        let flags = u8::from(item.doc_covered) | (u8::from(item.test_covered) << 1);
        w.u8(flags);
    }
    w.buf
}

fn decode_analytics(bytes: &[u8]) -> Option<CachedGraphAnalytics> {
    let mut r = BinReader::new(bytes)?;
    let header_bytes = r.bytes()?;
    let header: GraphAnalyticsHeader = serde_json::from_slice(header_bytes).ok()?;
    let cnt = r.u32()? as usize;
    let mut by_symbol = HashMap::with_capacity(cnt.min(100_000));
    for _ in 0..cnt {
        let symbol_id = r.i64()?;
        let community_id = r.u32()?;
        let pagerank = r.f32()?;
        let fan_in = r.u32()?;
        let fan_out = r.u32()?;
        let bridge_score = r.u32()?;
        let island_id = r.u32()?;
        let island_size = r.u32()?;
        let flags = r.u8()?;
        by_symbol.insert(
            symbol_id,
            NodeAnalytics {
                symbol_id,
                community_id,
                pagerank,
                fan_in,
                fan_out,
                bridge_score,
                island_id,
                island_size,
                doc_covered: (flags & 1) != 0,
                test_covered: (flags & 2) != 0,
            },
        );
    }

    Some(CachedGraphAnalytics {
        project_id: header.project_id,
        revision: header.revision,
        modularity: header.modularity,
        by_symbol,
        communities: header.communities,
        bridges: header.bridges,
        cross_edges: header.cross_edges,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{
        decode_analytics, decode_manifold, encode_analytics, encode_manifold,
        load_community_labels, load_manifold_from_db, store_manifold_in_db, upsert_community_label,
        CachedCommunityInfo, CachedGraphAnalytics, CachedManifold, CachedVectorPoint,
        CommunityLabelRow, NodeAnalytics, VizMemoryCache,
    };
    use crate::codegraph::pca::PcaBasis3d;
    use crate::storage::Database;

    #[test]
    fn binary_roundtrip_manifold_and_sqlite_cache() {
        let db = Database::open_in_memory().expect("db");
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO projects (id, name, pack_id, pack_sha256, qdrant_prefix)
                 VALUES ('p1', 'P1', 'pack1', 'sha', 'trimtab_p1')",
                [],
            )?;
            Ok::<_, crate::storage::StorageError>(())
        })
        .expect("project");

        let m = CachedManifold {
            project_id: "p1".into(),
            scope: "code".into(),
            collection: "trimtab_p1_code__abc".into(),
            model: "embed".into(),
            model_fingerprint: "abc".into(),
            revision: "rev-1".into(),
            dimensions: 4,
            explained_variance: [0.6, 0.2, 0.1],
            basis: PcaBasis3d {
                dimensions: 4,
                normalize_l2: true,
                mean: vec![0.1, 0.2, 0.3, 0.4],
                components: [
                    vec![1.0, 0.0, 0.0, 0.0],
                    vec![0.0, 1.0, 0.0, 0.0],
                    vec![0.0, 0.0, 1.0, 0.0],
                ],
                explained_variance: [0.6, 0.2, 0.1],
            },
            points: vec![CachedVectorPoint {
                id: "pt-1".into(),
                label: "fn_one".into(),
                group: "repo-a".into(),
                repo_id: Some("repo-a".into()),
                vault_id: None,
                file_path: "src/lib.rs".into(),
                language: Some("rust".into()),
                kind: Some("function".into()),
                start_line: Some(12),
                symbol_id: Some(99),
                is_doc: false,
                pca: [0.1, -0.2, 0.3],
                umap: [0.4, 0.5, -0.1],
                community_id: 0,
                degree_knn: 3,
                twin_score: 0.75,
            }],
            communities: vec![CachedCommunityInfo {
                id: 0,
                size: 1,
                auto_label: "Lib · Core".into(),
                llm_label: None,
                llm_summary: None,
                keywords: vec!["lib".into()],
                centroid_pca: [0.1, -0.2, 0.3],
                centroid_umap: [0.4, 0.5, -0.1],
            }],
            knn_edges: vec![(0, 0, 0.99)],
            bi_links: vec![],
            undocumented_count: 0,
            orphan_doc_count: 0,
        };

        let bytes = encode_manifold(&m);
        let decoded = decode_manifold(&bytes).expect("decode");
        assert_eq!(decoded.points, m.points);
        assert_eq!(decoded.basis, m.basis);

        store_manifold_in_db(&db, "k1", &m).expect("store");
        let loaded = load_manifold_from_db(&db, "k1")
            .expect("load")
            .expect("hit");
        assert_eq!(loaded.points.len(), 1);
        assert_eq!(loaded.points[0].symbol_id, Some(99));

        upsert_community_label(
            &db,
            "p1",
            "ast",
            "rev-1",
            &CommunityLabelRow {
                community_id: 0,
                auto_label: "Auto".into(),
                llm_label: Some("Moteur Core".into()),
                llm_summary: Some("Gestion du graphe".into()),
                model: Some("local-llm".into()),
            },
        )
        .expect("upsert label");
        let labels = load_community_labels(&db, "p1", "ast", "rev-1").expect("labels");
        assert_eq!(
            labels.get(&0).and_then(|l| l.llm_label.as_deref()),
            Some("Moteur Core")
        );

        let mut by_sym = HashMap::new();
        by_sym.insert(
            42,
            NodeAnalytics {
                symbol_id: 42,
                community_id: 1,
                pagerank: 0.05,
                fan_in: 3,
                fan_out: 2,
                bridge_score: 1,
                island_id: 0,
                island_size: 10,
                doc_covered: true,
                test_covered: false,
            },
        );
        let analytics = CachedGraphAnalytics {
            project_id: "p1".into(),
            revision: "rev-1".into(),
            modularity: 0.42,
            by_symbol: by_sym,
            communities: vec![],
            bridges: vec![],
            cross_edges: vec![],
        };
        let a_bytes = encode_analytics(&analytics);
        let a_dec = decode_analytics(&a_bytes).expect("decode analytics");
        assert_eq!(a_dec.by_symbol.get(&42), analytics.by_symbol.get(&42));

        let mem = VizMemoryCache::default();
        mem.put_manifold("k1".into(), std::sync::Arc::new(loaded));
        assert!(mem.get_manifold("k1").is_some());
    }
}
