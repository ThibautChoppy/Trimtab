//! Indexation vectorielle Qdrant (vault Obsidian hors archives + symboles code)
//! et recherche hybride Qdrant + graphe SQLite (D003, D004, D006, D011).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::codegraph::pca::project_pca_2d;
use crate::codegraph::qdrant::{deterministic_point_uuid, QdrantClient, QdrantError, QdrantPoint};
use crate::codegraph::{CodeGraphEngine, CodeSymbol, EdgeKind, SymbolSearchFilter};
use crate::domain::{ActorContext, TaskContextPacket};
use crate::inference::{EmbeddingClient, EmbeddingProvider, InferenceError};
use crate::pack::{qdrant_collection_alias, LoadedPack, PackStore, ResolvedVault};
use crate::storage::protocol::{insert_audit, AuditEntry};
use crate::storage::{Database, StorageError};

const MAX_VAULT_FILE_BYTES: u64 = 256 * 1024;
const MAX_CHUNK_CHARS: usize = 1200;
const EMBED_BATCH_SIZE: usize = 16;

/// Dossiers strictement exclus de l'indexation du vault Obsidian (D004).
const EXCLUDED_VAULT_DIRS: &[&str] = &[
    "90-Archives",
    "99-Pieces-jointes",
    ".obsidian",
    ".trash",
    ".git",
];

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("projet introuvable : '{0}'")]
    ProjectNotFound(String),
    #[error("répertoire vault introuvable : {0}")]
    MissingVaultDir(PathBuf),
    #[error("aucun vault configuré pour le projet '{0}' (renseignez vaults ou vault_dir dans pack.yaml)")]
    VaultDirNotConfigured(String),
    #[error("vault '{vault_id}' introuvable dans le projet '{project_id}'")]
    VaultNotFound {
        project_id: String,
        vault_id: String,
    },
    #[error("note Markdown introuvable : '{0}'")]
    NoteNotFound(String),
    #[error("chemin vault invalide ou interdit (anti-path-traversal) : {0}")]
    InvalidVaultPath(String),
    #[error("paramètre invalide : {0}")]
    InvalidInput(String),
    #[error("erreur d'inférence embeddings : {0}")]
    Inference(#[from] InferenceError),
    #[error("erreur Qdrant : {0}")]
    Qdrant(#[from] QdrantError),
    #[error("erreur SQLite : {0}")]
    Storage(#[from] StorageError),
    #[error("erreur d'entrée/sortie : {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultSingleIndexSummary {
    pub vault_id: String,
    pub vault_name: String,
    pub role: String,
    pub files_indexed: usize,
    pub chunks_upserted: usize,
    pub skipped_unchanged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultIndexReport {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_id: Option<String>,
    pub collection_alias: String,
    pub active_collection: String,
    pub model_fingerprint: String,
    pub model_switched: bool,
    pub files_indexed: usize,
    pub chunks_upserted: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vaults: Vec<VaultSingleIndexSummary>,
}

/// Descripteur d'un vault exposé par `vault_list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultSummary {
    pub id: String,
    pub name: String,
    pub role: String,
    pub available: bool,
}

/// Entrée de note Markdown retournée par `vault_list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultNoteEntry {
    pub vault_id: String,
    pub vault_name: String,
    pub role: String,
    pub path: String,
    pub title: String,
    pub size_bytes: u64,
}

/// Résultat structuré de `vault_list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultListResult {
    pub project_id: String,
    pub vaults: Vec<VaultSummary>,
    pub notes: Vec<VaultNoteEntry>,
    pub total_notes: usize,
    pub truncated: bool,
}

/// Contenu sécurisé d'une note retourné par `vault_read`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultNoteContent {
    pub project_id: String,
    pub vault_id: String,
    pub vault_name: String,
    pub role: String,
    pub path: String,
    pub size_bytes: u64,
    pub truncated: bool,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodeSyncReport {
    pub project_id: String,
    pub repo_id: String,
    pub collection_alias: String,
    pub active_collection: String,
    pub model_fingerprint: String,
    pub model_switched: bool,
    pub symbols_synced: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VaultHit {
    #[serde(default)]
    pub vault_id: String,
    pub path: String,
    pub heading: String,
    pub excerpt: String,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HybridSearchResult {
    pub source: &'static str,
    pub vault_hits: Vec<VaultHit>,
    pub symbols: Vec<CodeSymbol>,
    pub related_tests: Vec<CodeSymbol>,
}

/// Résultat individuel d'une recherche sémantique sur le graphe de code.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SemanticCodeHit {
    pub symbol: CodeSymbol,
    pub score: f32,
}

/// Résultat agrégé de `graph_semantic_search` (Qdrant + filtres `repo_id`/`language`/`path_prefix`, avec repli SQLite).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SemanticCodeSearchResult {
    pub source: &'static str,
    pub project_id: String,
    pub query: String,
    pub hits: Vec<SemanticCodeHit>,
}

/// Résumé d'un cluster/groupe (dépôt ou vault) dans la carte vectorielle 2D PCA.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VectorMapGroup {
    pub id: String,
    pub count: usize,
}

/// Point projeté en 2D par PCA sur les vecteurs Qdrant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VectorMapPoint {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub label: String,
    pub group: String,
    pub repo_id: Option<String>,
    pub vault_id: Option<String>,
    pub file_path: String,
    pub language: Option<String>,
    pub kind: Option<String>,
    pub start_line: Option<i64>,
}

/// Réponse structurée de `GET /v1/projects/{id}/vectors/map`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VectorMapResponse {
    pub project_id: String,
    pub scope: String,
    pub collection: String,
    pub model: String,
    pub dimensions: usize,
    pub sample_count: usize,
    pub explained_variance: [f64; 2],
    pub groups: Vec<VectorMapGroup>,
    pub points: Vec<VectorMapPoint>,
}

/// Paramètres de requête pour la carte vectorielle 2D PCA.
#[derive(Debug, Clone)]
pub struct VectorMapQuery {
    pub scope: String,
    pub repo_id: Option<String>,
    pub vault_id: Option<String>,
    pub sample_limit: usize,
}

/// Orchestrateur de la mémoire vectorielle Qdrant + graphe SQLite.
#[derive(Clone)]
pub struct MemoryEngine {
    db: Database,
    packs: PackStore,
    codegraph: CodeGraphEngine,
    qdrant: QdrantClient,
}

impl MemoryEngine {
    pub fn new(
        db: Database,
        packs: impl Into<PackStore>,
        codegraph: CodeGraphEngine,
        qdrant_url: &str,
    ) -> Result<Self, MemoryError> {
        let qdrant = QdrantClient::new(qdrant_url)?;
        Ok(Self {
            db,
            packs: packs.into(),
            codegraph,
            qdrant,
        })
    }

    /// Résout le répertoire vault à indexer : utilise `requested` si fourni, sinon `pack.vault_dir`.
    /// Rejette tout composant `..` (anti-path-traversal).
    pub fn resolve_vault_dir(
        &self,
        project_id: &str,
        requested: Option<&Path>,
    ) -> Result<PathBuf, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let candidate = match requested {
            Some(path) if !path.as_os_str().is_empty() => {
                for comp in path.components() {
                    if matches!(comp, Component::ParentDir) {
                        return Err(MemoryError::InvalidVaultPath(path.display().to_string()));
                    }
                }
                path.to_path_buf()
            }
            _ => pack
                .vault_dir
                .clone()
                .ok_or_else(|| MemoryError::VaultDirNotConfigured(project_id.to_string()))?,
        };
        Ok(candidate)
    }

    /// Indexe un vault ciblé (`vault_id` ou `vault_dir`), ou tous les vaults déclarés du projet (`all` ou multi-vaults).
    pub async fn index_vault_target(
        &self,
        actor: &ActorContext,
        project_id: &str,
        vault_id: Option<&str>,
        requested_dir: Option<&Path>,
        all: bool,
    ) -> Result<VaultIndexReport, MemoryError> {
        let pack = self.require_pack(project_id)?;

        // 1. Chemin explicite fourni (rétrocompatibilité tests & CLI `--vault-dir`)
        if let Some(path) = requested_dir.filter(|p| !p.as_os_str().is_empty()) {
            for comp in path.components() {
                if matches!(comp, Component::ParentDir) {
                    return Err(MemoryError::InvalidVaultPath(path.display().to_string()));
                }
            }
            let target = ResolvedVault {
                id: vault_id
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("default")
                    .to_string(),
                name: "Vault explicite".to_string(),
                path: path.to_path_buf(),
                role: "docs".to_string(),
            };
            return self.index_vault_list(actor, &pack, &[target], false).await;
        }

        // 2. Vault nommé spécifique
        if let Some(vid) = vault_id.map(str::trim).filter(|s| !s.is_empty()) {
            let target =
                pack.find_vault(vid)
                    .cloned()
                    .ok_or_else(|| MemoryError::VaultNotFound {
                        project_id: project_id.to_string(),
                        vault_id: vid.to_string(),
                    })?;
            return self.index_vault_list(actor, &pack, &[target], false).await;
        }

        // 3. Tous les vaults déclarés du projet (ou unique vault par défaut)
        if pack.vaults.is_empty() {
            return Err(MemoryError::VaultDirNotConfigured(project_id.to_string()));
        }
        let multi = all || pack.vaults.len() > 1;
        self.index_vault_list(actor, &pack, &pack.vaults, multi)
            .await
    }

    /// Variante ergonomique utilisant `pack.yaml` (`vaults:` ou `vault_dir:`) lorsque `requested` est `None`.
    pub async fn index_vault_resolved(
        &self,
        actor: &ActorContext,
        project_id: &str,
        requested: Option<&Path>,
    ) -> Result<VaultIndexReport, MemoryError> {
        self.index_vault_target(actor, project_id, None, requested, false)
            .await
    }

    /// Indexe un vault Obsidian dans Qdrant (hors `90-Archives/` et `99-Pieces-jointes/`, D004)
    /// avec versionnement par empreinte modèle et bascule atomique d'alias (D006).
    pub async fn index_vault(
        &self,
        actor: &ActorContext,
        project_id: &str,
        vault_dir: &Path,
    ) -> Result<VaultIndexReport, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let target = ResolvedVault {
            id: "default".to_string(),
            name: "Vault principal".to_string(),
            path: vault_dir.to_path_buf(),
            role: "docs".to_string(),
        };
        self.index_vault_list(actor, &pack, &[target], false).await
    }

    async fn index_vault_list(
        &self,
        actor: &ActorContext,
        pack: &LoadedPack,
        targets: &[ResolvedVault],
        is_multi: bool,
    ) -> Result<VaultIndexReport, MemoryError> {
        let project_id = pack.project_id.as_str();
        for v in targets {
            if !v.path.is_dir() {
                return Err(MemoryError::MissingVaultDir(v.path.clone()));
            }
        }
        let embedder = EmbeddingClient::from_profile(pack.inference.docs_embeddings.clone())?;
        if !embedder.is_enabled() {
            return Err(MemoryError::Inference(InferenceError::Disabled));
        }

        let alias = qdrant_collection_alias(project_id, "docs");
        let model_fp = embedder.model_fingerprint().to_string();
        let active_collection = format!("{alias}__{model_fp}");

        let mut total_files = 0usize;
        let mut total_chunks = 0usize;
        let mut any_model_switched = false;
        let mut summaries = Vec::with_capacity(targets.len());

        for vault in targets {
            let cursor_id = if vault.id == "default" {
                "vault".to_string()
            } else {
                format!("vault:{}", vault.id)
            };
            let prev_cursor = self.read_cursor(project_id, &cursor_id)?;
            let model_switched = prev_cursor
                .as_ref()
                .is_some_and(|c| c.model_fingerprint != model_fp);
            any_model_switched |= model_switched;

            let chunks = collect_vault_chunks(&vault.path)?;
            let vault_hash = hash_vault_chunks(&chunks);

            if !model_switched
                && prev_cursor
                    .as_ref()
                    .is_some_and(|c| c.last_fingerprint == vault_hash)
            {
                summaries.push(VaultSingleIndexSummary {
                    vault_id: vault.id.clone(),
                    vault_name: vault.name.clone(),
                    role: vault.role.clone(),
                    files_indexed: 0,
                    chunks_upserted: 0,
                    skipped_unchanged: true,
                });
                continue;
            }

            let mut points = Vec::with_capacity(chunks.len());
            let mut vector_size = pack.inference.docs_embeddings.dimensions.unwrap_or(0);

            for batch in chunks.chunks(EMBED_BATCH_SIZE) {
                let texts: Vec<String> = batch
                    .iter()
                    .map(|c| format!("{} — {}\n{}", c.rel_path, c.heading, c.body))
                    .collect();
                let vectors = embedder.embed_batch(&texts).await?;
                for (chunk, vec) in batch.iter().zip(vectors) {
                    if vector_size == 0 {
                        vector_size = vec.len();
                    }
                    let key = if vault.id == "default" {
                        format!("{}#{}#{}", chunk.rel_path, chunk.heading, chunk.chunk_idx)
                    } else {
                        format!(
                            "{}:{}#{}#{}",
                            vault.id, chunk.rel_path, chunk.heading, chunk.chunk_idx
                        )
                    };
                    let id = deterministic_point_uuid(&alias, &key);
                    points.push(QdrantPoint {
                        id,
                        vector: vec,
                        payload: json!({
                            "project_id": project_id,
                            "source_kind": "vault",
                            "vault_id": vault.id,
                            "vault_role": vault.role,
                            "path": chunk.rel_path,
                            "heading": chunk.heading,
                            "excerpt": truncate_chars(&chunk.body, 360),
                        }),
                    });
                }
            }

            if vector_size > 0 {
                self.qdrant
                    .ensure_collection(&active_collection, vector_size)
                    .await?;
                self.qdrant
                    .upsert_points(&active_collection, &points)
                    .await?;
                self.qdrant
                    .switch_alias_atomic(&alias, &active_collection)
                    .await?;
            }

            let files_count = chunks
                .iter()
                .map(|c| c.rel_path.as_str())
                .collect::<BTreeSet<_>>()
                .len();

            self.record_cursor_and_audit(
                actor,
                pack,
                CursorUpdate {
                    source_id: &cursor_id,
                    source_kind: "vault",
                    alias: &alias,
                    active_collection: &active_collection,
                    model_fp: &model_fp,
                    last_fp: &vault_hash,
                    audit_action: "vault_indexed",
                    details_json: &json!({
                        "vault_id": vault.id,
                        "files": files_count,
                        "chunks": points.len(),
                        "model_switched": model_switched,
                    })
                    .to_string(),
                },
            )?;

            total_files += files_count;
            total_chunks += points.len();
            summaries.push(VaultSingleIndexSummary {
                vault_id: vault.id.clone(),
                vault_name: vault.name.clone(),
                role: vault.role.clone(),
                files_indexed: files_count,
                chunks_upserted: points.len(),
                skipped_unchanged: false,
            });
        }

        let single_vault_id = if !is_multi && targets.len() == 1 {
            targets.first().map(|v| v.id.clone())
        } else {
            None
        };

        Ok(VaultIndexReport {
            project_id: project_id.to_string(),
            vault_id: single_vault_id,
            collection_alias: alias,
            active_collection,
            model_fingerprint: model_fp,
            model_switched: any_model_switched,
            files_indexed: total_files,
            chunks_upserted: total_chunks,
            vaults: summaries,
        })
    }

    /// Liste les vaults déclarés et leurs notes Markdown (filtrables par `vault_id` et `prefix`, anti-traversal).
    pub fn list_vault_notes(
        &self,
        project_id: &str,
        vault_id: Option<&str>,
        prefix: Option<&str>,
        limit: usize,
    ) -> Result<VaultListResult, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let cap = limit.clamp(1, 500);

        let clean_prefix = match prefix.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => Some(sanitize_relative_vault_prefix(p)?),
            None => None,
        };

        let all_vaults: Vec<VaultSummary> = pack
            .vaults
            .iter()
            .map(|v| VaultSummary {
                id: v.id.clone(),
                name: v.name.clone(),
                role: v.role.clone(),
                available: v.path.is_dir(),
            })
            .collect();

        let selected: Vec<&ResolvedVault> = match vault_id.map(str::trim).filter(|s| !s.is_empty())
        {
            Some(vid) => {
                let found = pack
                    .find_vault(vid)
                    .ok_or_else(|| MemoryError::VaultNotFound {
                        project_id: project_id.to_string(),
                        vault_id: vid.to_string(),
                    })?;
                vec![found]
            }
            None => pack.vaults.iter().collect(),
        };

        let mut notes = Vec::new();
        let mut total_notes = 0usize;
        let mut truncated = false;

        for vault in selected {
            if !vault.path.is_dir() {
                continue;
            }
            let files = discover_vault_markdown_files(&vault.path)?;
            for (rel, abs, size_bytes) in files {
                if let Some(ref pfx) = clean_prefix {
                    if !rel.starts_with(pfx.as_str()) {
                        continue;
                    }
                }
                total_notes += 1;
                if notes.len() < cap {
                    let title = extract_markdown_title(&abs, &rel);
                    notes.push(VaultNoteEntry {
                        vault_id: vault.id.clone(),
                        vault_name: vault.name.clone(),
                        role: vault.role.clone(),
                        path: rel,
                        title,
                        size_bytes,
                    });
                } else {
                    truncated = true;
                }
            }
        }

        Ok(VaultListResult {
            project_id: project_id.to_string(),
            vaults: all_vaults,
            notes,
            total_notes,
            truncated,
        })
    }

    /// Lit en toute sécurité une note Markdown d'un vault déclaré (anti-path-traversal + anti-symlink escape).
    pub fn read_vault_note(
        &self,
        project_id: &str,
        vault_id: Option<&str>,
        note_path: &str,
        max_bytes: Option<usize>,
    ) -> Result<VaultNoteContent, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let vault = match vault_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(vid) => pack
                .find_vault(vid)
                .ok_or_else(|| MemoryError::VaultNotFound {
                    project_id: project_id.to_string(),
                    vault_id: vid.to_string(),
                })?,
            None => pack
                .vaults
                .first()
                .ok_or_else(|| MemoryError::VaultDirNotConfigured(project_id.to_string()))?,
        };

        if !vault.path.is_dir() {
            return Err(MemoryError::MissingVaultDir(vault.path.clone()));
        }

        let clean_rel = sanitize_relative_note_path(note_path)?;
        let candidate = vault.path.join(&clean_rel);
        if !candidate.exists() {
            return Err(MemoryError::NoteNotFound(clean_rel));
        }

        // Confinement canonique : empêche tout symlink d'échapper hors du répertoire du vault.
        let canon_root = std::fs::canonicalize(&vault.path)?;
        let canon_target = std::fs::canonicalize(&candidate)?;
        if !canon_target.starts_with(&canon_root) || !canon_target.is_file() {
            return Err(MemoryError::InvalidVaultPath(note_path.to_string()));
        }

        let meta = std::fs::metadata(&canon_target)?;
        let size_bytes = meta.len();
        let cap_bytes = max_bytes
            .unwrap_or(MAX_VAULT_FILE_BYTES as usize)
            .clamp(256, MAX_VAULT_FILE_BYTES as usize);

        let raw_bytes = std::fs::read(&canon_target)?;
        let truncated = raw_bytes.len() > cap_bytes;
        let slice = if truncated {
            raw_bytes.get(..cap_bytes).unwrap_or(&raw_bytes)
        } else {
            &raw_bytes
        };
        let content = String::from_utf8_lossy(slice).into_owned();

        Ok(VaultNoteContent {
            project_id: project_id.to_string(),
            vault_id: vault.id.clone(),
            vault_name: vault.name.clone(),
            role: vault.role.clone(),
            path: clean_rel,
            size_bytes,
            truncated,
            content,
        })
    }

    /// Synchronise les vecteurs code si et seulement si `code_embeddings` est actif pour ce projet.
    /// Ne bloque jamais l'indexation AST SQLite (D007) : renvoie `(report, warning)`.
    pub async fn sync_code_vectors_if_enabled(
        &self,
        actor: &ActorContext,
        project_id: &str,
        repo_id: &str,
    ) -> (Option<CodeSyncReport>, Option<String>) {
        let Ok(pack) = self.require_pack(project_id) else {
            return (None, None);
        };
        if !pack.inference.code_embeddings.is_enabled() {
            return (None, None);
        }
        match self.sync_code_vectors(actor, project_id, repo_id).await {
            Ok(rep) => (Some(rep), None),
            Err(err) => (None, Some(err.to_string())),
        }
    }

    /// Synchronise les vecteurs des `code_symbols` SQLite vers Qdrant (profil `code_embeddings`)
    /// par lots paginés bornés (D015) avec bascule atomique d'alias si le modèle a changé (D006, D007).
    pub async fn sync_code_vectors(
        &self,
        actor: &ActorContext,
        project_id: &str,
        repo_id: &str,
    ) -> Result<CodeSyncReport, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let embedder = EmbeddingClient::from_profile(pack.inference.code_embeddings.clone())?;
        if !embedder.is_enabled() {
            return Err(MemoryError::Inference(InferenceError::Disabled));
        }

        let alias = qdrant_collection_alias(project_id, "code");
        let model_fp = embedder.model_fingerprint().to_string();
        let active_collection = format!("{alias}__{model_fp}");

        let cursor_key = format!("codevec:{repo_id}");
        let prev_cursor = self.read_cursor(project_id, &cursor_key)?;
        let model_switched = prev_cursor
            .as_ref()
            .is_some_and(|c| c.model_fingerprint != model_fp);

        let mut total_synced = 0usize;
        let mut last_id = 0_i64;
        let mut vector_size = pack.inference.code_embeddings.dimensions.unwrap_or(0);
        let mut collection_ensured = false;

        // Pagination bornée (max 40 pages x 500 = 20 000 symboles, empreinte RAM constante D015)
        for _ in 0..40 {
            let symbols =
                self.load_symbols_to_embed_page(project_id, repo_id, model_switched, last_id)?;
            if symbols.is_empty() {
                break;
            }
            if let Some(last) = symbols.last() {
                last_id = last.id;
            }

            let mut points = Vec::with_capacity(symbols.len());
            let mut id_pairs: Vec<(i64, String)> = Vec::with_capacity(symbols.len());

            for batch in symbols.chunks(EMBED_BATCH_SIZE) {
                let texts: Vec<String> = batch
                    .iter()
                    .map(|s| {
                        let doc = s.doc_comment.as_deref().unwrap_or("");
                        format!(
                            "[{} | {}] {} {} {}\n{}",
                            s.language,
                            s.file_path,
                            s.kind.as_str(),
                            s.qualified_name,
                            s.signature,
                            doc
                        )
                    })
                    .collect();
                let vectors = embedder.embed_batch(&texts).await?;
                for (sym, vec) in batch.iter().zip(vectors) {
                    if vector_size == 0 {
                        vector_size = vec.len();
                    }
                    let point_id = deterministic_point_uuid(
                        &alias,
                        &format!("{}:{}", sym.repo_id, sym.qualified_name),
                    );
                    id_pairs.push((sym.id, point_id.clone()));
                    points.push(QdrantPoint {
                        id: point_id,
                        vector: vec,
                        payload: json!({
                            "project_id": project_id,
                            "repo_id": sym.repo_id,
                            "language": sym.language,
                            "kind": sym.kind.as_str(),
                            "symbol_id": sym.id,
                            "name": sym.name,
                            "qualified_name": sym.qualified_name,
                            "path": sym.file_path,
                            "start_line": sym.start_line,
                        }),
                    });
                }
            }

            if vector_size > 0 && !points.is_empty() {
                if !collection_ensured {
                    self.qdrant
                        .ensure_collection(&active_collection, vector_size)
                        .await?;
                    collection_ensured = true;
                }
                self.qdrant
                    .upsert_points(&active_collection, &points)
                    .await?;
            }

            self.db.with_conn(|conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(StorageError::from)?;
                let mut stmt = tx
                    .prepare_cached(
                        "UPDATE code_symbols SET qdrant_point_id = ?1 WHERE id = ?2 AND project_id = ?3",
                    )
                    .map_err(StorageError::from)?;
                for (sym_id, point_id) in &id_pairs {
                    stmt.execute(params![point_id, sym_id, project_id])
                        .map_err(StorageError::from)?;
                }
                drop(stmt);
                tx.commit().map_err(StorageError::from)?;
                Ok::<_, MemoryError>(())
            })?;

            total_synced += id_pairs.len();
            if symbols.len() < 500 {
                break;
            }
        }

        if total_synced == 0 && !model_switched {
            return Ok(CodeSyncReport {
                project_id: project_id.to_string(),
                repo_id: repo_id.to_string(),
                collection_alias: alias,
                active_collection,
                model_fingerprint: model_fp,
                model_switched: false,
                symbols_synced: 0,
            });
        }

        if collection_ensured {
            self.qdrant
                .switch_alias_atomic(&alias, &active_collection)
                .await?;
        }

        self.record_cursor_and_audit(
            actor,
            &pack,
            CursorUpdate {
                source_id: &cursor_key,
                source_kind: "code",
                alias: &alias,
                active_collection: &active_collection,
                model_fp: &model_fp,
                last_fp: &format!("count:{total_synced}"),
                audit_action: "code_vectors_synced",
                details_json: &json!({
                    "repo_id": repo_id,
                    "symbols_synced": total_synced,
                    "model_switched": model_switched,
                })
                .to_string(),
            },
        )?;

        Ok(CodeSyncReport {
            project_id: project_id.to_string(),
            repo_id: repo_id.to_string(),
            collection_alias: alias,
            active_collection,
            model_fingerprint: model_fp,
            model_switched,
            symbols_synced: total_synced,
        })
    }

    /// Recherche sémantique dans les vecteurs Qdrant du graphe de code avec filtres `repo_id`,
    /// `language` et `path_prefix` (avec repli déterministe SQLite si embeddings `off`).
    pub async fn semantic_code_search(
        &self,
        project_id: &str,
        query: &str,
        filter: SymbolSearchFilter<'_>,
        limit: usize,
    ) -> Result<SemanticCodeSearchResult, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let cap = limit.clamp(1, 50);
        let norm_prefix = filter
            .path_prefix
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| p.replace('\\', "/").trim_start_matches('/').to_string());
        let norm_lang = filter
            .language
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let norm_repo = filter.repo_id.map(str::trim).filter(|s| !s.is_empty());

        if pack.inference.code_embeddings.is_enabled() {
            if let Ok(embedder) =
                EmbeddingClient::from_profile(pack.inference.code_embeddings.clone())
            {
                if let Ok(vecs) = embedder.embed_batch(&[query.to_string()]).await {
                    if let Some(first) = vecs.first() {
                        let mut must = vec![json!({
                            "key": "project_id",
                            "match": { "value": project_id }
                        })];
                        if let Some(repo) = norm_repo {
                            must.push(json!({
                                "key": "repo_id",
                                "match": { "value": repo }
                            }));
                        }
                        if let Some(ref lang) = norm_lang {
                            must.push(json!({
                                "key": "language",
                                "match": { "value": lang }
                            }));
                        }
                        let qdrant_filter = json!({ "must": must });
                        let alias = qdrant_collection_alias(project_id, "code");
                        let fetch_cap = (cap * 3).clamp(cap, 50);
                        if let Ok(raw_hits) = self
                            .qdrant
                            .search(&alias, first, fetch_cap, Some(qdrant_filter))
                            .await
                        {
                            let mut seen = BTreeSet::new();
                            let mut hits = Vec::new();
                            for hit in raw_hits {
                                let Some(qname) = hit
                                    .payload
                                    .get("qualified_name")
                                    .and_then(serde_json::Value::as_str)
                                else {
                                    continue;
                                };
                                let hit_repo = hit
                                    .payload
                                    .get("repo_id")
                                    .and_then(serde_json::Value::as_str)
                                    .or(norm_repo);
                                if let Ok(found) =
                                    self.codegraph.get_symbol(project_id, qname, hit_repo, 2)
                                {
                                    for sym in found {
                                        if let Some(repo) = norm_repo {
                                            if sym.repo_id != repo {
                                                continue;
                                            }
                                        }
                                        if let Some(ref lang) = norm_lang {
                                            if !sym.language.eq_ignore_ascii_case(lang) {
                                                continue;
                                            }
                                        }
                                        if let Some(ref pfx) = norm_prefix {
                                            if !sym.file_path.starts_with(pfx.as_str()) {
                                                continue;
                                            }
                                        }
                                        if seen.insert(sym.id) {
                                            hits.push(SemanticCodeHit {
                                                symbol: sym,
                                                score: hit.score,
                                            });
                                            if hits.len() >= cap {
                                                break;
                                            }
                                        }
                                    }
                                }
                                if hits.len() >= cap {
                                    break;
                                }
                            }
                            if !hits.is_empty() {
                                return Ok(SemanticCodeSearchResult {
                                    source: "qdrant_semantic",
                                    project_id: project_id.to_string(),
                                    query: query.to_string(),
                                    hits,
                                });
                            }
                        }
                    }
                }
            }
        }

        // Repli déterministe filtré sur le graphe AST SQLite
        let fallback_syms = self
            .codegraph
            .search_symbols_filtered(project_id, query, filter, cap)
            .unwrap_or_default();
        let hits = fallback_syms
            .into_iter()
            .map(|symbol| SemanticCodeHit { symbol, score: 1.0 })
            .collect();
        Ok(SemanticCodeSearchResult {
            source: "codegraph_sqlite_fallback",
            project_id: project_id.to_string(),
            query: query.to_string(),
            hits,
        })
    }

    /// Recherche hybride Qdrant (vault + code) + voisinage tests SQLite (`code_edges`).
    pub async fn hybrid_search(
        &self,
        project_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<HybridSearchResult, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let cap = limit.clamp(1, 20);

        let vault_hits = self.search_vault_hits(&pack, query, cap.min(6)).await;
        let mut code_symbols = self.search_code_hits(&pack, query, cap).await;
        let mut seen_sym_ids: BTreeSet<i64> = code_symbols.iter().map(|s| s.id).collect();

        // Complément déterministe SQLite si Qdrant n'a pas renvoyé de symboles code.
        if code_symbols.is_empty() {
            if let Ok(Some(slice)) = self.codegraph.build_context_slice(project_id, query, cap) {
                for sym in slice.symbols {
                    if seen_sym_ids.insert(sym.id) {
                        code_symbols.push(sym);
                    }
                }
            }
        }

        let related_tests = self.collect_related_tests(project_id, &code_symbols);
        let source = if !vault_hits.is_empty() || pack.inference.code_embeddings.is_enabled() {
            "hybrid_qdrant_sqlite"
        } else {
            "codegraph_sqlite"
        };

        Ok(HybridSearchResult {
            source,
            vault_hits,
            symbols: code_symbols,
            related_tests,
        })
    }

    async fn search_vault_hits(
        &self,
        pack: &LoadedPack,
        query: &str,
        limit: usize,
    ) -> Vec<VaultHit> {
        if !pack.inference.docs_embeddings.is_enabled() {
            return Vec::new();
        }
        let Ok(embedder) = EmbeddingClient::from_profile(pack.inference.docs_embeddings.clone())
        else {
            return Vec::new();
        };
        let Ok(vecs) = embedder.embed_batch(&[query.to_string()]).await else {
            return Vec::new();
        };
        let Some(first) = vecs.first() else {
            return Vec::new();
        };
        let alias = qdrant_collection_alias(&pack.project_id, "docs");
        let Ok(hits) = self.qdrant.search(&alias, first, limit, None).await else {
            return Vec::new();
        };
        hits.into_iter()
            .map(|hit| VaultHit {
                vault_id: hit
                    .payload
                    .get("vault_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("default")
                    .to_string(),
                path: hit
                    .payload
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                heading: hit
                    .payload
                    .get("heading")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                excerpt: hit
                    .payload
                    .get("excerpt")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                score: hit.score,
            })
            .collect()
    }

    async fn search_code_hits(
        &self,
        pack: &LoadedPack,
        query: &str,
        limit: usize,
    ) -> Vec<CodeSymbol> {
        if !pack.inference.code_embeddings.is_enabled() {
            return Vec::new();
        }
        let Ok(embedder) = EmbeddingClient::from_profile(pack.inference.code_embeddings.clone())
        else {
            return Vec::new();
        };
        let Ok(vecs) = embedder.embed_batch(&[query.to_string()]).await else {
            return Vec::new();
        };
        let Some(first) = vecs.first() else {
            return Vec::new();
        };
        let alias = qdrant_collection_alias(&pack.project_id, "code");
        let Ok(hits) = self.qdrant.search(&alias, first, limit, None).await else {
            return Vec::new();
        };

        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for hit in hits {
            let Some(qname) = hit
                .payload
                .get("qualified_name")
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            if let Ok(found) = self.codegraph.get_symbol(&pack.project_id, qname, None, 1) {
                for sym in found {
                    if seen.insert(sym.id) {
                        out.push(sym);
                    }
                }
            }
        }
        out
    }

    fn collect_related_tests(&self, project_id: &str, symbols: &[CodeSymbol]) -> Vec<CodeSymbol> {
        let mut related_tests = Vec::new();
        let mut seen_tests = BTreeSet::new();
        for sym in symbols {
            let Ok(rels) = self.codegraph.callers(project_id, &sym.name, 5) else {
                continue;
            };
            for rel in rels {
                if rel.edge_kind != EdgeKind::Tests {
                    continue;
                }
                if let Some(test_sym) = rel.symbol {
                    if seen_tests.insert(test_sym.id) && related_tests.len() < 6 {
                        related_tests.push(test_sym);
                    }
                }
            }
        }
        related_tests
    }

    /// Enrichit le paquet JSON *Just-In-Time* en hybride (Qdrant + SQLite) avec repli gracieux.
    pub async fn enrich_task_context(&self, packet: &mut TaskContextPacket) {
        let mut query = packet.task.title.clone();
        if let Some(next) = &packet.task.next_action {
            query.push(' ');
            query.push_str(next);
        }
        if let Ok(hybrid) = self.hybrid_search(&packet.project_id, &query, 6).await {
            if !hybrid.vault_hits.is_empty() || !hybrid.symbols.is_empty() {
                if let Ok(val) = serde_json::to_value(hybrid) {
                    packet.context_bundle = Some(val);
                    return;
                }
            }
        }
        self.codegraph.enrich_task_context(packet);
    }

    /// Récupère un échantillon borné de points avec vecteurs depuis Qdrant et calcule la projection
    /// PCA 2D en Rust pur (V1.3, D006, D015).
    pub async fn vector_map(
        &self,
        project_id: &str,
        query: &VectorMapQuery,
    ) -> Result<VectorMapResponse, MemoryError> {
        let pack = self.require_pack(project_id)?;
        let scope_norm = query.scope.trim().to_ascii_lowercase();
        let (is_code, alias_suffix, emb_profile) = match scope_norm.as_str() {
            "" | "code" => (true, "code", &pack.inference.code_embeddings),
            "docs" => (false, "docs", &pack.inference.docs_embeddings),
            other => {
                return Err(MemoryError::InvalidInput(format!(
                    "scope '{other}' invalide (attendu : 'code' ou 'docs')"
                )));
            }
        };

        let sample_limit = query.sample_limit.clamp(1, 1500);
        let alias = qdrant_collection_alias(project_id, alias_suffix);
        let active_collection = self
            .read_latest_collection(project_id, if is_code { "codevec:%" } else { "vault%" })?
            .unwrap_or_else(|| alias.clone());

        let model = if emb_profile.is_enabled() {
            emb_profile
                .model
                .clone()
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| emb_profile.preset.as_str().to_string())
        } else {
            "off".to_string()
        };

        let mut must = vec![json!({
            "key": "project_id",
            "match": { "value": project_id }
        })];
        if is_code {
            if let Some(repo) = query
                .repo_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                must.push(json!({
                    "key": "repo_id",
                    "match": { "value": repo }
                }));
            }
        } else if let Some(vault) = query
            .vault_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            must.push(json!({
                "key": "vault_id",
                "match": { "value": vault }
            }));
        }

        let scrolled = self
            .qdrant
            .scroll_with_vectors(&alias, sample_limit, Some(json!({ "must": must })))
            .await?;

        if scrolled.is_empty() {
            return Ok(VectorMapResponse {
                project_id: project_id.to_string(),
                scope: alias_suffix.to_string(),
                collection: active_collection,
                model,
                dimensions: emb_profile.dimensions.unwrap_or(0),
                sample_count: 0,
                explained_variance: [0.0, 0.0],
                groups: Vec::new(),
                points: Vec::new(),
            });
        }

        let expected_dim = scrolled.first().map_or(0, |p| p.vector.len());
        let valid_points: Vec<_> = scrolled
            .into_iter()
            .filter(|p| p.vector.len() == expected_dim && expected_dim > 0)
            .collect();

        let raw_vectors: Vec<Vec<f32>> = valid_points.iter().map(|p| p.vector.clone()).collect();
        let pca = project_pca_2d(&raw_vectors);

        // Enrichissement ciblé `start_line` uniquement pour les symbol_id absents du payload Qdrant (D015).
        let missing_symbol_ids: Vec<i64> = if is_code {
            valid_points
                .iter()
                .filter(|pt| {
                    pt.payload
                        .get("start_line")
                        .and_then(serde_json::Value::as_i64)
                        .is_none()
                })
                .filter_map(|pt| {
                    pt.payload
                        .get("symbol_id")
                        .and_then(serde_json::Value::as_i64)
                })
                .collect()
        } else {
            Vec::new()
        };
        let line_lookup = if !missing_symbol_ids.is_empty() {
            self.load_symbol_start_lines(project_id, &missing_symbol_ids)
                .unwrap_or_default()
        } else {
            HashMap::new()
        };

        let mut group_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut points = Vec::with_capacity(valid_points.len());

        for (pt, coord) in valid_points.into_iter().zip(pca.coords) {
            let p = &pt.payload;
            let file_path = p
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();

            let (label, group, repo_id, vault_id, language, kind, start_line) = if is_code {
                let repo = p
                    .get("repo_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("default")
                    .to_string();
                let qname = p
                    .get("qualified_name")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| p.get("name").and_then(serde_json::Value::as_str))
                    .unwrap_or(&file_path)
                    .to_string();
                let lang = p
                    .get("language")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                let sym_kind = p
                    .get("kind")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                let start_line = p
                    .get("start_line")
                    .and_then(serde_json::Value::as_i64)
                    .or_else(|| {
                        p.get("symbol_id")
                            .and_then(serde_json::Value::as_i64)
                            .and_then(|sid| line_lookup.get(&sid).copied())
                    });
                (
                    qname,
                    repo.clone(),
                    Some(repo),
                    None,
                    lang,
                    sym_kind,
                    start_line,
                )
            } else {
                let vault = p
                    .get("vault_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("default")
                    .to_string();
                let heading = p
                    .get("heading")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&file_path)
                    .to_string();
                let role = p
                    .get("vault_role")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
                    .or_else(|| Some("note".to_string()));
                (
                    heading,
                    vault.clone(),
                    None,
                    Some(vault),
                    Some("markdown".to_string()),
                    role,
                    None,
                )
            };

            *group_counts.entry(group.clone()).or_insert(0) += 1;
            points.push(VectorMapPoint {
                id: pt.id,
                x: coord[0],
                y: coord[1],
                label,
                group,
                repo_id,
                vault_id,
                file_path,
                language,
                kind,
                start_line,
            });
        }

        let mut groups: Vec<VectorMapGroup> = group_counts
            .into_iter()
            .map(|(id, count)| VectorMapGroup { id, count })
            .collect();
        groups.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.id.cmp(&b.id)));

        Ok(VectorMapResponse {
            project_id: project_id.to_string(),
            scope: alias_suffix.to_string(),
            collection: active_collection,
            model,
            dimensions: expected_dim,
            sample_count: points.len(),
            explained_variance: pca.explained_variance,
            groups,
            points,
        })
    }

    fn read_latest_collection(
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
            let col = stmt
                .query_row(params![project_id, source_like], |r| r.get::<_, String>(0))
                .optional()
                .map_err(StorageError::from)?;
            Ok(col.filter(|s| !s.is_empty()))
        })
    }

    fn load_symbol_start_lines(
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
                if let Some(line) = stmt
                    .query_row(params![project_id, sid], |r| r.get::<_, i64>(0))
                    .optional()
                    .map_err(StorageError::from)?
                {
                    map.insert(sid, line);
                }
            }
            Ok(map)
        })
    }

    fn require_pack(&self, project_id: &str) -> Result<Arc<LoadedPack>, MemoryError> {
        self.packs
            .get(project_id)
            .ok_or_else(|| MemoryError::ProjectNotFound(project_id.to_string()))
    }

    fn read_cursor(
        &self,
        project_id: &str,
        source_id: &str,
    ) -> Result<Option<IndexCursorRow>, MemoryError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT model_fingerprint, last_fingerprint
                     FROM index_cursors
                     WHERE project_id = ?1 AND source_id = ?2
                     LIMIT 1",
                )
                .map_err(StorageError::from)?;
            let row = stmt
                .query_row(params![project_id, source_id], |r| {
                    Ok(IndexCursorRow {
                        model_fingerprint: r.get(0)?,
                        last_fingerprint: r.get(1)?,
                    })
                })
                .optional()
                .map_err(StorageError::from)?;
            Ok(row)
        })
    }

    fn load_symbols_to_embed_page(
        &self,
        project_id: &str,
        repo_id: &str,
        force_all: bool,
        after_id: i64,
    ) -> Result<Vec<CodeSymbol>, MemoryError> {
        let sql = if force_all {
            "SELECT s.id, s.project_id, s.repo_id, f.path, f.language, s.kind,
                    s.name, s.qualified_name, s.signature, s.visibility,
                    s.start_line, s.end_line, s.doc_comment
             FROM code_symbols s
             JOIN code_files f ON f.id = s.file_id
             WHERE s.project_id = ?1 AND s.repo_id = ?2
               AND s.kind != 'module' AND s.id > ?3
             ORDER BY s.id ASC
             LIMIT 500"
        } else {
            "SELECT s.id, s.project_id, s.repo_id, f.path, f.language, s.kind,
                    s.name, s.qualified_name, s.signature, s.visibility,
                    s.start_line, s.end_line, s.doc_comment
             FROM code_symbols s
             JOIN code_files f ON f.id = s.file_id
             WHERE s.project_id = ?1 AND s.repo_id = ?2
               AND s.kind != 'module' AND s.qdrant_point_id IS NULL AND s.id > ?3
             ORDER BY s.id ASC
             LIMIT 500"
        };

        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare_cached(sql).map_err(StorageError::from)?;
            let rows = stmt
                .query_map(params![project_id, repo_id, after_id], |row| {
                    let kind_raw: String = row.get(5)?;
                    let kind = crate::codegraph::SymbolKind::from_str_slug(&kind_raw)
                        .unwrap_or(crate::codegraph::SymbolKind::Function);
                    Ok(CodeSymbol {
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
                    })
                })
                .map_err(StorageError::from)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(StorageError::from)?);
            }
            Ok(out)
        })
    }

    fn record_cursor_and_audit(
        &self,
        actor: &ActorContext,
        pack: &LoadedPack,
        upd: CursorUpdate<'_>,
    ) -> Result<(), MemoryError> {
        self.db.with_conn(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(StorageError::from)?;
            tx.execute(
                "INSERT INTO index_cursors
                    (project_id, source_id, source_kind, collection_alias, active_collection, model_fingerprint, last_fingerprint)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(project_id, source_id) DO UPDATE SET
                    collection_alias = excluded.collection_alias,
                    active_collection = excluded.active_collection,
                    model_fingerprint = excluded.model_fingerprint,
                    last_fingerprint = excluded.last_fingerprint,
                    indexed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
                params![
                    pack.project_id,
                    upd.source_id,
                    upd.source_kind,
                    upd.alias,
                    upd.active_collection,
                    upd.model_fp,
                    upd.last_fp,
                ],
            )
            .map_err(StorageError::from)?;

            insert_audit(
                &tx,
                &AuditEntry {
                    project_id: &pack.project_id,
                    entity_type: "index",
                    entity_id: upd.source_id,
                    action: upd.audit_action,
                    actor,
                    pack_sha256: Some(&pack.sha256),
                    details_json: upd.details_json,
                },
            )?;
            tx.commit().map_err(StorageError::from)?;
            Ok(())
        })
    }
}

struct IndexCursorRow {
    model_fingerprint: String,
    last_fingerprint: String,
}

struct CursorUpdate<'a> {
    source_id: &'a str,
    source_kind: &'a str,
    alias: &'a str,
    active_collection: &'a str,
    model_fp: &'a str,
    last_fp: &'a str,
    audit_action: &'a str,
    details_json: &'a str,
}

struct VaultChunk {
    rel_path: String,
    heading: String,
    chunk_idx: usize,
    body: String,
}

/// Parcourt un vault Obsidian en excluant strictement `90-Archives/` et `99-Pieces-jointes/` (D004).
fn discover_vault_markdown_files(root: &Path) -> Result<Vec<(String, PathBuf, u64)>, MemoryError> {
    let mut md_files = Vec::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let ft = entry.file_type()?;
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if !EXCLUDED_VAULT_DIRS
                    .iter()
                    .any(|ex| ex.eq_ignore_ascii_case(name_str.as_ref()))
                {
                    stack.push(path);
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let size = entry.metadata()?.len();
            if size > MAX_VAULT_FILE_BYTES {
                continue;
            }
            let is_md = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("md"));
            if is_md {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                md_files.push((rel, path, size));
            }
        }
    }

    md_files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(md_files)
}

fn collect_vault_chunks(root: &Path) -> Result<Vec<VaultChunk>, MemoryError> {
    let md_files = discover_vault_markdown_files(root)?;
    let mut chunks = Vec::new();
    for (rel_path, abs_path, _) in md_files {
        let Ok(content) = std::fs::read_to_string(&abs_path) else {
            continue;
        };
        split_markdown_sections(&rel_path, &content, &mut chunks);
    }
    Ok(chunks)
}

fn sanitize_relative_vault_prefix(raw: &str) -> Result<String, MemoryError> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.contains('\0') || normalized.starts_with('/') {
        return Err(MemoryError::InvalidVaultPath(raw.to_string()));
    }
    let mut parts = Vec::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                parts.push(s.into_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(MemoryError::InvalidVaultPath(raw.to_string()));
            }
        }
    }
    Ok(parts.join("/"))
}

fn sanitize_relative_note_path(raw: &str) -> Result<String, MemoryError> {
    let clean = sanitize_relative_vault_prefix(raw)?;
    if clean.is_empty() {
        return Err(MemoryError::InvalidVaultPath(raw.to_string()));
    }
    let is_md = Path::new(&clean)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md"));
    if !is_md {
        return Err(MemoryError::InvalidVaultPath(format!(
            "seules les notes Markdown (.md) sont lisibles : '{raw}'"
        )));
    }
    for segment in clean.split('/') {
        if matches!(segment, ".git" | ".obsidian" | ".trash") {
            return Err(MemoryError::InvalidVaultPath(raw.to_string()));
        }
    }
    Ok(clean)
}

fn extract_markdown_title(abs_path: &Path, fallback_rel: &str) -> String {
    if let Ok(file) = std::fs::File::open(abs_path) {
        use std::io::{BufRead, BufReader};
        let reader = BufReader::new(file);
        for line in reader.lines().take(25).map_while(Result::ok) {
            let trimmed = line.trim();
            if let Some(h1) = trimmed.strip_prefix("# ") {
                let t = h1.trim();
                if !t.is_empty() {
                    return t.to_string();
                }
            }
        }
    }
    Path::new(fallback_rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(fallback_rel)
        .to_string()
}

fn split_markdown_sections(rel_path: &str, content: &str, out: &mut Vec<VaultChunk>) {
    let mut current_heading = rel_path.to_string();
    let mut buf = String::new();
    let mut idx = 0usize;

    for line in content.lines() {
        if line.starts_with('#') {
            if !buf.trim().is_empty() {
                out.push(VaultChunk {
                    rel_path: rel_path.to_string(),
                    heading: current_heading.clone(),
                    chunk_idx: idx,
                    body: truncate_chars(buf.trim(), MAX_CHUNK_CHARS),
                });
                idx += 1;
                buf.clear();
            }
            current_heading = line.trim_start_matches('#').trim().to_string();
        } else {
            if buf.len() < MAX_CHUNK_CHARS {
                buf.push_str(line);
                buf.push('\n');
            }
        }
    }

    if !buf.trim().is_empty() {
        out.push(VaultChunk {
            rel_path: rel_path.to_string(),
            heading: current_heading,
            chunk_idx: idx,
            body: truncate_chars(buf.trim(), MAX_CHUNK_CHARS),
        });
    }
}

fn hash_vault_chunks(chunks: &[VaultChunk]) -> String {
    let mut hasher = Sha256::new();
    for c in chunks {
        hasher.update(c.rel_path.as_bytes());
        hasher.update(b"\0");
        hasher.update(c.heading.as_bytes());
        hasher.update(b"\0");
        hasher.update(c.body.as_bytes());
        hasher.update(b"\0");
    }
    hex::encode(hasher.finalize())
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}
