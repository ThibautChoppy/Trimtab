pub mod chat;
pub mod embeddings;
pub mod lifecycle;
#[cfg(feature = "onnx-embed")]
pub mod onnx;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use chat::{ChatClient, ChatProvider, ChatRequest, ChatResponse, ChatUsage};
pub use embeddings::{EmbeddingClient, EmbeddingProvider};
pub use lifecycle::{
    detect_local_server, discover_models_for_profile, discover_server_models, ensure_model_loaded,
    ensure_model_loaded_with_options, lmstudio_api_v1_base, ollama_api_base, DiscoveredModel,
    EnsureModelReport, LoadedModelInstance, LocalServerKind, ServerModelsDiscovery,
};

/// Rôles d'inférence découplés et configurables indépendamment (D006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InferenceRole {
    CodeEmbeddings,
    DocsEmbeddings,
    CodeSummarizer,
    Advisor,
}

impl InferenceRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CodeEmbeddings => "code_embeddings",
            Self::DocsEmbeddings => "docs_embeddings",
            Self::CodeSummarizer => "code_summarizer",
            Self::Advisor => "advisor",
        }
    }

    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "code_embeddings" => Some(Self::CodeEmbeddings),
            "docs_embeddings" => Some(Self::DocsEmbeddings),
            "code_summarizer" => Some(Self::CodeSummarizer),
            "advisor" => Some(Self::Advisor),
            _ => None,
        }
    }
}

/// Protocoles d'inférence communautaires supportés (local, cloud ou intégré, D006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InferenceProtocol {
    OpenaiCompat,
    OpenaiResponses,
    Ollama,
    Anthropic,
    Gemini,
    AzureOpenai,
    Cohere,
    Huggingface,
    OnnxEmbedded,
    Off,
}

impl InferenceProtocol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenaiCompat => "openai_compat",
            Self::OpenaiResponses => "openai_responses",
            Self::Ollama => "ollama",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::AzureOpenai => "azure_openai",
            Self::Cohere => "cohere",
            Self::Huggingface => "huggingface",
            Self::OnnxEmbedded => "onnx_embedded",
            Self::Off => "off",
        }
    }

    /// Adaptateurs livrés en priorité dans la première vague (D014).
    pub const fn is_priority_v1(self) -> bool {
        matches!(self, Self::OpenaiCompat | Self::Ollama | Self::Off)
    }
}

#[derive(Debug, Error)]
pub enum InferenceError {
    #[error("le fournisseur d'inférence est désactivé (mode off)")]
    Disabled,
    #[error("protocole {0:?} non encore branché dans cette vague (priorité V1 : openai_compat + ollama, D014)")]
    UnsupportedProtocol(InferenceProtocol),
    #[error(
        "feature Cargo `onnx-embed` non activée dans ce binaire (hors image par défaut, D014)"
    )]
    OnnxFeatureDisabled,
    #[error("configuration d'inférence incomplète : {0}")]
    InvalidConfig(String),
    #[error("erreur de secret : {0}")]
    Secret(#[from] crate::security::SecretError),
    #[error("erreur HTTP vers le fournisseur d'inférence : {0}")]
    Http(#[from] reqwest::Error),
    #[error("réponse HTTP {status} du fournisseur d'inférence : {body}")]
    RemoteStatus { status: u16, body: String },
    #[error("réponse d'embeddings invalide : {0}")]
    InvalidResponse(String),
    #[error("modèle '{model}' introuvable sur le serveur local ({endpoint}) ; modèles disponibles : {available}")]
    ModelNotInstalled {
        model: String,
        endpoint: String,
        available: String,
    },
    #[error("gestion automatique du cycle de vie non supportée pour ce profil : {0}")]
    LifecycleUnsupported(String),
}

#[cfg(test)]
mod tests {
    use super::{InferenceProtocol, InferenceRole};

    #[test]
    fn inference_enums_roundtrip_and_priority() {
        let p: InferenceProtocol = serde_json::from_str("\"openai_compat\"").expect("de");
        assert_eq!(p, InferenceProtocol::OpenaiCompat);
        assert!(p.is_priority_v1());
        assert!(InferenceProtocol::Ollama.is_priority_v1());
        assert!(!InferenceProtocol::Anthropic.is_priority_v1());

        let r: InferenceRole = serde_json::from_str("\"code_embeddings\"").expect("de");
        assert_eq!(r, InferenceRole::CodeEmbeddings);
    }
}
