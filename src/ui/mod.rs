//! Micro-UI web embarquée (Boîte d'attentes, tâches actives/suspendues, Graphe 2D/3D, Carte PCA 2D — zéro CDN).

use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse};

const INDEX_HTML: &str = include_str!("index.html");
const GRAPH_EXPLORER_JS: &str = include_str!("graph_explorer.js");
const VECTOR_MAP_JS: &str = include_str!("vector_map.js");

pub async fn index_html() -> Html<&'static str> {
    Html(INDEX_HTML)
}

pub async fn graph_explorer_js() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        GRAPH_EXPLORER_JS,
    )
}

pub async fn vector_map_js() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        VECTOR_MAP_JS,
    )
}
