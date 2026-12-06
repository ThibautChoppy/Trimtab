//! Trait `ChatProvider` et adaptateurs communautaires D006
//! (`openai_compat`, `openai_responses`, `ollama`, `anthropic`, `gemini`,
//! `azure_openai`, `cohere`, `huggingface`, `off`) — zéro nouvelle crate (D015).

use std::time::{Duration, Instant};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::inference::embeddings::BoxFuture;
use crate::inference::{InferenceError, InferenceProtocol};
use crate::pack::inference::ResolvedModelProfile;
use crate::security::resolve_secret;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatRequest {
    pub system_prompt: String,
    pub user_prompt: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatUsage {
    pub latency_ms: u64,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatResponse {
    pub protocol: InferenceProtocol,
    pub model: String,
    pub content: String,
    pub usage: ChatUsage,
}

/// Trait générique complet d'inférence chat/raisonnement (D006, D014).
pub trait ChatProvider: Send + Sync {
    fn protocol(&self) -> InferenceProtocol;
    fn model_name(&self) -> &str;
    fn is_enabled(&self) -> bool;
    fn complete<'a>(
        &'a self,
        request: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, InferenceError>>;
}

/// Client concret multi-providers léger basé sur `reqwest`.
#[derive(Debug, Clone)]
pub struct ChatClient {
    http: Client,
    profile: ResolvedModelProfile,
}

impl ChatClient {
    pub fn from_profile(profile: ResolvedModelProfile) -> Result<Self, InferenceError> {
        let http = Client::builder()
            .timeout(Duration::from_millis(profile.timeout_ms))
            .build()?;
        Ok(Self { http, profile })
    }

    async fn call_openai_compat(
        &self,
        req: &ChatRequest,
        url: String,
        use_azure_header: bool,
    ) -> Result<(String, Option<u64>, Option<u64>), InferenceError> {
        let model = self.require_model()?;
        let mut body = json!({
            "model": model,
            "messages": [
                { "role": "system", "content": req.system_prompt },
                { "role": "user", "content": req.user_prompt }
            ]
        });
        if let Some(obj) = body.as_object_mut() {
            if let Some(temp) = self.profile.temperature {
                obj.insert("temperature".to_string(), json!(temp));
            }
            if let Some(max_tok) = self.profile.max_tokens {
                obj.insert("max_tokens".to_string(), json!(max_tok));
            }
        }

        let mut builder = self.http.post(&url).json(&body);
        if let Some(token) = self.resolve_api_key()? {
            builder = if use_azure_header {
                builder.header("api-key", token)
            } else {
                builder.bearer_auth(token)
            };
        }

        let json_val = send_json_checked(builder).await?;
        let content = json_val
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                InferenceError::InvalidResponse("choices[0].message.content manquant".to_string())
            })?
            .to_string();

        let prompt_tok = json_val
            .get("usage")
            .and_then(|u| u.get("prompt_tokens"))
            .and_then(Value::as_u64);
        let comp_tok = json_val
            .get("usage")
            .and_then(|u| u.get("completion_tokens"))
            .and_then(Value::as_u64);
        Ok((content, prompt_tok, comp_tok))
    }

    async fn call_openai_responses(
        &self,
        req: &ChatRequest,
    ) -> Result<(String, Option<u64>, Option<u64>), InferenceError> {
        let base = self.require_base_url()?;
        let model = self.require_model()?;
        let url = format!("{}/responses", base.trim_end_matches('/'));
        let mut body = json!({
            "model": model,
            "instructions": req.system_prompt,
            "input": req.user_prompt
        });
        if let Some(obj) = body.as_object_mut() {
            if let Some(max_tok) = self.profile.max_tokens {
                obj.insert("max_output_tokens".to_string(), json!(max_tok));
            }
        }

        let mut builder = self.http.post(&url).json(&body);
        if let Some(token) = self.resolve_api_key()? {
            builder = builder.bearer_auth(token);
        }

        let json_val = send_json_checked(builder).await?;
        let content = json_val
            .get("output_text")
            .and_then(Value::as_str)
            .or_else(|| {
                json_val
                    .get("output")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(|o| o.get("content"))
                    .and_then(Value::as_array)
                    .and_then(|c| c.first())
                    .and_then(|item| item.get("text"))
                    .and_then(Value::as_str)
            })
            .ok_or_else(|| {
                InferenceError::InvalidResponse(
                    "output_text manquant (openai_responses)".to_string(),
                )
            })?
            .to_string();

        let prompt_tok = json_val
            .get("usage")
            .and_then(|u| u.get("input_tokens"))
            .and_then(Value::as_u64);
        let comp_tok = json_val
            .get("usage")
            .and_then(|u| u.get("output_tokens"))
            .and_then(Value::as_u64);
        Ok((content, prompt_tok, comp_tok))
    }

    async fn call_ollama(
        &self,
        req: &ChatRequest,
    ) -> Result<(String, Option<u64>, Option<u64>), InferenceError> {
        let base = self.require_base_url()?;
        let model = self.require_model()?;
        let url = format!("{}/api/chat", base.trim_end_matches('/'));
        let body = json!({
            "model": model,
            "stream": false,
            "messages": [
                { "role": "system", "content": req.system_prompt },
                { "role": "user", "content": req.user_prompt }
            ],
            "options": {
                "temperature": self.profile.temperature.unwrap_or(0.1)
            }
        });

        let json_val = send_json_checked(self.http.post(&url).json(&body)).await?;
        let content = json_val
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                InferenceError::InvalidResponse("message.content manquant (ollama)".to_string())
            })?
            .to_string();
        let prompt_tok = json_val.get("prompt_eval_count").and_then(Value::as_u64);
        let comp_tok = json_val.get("eval_count").and_then(Value::as_u64);
        Ok((content, prompt_tok, comp_tok))
    }

    async fn call_anthropic(
        &self,
        req: &ChatRequest,
    ) -> Result<(String, Option<u64>, Option<u64>), InferenceError> {
        let base = self.require_base_url()?;
        let model = self.require_model()?;
        let url = format!("{}/v1/messages", base.trim_end_matches('/'));
        let body = json!({
            "model": model,
            "max_tokens": self.profile.max_tokens.unwrap_or(1024),
            "temperature": self.profile.temperature.unwrap_or(0.1),
            "system": req.system_prompt,
            "messages": [
                { "role": "user", "content": req.user_prompt }
            ]
        });

        let mut builder = self
            .http
            .post(&url)
            .header("anthropic-version", "2023-06-01")
            .json(&body);
        if let Some(token) = self.resolve_api_key()? {
            builder = builder.header("x-api-key", token);
        }

        let json_val = send_json_checked(builder).await?;
        let content = json_val
            .get("content")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|b| b.get("text"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                InferenceError::InvalidResponse("content[0].text manquant (anthropic)".to_string())
            })?
            .to_string();
        let prompt_tok = json_val
            .get("usage")
            .and_then(|u| u.get("input_tokens"))
            .and_then(Value::as_u64);
        let comp_tok = json_val
            .get("usage")
            .and_then(|u| u.get("output_tokens"))
            .and_then(Value::as_u64);
        Ok((content, prompt_tok, comp_tok))
    }

    async fn call_gemini(
        &self,
        req: &ChatRequest,
    ) -> Result<(String, Option<u64>, Option<u64>), InferenceError> {
        let base = self.require_base_url()?;
        let model = self.require_model()?;
        let url = format!(
            "{}/models/{}:generateContent",
            base.trim_end_matches('/'),
            model
        );
        let body = json!({
            "systemInstruction": {
                "parts": [{ "text": req.system_prompt }]
            },
            "contents": [{
                "role": "user",
                "parts": [{ "text": req.user_prompt }]
            }],
            "generationConfig": {
                "temperature": self.profile.temperature.unwrap_or(0.1),
                "maxOutputTokens": self.profile.max_tokens.unwrap_or(1024)
            }
        });

        let mut builder = self.http.post(&url).json(&body);
        if let Some(token) = self.resolve_api_key()? {
            builder = builder.header("x-goog-api-key", token);
        }

        let json_val = send_json_checked(builder).await?;
        let content = json_val
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
            .and_then(|p| p.first())
            .and_then(|p| p.get("text"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                InferenceError::InvalidResponse(
                    "candidates[0].content.parts[0].text manquant (gemini)".to_string(),
                )
            })?
            .to_string();
        let prompt_tok = json_val
            .get("usageMetadata")
            .and_then(|u| u.get("promptTokenCount"))
            .and_then(Value::as_u64);
        let comp_tok = json_val
            .get("usageMetadata")
            .and_then(|u| u.get("candidatesTokenCount"))
            .and_then(Value::as_u64);
        Ok((content, prompt_tok, comp_tok))
    }

    async fn call_cohere(
        &self,
        req: &ChatRequest,
    ) -> Result<(String, Option<u64>, Option<u64>), InferenceError> {
        let base = self.require_base_url()?;
        let model = self.require_model()?;
        let url = format!("{}/chat", base.trim_end_matches('/'));
        let body = json!({
            "model": model,
            "messages": [
                { "role": "system", "content": req.system_prompt },
                { "role": "user", "content": req.user_prompt }
            ],
            "temperature": self.profile.temperature.unwrap_or(0.1)
        });

        let mut builder = self.http.post(&url).json(&body);
        if let Some(token) = self.resolve_api_key()? {
            builder = builder.bearer_auth(token);
        }

        let json_val = send_json_checked(builder).await?;
        let content = json_val
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|b| b.get("text"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                InferenceError::InvalidResponse(
                    "message.content[0].text manquant (cohere)".to_string(),
                )
            })?
            .to_string();
        let prompt_tok = json_val
            .get("usage")
            .and_then(|u| u.get("tokens"))
            .and_then(|t| t.get("input_tokens"))
            .and_then(Value::as_u64);
        let comp_tok = json_val
            .get("usage")
            .and_then(|u| u.get("tokens"))
            .and_then(|t| t.get("output_tokens"))
            .and_then(Value::as_u64);
        Ok((content, prompt_tok, comp_tok))
    }

    fn require_base_url(&self) -> Result<&str, InferenceError> {
        self.profile
            .base_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| InferenceError::InvalidConfig("base_url manquant".to_string()))
    }

    fn require_model(&self) -> Result<&str, InferenceError> {
        self.profile
            .model
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| InferenceError::InvalidConfig("model manquant".to_string()))
    }

    fn resolve_api_key(&self) -> Result<Option<String>, InferenceError> {
        match self.profile.api_key_env.as_deref() {
            Some(env_name) if !env_name.trim().is_empty() => Ok(resolve_secret(env_name)?),
            _ => Ok(None),
        }
    }
}

impl ChatProvider for ChatClient {
    fn protocol(&self) -> InferenceProtocol {
        self.profile.protocol
    }

    fn model_name(&self) -> &str {
        self.profile.model.as_deref().unwrap_or("off")
    }

    fn is_enabled(&self) -> bool {
        self.profile.is_enabled()
    }

    fn complete<'a>(
        &'a self,
        request: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, InferenceError>> {
        Box::pin(async move {
            let started = Instant::now();
            if self.profile.auto_manage_models {
                let _ = crate::inference::ensure_model_loaded(&self.profile).await?;
            }
            let (content, prompt_tokens, completion_tokens) = match self.profile.protocol {
                InferenceProtocol::Off => return Err(InferenceError::Disabled),
                InferenceProtocol::OnnxEmbedded => {
                    return Err(InferenceError::UnsupportedProtocol(
                        InferenceProtocol::OnnxEmbedded,
                    ))
                }
                InferenceProtocol::OpenaiCompat => {
                    let url = format!(
                        "{}/chat/completions",
                        self.require_base_url()?.trim_end_matches('/')
                    );
                    self.call_openai_compat(request, url, false).await?
                }
                InferenceProtocol::Huggingface => {
                    let base = self.require_base_url()?.trim_end_matches('/');
                    let url = if base.ends_with("/v1") {
                        format!("{base}/chat/completions")
                    } else {
                        format!("{base}/v1/chat/completions")
                    };
                    self.call_openai_compat(request, url, false).await?
                }
                InferenceProtocol::AzureOpenai => {
                    let base = self.require_base_url()?.trim_end_matches('/');
                    let url = if base.contains("chat/completions") {
                        base.to_string()
                    } else {
                        format!("{base}/chat/completions?api-version=2024-06-01")
                    };
                    self.call_openai_compat(request, url, true).await?
                }
                InferenceProtocol::OpenaiResponses => self.call_openai_responses(request).await?,
                InferenceProtocol::Ollama => self.call_ollama(request).await?,
                InferenceProtocol::Anthropic => self.call_anthropic(request).await?,
                InferenceProtocol::Gemini => self.call_gemini(request).await?,
                InferenceProtocol::Cohere => self.call_cohere(request).await?,
            };

            let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            Ok(ChatResponse {
                protocol: self.profile.protocol,
                model: self.model_name().to_string(),
                content,
                usage: ChatUsage {
                    latency_ms,
                    prompt_tokens,
                    completion_tokens,
                },
            })
        })
    }
}

async fn send_json_checked(builder: reqwest::RequestBuilder) -> Result<Value, InferenceError> {
    let resp = builder.send().await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let short: String = body.chars().take(240).collect();
        return Err(InferenceError::RemoteStatus {
            status: status.as_u16(),
            body: short,
        });
    }
    Ok(resp.json().await?)
}
