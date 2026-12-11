//! Publication d'un rapport par l'instance, avec le jeton GitHub **de l'utilisateur** (V1.8.1).
//!
//! Chemin optionnel : il ne sert que si l'utilisateur a confié son propre jeton à l'instance
//! (`TRIMTAB_GITHUB_TOKEN_FILE`, sinon `TRIMTAB_GITHUB_TOKEN`). Sans jeton, c'est son agent qui
//! publie avec `gh`. Aucun jeton du mainteneur n'existe, ni ici ni ailleurs.
//!
//! Garde-fous : hôte d'API figé (l'appelant ne fournit aucune URL, donc aucune SSRF),
//! redirections refusées, délai borné, jeton relu à chaque envoi et jamais journalisé, URL
//! renvoyée par GitHub revalidée avant d'être enregistrée.

use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::Client;
use serde_json::Value;
use thiserror::Error;

use crate::exec::redact::redact_and_truncate;
use crate::licensing::REPORT_REPOSITORY;
use crate::security::resolve_secret;

use super::{validate_published_url, ReportKind};

/// Variable (ou `<variable>_FILE`) qui porte le jeton GitHub de l'utilisateur.
pub const TOKEN_ENV: &str = "TRIMTAB_GITHUB_TOKEN";

const GITHUB_API_BASE: &str = "https://api.github.com";
const GITHUB_API_VERSION: &str = "2022-11-28";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
const MAX_ERROR_BYTES: usize = 200;

#[derive(Debug, Error)]
pub enum PublishError {
    #[error("jeton GitHub illisible : vérifie {TOKEN_ENV}_FILE")]
    Token,
    #[error("GitHub injoignable : {0}")]
    Transport(String),
    #[error("GitHub a refusé la publication (HTTP {status}) : {message}")]
    Rejected { status: u16, message: String },
    #[error("réponse GitHub inattendue : {0}")]
    UnexpectedResponse(String),
}

#[derive(Clone)]
enum TokenSource {
    /// Relu à chaque envoi : une rotation du jeton ne demande aucun redémarrage.
    Environment,
    #[cfg(test)]
    Fixed(Option<String>),
}

/// Client de publication GitHub, propre au dépôt des rapports Trimtab.
#[derive(Clone)]
pub struct GithubPublisher {
    http: Client,
    api_base: String,
    token: TokenSource,
}

impl GithubPublisher {
    /// Client de production : API GitHub publique, jeton lu dans l'environnement du processus.
    pub fn from_environment() -> Result<Self, PublishError> {
        Self::build(GITHUB_API_BASE.to_string(), TokenSource::Environment)
    }

    #[cfg(test)]
    pub(crate) fn for_tests(api_base: &str, token: Option<&str>) -> Self {
        Self::build(
            api_base.trim_end_matches('/').to_string(),
            TokenSource::Fixed(token.map(str::to_string)),
        )
        .expect("client HTTP de test")
    }

    fn build(api_base: String, token: TokenSource) -> Result<Self, PublishError> {
        let http = Client::builder()
            .redirect(Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("trimtab/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| PublishError::Transport(e.to_string()))?;
        Ok(Self {
            http,
            api_base,
            token,
        })
    }

    fn token(&self) -> Result<Option<String>, PublishError> {
        match &self.token {
            TokenSource::Environment => resolve_secret(TOKEN_ENV).map_err(|_| PublishError::Token),
            #[cfg(test)]
            TokenSource::Fixed(token) => Ok(token.clone()),
        }
    }

    /// Vrai si l'utilisateur a confié un jeton à l'instance (même illisible : l'erreur sera
    /// signalée au moment de publier plutôt que masquée).
    pub fn is_configured(&self) -> bool {
        !matches!(self.token(), Ok(None))
    }

    /// Publie le rapport et renvoie son URL validée, ou `None` si aucun jeton n'est configuré.
    pub async fn publish(
        &self,
        kind: ReportKind,
        payload: &Value,
    ) -> Result<Option<String>, PublishError> {
        let Some(token) = self.token()? else {
            return Ok(None);
        };
        let url = format!(
            "{}/repos/{REPORT_REPOSITORY}/{}",
            self.api_base,
            kind.api_path()
        );
        let response = self
            .http
            .post(&url)
            .bearer_auth(token)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", GITHUB_API_VERSION)
            .json(payload)
            .send()
            .await
            .map_err(|e| PublishError::Transport(e.without_url().to_string()))?;

        let status = response.status();
        if response
            .content_length()
            .is_some_and(|len| len > MAX_RESPONSE_BYTES)
        {
            return Err(PublishError::UnexpectedResponse(
                "réponse trop volumineuse".to_string(),
            ));
        }
        let body = response
            .bytes()
            .await
            .map_err(|e| PublishError::Transport(e.without_url().to_string()))?;
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if !status.is_success() {
            let message = parsed
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("aucun détail fourni");
            return Err(PublishError::Rejected {
                status: status.as_u16(),
                message: redact_and_truncate(message, MAX_ERROR_BYTES),
            });
        }
        let html_url = parsed
            .get("html_url")
            .and_then(Value::as_str)
            .ok_or_else(|| PublishError::UnexpectedResponse("champ html_url absent".to_string()))?;
        validate_published_url(kind, html_url)
            .map(Some)
            .map_err(|_| PublishError::UnexpectedResponse("URL hors du dépôt attendu".to_string()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Arc, Mutex};

    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode, Uri};
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::json;

    use super::*;

    /// Requête reçue par le faux serveur GitHub.
    #[derive(Debug, Clone, Default)]
    pub(crate) struct Received {
        pub path: String,
        pub authorization: String,
        pub api_version: String,
        pub body: Value,
    }

    #[derive(Clone)]
    struct Mock {
        received: Arc<Mutex<Vec<Received>>>,
        status: StatusCode,
        reply: Value,
    }

    async fn capture(
        State(mock): State<Mock>,
        uri: Uri,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> (StatusCode, [(&'static str, &'static str); 1], Json<Value>) {
        let header = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        mock.received.lock().expect("verrou").push(Received {
            path: uri.path().to_string(),
            authorization: header("authorization"),
            api_version: header("x-github-api-version"),
            body,
        });
        // L'en-tête Location vérifie qu'aucune redirection n'est suivie.
        (
            mock.status,
            [("location", "http://127.0.0.1:1/ailleurs")],
            Json(mock.reply),
        )
    }

    /// Démarre un faux GitHub local et renvoie son adresse et le journal des requêtes reçues.
    pub(crate) async fn mock_github(
        status: StatusCode,
        reply: Value,
    ) -> (String, Arc<Mutex<Vec<Received>>>) {
        let received = Arc::new(Mutex::new(Vec::new()));
        let mock = Mock {
            received: Arc::clone(&received),
            status,
            reply,
        };
        let app = Router::new()
            .route("/repos/{owner}/{repo}/issues", post(capture))
            .route(
                "/repos/{owner}/{repo}/security-advisories/reports",
                post(capture),
            )
            .with_state(mock);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("écoute locale");
        let addr = listener.local_addr().expect("adresse");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), received)
    }

    /// Jeton factice assemblé à l'exécution : aucun motif de secret dans le dépôt.
    pub(crate) fn fake_token() -> String {
        ["gh", "p_", "FAKEfake0123FAKEfake0123FAKEfake0123"].concat()
    }

    #[tokio::test]
    async fn publishes_an_issue_with_the_users_token_and_returns_the_validated_url() {
        let issue_url = format!("https://github.com/{REPORT_REPOSITORY}/issues/42");
        let (base, received) =
            mock_github(StatusCode::CREATED, json!({ "html_url": issue_url })).await;
        let token = fake_token();
        let publisher = GithubPublisher::for_tests(&base, Some(&token));
        assert!(publisher.is_configured());

        let payload = json!({ "title": "[auto] essai", "body": "corps", "labels": ["bug"] });
        let url = publisher
            .publish(ReportKind::Bug, &payload)
            .await
            .expect("publication");
        assert_eq!(url.as_deref(), Some(issue_url.as_str()));

        let seen = received.lock().expect("verrou").clone();
        assert_eq!(seen.len(), 1);
        let request = seen.first().expect("requête");
        assert_eq!(
            request.path,
            format!("/repos/{REPORT_REPOSITORY}/issues"),
            "seul le dépôt des rapports est visé"
        );
        assert_eq!(request.authorization, format!("Bearer {token}"));
        assert_eq!(request.api_version, GITHUB_API_VERSION);
        assert_eq!(request.body, payload);
    }

    #[tokio::test]
    async fn security_reports_go_to_the_private_advisory_endpoint() {
        let advisory = format!(
            "https://github.com/{REPORT_REPOSITORY}/security/advisories/GHSA-2345-cfgh-jmpq"
        );
        let (base, received) =
            mock_github(StatusCode::CREATED, json!({ "html_url": advisory })).await;
        let publisher = GithubPublisher::for_tests(&base, Some(&fake_token()));
        let url = publisher
            .publish(ReportKind::Security, &json!({ "summary": "s" }))
            .await
            .expect("publication");
        assert_eq!(url.as_deref(), Some(advisory.as_str()));
        let seen = received.lock().expect("verrou").clone();
        assert_eq!(
            seen.first().map(|r| r.path.clone()),
            Some(format!(
                "/repos/{REPORT_REPOSITORY}/security-advisories/reports"
            ))
        );
    }

    #[tokio::test]
    async fn without_token_nothing_is_sent() {
        let (base, received) = mock_github(StatusCode::CREATED, json!({})).await;
        let publisher = GithubPublisher::for_tests(&base, None);
        assert!(!publisher.is_configured());
        let url = publisher
            .publish(ReportKind::Bug, &json!({}))
            .await
            .expect("sans jeton");
        assert!(url.is_none());
        assert!(received.lock().expect("verrou").is_empty());
    }

    #[tokio::test]
    async fn refusals_redirects_and_foreign_urls_are_errors_without_leaking_the_token() {
        let token = fake_token();

        // Refus GitHub : le message est repris, borné et masqué.
        let reply = json!({ "message": format!("Bad credentials {token}") });
        let (base, _) = mock_github(StatusCode::UNAUTHORIZED, reply).await;
        let err = GithubPublisher::for_tests(&base, Some(&token))
            .publish(ReportKind::Bug, &json!({}))
            .await
            .expect_err("refus");
        assert!(matches!(err, PublishError::Rejected { status: 401, .. }));
        assert!(!err.to_string().contains(&token), "{err}");

        // Redirection : jamais suivie (le jeton ne part pas vers un autre hôte).
        let (base, received) = mock_github(StatusCode::FOUND, json!({})).await;
        let err = GithubPublisher::for_tests(&base, Some(&token))
            .publish(ReportKind::Bug, &json!({}))
            .await
            .expect_err("redirection");
        assert!(matches!(err, PublishError::Rejected { status: 302, .. }));
        assert_eq!(received.lock().expect("verrou").len(), 1);

        // URL renvoyée hors du dépôt attendu, ou issue publique pour une faille : refusée.
        for (kind, html_url) in [
            (
                ReportKind::Bug,
                "https://exemple.invalid/issues/1".to_string(),
            ),
            (
                ReportKind::Security,
                format!("https://github.com/{REPORT_REPOSITORY}/issues/7"),
            ),
        ] {
            let (base, _) = mock_github(StatusCode::CREATED, json!({ "html_url": html_url })).await;
            let err = GithubPublisher::for_tests(&base, Some(&token))
                .publish(kind, &json!({}))
                .await
                .expect_err("URL étrangère");
            assert!(matches!(err, PublishError::UnexpectedResponse(_)), "{err}");
        }
    }
}
