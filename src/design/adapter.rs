//! Trait découplé `DesignAdapter: Send + Sync` et DTOs normalisés (modèle `ForgeAdapter`, D016).

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::design::DesignError;
use crate::pack::{DesignProviderKind, DesignSpec};

/// Future typé sans macro externe (cohérent avec `inference::embeddings::BoxFuture`, D015).
pub type DesignBoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// État opérationnel du moteur de design pour un projet (mode dégradé propre).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignBackendState {
    Disabled,
    Unreachable,
    Live,
    Headless,
}

impl DesignBackendState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Unreachable => "unreachable",
            Self::Live => "live",
            Self::Headless => "headless",
        }
    }
}

/// Transport effectivement utilisé pour exécuter un appel design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignTransport {
    None,
    LiveHttp,
    HeadlessStdio,
    Cli,
}

impl DesignTransport {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::LiveHttp => "live_http",
            Self::HeadlessStdio => "headless_stdio",
            Self::Cli => "cli",
        }
    }
}

/// Résultat d'une sonde de disponibilité du backend design.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesignProbeResult {
    pub state: DesignBackendState,
    pub transport: DesignTransport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct InspectRequest {
    pub file_path: Option<PathBuf>,
    pub page_id: Option<String>,
    pub node_ids: Vec<String>,
    pub depth: Option<i64>,
    pub include_variables: bool,
}

#[derive(Debug, Clone)]
pub struct ScreenshotRequest {
    pub file_path: Option<PathBuf>,
    pub node_id: String,
    pub format: String,
    pub scale: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenshotOutput {
    pub transport: DesignTransport,
    pub node_id: String,
    pub format: String,
    pub mime_type: String,
    pub image_base64: String,
    pub raw: Value,
}

#[derive(Debug, Clone)]
pub struct ApplyRequest {
    pub file_path: Option<PathBuf>,
    pub page_id: Option<String>,
    pub operations: Option<String>,
    pub script: Option<String>,
    pub nodes_json: Option<String>,
    pub finalize: bool,
    pub root_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct LintRequest {
    pub file_path: Option<PathBuf>,
    pub node_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ExportCodeRequest {
    pub file_path: Option<PathBuf>,
    pub framework: String,
    pub node_ids: Vec<String>,
    pub page_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImportFigmaRequest {
    pub fig_path: PathBuf,
    pub output_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct RawCallRequest {
    pub tool: String,
    pub arguments: Value,
    pub file_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesignToolOutput {
    pub transport: DesignTransport,
    pub data: Value,
}

/// Trait générique pour tout moteur de design vectoriel pilotable par Trimtab (D016).
pub trait DesignAdapter: Send + Sync {
    fn provider(&self) -> DesignProviderKind;

    /// Sonde l'état courant du backend (`disabled`, `live`, `headless`, `unreachable`) sans lancer de processus persistant.
    fn probe<'a>(&'a self, spec: &'a DesignSpec) -> DesignBoxFuture<'a, DesignProbeResult>;

    /// Inspecte l'état du document, ses pages, ses nœuds et ses variables/tokens.
    fn inspect<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a InspectRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>>;

    /// Produit un rendu visuel (PNG/JPEG/WebP/PDF) d'une page ou d'un nœud ciblé.
    fn screenshot<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a ScreenshotRequest,
    ) -> DesignBoxFuture<'a, Result<ScreenshotOutput, DesignError>>;

    /// Applique un lot transactionnel d'opérations design (`batch_design` + option `finalize_design`).
    fn apply<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a ApplyRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>>;

    /// Exécute le linter design (`lint_document`).
    fn lint<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a LintRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>>;

    /// Exporte un écran/composant vers une stack cible (`codegen_export`).
    fn export_code<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a ExportCodeRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>>;

    /// Convertit un fichier `.fig` local en `.op` Git-friendly (`op import:figma`).
    fn import_figma<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a ImportFigmaRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>>;

    /// Appelle un outil MCP brut préalablement autorisé par la politique allowlist/denylist.
    fn call_raw<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a RawCallRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>>;
}
