pub mod inference;
pub mod protocol;
pub mod repos;
pub mod rules;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub use inference::{InferenceSpec, ResolvedModelProfile};
pub use protocol::{GateDef, GateKind, ProtocolSpec};
pub use repos::{
    ForgeEndpointDef, MirrorDef, ReplicationTrigger, RepoCodegraphDef, RepoDef, ReposSpec,
};
pub use rules::{RuleDef, RuleLevel, RuleScope, RulesSpec};

#[derive(Debug, Error)]
pub enum PackError {
    #[error("répertoire de packs introuvable : {0}")]
    MissingDirectory(PathBuf),
    #[error("manifeste pack.yaml introuvable dans : {0}")]
    MissingManifest(PathBuf),
    #[error("aucun pack valide trouvé dans : {0}")]
    NoPacksFound(PathBuf),
    #[error("identifiant de projet dupliqué : {0}")]
    DuplicateProjectId(String),
    #[error("erreur de lecture du pack : {0}")]
    Io(#[from] std::io::Error),
    #[error("erreur YAML dans {path} : {source}")]
    Yaml {
        path: PathBuf,
        source: serde_yaml_ng::Error,
    },
    #[error("manifeste invalide : {0}")]
    InvalidManifest(String),
    #[error("protocole YAML invalide : {0}")]
    InvalidProtocol(String),
    #[error("règles YAML invalides : {0}")]
    InvalidRules(String),
    #[error("configuration d'inférence YAML invalide : {0}")]
    InvalidInference(String),
    #[error("catalogue repos.yaml invalide : {0}")]
    InvalidRepos(String),
}

/// Manifeste d'un pack déclaratif scopé par projet (D011).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackManifest {
    pub version: u32,
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Chemin optionnel du vault documentaire du projet (relatif au dossier pack ou sous `TRIMTAB_VAULT_ROOT`, défaut `/vault`).
    #[serde(default)]
    pub vault_dir: Option<String>,
    #[serde(default)]
    pub files: PackFiles,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackFiles {
    #[serde(default)]
    pub protocols: Option<String>,
    #[serde(default)]
    pub rules: Option<String>,
    #[serde(default)]
    pub inference: Option<String>,
    #[serde(default)]
    pub repos: Option<String>,
}

/// Pack d'un projet chargé et validé en mémoire avec empreinte SHA-256 et préfixe Qdrant (D011).
#[derive(Debug, Clone, Serialize)]
pub struct LoadedPack {
    pub project_id: String,
    pub qdrant_prefix: String,
    pub manifest: PackManifest,
    pub sha256: String,
    pub yaml_files: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault_dir: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<ProtocolSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<RulesSpec>,
    #[serde(default)]
    pub inference: InferenceSpec,
    #[serde(default)]
    pub repos: ReposSpec,
}

/// Registre multi-projets de packs déclaratifs chargés au démarrage (D011).
#[derive(Debug, Clone, Serialize)]
pub struct PackRegistry {
    pub projects: BTreeMap<String, LoadedPack>,
}

#[derive(Debug)]
struct PackStoreInner {
    registry: Arc<PackRegistry>,
    by_project: BTreeMap<String, Arc<LoadedPack>>,
}

impl PackStoreInner {
    fn from_registry(registry: Arc<PackRegistry>) -> Self {
        let by_project = registry
            .projects
            .iter()
            .map(|(k, v)| (k.clone(), Arc::new(v.clone())))
            .collect();
        Self {
            registry,
            by_project,
        }
    }
}

/// Conteneur partagé rechargeable à chaud (`RwLock`) avec lookup `Arc<LoadedPack>` sans copie (D011, D015).
#[derive(Debug, Clone)]
pub struct PackStore {
    inner: Arc<RwLock<PackStoreInner>>,
}

impl PackStore {
    pub fn new(registry: Arc<PackRegistry>) -> Self {
        Self {
            inner: Arc::new(RwLock::new(PackStoreInner::from_registry(registry))),
        }
    }

    /// Renvoie un instantané léger (`Arc::clone`) du registre complet.
    pub fn snapshot(&self) -> Arc<PackRegistry> {
        match self.inner.read() {
            Ok(guard) => Arc::clone(&guard.registry),
            Err(poisoned) => Arc::clone(&poisoned.into_inner().registry),
        }
    }

    /// Lookup O(log N) sans cloner le pack (`Arc<LoadedPack>`).
    pub fn get(&self, project_id: &str) -> Option<Arc<LoadedPack>> {
        match self.inner.read() {
            Ok(guard) => guard.by_project.get(project_id).map(Arc::clone),
            Err(poisoned) => poisoned
                .into_inner()
                .by_project
                .get(project_id)
                .map(Arc::clone),
        }
    }

    /// Remplace atomiquement le registre actif après validation complète sur disque.
    pub fn replace(&self, next: Arc<PackRegistry>) {
        let state = PackStoreInner::from_registry(next);
        match self.inner.write() {
            Ok(mut guard) => *guard = state,
            Err(poisoned) => *poisoned.into_inner() = state,
        }
    }
}

impl From<Arc<PackRegistry>> for PackStore {
    fn from(registry: Arc<PackRegistry>) -> Self {
        Self::new(registry)
    }
}

fn resolve_safe_pack_file(dir: &Path, rel: &str) -> Result<PathBuf, PackError> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return Err(PackError::InvalidManifest(
            "chemin de fichier de pack vide".to_string(),
        ));
    }
    let rel_path = Path::new(trimmed);
    for comp in rel_path.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(PackError::InvalidManifest(format!(
                    "chemin de fichier de pack interdit hors du dossier du pack : '{trimmed}'"
                )));
            }
        }
    }
    Ok(dir.join(rel_path))
}

/// Valide un champ `vault_dir` de `pack.yaml` contre tout path-traversal (`..`, nul, chemins absolus hors racine autorisée).
/// - Chemin relatif (ex. `vault`, `docs/vault`) : résolu strictement sous le dossier du pack.
/// - Chemin absolu (ex. `/vault`, `/vault/mon-projet`) : autorisé uniquement sous `TRIMTAB_VAULT_ROOT` (défaut `/vault`).
pub fn resolve_safe_vault_dir(pack_dir: &Path, raw: &str) -> Result<PathBuf, PackError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(PackError::InvalidManifest(
            "chemin vault_dir vide ou invalide".to_string(),
        ));
    }
    let candidate = Path::new(trimmed);
    for comp in candidate.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(PackError::InvalidManifest(format!(
                "path-traversal interdit dans vault_dir : '{trimmed}'"
            )));
        }
    }

    if candidate.is_absolute() {
        let allowed_root_str = std::env::var("TRIMTAB_VAULT_ROOT")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/vault".to_string());
        let allowed_root = Path::new(&allowed_root_str);
        if !candidate.starts_with(allowed_root) {
            return Err(PackError::InvalidManifest(format!(
                "chemin absolu vault_dir interdit hors de '{}' : '{trimmed}'",
                allowed_root.display()
            )));
        }
        return Ok(candidate.to_path_buf());
    }

    resolve_safe_pack_file(pack_dir, trimmed)
}

/// Calcule le préfixe de collections Qdrant isolé par projet (D011).
pub fn qdrant_prefix_for_project(project_id: &str) -> String {
    let sanitized: String = project_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("trimtab_{sanitized}")
}

/// Construit le nom d'alias Qdrant scopé par projet (ex. `trimtab_default_code`).
pub fn qdrant_collection_alias(project_id: &str, kind: &str) -> String {
    format!("{}_{}", qdrant_prefix_for_project(project_id), kind)
}

impl LoadedPack {
    pub fn load_from_dir(dir: &Path) -> Result<Self, PackError> {
        if !dir.is_dir() {
            return Err(PackError::MissingDirectory(dir.to_path_buf()));
        }

        let manifest_path = dir.join("pack.yaml");
        if !manifest_path.is_file() {
            return Err(PackError::MissingManifest(dir.to_path_buf()));
        }

        let raw_manifest = std::fs::read_to_string(&manifest_path)?;
        let manifest: PackManifest =
            serde_yaml_ng::from_str(&raw_manifest).map_err(|source| PackError::Yaml {
                path: manifest_path.clone(),
                source,
            })?;

        if manifest.version != 1 {
            return Err(PackError::InvalidManifest(format!(
                "version non supportée : {} (attendu : 1)",
                manifest.version
            )));
        }
        if manifest.id.trim().is_empty() {
            return Err(PackError::InvalidManifest(
                "le champ 'id' ne peut pas être vide".to_string(),
            ));
        }

        let fallback_project = dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&manifest.id)
            .to_string();
        let project_id = manifest
            .project_id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_project);
        let qdrant_prefix = qdrant_prefix_for_project(&project_id);

        let vault_dir = match manifest
            .vault_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => Some(resolve_safe_vault_dir(dir, raw)?),
            None => None,
        };

        let protocol = match &manifest.files.protocols {
            Some(rel) => Some(ProtocolSpec::load_from_file(&resolve_safe_pack_file(
                dir, rel,
            )?)?),
            None => None,
        };
        let rules = match &manifest.files.rules {
            Some(rel) => Some(RulesSpec::load_from_file(&resolve_safe_pack_file(
                dir, rel,
            )?)?),
            None => None,
        };
        let inference = match &manifest.files.inference {
            Some(rel) => InferenceSpec::load_from_file(&resolve_safe_pack_file(dir, rel)?)?,
            None => InferenceSpec::default(),
        };
        let repos = match &manifest.files.repos {
            Some(rel) => ReposSpec::load_from_file(&resolve_safe_pack_file(dir, rel)?)?,
            None => ReposSpec::default(),
        };

        let mut yaml_entries: Vec<(String, Vec<u8>)> = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if matches!(ext, "yaml" | "yml") {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let bytes = std::fs::read(&path)?;
                    let _: serde_yaml_ng::Value =
                        serde_yaml_ng::from_slice(&bytes).map_err(|source| PackError::Yaml {
                            path: path.clone(),
                            source,
                        })?;
                    yaml_entries.push((name, bytes));
                }
            }
        }
        yaml_entries.sort_by(|a, b| a.0.cmp(&b.0));

        let mut hasher = Sha256::new();
        let mut yaml_files = Vec::with_capacity(yaml_entries.len());
        for (name, bytes) in &yaml_entries {
            hasher.update(name.as_bytes());
            hasher.update(b"\0");
            hasher.update(bytes);
            hasher.update(b"\0");
            yaml_files.push(name.clone());
        }

        Ok(Self {
            project_id,
            qdrant_prefix,
            manifest,
            sha256: hex::encode(hasher.finalize()),
            yaml_files,
            vault_dir,
            protocol,
            rules,
            inference,
            repos,
        })
    }
}

impl PackRegistry {
    /// Charge soit un pack unique (`dir/pack.yaml`), soit un répertoire multi-projets
    /// contenant des sous-dossiers `<projet>/pack.yaml` (D011).
    pub fn load_from_path(root: &Path) -> Result<Self, PackError> {
        if !root.is_dir() {
            return Err(PackError::MissingDirectory(root.to_path_buf()));
        }

        let mut projects = BTreeMap::new();
        if root.join("pack.yaml").is_file() {
            let pack = LoadedPack::load_from_dir(root)?;
            projects.insert(pack.project_id.clone(), pack);
            return Ok(Self { projects });
        }

        let mut subdirs: Vec<PathBuf> = Vec::new();
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() && path.join("pack.yaml").is_file() {
                subdirs.push(path);
            }
        }
        subdirs.sort();

        for subdir in subdirs {
            let pack = LoadedPack::load_from_dir(&subdir)?;
            if projects.contains_key(&pack.project_id) {
                return Err(PackError::DuplicateProjectId(pack.project_id));
            }
            projects.insert(pack.project_id.clone(), pack);
        }

        if projects.is_empty() {
            return Err(PackError::NoPacksFound(root.to_path_buf()));
        }

        Ok(Self { projects })
    }

    pub fn get(&self, project_id: &str) -> Option<&LoadedPack> {
        self.projects.get(project_id)
    }

    pub fn len(&self) -> usize {
        self.projects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.projects.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::{qdrant_collection_alias, qdrant_prefix_for_project};

    #[test]
    fn builds_isolated_qdrant_prefixes() {
        assert_eq!(
            qdrant_prefix_for_project("Mon-Projet"),
            "trimtab_mon_projet"
        );
        assert_eq!(
            qdrant_collection_alias("Mon-Projet", "code"),
            "trimtab_mon_projet_code"
        );
    }
}
