//! Micro-UI web embarquée (Boîte d'attentes, tâches actives/suspendues, Inbox — zéro CDN).

use axum::response::Html;

const INDEX_HTML: &str = include_str!("index.html");

pub async fn index_html() -> Html<&'static str> {
    Html(INDEX_HTML)
}
