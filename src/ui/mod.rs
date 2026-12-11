//! Micro-UI web embarquée modulaire (Boîte d'attentes, tâches actives/suspendues,
//! Graphe WebGL2/WebGPU LOD, Carte Vectorielle UMAP/PCA 2D/3D, Télescope Sémantique — zéro CDN).

use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse};

const INDEX_HTML: &str = include_str!("index.html");
const TOKENS_CSS: &str = include_str!("tokens.css");
const COMPONENTS_CSS: &str = include_str!("components.css");
const APP_JS: &str = include_str!("app.js");
const MATH_VIZ_JS: &str = include_str!("math_viz.js");
const RENDER_ENGINE_JS: &str = include_str!("render_engine.js");
const GRAPH_EXPLORER_JS: &str = include_str!("graph_explorer.js");
const VECTOR_MAP_JS: &str = include_str!("vector_map.js");
const EXPERIENCE_CSS: &str = include_str!("experience.css");
const EXPERIENCE_JS: &str = include_str!("experience.js");

pub async fn index_html() -> Html<&'static str> {
    Html(INDEX_HTML)
}

pub async fn tokens_css() -> impl IntoResponse {
    css_asset(TOKENS_CSS)
}

pub async fn components_css() -> impl IntoResponse {
    css_asset(COMPONENTS_CSS)
}

pub async fn app_js() -> impl IntoResponse {
    js_asset(APP_JS)
}

pub async fn math_viz_js() -> impl IntoResponse {
    js_asset(MATH_VIZ_JS)
}

pub async fn render_engine_js() -> impl IntoResponse {
    js_asset(RENDER_ENGINE_JS)
}

pub async fn graph_explorer_js() -> impl IntoResponse {
    js_asset(GRAPH_EXPLORER_JS)
}

pub async fn vector_map_js() -> impl IntoResponse {
    js_asset(VECTOR_MAP_JS)
}

pub async fn experience_css() -> impl IntoResponse {
    css_asset(EXPERIENCE_CSS)
}

pub async fn experience_js() -> impl IntoResponse {
    js_asset(EXPERIENCE_JS)
}

fn css_asset(body: &'static str) -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
}

fn js_asset(body: &'static str) -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
}
