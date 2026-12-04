use serde_json::{json, Value};

/// Génère le contrat OpenAPI 3.1 compact des endpoints V1 (zéro dépendance lourde, D015).
pub fn openapi_document() -> Value {
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Trimtab API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Contrat HTTP JSON unique du moteur multi-projets Trimtab (Protocole, Boîte d'attentes, Inbox, Paquet Just-In-Time, MCP)."
        },
        "paths": {
            "/healthz": { "get": { "summary": "État de santé SQLite WAL et projets chargés" } },
            "/openapi.json": { "get": { "summary": "Spécification OpenAPI 3.1" } },
            "/mcp": { "post": { "summary": "Endpoint MCP JSON-RPC 2.0 (Streamable HTTP)" } },
            "/v1/projects": { "get": { "summary": "Liste des projets chargés depuis les packs YAML" } },
            "/v1/projects/{project_id}/tasks": {
                "get": { "summary": "Liste bornée des tâches d'un projet (?state=&limit=)" },
                "post": { "summary": "Crée une tâche dans l'état initial triage" }
            },
            "/v1/projects/{project_id}/tasks/{task_id}": {
                "get": { "summary": "Détail d'une tâche" }
            },
            "/v1/projects/{project_id}/tasks/{task_id}/context": {
                "get": { "summary": "Paquet JSON Just-In-Time (règles actives, portes suivantes, attentes bloquantes)" }
            },
            "/v1/projects/{project_id}/tasks/{task_id}/claim": {
                "post": { "summary": "Revendique une tâche (owner_session + verrou optimiste)" }
            },
            "/v1/projects/{project_id}/tasks/{task_id}/release": {
                "post": { "summary": "Libère owner_session sur une tâche" }
            },
            "/v1/projects/{project_id}/tasks/{task_id}/amend": {
                "post": { "summary": "Amende une tâche active" }
            },
            "/v1/projects/{project_id}/tasks/{task_id}/urgent": {
                "post": { "summary": "Push urgence : suspend la tâche parent et crée une tâche urgente liée" }
            },
            "/v1/projects/{project_id}/tasks/{task_id}/transition": {
                "post": { "summary": "Fait évoluer l'état d'une tâche avec vérification des portes et Pop auto si clos" }
            },
            "/v1/projects/{project_id}/tasks/{task_id}/evidences": {
                "post": { "summary": "Enregistre une preuve de porte" }
            },
            "/v1/projects/{project_id}/waits": {
                "get": { "summary": "Liste les attentes utilisateur ouvertes" },
                "post": { "summary": "Ouvre une attente utilisateur typée" }
            },
            "/v1/projects/{project_id}/waits/{wait_id}/resolve": {
                "post": { "summary": "Résout une attente utilisateur (rôle human obligatoire si blocking=true)" }
            },
            "/v1/projects/{project_id}/inbox": {
                "get": { "summary": "Liste les éléments de l'Inbox" },
                "post": { "summary": "Capture une demande annexe dans l'Inbox" }
            },
            "/v1/projects/{project_id}/inbox/{item_id}/promote": {
                "post": { "summary": "Promeut un élément Inbox en tâche" }
            },
            "/v1/projects/{project_id}/inbox/{item_id}/dismiss": {
                "post": { "summary": "Écarte un élément Inbox" }
            },
            "/v1/projects/{project_id}/audit": {
                "get": { "summary": "Consulte le journal d'audit immuable (?entity_id=&limit=)" }
            },
            "/v1/projects/{project_id}/graph/reindex": {
                "post": { "summary": "Indexe incrémentalement un dépôt Git via clone éphémère (tree-sitter + SQLite WAL)" }
            },
            "/v1/projects/{project_id}/graph/search": {
                "get": { "summary": "Recherche bornée de symboles dans le graphe de code (?q=&repo_id=&limit=)" }
            },
            "/v1/projects/{project_id}/graph/symbol": {
                "get": { "summary": "Résout un symbole exact (?name=&repo_id=)" }
            },
            "/v1/projects/{project_id}/graph/callers": {
                "get": { "summary": "Liste les appelants et tests d'un symbole (?symbol=&limit=)" }
            },
            "/v1/projects/{project_id}/graph/callees": {
                "get": { "summary": "Liste les cibles appelées par un symbole (?symbol=&limit=)" }
            },
            "/v1/projects/{project_id}/graph/impact": {
                "get": { "summary": "Analyse d'impact bornée (symboles dépendants et tests à relancer, ?target=&depth=&limit=)" }
            },
            "/v1/projects/{project_id}/memory/index-vault": {
                "post": { "summary": "Indexe le vault Obsidian dans Qdrant (hors 90-Archives et 99-Pieces-jointes) avec bascule atomique par alias" }
            },
            "/v1/projects/{project_id}/memory/sync-code": {
                "post": { "summary": "Synchronise les vecteurs des symboles code SQLite vers Qdrant avec bascule atomique par alias" }
            },
            "/v1/projects/{project_id}/memory/search": {
                "get": { "summary": "Recherche hybride Qdrant (vault + code) et voisinage tests SQLite (?q=&limit=)" }
            },
            "/v1/projects/{project_id}/webhooks/{provider}": {
                "post": { "summary": "Ingère un webhook signé (forgejo, gitea, codeberg, gitlab, github, bitbucket, azure_devops, gogs, generic_git), enfile la réplication et alimente Piliers 1 & 2" }
            },
            "/v1/projects/{project_id}/repos/status": {
                "get": { "summary": "Supervision de l'état de synchronisation et des jobs de réplication d'un projet" }
            },
            "/v1/projects/{project_id}/repos/{repo_id}/sync": {
                "post": { "summary": "Déclenche une réplication ciblée éphémère vers les miroirs d'un dépôt" }
            },
            "/v1/projects/{project_id}/repos/process-jobs": {
                "post": { "summary": "Exécute les jobs de réplication en attente ou en retry" }
            }
        }
    })
}
