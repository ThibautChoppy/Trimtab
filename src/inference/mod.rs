use serde::{Deserialize, Serialize};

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
    /// Adaptateurs livrés en priorité dans la première vague (D014).
    pub fn is_priority_v1(self) -> bool {
        matches!(self, Self::OpenaiCompat | Self::Ollama | Self::Off)
    }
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
