//! Trait `EmbeddingProvider` et adaptateurs prioritaires V1 (`openai_compat`, `ollama`, `off`).

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;
use serde_json::json;

use crate::inference::{InferenceError, InferenceProtocol};
use crate::pack::inference::ResolvedModelProfile;
use crate::security::resolve_secret;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Trait générique complet d'embeddings (D006, D014).
pub trait EmbeddingProvider: Send + Sync {
    fn protocol(&self) -> InferenceProtocol;
    fn model_name(&self) -> &str;
    fn model_fingerprint(&self) -> &str;
    fn embed_batch<'a>(
        &'a self,
        texts: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<Vec<f32>>, InferenceError>>;
}

/// Client concret léger dispatchant vers l'adaptateur actif.
#[derive(Debug, Clone)]
pub struct EmbeddingClient {
    http: Client,
    profile: ResolvedModelProfile,
    fingerprint: String,
}

impl EmbeddingClient {
    pub fn from_profile(profile: ResolvedModelProfile) -> Result<Self, InferenceError> {
        let http = Client::builder()
            .timeout(Duration::from_millis(profile.timeout_ms))
            .build()?;
        let fingerprint = profile.model_fingerprint();
        Ok(Self {
            http,
            profile,
            fingerprint,
        })
    }

    pub fn is_enabled(&self) -> bool {
        self.profile.is_enabled()
    }

    async fn embed_openai_compat(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, InferenceError> {
        let base_url = self
            .profile
            .base_url
            .as_deref()
            .ok_or_else(|| InferenceError::InvalidConfig("base_url manquant".to_string()))?;
        let model = self
            .profile
            .model
            .as_deref()
            .ok_or_else(|| InferenceError::InvalidConfig("model manquant".to_string()))?;

        let url = format!("{}/embeddings", base_url.trim_end_matches('/'));
        let mut req = self.http.post(&url).json(&json!({
            "model": model,
            "input": texts,
        }));

        if let Some(env_name) = self.profile.api_key_env.as_deref() {
            if let Some(token) = resolve_secret(env_name)? {
                req = req.bearer_auth(token);
            }
        }

        let resp = req.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let short: String = body.chars().take(240).collect();
            return Err(InferenceError::RemoteStatus {
                status: status.as_u16(),
                body: short,
            });
        }

        let parsed: OpenAiEmbedResponse = resp.json().await?;
        let mut items = parsed.data;
        items.sort_by_key(|d| d.index);
        if items.len() != texts.len() {
            return Err(InferenceError::InvalidResponse(format!(
                "nombre de vecteurs inattendu : {} reçu(s) pour {} texte(s)",
                items.len(),
                texts.len()
            )));
        }
        Ok(items.into_iter().map(|d| d.embedding).collect())
    }

    async fn embed_ollama(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, InferenceError> {
        let base_url = self
            .profile
            .base_url
            .as_deref()
            .ok_or_else(|| InferenceError::InvalidConfig("base_url manquant".to_string()))?;
        let model = self
            .profile
            .model
            .as_deref()
            .ok_or_else(|| InferenceError::InvalidConfig("model manquant".to_string()))?;

        let url = format!("{}/api/embed", base_url.trim_end_matches('/'));
        let resp = self
            .http
            .post(&url)
            .json(&json!({
                "model": model,
                "input": texts,
            }))
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let short: String = body.chars().take(240).collect();
            return Err(InferenceError::RemoteStatus {
                status: status.as_u16(),
                body: short,
            });
        }

        let parsed: OllamaEmbedResponse = resp.json().await?;
        if parsed.embeddings.len() != texts.len() {
            return Err(InferenceError::InvalidResponse(format!(
                "nombre de vecteurs Ollama inattendu : {} reçu(s) pour {} texte(s)",
                parsed.embeddings.len(),
                texts.len()
            )));
        }
        Ok(parsed.embeddings)
    }
}

impl EmbeddingProvider for EmbeddingClient {
    fn protocol(&self) -> InferenceProtocol {
        self.profile.protocol
    }

    fn model_name(&self) -> &str {
        self.profile.model.as_deref().unwrap_or("off")
    }

    fn model_fingerprint(&self) -> &str {
        &self.fingerprint
    }

    fn embed_batch<'a>(
        &'a self,
        texts: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<Vec<f32>>, InferenceError>> {
        Box::pin(async move {
            if texts.is_empty() {
                return Ok(Vec::new());
            }
            match self.profile.protocol {
                InferenceProtocol::Off => Err(InferenceError::Disabled),
                InferenceProtocol::OpenaiCompat => self.embed_openai_compat(texts).await,
                InferenceProtocol::Ollama => self.embed_ollama(texts).await,
                InferenceProtocol::OnnxEmbedded => Err(InferenceError::OnnxFeatureDisabled),
                other => Err(InferenceError::UnsupportedProtocol(other)),
            }
        })
    }
}

#[derive(Debug, Deserialize)]
struct OpenAiEmbedResponse {
    data: Vec<OpenAiEmbedItem>,
}

#[derive(Debug, Deserialize)]
struct OpenAiEmbedItem {
    #[serde(default)]
    index: usize,
    embedding: Vec<f32>,
}

#[derive(Debug, Deserialize)]
struct OllamaEmbedResponse {
    embeddings: Vec<Vec<f32>>,
}
