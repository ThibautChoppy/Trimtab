//! Commande `trimtab init` : génère `.env`, un squelette `packs/<projet>/` prêt à l'emploi
//! et un guide Zitadel / OpenBao / Qdrant / Prometheus prêt à copier (zéro couplage métier, D001).

use std::path::{Path, PathBuf};

use clap::Args;
use serde::Serialize;

const DEFAULT_PROTOCOLS_YAML: &str = include_str!("../../packs/default/protocols.yaml");
const DEFAULT_RULES_YAML: &str = include_str!("../../packs/default/rules.yaml");
const DEFAULT_INFERENCE_YAML: &str = include_str!("../../packs/default/inference.example.yaml");
const DEFAULT_REPOS_YAML: &str = include_str!("../../packs/default/repos.example.yaml");

const TPL_VAULT_ACCUEIL: &str = include_str!("../../templates/project-vault/00-Accueil.md");
const TPL_VAULT_GOUVERNANCE: &str =
    include_str!("../../templates/project-vault/01-Plan-et-Securite/00-Gouvernance-et-Regles.md");
const TPL_VAULT_DEPOTS: &str = include_str!("../../templates/project-vault/02-Depots/00-Depots.md");
const TPL_VAULT_VAULTS: &str = include_str!("../../templates/project-vault/03-Vaults/00-Vaults.md");
const TPL_VAULT_CATALOGUE: &str =
    include_str!("../../templates/project-vault/04-Ressources/00-Catalogue.md");
const TPL_VAULT_RADAR: &str =
    include_str!("../../templates/project-vault/05-Radar-Veille/00-Veille-Tech.md");
const TPL_VAULT_PACK_YAML: &str = include_str!("../../templates/project-vault/pack/pack.yaml");
const TPL_VAULT_PROTOCOLS_YAML: &str =
    include_str!("../../templates/project-vault/pack/protocols.yaml");
const TPL_VAULT_RULES_YAML: &str = include_str!("../../templates/project-vault/pack/rules.yaml");
const TPL_VAULT_REPOS_YAML: &str = include_str!("../../templates/project-vault/pack/repos.yaml");
const TPL_VAULT_RESOURCES_YAML: &str =
    include_str!("../../templates/project-vault/pack/resources.yaml");
const TPL_VAULT_INFERENCE_YAML: &str =
    include_str!("../../templates/project-vault/pack/inference.yaml");

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Identifiant du projet à initialiser (ex. `mon-projet`, lettres/chiffres/`-`/`_`).
    #[arg(long, default_value = "mon-projet")]
    pub project: String,

    /// Nom lisible du projet dans l'interface Trimtab.
    #[arg(long)]
    pub name: Option<String>,

    /// Répertoire cible où créer `.env` et `packs/<projet>/`.
    #[arg(long, default_value = ".")]
    pub dir: PathBuf,

    /// Instancie un Vault Obsidian Projet complet (template open-source Step 0) dans ce dossier.
    #[arg(long)]
    pub vault: Option<PathBuf>,

    /// Pré-remplit la section OIDC / Zitadel dans `.env`.
    #[arg(long)]
    pub with_oidc: bool,

    /// Pré-remplit la section secrets `*_FILE` (OpenBao / Docker secrets) et Qdrant externe dans `.env`.
    #[arg(long)]
    pub with_openbao: bool,

    /// Autorise l'écrasement des fichiers existants.
    #[arg(long)]
    pub force: bool,

    /// Affiche le résultat au format JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Serialize)]
pub struct InitReport {
    pub project_id: String,
    pub target_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault_dir: Option<String>,
    pub created: Vec<String>,
    pub skipped: Vec<String>,
}

pub fn handle_init_cmd(args: InitArgs) -> Result<(), Box<dyn std::error::Error>> {
    let report = run_init(&args)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "Initialisation Trimtab terminée pour le projet '{}' dans {} :",
            report.project_id, report.target_dir
        );
        for f in &report.created {
            println!("  [+] {f}");
        }
        for f in &report.skipped {
            println!("  [=] {f} (déjà présent, conservé — utilisez --force pour remplacer)");
        }
        println!();
        println!("Prochaines étapes :");
        println!("  1. Vérifiez .env puis démarrez : docker compose up -d --build");
        println!("  2. Lancez le diagnostic : trimtab doctor");
        println!(
            "  3. Consultez packs/{}/GUIDE-BOOTSTRAP.md pour Zitadel (PKCE) & OpenBao (*_FILE).",
            report.project_id
        );
    }
    Ok(())
}

pub fn run_init(args: &InitArgs) -> Result<InitReport, Box<dyn std::error::Error>> {
    let project_id = args.project.trim();
    if project_id.is_empty()
        || !project_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "identifiant de projet invalide '{project_id}' : utilisez uniquement [a-zA-Z0-9_-]"
        )
        .into());
    }

    let project_name = args
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(project_id);

    let pack_dir = args.dir.join("packs").join(project_id);
    std::fs::create_dir_all(&pack_dir)?;

    let mut created = Vec::new();
    let mut skipped = Vec::new();

    let env_content = render_env_template(
        project_id,
        args.with_oidc,
        args.with_openbao,
        args.vault.as_deref(),
    );
    write_managed(
        &args.dir.join(".env"),
        &env_content,
        args.force,
        &mut created,
        &mut skipped,
    )?;

    let pack_yaml = render_pack_yaml(project_id, project_name, args.vault.is_some());
    write_managed(
        &pack_dir.join("pack.yaml"),
        &pack_yaml,
        args.force,
        &mut created,
        &mut skipped,
    )?;
    write_managed(
        &pack_dir.join("protocols.yaml"),
        DEFAULT_PROTOCOLS_YAML,
        args.force,
        &mut created,
        &mut skipped,
    )?;
    write_managed(
        &pack_dir.join("rules.yaml"),
        DEFAULT_RULES_YAML,
        args.force,
        &mut created,
        &mut skipped,
    )?;
    write_managed(
        &pack_dir.join("inference.yaml"),
        DEFAULT_INFERENCE_YAML,
        args.force,
        &mut created,
        &mut skipped,
    )?;
    write_managed(
        &pack_dir.join("repos.yaml"),
        DEFAULT_REPOS_YAML,
        args.force,
        &mut created,
        &mut skipped,
    )?;
    write_managed(
        &pack_dir.join("resources.yaml"),
        &render_tpl(TPL_VAULT_RESOURCES_YAML, project_id, project_name),
        args.force,
        &mut created,
        &mut skipped,
    )?;

    let guide = render_bootstrap_guide(project_id);
    write_managed(
        &pack_dir.join("GUIDE-BOOTSTRAP.md"),
        &guide,
        args.force,
        &mut created,
        &mut skipped,
    )?;

    let vault_dir_str = if let Some(ref vault_root) = args.vault {
        instantiate_project_vault(
            vault_root,
            project_id,
            project_name,
            args.force,
            &mut created,
            &mut skipped,
        )?;
        Some(vault_root.display().to_string())
    } else {
        None
    };

    Ok(InitReport {
        project_id: project_id.to_string(),
        target_dir: args.dir.display().to_string(),
        vault_dir: vault_dir_str,
        created,
        skipped,
    })
}

fn render_tpl(tpl: &str, project_id: &str, project_name: &str) -> String {
    tpl.replace("{{PROJECT_ID}}", project_id)
        .replace("{{PROJECT_NAME}}", project_name)
}

/// Instancie le template open-source complet de « Vault Projet Trimtab » dans `vault_root`.
pub fn instantiate_project_vault(
    vault_root: &Path,
    project_id: &str,
    project_name: &str,
    force: bool,
    created: &mut Vec<String>,
    skipped: &mut Vec<String>,
) -> Result<(), std::io::Error> {
    let files: &[(&str, &str)] = &[
        ("00-Accueil.md", TPL_VAULT_ACCUEIL),
        (
            "01-Plan-et-Securite/00-Gouvernance-et-Regles.md",
            TPL_VAULT_GOUVERNANCE,
        ),
        ("02-Depots/00-Depots.md", TPL_VAULT_DEPOTS),
        ("03-Vaults/00-Vaults.md", TPL_VAULT_VAULTS),
        ("04-Ressources/00-Catalogue.md", TPL_VAULT_CATALOGUE),
        ("05-Radar-Veille/00-Veille-Tech.md", TPL_VAULT_RADAR),
        ("pack/pack.yaml", TPL_VAULT_PACK_YAML),
        ("pack/protocols.yaml", TPL_VAULT_PROTOCOLS_YAML),
        ("pack/rules.yaml", TPL_VAULT_RULES_YAML),
        ("pack/repos.yaml", TPL_VAULT_REPOS_YAML),
        ("pack/resources.yaml", TPL_VAULT_RESOURCES_YAML),
        ("pack/inference.yaml", TPL_VAULT_INFERENCE_YAML),
    ];

    for (rel, tpl) in files {
        let dest = vault_root.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let rendered = render_tpl(tpl, project_id, project_name);
        write_managed(&dest, &rendered, force, created, skipped)?;
    }
    Ok(())
}

fn write_managed(
    path: &Path,
    content: &str,
    force: bool,
    created: &mut Vec<String>,
    skipped: &mut Vec<String>,
) -> Result<(), std::io::Error> {
    if path.exists() && !force {
        skipped.push(path.display().to_string());
        return Ok(());
    }
    std::fs::write(path, content)?;
    created.push(path.display().to_string());
    Ok(())
}

fn render_pack_yaml(project_id: &str, project_name: &str, with_vault: bool) -> String {
    let vault_block = if with_vault {
        format!(
            r#"vaults:
  - id: principal
    name: "Vault {project_name}"
    path: "/vault"
    role: docs"#
        )
    } else {
        r#"# Multi-vaults Obsidian confinés sous TRIMTAB_VAULT_ROOT (défaut /vault monté via TRIMTAB_VAULT_DIR).
# vaults:
#   - id: principal
#     name: "Vault principal"
#     path: "/vault"
#     role: docs"#
            .to_string()
    };
    format!(
        r#"version: 1
id: {project_id}-v1
project_id: {project_id}
name: "{project_name}"
description: "Pack déclaratif Trimtab du projet {project_name}."
{vault_block}
files:
  protocols: protocols.yaml
  rules: rules.yaml
  inference: inference.yaml
  repos: repos.yaml
  resources: resources.yaml
"#
    )
}

fn render_env_template(
    project_id: &str,
    with_oidc: bool,
    with_openbao: bool,
    vault_dir: Option<&Path>,
) -> String {
    let oidc_block = if with_oidc {
        r#"TRIMTAB_OIDC_ISSUER=https://auth.exemple.local
TRIMTAB_OIDC_CLIENT_ID=A_RENSEIGNER_CLIENT_ID_PKCE
TRIMTAB_OIDC_AUDIENCE=
TRIMTAB_OIDC_SCOPES="openid profile email urn:zitadel:iam:org:project:roles"
TRIMTAB_OIDC_ROLE_CLAIM=urn:zitadel:iam:org:project:roles
TRIMTAB_OIDC_HUMAN_ROLE=human
TRIMTAB_OIDC_AGENT_ROLE=agent"#
    } else {
        r#"# TRIMTAB_OIDC_ISSUER=https://auth.exemple.local
# TRIMTAB_OIDC_CLIENT_ID=A_RENSEIGNER_CLIENT_ID_PKCE
# TRIMTAB_OIDC_AUDIENCE=
# TRIMTAB_OIDC_SCOPES="openid profile email urn:zitadel:iam:org:project:roles"
# TRIMTAB_OIDC_ROLE_CLAIM=urn:zitadel:iam:org:project:roles
# TRIMTAB_OIDC_HUMAN_ROLE=human
# TRIMTAB_OIDC_AGENT_ROLE=agent"#
    };

    let vault_line = match vault_dir {
        Some(v) => format!("TRIMTAB_VAULT_DIR={}", v.display()),
        None if with_openbao => "TRIMTAB_VAULT_DIR=./vault".to_string(),
        None => "# TRIMTAB_VAULT_DIR=./vault".to_string(),
    };
    let openbao_block = if with_openbao {
        format!(
            r#"TRIMTAB_SECRETS_DIR=/run/secrets
{vault_line}
# Pour utiliser un Qdrant déjà déployé, renseignez son URL et lancez :
#   docker compose --profile external-qdrant up -d trimtab-external-qdrant
TRIMTAB_QDRANT_URL=http://qdrant-externe:6333"#
        )
    } else {
        format!(
            r#"# TRIMTAB_SECRETS_DIR=/run/secrets
{vault_line}
TRIMTAB_QDRANT_URL=http://qdrant:6333"#
        )
    };

    format!(
        r#"# Configuration Trimtab — Projet `{project_id}`
# Ne commitez jamais ce fichier s'il contient des secrets réels.
# Tous les secrets supportent en priorité la variante `<VAR>_FILE` (OpenBao / Docker secrets).

TRIMTAB_PORT=7420
TRIMTAB_PACKS_DIR=./packs
TRIMTAB_LLM_MODE=off
TRIMTAB_REPLICATION_POLL_SECS=30
TRIMTAB_CARGO_FEATURES=
RUST_LOG=trimtab=info

# --- Qdrant, Secrets (*_FILE) et Vault optionnel ---
{openbao_block}

# --- Authentification OIDC / Zitadel (laisser commenté pour le mode solo local) ---
{oidc_block}

# --- Ports Qdrant embarqué (mode par défaut) ---
QDRANT_HTTP_PORT=6333
QDRANT_GRPC_PORT=6334
"#
    )
}

fn render_bootstrap_guide(project_id: &str) -> String {
    format!(
        r#"# Guide de bootstrap — Projet `{project_id}`

## 1. Démarrage solo local (2 minutes)

```bash
docker compose up -d --build
docker compose exec -T trimtab trimtab doctor
```

Ouvrez ensuite `http://127.0.0.1:7420/`.

## 2. Configurer Zitadel (OIDC PKCE + rôles `human` / `agent`)

1. Créez un projet dans Zitadel avec deux rôles : `human` et `agent`.
2. Créez une application **User Agent** (méthode **PKCE**, sans client secret) :
   - **Redirect URI** : `https://<votre-domaine-trimtab>/auth/callback` (ou `http://127.0.0.1:7420/auth/callback` en local)
   - **Post Logout URI** : `https://<votre-domaine-trimtab>/`
   - Activez **Access Token JWT** et **Assert Roles on Authentication** (claim `urn:zitadel:iam:org:project:roles`).
3. Pour vos agents automatisés (API/MCP), créez un **Machine User** ou service account portant uniquement le rôle `agent` (jamais `human`).
4. Renseignez dans `.env` :

```env
TRIMTAB_OIDC_ISSUER=https://auth.votre-domaine.tld
TRIMTAB_OIDC_CLIENT_ID=<client_id_application_pkce>
TRIMTAB_OIDC_ROLE_CLAIM=urn:zitadel:iam:org:project:roles
TRIMTAB_OIDC_HUMAN_ROLE=human
TRIMTAB_OIDC_AGENT_ROLE=agent
```

## 3. Configurer OpenBao / Docker secrets (`*_FILE`)

Montez vos fichiers secrets en lecture seule dans `/run/secrets` (`TRIMTAB_SECRETS_DIR`) et référencez-les via la variante `*_FILE` :

```env
TRIMTAB_SECRETS_DIR=/srv/openbao/rendered-secrets
FORGE_TOKEN_FILE=/run/secrets/forge_token
GITHUB_TOKEN_FILE=/run/secrets/github_token
WEBHOOK_SECRET_FILE=/run/secrets/webhook_secret
```

Dans `repos.yaml`, référencez simplement le nom de base (`token_env: FORGE_TOKEN`) : Trimtab lit automatiquement `FORGE_TOKEN_FILE` en priorité.

## 4. Raccorder un Qdrant externe déjà déployé

```bash
TRIMTAB_QDRANT_URL=http://qdrant-externe:6333 \
  docker compose --profile external-qdrant up -d trimtab-external-qdrant
```

## 5. Scraping Prometheus / VictoriaMetrics

Exposition native sans authentification sur `GET /metrics` (`text/plain; version=0.0.4`) :

```yaml
scrape_configs:
  - job_name: trimtab
    static_configs:
      - targets: ["trimtab:7420"]
```

## 6. Ré-indexation multi-dépôts & Vault

```bash
# Ré-indexer tous les dépôts `codegraph.enabled: true` de `repos.yaml`
curl -X POST http://127.0.0.1:7420/v1/projects/{project_id}/graph/reindex \
  -H "Content-Type: application/json" -d '{{"all": true}}'

# Indexer le vault configuré dans `pack.yaml:vault_dir`
curl -X POST http://127.0.0.1:7420/v1/projects/{project_id}/memory/index-vault \
  -H "Content-Type: application/json" -d '{{}}'
```
"#
    )
}
