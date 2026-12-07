//! Client REST HTTP léger pour Qdrant (zéro pile gRPC lourde, D003, D006, D015).

use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::codegraph::pca::QuantizedUnitVectors;

const UPSERT_BATCH_SIZE: usize = 32;
const MAX_STREAM_SCROLL_POINTS: usize = 35_000;
const STREAM_SCROLL_PAGE_SIZE: usize = 256;

#[derive(Debug, Error)]
pub enum QdrantError {
    #[error("erreur HTTP vers Qdrant : {0}")]
    Http(#[from] reqwest::Error),
    #[error("Qdrant a répondu HTTP {status} : {body}")]
    RemoteStatus { status: u16, body: String },
    #[error("réponse Qdrant invalide : {0}")]
    InvalidResponse(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct QdrantPoint {
    pub id: String,
    pub vector: Vec<f32>,
    pub payload: Value,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct VectorHit {
    pub id: Value,
    pub score: f32,
    #[serde(default)]
    pub payload: Value,
}

/// Point récupéré via `/points/scroll` avec son vecteur d'embedding (pour projection PCA 2D).
#[derive(Debug, Clone, PartialEq)]
pub struct ScrolledPoint {
    pub id: String,
    pub vector: Vec<f32>,
    pub payload: Value,
}

/// Métadonnées d'un point récupéré en streaming (sans garder le vecteur brut `f32` en RAM, D015).
#[derive(Debug, Clone, PartialEq)]
pub struct ScrolledPointMeta {
    pub id: String,
    pub payload: Value,
}

/// Statistiques légères d'une collection Qdrant (`GET /collections/{name}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QdrantCollectionStats {
    pub points_count: usize,
    pub vector_size: Option<usize>,
}

/// Client REST Qdrant compact avec bascule atomique par alias de collection (D006).
#[derive(Debug, Clone)]
pub struct QdrantClient {
    base_url: String,
    http: Client,
}

impl QdrantClient {
    pub fn new(base_url: impl Into<String>) -> Result<Self, QdrantError> {
        let http = Client::builder().timeout(Duration::from_secs(15)).build()?;
        let normalized = base_url.into().trim_end_matches('/').to_string();
        Ok(Self {
            base_url: normalized,
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Lit les compteurs légers d'une collection/alias (`points_count`, `vector_size`) sans scroller les vecteurs.
    /// Retourne `Ok(None)` si 404 ou non supporté par un mock de test.
    pub async fn collection_info(
        &self,
        collection_or_alias: &str,
    ) -> Result<Option<QdrantCollectionStats>, QdrantError> {
        let url = format!("{}/collections/{}", self.base_url, collection_or_alias);
        let Ok(resp) = self.http.get(&url).send().await else {
            return Ok(None);
        };
        if !resp.status().is_success() {
            return Ok(None);
        }
        let Ok(val) = resp.json::<Value>().await else {
            return Ok(None);
        };
        let Some(res) = val.get("result") else {
            return Ok(None);
        };
        let points_count = res
            .get("points_count")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        let vector_size = res
            .get("config")
            .and_then(|c| c.get("params"))
            .and_then(|p| p.get("vectors"))
            .and_then(|v| v.get("size"))
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok());
        Ok(Some(QdrantCollectionStats {
            points_count,
            vector_size,
        }))
    }

    /// Crée la collection physique si elle n'existe pas encore (distance Cosine).
    pub async fn ensure_collection(
        &self,
        collection_name: &str,
        vector_size: usize,
    ) -> Result<(), QdrantError> {
        let url = format!("{}/collections/{}", self.base_url, collection_name);
        let resp = self
            .http
            .put(&url)
            .json(&json!({
                "vectors": {
                    "size": vector_size,
                    "distance": "Cosine"
                }
            }))
            .send()
            .await?;

        let status = resp.status();
        // 200 OK (créée) ou 409 Conflict (existe déjà) sont tous deux valides.
        if status.is_success() || status.as_u16() == 409 {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        Err(QdrantError::RemoteStatus {
            status: status.as_u16(),
            body: body.chars().take(240).collect(),
        })
    }

    /// Insère ou met à jour des points par lots bornés (D015 : empreinte RAM maîtrisée).
    pub async fn upsert_points(
        &self,
        collection_name: &str,
        points: &[QdrantPoint],
    ) -> Result<usize, QdrantError> {
        let url = format!(
            "{}/collections/{}/points?wait=true",
            self.base_url, collection_name
        );
        let mut total = 0usize;
        for chunk in points.chunks(UPSERT_BATCH_SIZE) {
            let resp = self
                .http
                .put(&url)
                .json(&json!({ "points": chunk }))
                .send()
                .await?;
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(QdrantError::RemoteStatus {
                    status: status.as_u16(),
                    body: body.chars().take(240).collect(),
                });
            }
            total += chunk.len();
        }
        Ok(total)
    }

    /// Bascule atomiquement un alias (`trimtab_<project>_code` ou `_docs`) vers une nouvelle
    /// collection versionnée par empreinte de modèle (D006).
    pub async fn switch_alias_atomic(
        &self,
        alias_name: &str,
        target_collection: &str,
    ) -> Result<(), QdrantError> {
        let url = format!("{}/collections/aliases", self.base_url);
        let resp = self
            .http
            .post(&url)
            .json(&json!({
                "actions": [
                    { "delete_alias": { "alias_name": alias_name } },
                    { "create_alias": { "collection_name": target_collection, "alias_name": alias_name } }
                ]
            }))
            .send()
            .await?;

        if resp.status().is_success() {
            return Ok(());
        }

        // Si l'alias n'existait pas encore et que le serveur rejette `delete_alias`,
        // on retente un `create_alias` seul.
        let retry = self
            .http
            .post(&url)
            .json(&json!({
                "actions": [
                    { "create_alias": { "collection_name": target_collection, "alias_name": alias_name } }
                ]
            }))
            .send()
            .await?;

        let status = retry.status();
        if status.is_success() {
            return Ok(());
        }
        let body = retry.text().await.unwrap_or_default();
        Err(QdrantError::RemoteStatus {
            status: status.as_u16(),
            body: body.chars().take(240).collect(),
        })
    }

    /// Recherche les plus proches voisins dans une collection ou via son alias.
    pub async fn search(
        &self,
        collection_or_alias: &str,
        vector: &[f32],
        limit: usize,
        filter: Option<Value>,
    ) -> Result<Vec<VectorHit>, QdrantError> {
        let url = format!(
            "{}/collections/{}/points/search",
            self.base_url, collection_or_alias
        );
        let mut body = json!({
            "vector": vector,
            "limit": limit.clamp(1, 50),
            "with_payload": true
        });
        if let Some(f) = filter {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("filter".to_string(), f);
            }
        }

        let resp = self.http.post(&url).json(&body).send().await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(QdrantError::RemoteStatus {
                status: status.as_u16(),
                body: text.chars().take(240).collect(),
            });
        }

        let parsed: QdrantSearchResponse = resp.json().await?;
        Ok(parsed.result)
    }

    /// Parcourt un échantillon borné de points avec leurs vecteurs (`scroll` avec `with_vector: true`).
    /// Retourne un vecteur vide si la collection/alias n'existe pas encore (HTTP 404).
    pub async fn scroll_with_vectors(
        &self,
        collection_or_alias: &str,
        limit: usize,
        filter: Option<Value>,
    ) -> Result<Vec<ScrolledPoint>, QdrantError> {
        let cap = limit.clamp(1, 1500);
        let url = format!(
            "{}/collections/{}/points/scroll",
            self.base_url, collection_or_alias
        );

        let mut collected = Vec::with_capacity(cap.min(256));
        let mut next_offset: Option<Value> = None;

        // Pagination bornée (max 12 pages) pour maîtriser la RAM et la latence (D015).
        for _ in 0..12 {
            let remaining = cap.saturating_sub(collected.len());
            if remaining == 0 {
                break;
            }
            let page_size = remaining.min(256);
            let mut body = json!({
                "limit": page_size,
                "with_payload": true,
                "with_vector": true
            });
            if let Some(obj) = body.as_object_mut() {
                if let Some(ref f) = filter {
                    obj.insert("filter".to_string(), f.clone());
                }
                if let Some(ref off) = next_offset {
                    obj.insert("offset".to_string(), off.clone());
                }
            }

            let resp = self.http.post(&url).json(&body).send().await?;
            let status = resp.status();
            if status.as_u16() == 404 {
                return Ok(Vec::new());
            }
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(QdrantError::RemoteStatus {
                    status: status.as_u16(),
                    body: text.chars().take(240).collect(),
                });
            }

            let parsed: QdrantScrollResponse = resp.json().await?;
            let page = parsed.result;
            let page_count = page.points.len();
            for raw in page.points {
                let Some(vector) = extract_vector(&raw.vector) else {
                    continue;
                };
                if vector.is_empty() {
                    continue;
                }
                let id_str = match raw.id {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                collected.push(ScrolledPoint {
                    id: id_str,
                    vector,
                    payload: raw.payload,
                });
                if collected.len() >= cap {
                    break;
                }
            }

            match page.next_page_offset {
                Some(off) if !off.is_null() && page_count > 0 => {
                    next_offset = Some(off);
                }
                _ => break,
            }
        }

        Ok(collected)
    }

    /// Scrolle jusqu'à `35 000` points en streaming page par page et quantifie immédiatement chaque
    /// vecteur en `i8` L2-normalisé (4× moins de RAM, zéro allocation `Vec<Vec<f32>>` globale — D015).
    pub async fn scroll_vectors_quantized(
        &self,
        collection_or_alias: &str,
        limit: usize,
        filter: Option<Value>,
    ) -> Result<(Vec<ScrolledPointMeta>, QuantizedUnitVectors), QdrantError> {
        let cap = limit.clamp(1, MAX_STREAM_SCROLL_POINTS);
        let url = format!(
            "{}/collections/{}/points/scroll",
            self.base_url, collection_or_alias
        );

        let mut metas = Vec::with_capacity(cap.min(1024));
        let mut qvecs: Option<QuantizedUnitVectors> = None;
        let mut next_offset: Option<Value> = None;
        let max_pages = (cap / 2).max(160);

        for _ in 0..max_pages {
            let remaining = cap.saturating_sub(metas.len());
            if remaining == 0 {
                break;
            }
            let page_size = remaining.min(STREAM_SCROLL_PAGE_SIZE);
            let mut body = json!({
                "limit": page_size,
                "with_payload": true,
                "with_vector": true
            });
            if let Some(obj) = body.as_object_mut() {
                if let Some(ref f) = filter {
                    obj.insert("filter".to_string(), f.clone());
                }
                if let Some(ref off) = next_offset {
                    obj.insert("offset".to_string(), off.clone());
                }
            }

            let resp = self.http.post(&url).json(&body).send().await?;
            let status = resp.status();
            if status.as_u16() == 404 {
                return Ok((Vec::new(), QuantizedUnitVectors::new(0, 0)));
            }
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(QdrantError::RemoteStatus {
                    status: status.as_u16(),
                    body: text.chars().take(240).collect(),
                });
            }

            let parsed: QdrantScrollResponse = resp.json().await?;
            let page = parsed.result;
            let page_count = page.points.len();
            for raw in page.points {
                let Some(vector) = extract_vector(&raw.vector) else {
                    continue;
                };
                if vector.is_empty() {
                    continue;
                }
                let qv = qvecs
                    .get_or_insert_with(|| QuantizedUnitVectors::new(vector.len(), cap.min(4096)));
                if vector.len() != qv.dim() {
                    continue;
                }
                qv.push_f32(&vector);
                let id_str = match raw.id {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                metas.push(ScrolledPointMeta {
                    id: id_str,
                    payload: raw.payload,
                });
                if metas.len() >= cap {
                    break;
                }
            }

            match page.next_page_offset {
                Some(off) if !off.is_null() && page_count > 0 => {
                    next_offset = Some(off);
                }
                _ => break,
            }
        }

        Ok((
            metas,
            qvecs.unwrap_or_else(|| QuantizedUnitVectors::new(0, 0)),
        ))
    }
}

#[derive(Debug, Deserialize)]
struct QdrantSearchResponse {
    #[serde(default)]
    result: Vec<VectorHit>,
}

#[derive(Debug, Deserialize)]
struct QdrantScrollResponse {
    #[serde(default)]
    result: QdrantScrollPage,
}

#[derive(Debug, Default, Deserialize)]
struct QdrantScrollPage {
    #[serde(default)]
    points: Vec<QdrantRawScrollPoint>,
    #[serde(default)]
    next_page_offset: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct QdrantRawScrollPoint {
    id: Value,
    #[serde(default)]
    payload: Value,
    #[serde(default)]
    vector: Value,
}

/// Extrait le vecteur `Vec<f32>` depuis la représentation JSON Qdrant (tableau simple ou map nommée).
fn extract_vector(raw: &Value) -> Option<Vec<f32>> {
    if let Some(arr) = raw.as_array() {
        return parse_f32_array(arr);
    }
    if let Some(obj) = raw.as_object() {
        if let Some(first_arr) = obj.values().find_map(Value::as_array) {
            return parse_f32_array(first_arr);
        }
    }
    None
}

fn parse_f32_array(arr: &[Value]) -> Option<Vec<f32>> {
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        let num = v.as_f64()?;
        out.push(num as f32);
    }
    Some(out)
}

/// Génère un UUID déterministe (format canonique accepté par Qdrant) sans crate externe (D015).
pub fn deterministic_point_uuid(namespace: &str, key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(namespace.as_bytes());
    hasher.update(b":");
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();
    let hex_str = hex::encode(digest);
    let p1 = hex_str.get(0..8).unwrap_or("00000000");
    let p2 = hex_str.get(8..12).unwrap_or("0000");
    let p3 = hex_str.get(12..16).unwrap_or("0000");
    let p4 = hex_str.get(16..20).unwrap_or("0000");
    let p5 = hex_str.get(20..32).unwrap_or("000000000000");
    format!("{p1}-{p2}-{p3}-{p4}-{p5}")
}

#[cfg(test)]
mod tests {
    use super::deterministic_point_uuid;

    #[test]
    fn generates_stable_uuid_v4_shaped_ids() {
        let a = deterministic_point_uuid("trimtab_default_code", "sym:1");
        let b = deterministic_point_uuid("trimtab_default_code", "sym:1");
        let c = deterministic_point_uuid("trimtab_default_code", "sym:2");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 36);
    }
}
