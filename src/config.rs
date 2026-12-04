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
}
