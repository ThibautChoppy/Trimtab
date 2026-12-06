use std::net::SocketAddr;
use std::path::PathBuf;

use crate::security::OidcConfig;

/// Configuration d'exécution du moteur Trimtab.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub bind: SocketAddr,
    pub db_path: PathBuf,
    pub packs_dir: PathBuf,
    pub work_dir: PathBuf,
    pub qdrant_url: String,
    pub llm_mode: String,
    pub oidc: OidcConfig,
}

impl AppConfig {
    /// Indique si la feature optionnelle `onnx-embed` a été compilée (hors image par défaut, D014).
    pub fn onnx_feature_enabled() -> bool {
        cfg!(feature = "onnx-embed")
    }

    /// Répertoire persistant inscriptible pour les packs créés/édités depuis l'UI Web (ex. `/data/packs`).
    /// Ne collisionne jamais avec `self.packs_dir` (`/config/packs:ro`).
    pub fn data_packs_dir(&self) -> PathBuf {
        if let Ok(raw) = std::env::var("TRIMTAB_DATA_PACKS_DIR") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        let base = self
            .db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let candidate = base.join("packs");
        if candidate == self.packs_dir {
            base.join("data-packs")
        } else {
            candidate
        }
    }
}
