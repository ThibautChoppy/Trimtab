//! Rapports automatiques sur Trimtab lui-même (V1.8.1).
//!
//! Chaîne **auditée → vérifiée → documentée** avant toute publication :
//! 1. *Audit* : chaque champ passe par le filtre anti-fuite (`exec::redact`), est borné en taille
//!    et nettoyé des caractères de contrôle ; le nombre de masquages est conservé.
//! 2. *Vérification* : étapes de reproduction et comportement observé obligatoires, version de
//!    Trimtab identique à celle qui tourne, empreinte SHA-256 anti-doublon.
//! 3. *Documentation* : corps Markdown aligné sur `.github/ISSUE_TEMPLATE/bug.yml`, prêt à publier.
//!
//! La publication est faite par l'agent de l'utilisateur, avec **sa propre identité GitHub**
//! (`gh` ou lien pré-rempli) : l'instance ne détient aucun jeton. Une faille de sécurité ne part
//! **jamais** en issue publique : elle passe par un GitHub Security Advisory privé.

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::domain::{ActorContext, JitRule, TaskContextPacket};
use crate::exec::redact::{redact_secrets, truncate_utf8_bytes, REDACTED_MARKER};
use crate::licensing::flags::{SELF_REPORT_BUGS, SELF_REPORT_SECURITY};
use crate::licensing::{LicensingEngine, LicensingError, REPORT_REPOSITORY};
use crate::pack::RuleLevel;
use crate::storage::{Database, StorageError};

const MAX_TITLE_BYTES: usize = 160;
const MAX_FIELD_BYTES: usize = 8 * 1024;
const MAX_EVIDENCE_BYTES: usize = 16 * 1024;
/// Longueur maximale d'un lien `issues/new` pré-rempli (limite pratique des navigateurs).
const MAX_PREFILLED_URL: usize = 7_500;

#[derive(Debug, Error)]
pub enum ReportError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Licensing(#[from] LicensingError),
    #[error("{0}")]
    Disabled(String),
    #[error("rapport invalide : {0}")]
    Invalid(String),
    #[error("rapport introuvable : '{0}'")]
    NotFound(String),
}

impl From<rusqlite::Error> for ReportError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Storage(StorageError::Sqlite(err))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    Bug,
    Security,
}

impl ReportKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::Security => "security",
        }
    }
    pub fn from_str_slug(raw: &str) -> Option<Self> {
        match raw.trim() {
            "bug" => Some(Self::Bug),
            "security" | "securite" | "sécurité" => Some(Self::Security),
            _ => None,
        }
    }
    const fn flag(self) -> &'static str {
        match self {
            Self::Bug => SELF_REPORT_BUGS,
            Self::Security => SELF_REPORT_SECURITY,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportSeverity {
    Low,
    Medium,
    High,
    Critical,
}

impl ReportSeverity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }
    pub fn from_str_slug(raw: &str) -> Option<Self> {
        match raw.trim() {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "critical" => Some(Self::Critical),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    Verified,
    Rejected,
    Duplicate,
    Published,
}

impl ReportStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Rejected => "rejected",
            Self::Duplicate => "duplicate",
            Self::Published => "published",
        }
    }
    fn from_db(raw: &str) -> Self {
        match raw {
            "rejected" => Self::Rejected,
            "duplicate" => Self::Duplicate,
            "published" => Self::Published,
            _ => Self::Verified,
        }
    }
}

/// Brouillon soumis par un agent (`report_trimtab_issue`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReportDraft {
    pub kind: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub component: String,
    pub severity: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub steps_to_reproduce: String,
    #[serde(default)]
    pub expected: String,
    #[serde(default)]
    pub actual: String,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub environment: String,
    /// Version de Trimtab observée par l'agent (`/healthz`) ; doit être la version courante.
    pub trimtab_version: Option<String>,
    pub project_id: Option<String>,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportAudit {
    pub redactions: u32,
    pub truncated_fields: Vec<&'static str>,
    pub checks: Vec<ReportCheck>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportCheck {
    pub id: &'static str,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrimtabReport {
    pub id: String,
    pub kind: ReportKind,
    pub status: ReportStatus,
    pub fingerprint: String,
    pub title: String,
    pub component: String,
    pub severity: String,
    pub trimtab_version: String,
    pub edition: String,
    pub body_markdown: String,
    pub redactions: i64,
    pub audit: serde_json::Value,
    pub project_id: Option<String>,
    pub task_id: Option<String>,
    pub duplicate_of: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub published_url: Option<String>,
    pub published_by: Option<String>,
    pub published_at: Option<String>,
}

/// Instructions de publication renvoyées à l'agent.
#[derive(Debug, Clone, Serialize)]
pub struct PublishInstructions {
    pub channel: &'static str,
    pub repository: &'static str,
    /// Lien web pré-rempli (issue) ou formulaire d'advisory privé.
    pub web_url: String,
    /// Commande `gh` à exécuter avec l'identité GitHub de l'utilisateur (corps lu sur stdin).
    pub gh_command: String,
    pub labels: Vec<&'static str>,
    pub must_publish: bool,
    pub then: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportOutcome {
    pub report: TrimtabReport,
    pub audit: ReportAudit,
    pub publish: Option<PublishInstructions>,
    pub message: String,
}

#[derive(Clone)]
pub struct ReportingEngine {
    db: Database,
    licensing: LicensingEngine,
}

impl ReportingEngine {
    pub fn new(db: Database, licensing: LicensingEngine) -> Self {
        Self { db, licensing }
    }

    /// Indique si le rapport d'un type est actif (édition + flags).
    pub fn is_active(&self, kind: ReportKind) -> bool {
        self.licensing.is_enabled(kind.flag()).unwrap_or(false)
    }

    /// Audite, vérifie et documente un rapport, puis l'enregistre.
    pub fn submit(
        &self,
        actor: &ActorContext,
        draft: ReportDraft,
    ) -> Result<ReportOutcome, ReportError> {
        let kind = draft
            .kind
            .as_deref()
            .map(|k| {
                ReportKind::from_str_slug(k).ok_or_else(|| {
                    ReportError::Invalid(format!("type inconnu : '{k}' (bug|security)"))
                })
            })
            .transpose()?
            .unwrap_or(ReportKind::Bug);
        if !self.is_active(kind) {
            return Err(ReportError::Disabled(format!(
                "le rapport automatique '{}' est désactivé sur cette instance (édition commerciale : activable par le groupe '{}')",
                kind.as_str(),
                self.licensing.admin_group()
            )));
        }
        let severity = match draft.severity.as_deref() {
            Some(raw) => ReportSeverity::from_str_slug(raw).ok_or_else(|| {
                ReportError::Invalid(format!(
                    "sévérité inconnue : '{raw}' (low|medium|high|critical)"
                ))
            })?,
            None if kind == ReportKind::Security => ReportSeverity::High,
            None => ReportSeverity::Medium,
        };

        // 1. Audit : masquage des secrets, bornes, caractères de contrôle.
        let mut redactions: u32 = 0;
        let mut truncated: Vec<&'static str> = Vec::new();
        let mut clean = |name: &'static str, raw: &str, max: usize| -> String {
            let sanitized: String = raw
                .chars()
                .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
                .collect();
            let redacted = redact_secrets(sanitized.trim());
            let added = redacted
                .matches(REDACTED_MARKER)
                .count()
                .saturating_sub(sanitized.matches(REDACTED_MARKER).count());
            redactions = redactions.saturating_add(u32::try_from(added).unwrap_or(u32::MAX));
            let (value, cut) = truncate_utf8_bytes(&redacted, max);
            if cut {
                truncated.push(name);
            }
            value
        };
        let title = clean(
            "title",
            &draft.title.replace(['\n', '\r'], " "),
            MAX_TITLE_BYTES,
        );
        let component = clean("component", &draft.component, 64);
        let summary = clean("summary", &draft.summary, MAX_FIELD_BYTES);
        let steps = clean(
            "steps_to_reproduce",
            &draft.steps_to_reproduce,
            MAX_FIELD_BYTES,
        );
        let expected = clean("expected", &draft.expected, MAX_FIELD_BYTES);
        let actual = clean("actual", &draft.actual, MAX_FIELD_BYTES);
        let evidence = clean("evidence", &draft.evidence, MAX_EVIDENCE_BYTES);
        let environment = clean("environment", &draft.environment, MAX_FIELD_BYTES);

        // 2. Vérification.
        let current_version = env!("CARGO_PKG_VERSION");
        let observed = draft
            .trimtab_version
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(current_version)
            .trim_start_matches('v')
            .to_string();
        let component_value = if component.is_empty() {
            "inconnu".to_string()
        } else {
            component.to_ascii_lowercase()
        };
        let checks = vec![
            ReportCheck {
                id: "title",
                passed: title.chars().count() >= 8,
                detail: "titre explicite d'au moins 8 caractères".to_string(),
            },
            ReportCheck {
                id: "reproduction",
                passed: steps.chars().count() >= 10,
                detail: "étapes de reproduction minimales fournies".to_string(),
            },
            ReportCheck {
                id: "observed_behaviour",
                passed: !actual.is_empty(),
                detail: "comportement observé décrit".to_string(),
            },
            ReportCheck {
                id: "version",
                passed: observed == current_version,
                detail: format!(
                    "version observée {observed}, version en service {current_version}"
                ),
            },
        ];
        let fingerprint = fingerprint(kind, &component_value, &title);
        let audit = ReportAudit {
            redactions,
            truncated_fields: truncated,
            checks,
        };
        let verified = audit.checks.iter().all(|c| c.passed);

        // 3. Documentation.
        let edition = self.licensing.edition();
        let body = render_body(
            kind,
            severity,
            &RenderInput {
                summary: &summary,
                steps: &steps,
                expected: &expected,
                actual: &actual,
                evidence: &evidence,
                environment: &environment,
                component: &component_value,
                version: current_version,
                edition: edition.as_str(),
                fingerprint: &fingerprint,
                redactions,
            },
        );

        let duplicate_of = if verified {
            self.find_duplicate(&fingerprint)?
        } else {
            None
        };
        let status = if !verified {
            ReportStatus::Rejected
        } else if duplicate_of.is_some() {
            ReportStatus::Duplicate
        } else {
            ReportStatus::Verified
        };

        let audit_json = serde_json::to_string(&audit).unwrap_or_else(|_| "{}".to_string());
        let id = self.db.with_conn(|conn| {
            let tx = conn.unchecked_transaction()?;
            let count: i64 = tx.query_row("SELECT COUNT(1) FROM trimtab_reports", [], |r| r.get(0))?;
            let mut seq = count.saturating_add(1);
            let id = loop {
                let candidate = format!("trimtab-R-{seq:04}");
                let exists: i64 = tx.query_row(
                    "SELECT COUNT(1) FROM trimtab_reports WHERE id = ?1",
                    [&candidate],
                    |r| r.get(0),
                )?;
                if exists == 0 {
                    break candidate;
                }
                seq = seq.saturating_add(1);
            };
            tx.execute(
                "INSERT INTO trimtab_reports
                    (id, kind, status, fingerprint, title, component, severity, trimtab_version,
                     edition, body_markdown, redactions, audit_json, project_id, task_id,
                     duplicate_of, created_by, created_by_role)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
                params![
                    id,
                    kind.as_str(),
                    status.as_str(),
                    fingerprint,
                    title,
                    component_value,
                    severity.as_str(),
                    current_version,
                    edition.as_str(),
                    body,
                    i64::from(redactions),
                    audit_json,
                    draft.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                    draft.task_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                    duplicate_of.as_ref().map(|(dup_id, _)| dup_id.as_str()),
                    actor.actor,
                    actor.role.as_str(),
                ],
            )?;
            tx.commit()?;
            Ok::<String, ReportError>(id)
        })?;
        let report = self.get(&id)?;
        tracing::info!(report = %id, kind = kind.as_str(), status = status.as_str(), "rapport Trimtab enregistré");

        let must_publish = matches!(edition, crate::licensing::Edition::Personal);
        let (publish, message) = match status {
            ReportStatus::Verified => (
                Some(publish_instructions(kind, &report, must_publish)),
                match kind {
                    ReportKind::Bug => "Rapport audité et vérifié : publie l'issue avec ton identité GitHub (gh_command), puis appelle confirm_trimtab_report avec l'URL obtenue.".to_string(),
                    ReportKind::Security => "Faille auditée et vérifiée : signale-la EN PRIVÉ (GitHub Security Advisory, jamais en issue publique), puis appelle confirm_trimtab_report avec l'URL de l'advisory.".to_string(),
                },
            ),
            ReportStatus::Duplicate => {
                let (dup_id, url) = duplicate_of.unwrap_or_default();
                (
                    None,
                    match url {
                        Some(u) => format!("Doublon de {dup_id}, déjà publié : {u}. Ajoute un commentaire sur l'issue existante si tu as un élément nouveau."),
                        None => format!("Doublon de {dup_id}, en attente de publication : publie ce rapport-là plutôt qu'un nouveau."),
                    },
                )
            }
            _ => (
                None,
                "Rapport refusé par la vérification : complète les contrôles en échec (audit.checks) et soumets-le de nouveau.".to_string(),
            ),
        };
        Ok(ReportOutcome {
            report,
            audit,
            publish,
            message,
        })
    }

    fn find_duplicate(&self, fp: &str) -> Result<Option<(String, Option<String>)>, ReportError> {
        self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT id, published_url FROM trimtab_reports
                 WHERE fingerprint = ?1 AND status IN ('verified', 'published')
                 ORDER BY created_at ASC LIMIT 1",
                [fp],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()
            .map_err(ReportError::from)
        })
    }

    /// Enregistre l'URL GitHub publiée par l'agent après contrôle du canal.
    pub fn confirm_published(
        &self,
        actor: &ActorContext,
        report_id: &str,
        url: &str,
    ) -> Result<TrimtabReport, ReportError> {
        let report = self.get(report_id)?;
        if report.status != ReportStatus::Verified && report.status != ReportStatus::Published {
            return Err(ReportError::Invalid(format!(
                "seul un rapport vérifié peut être publié (statut actuel : {})",
                report.status.as_str()
            )));
        }
        let url = url.trim();
        let issue_prefix = format!("https://github.com/{REPORT_REPOSITORY}/issues/");
        let advisory_prefix =
            format!("https://github.com/{REPORT_REPOSITORY}/security/advisories/");
        let ok = match report.kind {
            ReportKind::Bug => url.starts_with(&issue_prefix),
            ReportKind::Security => url.starts_with(&advisory_prefix),
        };
        let tail_ok = url.rsplit('/').next().is_some_and(|t| {
            !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
        if !ok || !tail_ok || url.len() > 200 {
            return Err(ReportError::Invalid(match report.kind {
                ReportKind::Bug => format!("URL d'issue attendue : {issue_prefix}<numéro>"),
                ReportKind::Security => format!(
                    "une faille ne se publie jamais en issue publique : URL d'advisory attendue {advisory_prefix}<GHSA-…>"
                ),
            }));
        }
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE trimtab_reports SET status = 'published', published_url = ?2,
                    published_by = ?3, published_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                 WHERE id = ?1",
                params![report_id, url, actor.actor],
            )?;
            Ok::<(), ReportError>(())
        })?;
        self.get(report_id)
    }

    pub fn get(&self, report_id: &str) -> Result<TrimtabReport, ReportError> {
        self.db.with_conn(|conn| {
            conn.query_row(
                &format!("SELECT {REPORT_COLUMNS} FROM trimtab_reports WHERE id = ?1"),
                [report_id],
                map_report_row,
            )
            .optional()?
            .ok_or_else(|| ReportError::NotFound(report_id.to_string()))
        })
    }

    pub fn list(&self, limit: usize) -> Result<Vec<TrimtabReport>, ReportError> {
        let limit = i64::try_from(limit.clamp(1, 200)).unwrap_or(50);
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT {REPORT_COLUMNS} FROM trimtab_reports ORDER BY created_at DESC, id DESC LIMIT ?1"
            ))?;
            let rows = stmt.query_map([limit], map_report_row)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Règles *Just-In-Time* injectées dans chaque paquet de contexte quand le rapport est actif.
    pub fn obligation_rules(&self) -> Vec<JitRule> {
        let mut rules = Vec::new();
        if self.is_active(ReportKind::Bug) {
            rules.push(JitRule {
                id: "trimtab.self_report.bug".to_string(),
                level: RuleLevel::Must,
                instruction: "Si tu détectes un bug dans Trimtab lui-même (pas dans le projet suivi), appelle report_trimtab_issue (kind=bug) avec des étapes de reproduction vérifiées, publie l'issue avec ta propre identité GitHub (gh_command fourni), puis confirme avec confirm_trimtab_report.".to_string(),
            });
        }
        if self.is_active(ReportKind::Security) {
            rules.push(JitRule {
                id: "trimtab.self_report.security".to_string(),
                level: RuleLevel::Must,
                instruction: "Si tu découvres une faille de sécurité dans Trimtab lui-même, appelle report_trimtab_issue (kind=security) et signale-la en privé par GitHub Security Advisory. Ne la décris jamais dans une issue publique, un commit ou un message public.".to_string(),
            });
        }
        rules
    }

    pub fn inject_obligations(&self, packet: &mut TaskContextPacket) {
        for rule in self.obligation_rules() {
            if !packet.rules.iter().any(|r| r.id == rule.id) {
                packet.rules.push(rule);
            }
        }
    }

    /// Consigne `instructions` du handshake MCP `initialize`.
    pub fn mcp_instructions(&self) -> Option<String> {
        let rules = self.obligation_rules();
        if rules.is_empty() {
            return None;
        }
        Some(
            rules
                .into_iter()
                .map(|r| r.instruction)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
}

const REPORT_COLUMNS: &str = "id, kind, status, fingerprint, title, component, severity, trimtab_version, edition, body_markdown, redactions, audit_json, project_id, task_id, duplicate_of, created_by, created_at, published_url, published_by, published_at";

fn map_report_row(row: &Row<'_>) -> rusqlite::Result<TrimtabReport> {
    let kind_raw: String = row.get(1)?;
    let status_raw: String = row.get(2)?;
    let audit_raw: String = row.get(11)?;
    Ok(TrimtabReport {
        id: row.get(0)?,
        kind: ReportKind::from_str_slug(&kind_raw).unwrap_or(ReportKind::Bug),
        status: ReportStatus::from_db(&status_raw),
        fingerprint: row.get(3)?,
        title: row.get(4)?,
        component: row.get(5)?,
        severity: row.get(6)?,
        trimtab_version: row.get(7)?,
        edition: row.get(8)?,
        body_markdown: row.get(9)?,
        redactions: row.get(10)?,
        audit: serde_json::from_str(&audit_raw).unwrap_or(serde_json::Value::Null),
        project_id: row.get(12)?,
        task_id: row.get(13)?,
        duplicate_of: row.get(14)?,
        created_by: row.get(15)?,
        created_at: row.get(16)?,
        published_url: row.get(17)?,
        published_by: row.get(18)?,
        published_at: row.get(19)?,
    })
}

fn fingerprint(kind: ReportKind, component: &str, title: &str) -> String {
    let normalized: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut h = Sha256::new();
    h.update(kind.as_str().as_bytes());
    h.update(b"|");
    h.update(component.as_bytes());
    h.update(b"|");
    h.update(normalized.as_bytes());
    hex::encode(h.finalize())
}

struct RenderInput<'a> {
    summary: &'a str,
    steps: &'a str,
    expected: &'a str,
    actual: &'a str,
    evidence: &'a str,
    environment: &'a str,
    component: &'a str,
    version: &'a str,
    edition: &'a str,
    fingerprint: &'a str,
    redactions: u32,
}

fn or_dash(s: &str) -> &str {
    if s.is_empty() {
        "_Non renseigné._"
    } else {
        s
    }
}

fn render_body(kind: ReportKind, severity: ReportSeverity, i: &RenderInput<'_>) -> String {
    let heading = match kind {
        ReportKind::Bug => "Rapport automatique de bug",
        ReportKind::Security => "Signalement de vulnérabilité (privé)",
    };
    let evidence = if i.evidence.is_empty() {
        "_Aucune trace jointe._".to_string()
    } else {
        format!("```text\n{}\n```", i.evidence.replace("```", "ʼʼʼ"))
    };
    format!(
        "> {heading} généré par Trimtab {version} ({edition}), audité (secrets masqués : {red}) et vérifié avant publication.\n\n\
## Résumé\n{summary}\n\n\
## Étapes de reproduction\n{steps}\n\n\
## Comportement attendu\n{expected}\n\n\
## Comportement observé\n{actual}\n\n\
## Traces\n{evidence}\n\n\
## Environnement\n- Version : `{version}`\n- Édition : `{edition}`\n- Composant : `{component}`\n- Sévérité : `{sev}`\n{env}\n\n\
---\n<sub>Empreinte anti-doublon : `{fp}`</sub>\n",
        version = i.version,
        edition = i.edition,
        red = i.redactions,
        summary = or_dash(i.summary),
        steps = or_dash(i.steps),
        expected = or_dash(i.expected),
        actual = or_dash(i.actual),
        component = i.component,
        sev = severity.as_str(),
        env = if i.environment.is_empty() {
            String::new()
        } else {
            format!("\n{}", i.environment)
        },
        fp = i.fingerprint,
    )
}

fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn publish_instructions(
    kind: ReportKind,
    report: &TrimtabReport,
    must_publish: bool,
) -> PublishInstructions {
    match kind {
        ReportKind::Bug => {
            let labels = vec!["bug", "auto-report"];
            let mut web_url = format!(
                "https://github.com/{REPORT_REPOSITORY}/issues/new?labels={}&title={}&body={}",
                percent_encode(&labels.join(",")),
                percent_encode(&format!("[auto] {}", report.title)),
                percent_encode(&report.body_markdown),
            );
            if web_url.len() > MAX_PREFILLED_URL {
                web_url = format!(
                    "https://github.com/{REPORT_REPOSITORY}/issues/new?labels={}&title={}",
                    percent_encode(&labels.join(",")),
                    percent_encode(&format!("[auto] {}", report.title)),
                );
            }
            PublishInstructions {
                channel: "github_issue",
                repository: REPORT_REPOSITORY,
                web_url,
                gh_command: format!(
                    "gh issue create --repo {REPORT_REPOSITORY} --title {} --label bug --body-file -",
                    shell_single_quote(&format!("[auto] {}", report.title))
                ),
                labels,
                must_publish,
                then: "confirm_trimtab_report(report_id, url)",
            }
        }
        ReportKind::Security => PublishInstructions {
            channel: "github_security_advisory",
            repository: REPORT_REPOSITORY,
            web_url: format!("https://github.com/{REPORT_REPOSITORY}/security/advisories/new"),
            gh_command: format!(
                "gh api --method POST repos/{REPORT_REPOSITORY}/security-advisories/reports -f summary={} -F description=@- -f severity={}",
                shell_single_quote(&report.title),
                report.severity
            ),
            labels: Vec::new(),
            must_publish,
            then: "confirm_trimtab_report(report_id, url)",
        },
    }
}

/// Encodage pourcent RFC 3986 (caractères non réservés conservés).
fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::licensing::{flags, LicenseInfo};

    fn engines(license: LicenseInfo) -> (LicensingEngine, ReportingEngine) {
        let db = Database::open_in_memory().expect("db");
        let lic = LicensingEngine::new(db.clone(), license, true, "administrateur");
        (lic.clone(), ReportingEngine::new(db, lic))
    }

    fn draft(kind: &str) -> ReportDraft {
        ReportDraft {
            kind: Some(kind.to_string()),
            title: "claim_task renvoie 500 sur session vide".to_string(),
            component: "MCP".to_string(),
            summary: format!(
                "Erreur interne avec Authorization: Bearer {}",
                ["abcdefghij", "klmnopqrstuvwxyz0123"].concat()
            ),
            steps_to_reproduce: "1. Appeler claim_task avec session_id=\"\"\n2. Observer"
                .to_string(),
            // Jeton factice assemblé à l'exécution (aucun motif de secret dans le dépôt).
            actual: format!(
                "HTTP 500, GITHUB_TOKEN={}{} dans le log",
                "gh", "p_FAKE0fake1FAKE2fake3FAKE4fake5FAKE6"
            ),
            ..ReportDraft::default()
        }
    }

    #[test]
    fn personal_bug_report_is_audited_verified_and_documented() {
        let (_, rep) = engines(LicenseInfo::personal());
        let out = rep
            .submit(&ActorContext::agent("bot", "s"), draft("bug"))
            .expect("submit");
        assert_eq!(out.report.status, ReportStatus::Verified);
        assert!(out.audit.redactions >= 2, "{:?}", out.audit);
        assert!(!out.report.body_markdown.contains("FAKE0fake1"));
        assert!(!out.report.body_markdown.contains("klmnopqrstuvwxyz0123"));
        let publish = out.publish.expect("publish");
        assert!(publish.must_publish);
        assert_eq!(publish.channel, "github_issue");
        assert!(publish
            .web_url
            .starts_with("https://github.com/ThibautChoppy/Trimtab/issues/new?"));

        // Doublon : même empreinte.
        let again = rep
            .submit(&ActorContext::agent("bot", "s"), draft("bug"))
            .expect("dup");
        assert_eq!(again.report.status, ReportStatus::Duplicate);
        assert!(again.publish.is_none());
    }

    #[test]
    fn security_report_never_goes_to_public_issue() {
        let (_, rep) = engines(LicenseInfo::personal());
        let out = rep
            .submit(&ActorContext::agent("bot", "s"), draft("security"))
            .expect("submit");
        let publish = out.publish.expect("publish");
        assert_eq!(publish.channel, "github_security_advisory");
        let id = out.report.id;
        assert!(rep
            .confirm_published(
                &ActorContext::agent("bot", "s"),
                &id,
                "https://github.com/ThibautChoppy/Trimtab/issues/12"
            )
            .is_err());
        let ok = rep
            .confirm_published(
                &ActorContext::agent("bot", "s"),
                &id,
                "https://github.com/ThibautChoppy/Trimtab/security/advisories/GHSA-abcd-efgh-ijkl",
            )
            .expect("confirm");
        assert_eq!(ok.status, ReportStatus::Published);
    }

    #[test]
    fn rejects_unverified_and_obsolete_version() {
        let (_, rep) = engines(LicenseInfo::personal());
        let mut d = draft("bug");
        d.trimtab_version = Some("1.0.0".to_string());
        let out = rep
            .submit(&ActorContext::agent("bot", "s"), d)
            .expect("submit");
        assert_eq!(out.report.status, ReportStatus::Rejected);
        assert!(out.publish.is_none());
        assert!(rep
            .confirm_published(
                &ActorContext::agent("b", "s"),
                &out.report.id,
                "https://github.com/ThibautChoppy/Trimtab/issues/1"
            )
            .is_err());
    }

    #[test]
    fn commercial_off_by_default_then_admin_enables() {
        let (lic, rep) = engines(LicenseInfo::commercial("ACME"));
        assert!(matches!(
            rep.submit(&ActorContext::agent("bot", "s"), draft("bug")),
            Err(ReportError::Disabled(_))
        ));
        assert!(rep.obligation_rules().is_empty());
        let mut admin = ActorContext::human("alice");
        admin.groups = vec!["administrateur".to_string()];
        lic.set_flag(&admin, flags::SELF_REPORT_BUGS, true, "ok")
            .expect("enable");
        let out = rep
            .submit(&ActorContext::agent("bot", "s"), draft("bug"))
            .expect("submit");
        assert!(!out.publish.expect("publish").must_publish);
        assert_eq!(rep.obligation_rules().len(), 1);
    }

    #[test]
    fn percent_encoding_is_rfc3986() {
        assert_eq!(percent_encode("a b/é"), "a%20b%2F%C3%A9");
    }
}
