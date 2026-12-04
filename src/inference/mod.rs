pub mod chat;
pub mod embeddings;
#[cfg(feature = "onnx-embed")]
pub mod onnx;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use chat::{ChatClient, ChatProvider, ChatRequest, ChatResponse, ChatUsage};
pub use embeddings::{EmbeddingClient, EmbeddingProvider};

/// Rôles d'inférence découplés et configurables indépendamment (D006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InferenceRole {
    CodeEmbeddings,
    DocsEmbeddings,
    CodeSummarizer,
    Advisor,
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
