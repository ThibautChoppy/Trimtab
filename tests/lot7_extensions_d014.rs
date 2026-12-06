use std::path::PathBuf;
use std::sync::Arc;

use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::net::TcpListener;

use trimtab::codegraph::parser::parse_source;
use trimtab::codegraph::{CodeGraphEngine, CodeLanguage, EdgeKind, SymbolKind};
use trimtab::domain::ActorContext;
use trimtab::inference::{
    EmbeddingClient, EmbeddingProvider, InferenceError, InferenceProtocol, InferenceRole,
};
use trimtab::pack::inference::ResolvedModelProfile;
use trimtab::pack::PackRegistry;
use trimtab::storage::Database;

#[test]
fn parses_go_c_cpp_java_and_csharp_symbols_edges_and_tests() {
    // 1. Go
    let go_src = r#"
package worker

import "fmt"

type Runner interface { Run() }
type Engine struct { id int }

func (e *Engine) Run() {
    helper()
    fmt.Println("ok")
}

func helper() {}

func TestEngineRun() {
    helper()
}
"#;
    let parsed_go = parse_source("pkg/worker.go", go_src, CodeLanguage::Go).expect("parse go");
    assert!(parsed_go
        .symbols
        .iter()
        .any(|s| s.kind == SymbolKind::Struct && s.name == "Engine"));
    assert!(parsed_go
        .symbols
        .iter()
        .any(|s| s.kind == SymbolKind::Interface && s.name == "Runner"));
    assert!(parsed_go
        .symbols
        .iter()
        .any(|s| s.kind == SymbolKind::Method && s.name == "Run"));
    assert!(parsed_go
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Imports && e.dst_target == "fmt"));
    assert!(parsed_go
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Calls && e.dst_target == "helper"));
    assert!(parsed_go
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Tests && e.dst_target == "helper"));

    // 2. C
    let c_src = r#"
#include <stdio.h>

struct Config { int port; };

int compute(int x) { return x + 1; }

int run_job(void) {
    return compute(41);
}
"#;
    let parsed_c = parse_source("src/core.c", c_src, CodeLanguage::C).expect("parse c");
    assert!(parsed_c
        .symbols
        .iter()
        .any(|s| s.kind == SymbolKind::Struct && s.name == "Config"));
    assert!(parsed_c
        .symbols
        .iter()
        .any(|s| s.kind == SymbolKind::Function && s.name == "compute"));
    assert!(parsed_c
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Imports && e.dst_target == "stdio.h"));
    assert!(parsed_c
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Calls && e.dst_target == "compute"));

    // 3. C++
    let cpp_src = r#"
#include "base.hpp"

namespace trimtab {
class Derived : public BaseRunner {
public:
    void execute() {
        dispatch();
    }
};
}
"#;
    let parsed_cpp =
        parse_source("src/derived.cpp", cpp_src, CodeLanguage::Cpp).expect("parse cpp");
    assert!(parsed_cpp
        .symbols
        .iter()
        .any(|s| s.kind == SymbolKind::Class && s.name == "Derived"));
    assert!(parsed_cpp
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Extends && e.dst_target == "BaseRunner"));
    assert!(parsed_cpp
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Calls && e.dst_target == "dispatch"));

    // 4. Java
    let java_src = r#"
import java.util.List;

public class OrderService extends BaseService implements Auditable {
    public void process() {
        validate();
    }

    @Test
    public void verifiesProcess() {
        validate();
    }
}
"#;
    let parsed_java =
        parse_source("src/OrderService.java", java_src, CodeLanguage::Java).expect("parse java");
    assert!(parsed_java
        .symbols
        .iter()
        .any(|s| s.kind == SymbolKind::Class && s.name == "OrderService"));
    assert!(parsed_java
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Extends && e.dst_target == "BaseService"));
    assert!(parsed_java
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Implements && e.dst_target == "Auditable"));
    assert!(parsed_java
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Calls && e.dst_target == "validate"));
    assert!(parsed_java
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Tests && e.dst_target == "validate"));

    // 5. C#
    let cs_src = r#"
using System;

namespace Trimtab.App;

public class SyncWorker : BaseWorker, ISyncTarget {
    public void Execute() {
        RunPipeline();
    }

    [Fact]
    public void ChecksPipeline() {
        RunPipeline();
    }
}
"#;
    let parsed_cs =
        parse_source("src/SyncWorker.cs", cs_src, CodeLanguage::CSharp).expect("parse cs");
    assert!(parsed_cs
        .symbols
        .iter()
        .any(|s| s.kind == SymbolKind::Class && s.name == "SyncWorker"));
    assert!(parsed_cs
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Extends && e.dst_target == "BaseWorker"));
    assert!(parsed_cs
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Implements && e.dst_target == "ISyncTarget"));
    assert!(parsed_cs
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Calls && e.dst_target == "RunPipeline"));
    assert!(parsed_cs
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Tests && e.dst_target == "RunPipeline"));
}

#[test]
fn indexes_multilanguage_directory_into_codegraph_and_computes_impact() {
    let dir = tempdir().expect("tempdir");
    let repo_dir = dir.path().join("polyglot");
    std::fs::create_dir_all(&repo_dir).expect("mkdir");
    std::fs::write(
        repo_dir.join("engine.go"),
        "package main\nfunc CoreOp() {}\nfunc TestCoreOp() { CoreOp() }\n",
    )
    .expect("write go");
    std::fs::write(
        repo_dir.join("Service.java"),
        "public class Service { public void run() { helper(); } }\n",
    )
    .expect("write java");

    let db = Database::open(&dir.path().join("trimtab.db")).expect("db");
    let packs_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("packs");
    let packs = Arc::new(PackRegistry::load_from_path(&packs_dir).expect("packs"));
    db.sync_projects(&packs).expect("sync");

    let actor = ActorContext::agent("test-agent", "sess-lot7");
    let engine = CodeGraphEngine::new(db, packs, dir.path().join("work"));
    let report = engine
        .reindex_directory(&actor, "default", "polyglot", &repo_dir, None)
        .expect("index dir");
    assert_eq!(report.files_indexed, 2);

    let impact = engine.impact("default", "CoreOp", 2, 20).expect("impact");
    assert!(impact.related_tests.iter().any(|t| t.name == "TestCoreOp"));
}

async fn start_mock_embed_server() -> Result<String, Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;

    let app = Router::new()
        .route(
            "/gemini/models/text-embedding-004:batchEmbedContents",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                assert!(headers.get("x-goog-api-key").is_none());
                let count = body
                    .get("requests")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                let embs: Vec<Value> = (0..count)
                    .map(|i| json!({ "values": [1.0, i as f32] }))
                    .collect();
                Json(json!({ "embeddings": embs }))
            }),
        )
        .route(
            "/azure/deployments/emb/embeddings",
            post(|Json(body): Json<Value>| async move {
                let count = body
                    .get("input")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                let data: Vec<Value> = (0..count)
                    .map(|i| json!({ "index": i, "embedding": [2.0, i as f32] }))
                    .collect();
                Json(json!({ "data": data }))
            }),
        )
        .route(
            "/cohere/embed",
            post(|Json(body): Json<Value>| async move {
                let count = body
                    .get("texts")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                let rows: Vec<Vec<f32>> = (0..count).map(|i| vec![3.0, i as f32]).collect();
                Json(json!({ "embeddings": { "float": rows } }))
            }),
        )
        .route(
            "/hf/embed",
            post(|Json(body): Json<Value>| async move {
                let count = body
                    .get("inputs")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                let rows: Vec<Vec<f32>> = (0..count).map(|i| vec![4.0, i as f32]).collect();
                Json(json!(rows))
            }),
        );

    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok(format!("http://{addr}"))
}

fn make_profile(
    protocol: InferenceProtocol,
    base_url: Option<String>,
    model: &str,
) -> ResolvedModelProfile {
    ResolvedModelProfile {
        role: InferenceRole::CodeEmbeddings,
        preset: protocol.as_str().to_string(),
        protocol,
        base_url,
        model: Some(model.to_string()),
        dimensions: Some(2),
        api_key_env: None,
        timeout_ms: 5_000,
        temperature: None,
        max_tokens: None,
        model_dir: None,
        auto_manage_models: false,
        exclusive_vram: false,
        context_length: None,
        flash_attention: None,
    }
}

#[tokio::test]
async fn embedding_client_supports_gemini_azure_cohere_huggingface_and_onnx_guard() {
    let base = start_mock_embed_server().await.expect("mock embed server");
    let texts = vec!["alpha".to_string(), "beta".to_string()];

    let cases = [
        (
            InferenceProtocol::Gemini,
            format!("{base}/gemini"),
            "text-embedding-004",
            1.0_f32,
        ),
        (
            InferenceProtocol::AzureOpenai,
            format!("{base}/azure/deployments/emb?api-version=2024-06-01"),
            "text-embedding-3-small",
            2.0_f32,
        ),
        (
            InferenceProtocol::Cohere,
            format!("{base}/cohere"),
            "embed-multilingual-v3.0",
            3.0_f32,
        ),
        (
            InferenceProtocol::Huggingface,
            format!("{base}/hf"),
            "BAAI/bge-small-en-v1.5",
            4.0_f32,
        ),
    ];

    for (proto, url, model, expected_first) in cases {
        let client =
            EmbeddingClient::from_profile(make_profile(proto, Some(url), model)).expect("client");
        let vectors = client.embed_batch(&texts).await.expect("embed batch");
        assert_eq!(vectors.len(), 2, "protocol {proto:?}");
        assert_eq!(
            vectors.first().and_then(|v| v.first()).copied(),
            Some(expected_first),
            "protocol {proto:?}"
        );
    }

    // Garde-fou ONNX : erreur explicite selon l'activation de la feature `onnx-embed`.
    let onnx_client = EmbeddingClient::from_profile(make_profile(
        InferenceProtocol::OnnxEmbedded,
        None,
        "all-MiniLM-L6-v2",
    ))
    .expect("onnx client");
    let err = onnx_client
        .embed_batch(&texts)
        .await
        .expect_err("onnx sans model_dir ou feature");
    if cfg!(feature = "onnx-embed") {
        assert!(matches!(err, InferenceError::InvalidConfig(_)));
    } else {
        assert!(matches!(err, InferenceError::OnnxFeatureDisabled));
    }
}
