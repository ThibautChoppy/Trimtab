//! Adaptateur `OpenPencilAdapter` pour `ZSeven-W/openpencil` (v0.9.x, MIT, 100 % Rust pur `wgpu`).
//!
//! Transports supportés :
//! 1. **Live HTTP MCP** (`POST http://127.0.0.1:<port>/mcp` ou URL explicite), avec auto-découverte
//!    JSON de `~/.openpencil/.op-mcp-port`, ping identitaire (`openpencil-mcp`) et en-tête
//!    d'authentification `X-OpenPencil-Token` (ou `token_env` / `*_FILE`, D010).
//! 2. **Repli Headless file-backed** (`openpencil-desktop --mcp <path.op>`, JSON-RPC NDJSON stdio)
//!    garantissant 0 Mo de RAM au repos.
//! 3. **CLI `op`** pour l'import Figma natif (`op import:figma <file.fig> --out <output.op>`).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::design::adapter::{
    ApplyRequest, DesignAdapter, DesignBackendState, DesignBoxFuture, DesignProbeResult,
    DesignToolOutput, DesignTransport, ExportCodeRequest, ImportFigmaRequest, InspectRequest,
    LintRequest, RawCallRequest, ScreenshotOutput, ScreenshotRequest,
};
use crate::design::DesignError;
use crate::pack::{DesignProviderKind, DesignSpec};
use crate::security::resolve_secret;

const OPENPENCIL_SERVER_NAME: &str = "openpencil-mcp";
const OPENPENCIL_TOKEN_HEADER: &str = "X-OpenPencil-Token";
const DEFAULT_OPENPENCIL_PORT: u16 = 3100;
const MAX_SUBPROCESS_STDOUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_SUBPROCESS_STDERR_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
struct ResolvedLiveEndpoint {
    url: String,
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PortDiscoveryFile {
    port: u16,
    #[serde(default)]
    token: Option<String>,
}

#[derive(Debug, Clone)]
struct McpCallDecoded {
    data: Value,
    image_base64: Option<String>,
    image_mime_type: Option<String>,
}

/// Adaptateur concret pour `ZSeven-W/openpencil` (Live HTTP + Headless stdio + CLI `op`).
#[derive(Clone)]
pub struct OpenPencilAdapter {
    http: Client,
}

impl OpenPencilAdapter {
    pub fn new() -> Result<Self, DesignError> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .build()
            .map_err(|e| DesignError::Transport(format!("initialisation client HTTP : {e}")))?;
        Ok(Self { http })
    }

    async fn call_tool(
        &self,
        spec: &DesignSpec,
        tool: &str,
        arguments: Value,
        file_path: Option<&Path>,
    ) -> Result<(DesignTransport, McpCallDecoded), DesignError> {
        let mut live_args = arguments.clone();
        if let Some(fp) = file_path {
            if let Some(obj) = live_args.as_object_mut() {
                obj.entry("filePath".to_string())
                    .or_insert_with(|| Value::String(fp.display().to_string()));
            }
        }

        match self.call_live_http(spec, tool, &live_args).await {
            Ok(decoded) => Ok((DesignTransport::LiveHttp, decoded)),
            Err(DesignError::Unreachable(live_reason)) => {
                let Some(fp) = file_path else {
                    return Err(DesignError::Unreachable(format!(
                        "{live_reason} (fournissez un `file_path` .op pour activer le repli headless)"
                    )));
                };
                let decoded = self
                    .call_headless_stdio(spec, fp, tool, &arguments)
                    .await
                    .map_err(|headless_err| match headless_err {
                        DesignError::Unreachable(h) => DesignError::Unreachable(format!(
                            "Live HTTP injoignable ({live_reason}) et repli headless indisponible ({h})"
                        )),
                        other => other,
                    })?;
                Ok((DesignTransport::HeadlessStdio, decoded))
            }
            Err(other) => Err(other),
        }
    }

    async fn call_live_http(
        &self,
        spec: &DesignSpec,
        tool: &str,
        arguments: &Value,
    ) -> Result<McpCallDecoded, DesignError> {
        let ep = resolve_live_endpoint(spec)?;
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": arguments
            }
        });

        let mut req = self
            .http
            .post(&ep.url)
            .timeout(Duration::from_millis(spec.timeout_ms))
            .header("Content-Type", "application/json")
            .json(&body);

        if let Some(token) = ep.token.as_deref().filter(|t| !t.is_empty()) {
            req = req.header(OPENPENCIL_TOKEN_HEADER, token);
        }

        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                DesignError::Timeout(format!(
                    "délai dépassé ({} ms) lors de l'appel OpenPencil '{tool}' sur {}",
                    spec.timeout_ms, ep.url
                ))
            } else if e.is_connect() {
                DesignError::Unreachable(format!("serveur OpenPencil absent sur {}", ep.url))
            } else {
                DesignError::Transport(format!("erreur HTTP OpenPencil sur {} : {e}", ep.url))
            }
        })?;

        let status = resp.status();
        let raw_text = resp.text().await.map_err(|e| {
            if e.is_timeout() {
                DesignError::Timeout(format!(
                    "délai dépassé lors de la lecture de la réponse OpenPencil '{tool}'"
                ))
            } else {
                DesignError::Transport(format!("lecture réponse OpenPencil : {e}"))
            }
        })?;

        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(DesignError::AuthenticationFailed(format!(
                "authentification OpenPencil refusée (HTTP {}) — vérifiez le jeton X-OpenPencil-Token ou token_env",
                status.as_u16()
            )));
        }
        if !status.is_success() {
            return Err(DesignError::Transport(format!(
                "OpenPencil a répondu HTTP {} : {}",
                status.as_u16(),
                truncate_str(&raw_text, 300)
            )));
        }

        decode_mcp_reply(&raw_text)
    }

    async fn probe_live_http(
        &self,
        spec: &DesignSpec,
    ) -> Result<Option<(String, Option<String>, Option<String>)>, DesignError> {
        let ep = resolve_live_endpoint(spec)?;
        let probe_timeout = Duration::from_millis(spec.timeout_ms.min(2_000));
        let ping_body = json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "ping"
        });

        let resp = match self
            .http
            .post(&ep.url)
            .timeout(probe_timeout)
            .header("Content-Type", "application/json")
            .json(&ping_body)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => return Ok(None),
        };

        let ping_text = match resp.text().await {
            Ok(t) => t,
            Err(_) => return Ok(None),
        };
        let Some(identity) = parse_ping_identity(&ping_text) else {
            return Ok(None);
        };
        let mode = identity
            .get("mode")
            .and_then(Value::as_str)
            .map(str::to_string);

        // Handshake stateless `initialize` pour récupérer la version exacte du serveur OpenPencil.
        let init_body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "trimtab",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        });
        let version = match self
            .http
            .post(&ep.url)
            .timeout(probe_timeout)
            .header("Content-Type", "application/json")
            .json(&init_body)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r.text().await.ok().and_then(|t| {
                serde_json::from_str::<Value>(&t).ok().and_then(|v| {
                    v.get("result")
                        .and_then(|res| res.get("serverInfo"))
                        .and_then(|info| info.get("version"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
            }),
            _ => None,
        };

        Ok(Some((ep.url, version, mode)))
    }

    async fn call_headless_stdio(
        &self,
        spec: &DesignSpec,
        file_path: &Path,
        tool: &str,
        arguments: &Value,
    ) -> Result<McpCallDecoded, DesignError> {
        let binary = spec.desktop_binary.clone();
        let target_file = file_path.to_path_buf();
        let timeout = Duration::from_millis(spec.timeout_ms);

        let init_line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "trimtab",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }))
        .map_err(|e| DesignError::Protocol(e.to_string()))?;

        let call_line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": arguments
            }
        }))
        .map_err(|e| DesignError::Protocol(e.to_string()))?;

        let stdin_payload = format!("{init_line}\n{call_line}\n");
        let tool_name = tool.to_string();

        let (stdout, stderr, exit_ok) = tokio::task::spawn_blocking(move || {
            run_subprocess_with_timeout(
                &binary,
                &[
                    "--mcp".to_string(),
                    target_file.to_string_lossy().to_string(),
                ],
                Some(stdin_payload.as_bytes()),
                timeout,
            )
        })
        .await
        .map_err(|e| DesignError::Transport(format!("tâche headless interrompue : {e}")))??;

        // Recherche de la ligne JSON-RPC correspondant à id = 2 (réponse `tools/call`).
        for line in stdout.lines().rev() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                let is_call_reply = val.get("id").and_then(Value::as_u64) == Some(2)
                    || val.get("id").and_then(Value::as_str) == Some("2");
                if is_call_reply {
                    return decode_mcp_reply(trimmed);
                }
            }
        }

        if !exit_ok {
            return Err(DesignError::ToolFailed(format!(
                "processus headless OpenPencil en échec sur '{tool_name}' : {}",
                truncate_str(stderr.trim(), 300)
            )));
        }

        Err(DesignError::Protocol(format!(
            "aucune réponse JSON-RPC id=2 reçue du mode headless pour '{tool_name}'"
        )))
    }
}

impl DesignAdapter for OpenPencilAdapter {
    fn provider(&self) -> DesignProviderKind {
        DesignProviderKind::Openpencil
    }

    fn probe<'a>(&'a self, spec: &'a DesignSpec) -> DesignBoxFuture<'a, DesignProbeResult> {
        Box::pin(async move {
            if !spec.enabled {
                return DesignProbeResult {
                    state: DesignBackendState::Disabled,
                    transport: DesignTransport::None,
                    version: None,
                    endpoint: None,
                    binary: None,
                    detail: "studio de design désactivé dans le pack projet".to_string(),
                };
            }

            if let Ok(Some((endpoint, version, mode))) = self.probe_live_http(spec).await {
                let mode_label = mode.as_deref().unwrap_or("live");
                return DesignProbeResult {
                    state: DesignBackendState::Live,
                    transport: DesignTransport::LiveHttp,
                    version,
                    endpoint: Some(endpoint),
                    binary: None,
                    detail: format!("serveur OpenPencil MCP joignable (mode={mode_label})"),
                };
            }

            if let Some(bin_path) = resolve_executable(&spec.desktop_binary) {
                return DesignProbeResult {
                    state: DesignBackendState::Headless,
                    transport: DesignTransport::HeadlessStdio,
                    version: None,
                    endpoint: resolve_live_endpoint(spec).ok().map(|e| e.url),
                    binary: Some(bin_path.display().to_string()),
                    detail:
                        "GUI OpenPencil non ouverte — repli headless file-backed disponible (0 Mo RAM au repos)"
                            .to_string(),
                };
            }

            DesignProbeResult {
                state: DesignBackendState::Unreachable,
                transport: DesignTransport::None,
                version: None,
                endpoint: resolve_live_endpoint(spec).ok().map(|e| e.url),
                binary: Some(spec.desktop_binary.clone()),
                detail: format!(
                    "OpenPencil live injoignable et binaire '{}' introuvable",
                    spec.desktop_binary
                ),
            }
        })
    }

    fn inspect<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a InspectRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>> {
        Box::pin(async move {
            let mut args = Map::new();
            if let Some(page_id) = req
                .page_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.insert("pageId".to_string(), Value::String(page_id.to_string()));
            }
            if !req.node_ids.is_empty() {
                args.insert(
                    "nodeIds".to_string(),
                    Value::Array(
                        req.node_ids
                            .iter()
                            .map(|id| Value::String(id.clone()))
                            .collect(),
                    ),
                );
            }
            if let Some(depth) = req.depth {
                args.insert("depth".to_string(), json!(depth));
            }
            if req.include_variables {
                args.insert("includeVariables".to_string(), Value::Bool(true));
            }

            // Si des nodeIds explicites ou include_variables sont demandés, `read_nodes` renvoie
            // l'arbre détaillé et les variables ; sinon `get_editor_state` fournit l'instantané complet.
            let tool = if !req.node_ids.is_empty() || req.include_variables {
                "read_nodes"
            } else {
                "get_editor_state"
            };

            let (transport, decoded) = self
                .call_tool(spec, tool, Value::Object(args), req.file_path.as_deref())
                .await?;
            Ok(DesignToolOutput {
                transport,
                data: decoded.data,
            })
        })
    }

    fn screenshot<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a ScreenshotRequest,
    ) -> DesignBoxFuture<'a, Result<ScreenshotOutput, DesignError>> {
        Box::pin(async move {
            let fmt = req.format.trim().to_ascii_lowercase();
            let use_export_nodes = fmt != "png" || (req.scale - 1.0).abs() > 0.001;

            let (transport, decoded) = if use_export_nodes {
                let args = json!({
                    "nodeIds": [req.node_id],
                    "format": fmt,
                    "scale": req.scale
                });
                self.call_tool(spec, "export_nodes", args, req.file_path.as_deref())
                    .await?
            } else {
                let args = json!({
                    "nodeId": req.node_id
                });
                self.call_tool(spec, "get_screenshot", args, req.file_path.as_deref())
                    .await?
            };

            let mime_type = decoded
                .image_mime_type
                .clone()
                .unwrap_or_else(|| mime_for_format(&fmt).to_string());

            let image_base64 = extract_screenshot_base64(&decoded).ok_or_else(|| {
                DesignError::Protocol(
                    "réponse OpenPencil screenshot/export sans contenu base64 exploitable"
                        .to_string(),
                )
            })?;

            Ok(ScreenshotOutput {
                transport,
                node_id: req.node_id.clone(),
                format: fmt,
                mime_type,
                image_base64,
                raw: decoded.data,
            })
        })
    }

    fn apply<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a ApplyRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>> {
        Box::pin(async move {
            let mut args = Map::new();
            if let Some(ops) = req
                .operations
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.insert("operations".to_string(), Value::String(ops.to_string()));
            }
            if let Some(script) = req
                .script
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.insert("script".to_string(), Value::String(script.to_string()));
            }
            if let Some(nodes) = req
                .nodes_json
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.insert("nodes_json".to_string(), Value::String(nodes.to_string()));
            }
            if let Some(page_id) = req
                .page_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.insert("pageId".to_string(), Value::String(page_id.to_string()));
            }

            let (transport, batch_decoded) = self
                .call_tool(
                    spec,
                    "batch_design",
                    Value::Object(args),
                    req.file_path.as_deref(),
                )
                .await?;

            if req.finalize {
                let mut fin_args = Map::new();
                if !req.root_ids.is_empty() {
                    fin_args.insert(
                        "root_ids".to_string(),
                        Value::Array(
                            req.root_ids
                                .iter()
                                .map(|id| Value::String(id.clone()))
                                .collect(),
                        ),
                    );
                }
                let (_, fin_decoded) = self
                    .call_tool(
                        spec,
                        "finalize_design",
                        Value::Object(fin_args),
                        req.file_path.as_deref(),
                    )
                    .await?;
                return Ok(DesignToolOutput {
                    transport,
                    data: json!({
                        "batch": batch_decoded.data,
                        "finalize": fin_decoded.data
                    }),
                });
            }

            Ok(DesignToolOutput {
                transport,
                data: batch_decoded.data,
            })
        })
    }

    fn lint<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a LintRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>> {
        Box::pin(async move {
            let mut args = Map::new();
            if let Some(node_id) = req
                .node_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.insert("nodeId".to_string(), Value::String(node_id.to_string()));
            }
            let (transport, decoded) = self
                .call_tool(
                    spec,
                    "lint_document",
                    Value::Object(args),
                    req.file_path.as_deref(),
                )
                .await?;
            Ok(DesignToolOutput {
                transport,
                data: decoded.data,
            })
        })
    }

    fn export_code<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a ExportCodeRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>> {
        Box::pin(async move {
            let mut args = Map::new();
            args.insert(
                "framework".to_string(),
                Value::String(req.framework.clone()),
            );
            if !req.node_ids.is_empty() {
                args.insert("nodeIds".to_string(), Value::String(req.node_ids.join(",")));
            }
            if let Some(page_id) = req
                .page_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.insert("pageId".to_string(), Value::String(page_id.to_string()));
            }
            let (transport, decoded) = self
                .call_tool(
                    spec,
                    "codegen_export",
                    Value::Object(args),
                    req.file_path.as_deref(),
                )
                .await?;
            Ok(DesignToolOutput {
                transport,
                data: decoded.data,
            })
        })
    }

    fn import_figma<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a ImportFigmaRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>> {
        Box::pin(async move {
            let cli_bin = spec.cli_binary.clone();
            let fig = req.fig_path.to_string_lossy().to_string();
            let out = req.output_path.to_string_lossy().to_string();
            let timeout = Duration::from_millis(spec.timeout_ms);

            let (stdout, stderr, exit_ok) = tokio::task::spawn_blocking(move || {
                run_subprocess_with_timeout(
                    &cli_bin,
                    &["import:figma".to_string(), fig, "--out".to_string(), out],
                    None,
                    timeout,
                )
            })
            .await
            .map_err(|e| {
                DesignError::Transport(format!("tâche import:figma interrompue : {e}"))
            })??;

            if !exit_ok {
                return Err(DesignError::ToolFailed(format!(
                    "échec `op import:figma` : {}",
                    truncate_str(stderr.trim(), 300)
                )));
            }

            let trimmed = stdout.trim();
            let data = serde_json::from_str::<Value>(trimmed).unwrap_or_else(|_| {
                json!({
                    "ok": true,
                    "filePath": req.output_path.display().to_string(),
                    "rawOutput": trimmed
                })
            });

            Ok(DesignToolOutput {
                transport: DesignTransport::Cli,
                data,
            })
        })
    }

    fn call_raw<'a>(
        &'a self,
        spec: &'a DesignSpec,
        req: &'a RawCallRequest,
    ) -> DesignBoxFuture<'a, Result<DesignToolOutput, DesignError>> {
        Box::pin(async move {
            let args = if req.arguments.is_object() {
                req.arguments.clone()
            } else {
                json!({})
            };
            let (transport, decoded) = self
                .call_tool(spec, &req.tool, args, req.file_path.as_deref())
                .await?;
            Ok(DesignToolOutput {
                transport,
                data: decoded.data,
            })
        })
    }
}

fn resolve_live_endpoint(spec: &DesignSpec) -> Result<ResolvedLiveEndpoint, DesignError> {
    let env_token = match spec.token_env.as_deref() {
        Some(var_name) => resolve_secret(var_name).map_err(|e| {
            DesignError::Configuration(format!("secret {var_name} illisible : {e}"))
        })?,
        None => None,
    };

    if spec.mcp_url.eq_ignore_ascii_case("auto") {
        let port_file = spec.port_file.clone().or_else(default_openpencil_port_file);
        let (port, file_token) = port_file
            .as_deref()
            .and_then(read_port_discovery_file)
            .unwrap_or((DEFAULT_OPENPENCIL_PORT, None));
        let token = env_token.or(file_token);
        return Ok(ResolvedLiveEndpoint {
            url: format!("http://127.0.0.1:{port}/mcp"),
            token,
        });
    }

    let normalized_url = normalize_mcp_url(&spec.mcp_url);
    let file_token = spec
        .port_file
        .as_deref()
        .and_then(read_port_discovery_file)
        .and_then(|(_, tok)| tok);

    Ok(ResolvedLiveEndpoint {
        url: normalized_url,
        token: env_token.or(file_token),
    })
}

fn normalize_mcp_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if let Some(after_scheme) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    {
        if !after_scheme.contains('/') {
            return format!("{trimmed}/mcp");
        }
    }
    trimmed.to_string()
}

fn default_openpencil_port_file() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .map(|home| home.join(".openpencil").join(".op-mcp-port"))
}

fn read_port_discovery_file(path: &Path) -> Option<(u16, Option<String>)> {
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = serde_json::from_str::<PortDiscoveryFile>(trimmed) {
        if parsed.port > 0 {
            let token = parsed
                .token
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            return Some((parsed.port, token));
        }
    }
    // Repli legacy : fichier contenant uniquement un numéro de port texte.
    if let Ok(port) = trimmed.parse::<u16>() {
        if port > 0 {
            return Some((port, None));
        }
    }
    None
}

fn parse_ping_identity(body: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(body).ok()?;
    let result = value.get("result")?;
    let identity = result.get("_meta").unwrap_or(result);
    if identity.get("server").and_then(Value::as_str) == Some(OPENPENCIL_SERVER_NAME) {
        Some(identity.clone())
    } else {
        None
    }
}

fn decode_mcp_reply(reply: &str) -> Result<McpCallDecoded, DesignError> {
    let value: Value = serde_json::from_str(reply).map_err(|e| {
        DesignError::Protocol(format!("réponse JSON-RPC OpenPencil invalide : {e}"))
    })?;

    if let Some(err_obj) = value.get("error") {
        let msg = err_obj
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("erreur JSON-RPC inconnue");
        return Err(DesignError::ToolFailed(msg.to_string()));
    }

    let Some(result) = value.get("result") else {
        return Err(DesignError::Protocol(
            "réponse JSON-RPC OpenPencil sans champ 'result'".to_string(),
        ));
    };

    if let Some(content) = result.get("content").and_then(Value::as_array) {
        let mut text_parts: Vec<&str> = Vec::new();
        let mut image_base64: Option<String> = None;
        let mut image_mime_type: Option<String> = None;

        for block in content {
            let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
            match block_type {
                "image" => {
                    if image_base64.is_none() {
                        image_base64 = block
                            .get("data")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        image_mime_type = block
                            .get("mimeType")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                }
                _ => {
                    if let Some(txt) = block.get("text").and_then(Value::as_str) {
                        text_parts.push(txt);
                    }
                }
            }
        }

        let joined = text_parts.join("\n");
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(DesignError::ToolFailed(if joined.is_empty() {
                "outil OpenPencil en erreur".to_string()
            } else {
                joined
            }));
        }

        let data = if joined.trim().is_empty() {
            if let Some(ref b64) = image_base64 {
                json!({
                    "image_base64": b64,
                    "mime_type": image_mime_type.as_deref().unwrap_or("image/png")
                })
            } else {
                result.clone()
            }
        } else {
            serde_json::from_str::<Value>(&joined).unwrap_or_else(|_| json!({ "text": joined }))
        };

        return Ok(McpCallDecoded {
            data,
            image_base64,
            image_mime_type,
        });
    }

    Ok(McpCallDecoded {
        data: result.clone(),
        image_base64: None,
        image_mime_type: None,
    })
}

fn extract_screenshot_base64(decoded: &McpCallDecoded) -> Option<String> {
    if let Some(ref b64) = decoded.image_base64 {
        if !b64.trim().is_empty() {
            return Some(b64.trim().to_string());
        }
    }
    if let Some(b64) = decoded
        .data
        .get("image_base64")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        return Some(b64.trim().to_string());
    }
    decoded
        .data
        .get("files")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|entry| entry.get("bytes_base64"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
}

fn mime_for_format(format: &str) -> &'static str {
    match format {
        "jpeg" | "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        _ => "image/png",
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

fn resolve_executable(bin: &str) -> Option<PathBuf> {
    let candidate = Path::new(bin);
    if bin.contains('/') || bin.contains('\\') || candidate.is_absolute() {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let direct = dir.join(bin);
        if direct.is_file() {
            return Some(direct);
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let with_ext = dir.join(format!("{bin}.{ext}"));
                if with_ext.is_file() {
                    return Some(with_ext);
                }
            }
        }
    }
    None
}

fn run_subprocess_with_timeout(
    binary: &str,
    args: &[String],
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
) -> Result<(String, String, bool), DesignError> {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                DesignError::Unreachable(format!("binaire '{binary}' introuvable"))
            } else {
                DesignError::Transport(format!("lancement '{binary}' impossible : {e}"))
            }
        })?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle =
        std::thread::spawn(move || read_bounded_pipe(stdout_pipe, MAX_SUBPROCESS_STDOUT_BYTES));
    let stderr_handle =
        std::thread::spawn(move || read_bounded_pipe(stderr_pipe, MAX_SUBPROCESS_STDERR_BYTES));

    if let Some(payload) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload);
            let _ = stdin.flush();
            // Fermeture explicite de stdin pour signaler EOF au serveur stdio.
        }
    }

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(DesignError::Timeout(format!(
                        "délai dépassé ({} ms) lors de l'exécution de '{binary}'",
                        timeout.as_millis()
                    )));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(DesignError::Transport(format!(
                    "attente processus '{binary}' : {e}"
                )));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    Ok((
        String::from_utf8_lossy(&stdout_bytes).to_string(),
        String::from_utf8_lossy(&stderr_bytes).to_string(),
        status.success(),
    ))
}

fn read_bounded_pipe<R: Read>(pipe: Option<R>, max_bytes: usize) -> Vec<u8> {
    let Some(mut reader) = pipe else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(out.len());
                if remaining > 0 {
                    let take = n.min(remaining);
                    if let Some(slice) = buf.get(..take) {
                        out.extend_from_slice(slice);
                    }
                }
            }
            Err(_) => break,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{decode_mcp_reply, normalize_mcp_url, parse_ping_identity};

    #[test]
    fn normalizes_bare_host_port_urls_and_preserves_explicit_paths() {
        assert_eq!(
            normalize_mcp_url("http://127.0.0.1:3100"),
            "http://127.0.0.1:3100/mcp"
        );
        assert_eq!(
            normalize_mcp_url("http://127.0.0.1:3100/mcp/lean"),
            "http://127.0.0.1:3100/mcp/lean"
        );
    }

    #[test]
    fn parses_openpencil_meta_and_legacy_ping_identities() {
        let meta = parse_ping_identity(
            r#"{"jsonrpc":"2.0","id":0,"result":{"_meta":{"server":"openpencil-mcp","mode":"live"}}}"#,
        );
        assert!(meta.is_some());
        let foreign = parse_ping_identity(
            r#"{"jsonrpc":"2.0","id":0,"result":{"_meta":{"server":"other"}}}"#,
        );
        assert!(foreign.is_none());
    }

    #[test]
    fn decodes_image_and_text_blocks_from_mcp_reply() {
        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"image","data":"AAAA","mimeType":"image/png"},{"type":"text","text":"{\"nodeId\":\"n1\"}"}]}}"#;
        let decoded = decode_mcp_reply(reply).expect("decode");
        assert_eq!(decoded.image_base64.as_deref(), Some("AAAA"));
        assert_eq!(decoded.image_mime_type.as_deref(), Some("image/png"));
        assert_eq!(decoded.data["nodeId"], "n1");
    }
}
