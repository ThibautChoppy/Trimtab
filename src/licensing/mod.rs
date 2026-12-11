//! Édition de licence, feature flags et onboarding d'instance (V1.8.1).
//!
//! - **Édition** : `personal` (usage personnel gratuit, PolyForm Noncommercial) ou
//!   `commercial` (licence payante, voir `COMMERCIAL-LICENSE.md`).
//! - **Licence** : fournie par un [`LicenseProvider`]. La V1.8.1 lit une licence *déclarée*
//!   (`TRIMTAB_EDITION`, `TRIMTAB_LICENSEE`, `TRIMTAB_LICENSE_ID`) ; un fournisseur à licence
//!   signée pourra la remplacer sans toucher aux appelants (`verification: signed`).
//! - **Feature flags** : catalogue statique ([`FLAGS`]) évalué selon l'édition, les droits de la
//!   licence (`entitlements`) et les surcharges du groupe administrateur (table
//!   `feature_flag_overrides`). Un flag obligatoire dans l'édition ne peut jamais être coupé.
//! - **Onboarding** : conditions d'usage acceptées une fois par un humain (`instance_settings`).

pub mod flags;

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::domain::ActorContext;
use crate::security::ActorRole;
use crate::storage::{Database, StorageError};

pub use flags::{FlagCategory, FlagDef, FlagPolicy, FlagSource, FlagState, FLAGS};

/// Version des conditions présentées à l'onboarding. Toute évolution des conditions
/// (ex. contenu du rapport automatique) incrémente cette valeur et redemande l'accord.
pub const ONBOARDING_TERMS_VERSION: &str = "1.8.1";

/// Dépôt public qui reçoit les rapports automatiques.
pub const REPORT_REPOSITORY: &str = "ThibautChoppy/Trimtab";

const SETTING_ONBOARDING: &str = "onboarding";

#[derive(Debug, Error)]
pub enum LicensingError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error("feature flag inconnu : '{0}'")]
    UnknownFlag(String),
    #[error("action réservée au groupe administrateur '{0}'")]
    Forbidden(String),
    #[error(
        "le flag '{flag}' est obligatoire dans l'édition {edition} et ne peut pas être modifié"
    )]
    Locked { flag: String, edition: &'static str },
    #[error("le flag '{0}' n'est pas modifiable par un administrateur")]
    NotToggleable(String),
    #[error("le flag '{flag}' exige le droit de licence '{entitlement}'")]
    NotEntitled { flag: String, entitlement: String },
    #[error("requête invalide : {0}")]
    Invalid(String),
}

impl From<rusqlite::Error> for LicensingError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Storage(StorageError::Sqlite(err))
    }
}

/// Édition sous laquelle l'instance fonctionne.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edition {
    /// Usage personnel gratuit (PolyForm Noncommercial 1.0.0).
    Personal,
    /// Usage en entreprise sous licence commerciale payante.
    Commercial,
}

impl Edition {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Commercial => "commercial",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Personal => "Personnelle (gratuite)",
            Self::Commercial => "Commerciale",
        }
    }

    pub fn from_str_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "personal" | "personnel" | "personnelle" | "free" | "gratuit" => Some(Self::Personal),
            "commercial" | "commerciale" | "enterprise" | "entreprise" => Some(Self::Commercial),
            _ => None,
        }
    }
}

/// Niveau de preuve de la licence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LicenseVerification {
    /// Licence déclarée par configuration, non vérifiée cryptographiquement (V1.8.1).
    Declared,
    /// Licence signée et vérifiée (réservé au futur fournisseur de licences).
    Signed,
}

/// Licence effective de l'instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseInfo {
    pub edition: Edition,
    pub verification: LicenseVerification,
    pub licensee: Option<String>,
    pub license_id: Option<String>,
    /// Date d'expiration ISO-8601 (`None` = sans échéance).
    pub expires_at: Option<String>,
    /// Droits accordés (`*` = tous). Utilisés par les flags dotés d'un `entitlement`.
    pub entitlements: Vec<String>,
}

impl LicenseInfo {
    pub fn personal() -> Self {
        Self {
            edition: Edition::Personal,
            verification: LicenseVerification::Declared,
            licensee: None,
            license_id: None,
            expires_at: None,
            entitlements: vec!["*".to_string()],
        }
    }

    pub fn commercial(licensee: impl Into<String>) -> Self {
        Self {
            edition: Edition::Commercial,
            licensee: Some(licensee.into()),
            ..Self::personal()
        }
    }

    pub fn has_entitlement(&self, entitlement: &str) -> bool {
        self.entitlements
            .iter()
            .any(|e| e == "*" || e.eq_ignore_ascii_case(entitlement))
    }
}

/// Source de licence interchangeable (déclarée aujourd'hui, signée demain).
pub trait LicenseProvider: Send + Sync {
    fn load(&self) -> LicenseInfo;
}

/// Licence déclarée par variables d'environnement (V1.8.1).
pub struct DeclaredLicenseProvider<F>
where
    F: Fn(&str) -> Option<String> + Send + Sync,
{
    lookup: F,
}

impl<F> DeclaredLicenseProvider<F>
where
    F: Fn(&str) -> Option<String> + Send + Sync,
{
    pub fn new(lookup: F) -> Self {
        Self { lookup }
    }
}

impl<F> LicenseProvider for DeclaredLicenseProvider<F>
where
    F: Fn(&str) -> Option<String> + Send + Sync,
{
    fn load(&self) -> LicenseInfo {
        let get = |key: &str| {
            (self.lookup)(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        // Édition inconnue ou absente : repli sur l'édition personnelle (la plus protectrice).
        let edition = get("TRIMTAB_EDITION")
            .and_then(|raw| Edition::from_str_slug(&raw))
            .unwrap_or(Edition::Personal);
        let entitlements = get("TRIMTAB_LICENSE_ENTITLEMENTS")
            .map(|raw| {
                raw.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec!["*".to_string()]);
        LicenseInfo {
            edition,
            verification: LicenseVerification::Declared,
            licensee: get("TRIMTAB_LICENSEE"),
            license_id: get("TRIMTAB_LICENSE_ID"),
            expires_at: get("TRIMTAB_LICENSE_EXPIRES_AT"),
            entitlements,
        }
    }
}

/// Charge la licence déclarée depuis l'environnement du processus.
pub fn license_from_env() -> LicenseInfo {
    DeclaredLicenseProvider::new(|k| std::env::var(k).ok()).load()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OnboardingStatus {
    pub completed: bool,
    pub terms_version: &'static str,
    pub accepted_version: Option<String>,
    pub accepted_by: Option<String>,
    pub accepted_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ViewerInfo {
    pub actor: String,
    pub role: ActorRole,
    pub is_admin: bool,
    pub admin_group: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportingLinks {
    pub repository: &'static str,
    pub issues_url: String,
    pub advisory_url: String,
    pub security_policy_url: String,
}

/// Vue d'ensemble servie à l'UI (`GET /v1/system/licence`).
#[derive(Debug, Clone, Serialize)]
pub struct LicensingOverview {
    pub version: &'static str,
    pub edition: Edition,
    pub edition_label: &'static str,
    pub license: LicenseInfo,
    pub flags: Vec<FlagState>,
    pub onboarding: OnboardingStatus,
    pub viewer: ViewerInfo,
    pub reporting: ReportingLinks,
}

#[derive(Debug, Clone, Serialize)]
pub struct LicensingHealth {
    pub edition: Edition,
    pub verification: LicenseVerification,
    pub onboarding_completed: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct OnboardingRecord {
    version: String,
    accepted_by: String,
    accepted_at: String,
}

/// Moteur de licence et de feature flags partagé par l'API, le MCP et l'UI.
#[derive(Clone)]
pub struct LicensingEngine {
    db: Database,
    license: LicenseInfo,
    oidc_enabled: bool,
    admin_group: String,
}

impl LicensingEngine {
    pub fn new(
        db: Database,
        license: LicenseInfo,
        oidc_enabled: bool,
        admin_group: impl Into<String>,
    ) -> Self {
        let admin_group = admin_group.into();
        let admin_group = if admin_group.trim().is_empty() {
            "administrateur".to_string()
        } else {
            admin_group.trim().to_string()
        };
        Self {
            db,
            license,
            oidc_enabled,
            admin_group,
        }
    }

    pub fn license(&self) -> &LicenseInfo {
        &self.license
    }

    pub fn edition(&self) -> Edition {
        self.license.edition
    }

    pub fn admin_group(&self) -> &str {
        &self.admin_group
    }

    /// Un administrateur d'instance est un humain membre du groupe `admin_group` (OIDC).
    /// Sans OIDC (poste local mono-utilisateur), tout humain est administrateur.
    pub fn is_admin(&self, actor: &ActorContext) -> bool {
        if actor.role != ActorRole::Human {
            return false;
        }
        if !self.oidc_enabled {
            return true;
        }
        actor
            .groups
            .iter()
            .any(|g| g.eq_ignore_ascii_case(&self.admin_group))
    }

    fn load_overrides(&self) -> Result<Vec<(String, bool)>, LicensingError> {
        self.db.with_conn(|conn| {
            let mut stmt =
                conn.prepare_cached("SELECT flag_key, enabled FROM feature_flag_overrides")?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? == 1))
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// État effectif de tous les flags du catalogue.
    pub fn flag_states(&self) -> Result<Vec<FlagState>, LicensingError> {
        let overrides = self.load_overrides()?;
        Ok(FLAGS
            .iter()
            .map(|def| {
                let ov = overrides
                    .iter()
                    .find(|(k, _)| k == def.key)
                    .map(|(_, v)| *v);
                flags::evaluate(def, &self.license, ov)
            })
            .collect())
    }

    pub fn flag_state(&self, key: &str) -> Result<FlagState, LicensingError> {
        let def = flags::find(key).ok_or_else(|| LicensingError::UnknownFlag(key.to_string()))?;
        let overrides = self.load_overrides()?;
        let ov = overrides.iter().find(|(k, _)| k == key).map(|(_, v)| *v);
        Ok(flags::evaluate(def, &self.license, ov))
    }

    pub fn is_enabled(&self, key: &str) -> Result<bool, LicensingError> {
        Ok(self.flag_state(key)?.enabled)
    }

    /// Active ou coupe un flag (groupe administrateur uniquement, jamais un flag verrouillé).
    pub fn set_flag(
        &self,
        actor: &ActorContext,
        key: &str,
        enabled: bool,
        reason: &str,
    ) -> Result<FlagState, LicensingError> {
        let def = flags::find(key).ok_or_else(|| LicensingError::UnknownFlag(key.to_string()))?;
        if !self.is_admin(actor) {
            return Err(LicensingError::Forbidden(self.admin_group.clone()));
        }
        let current = self.flag_state(key)?;
        if current.locked {
            return Err(LicensingError::Locked {
                flag: key.to_string(),
                edition: self.license.edition.as_str(),
            });
        }
        if !current.admin_toggleable {
            return Err(LicensingError::NotToggleable(key.to_string()));
        }
        if let Some(ent) = def.entitlement {
            if enabled && !self.license.has_entitlement(ent) {
                return Err(LicensingError::NotEntitled {
                    flag: key.to_string(),
                    entitlement: ent.to_string(),
                });
            }
        }
        let reason = crate::exec::redact::redact_and_truncate(reason.trim(), 512);
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO feature_flag_overrides (flag_key, enabled, updated_by, updated_by_role, reason, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
                 ON CONFLICT(flag_key) DO UPDATE SET
                    enabled = excluded.enabled,
                    updated_by = excluded.updated_by,
                    updated_by_role = excluded.updated_by_role,
                    reason = excluded.reason,
                    updated_at = excluded.updated_at",
                params![key, i64::from(enabled), actor.actor, actor.role.as_str(), reason],
            )?;
            Ok::<(), LicensingError>(())
        })?;
        tracing::info!(flag = key, enabled, actor = %actor.actor, "feature flag modifié par un administrateur");
        self.flag_state(key)
    }

    pub fn onboarding_status(&self) -> Result<OnboardingStatus, LicensingError> {
        let raw: Option<String> = self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT value FROM instance_settings WHERE key = ?1",
                [SETTING_ONBOARDING],
                |r| r.get(0),
            )
            .optional()
            .map_err(LicensingError::from)
        })?;
        let record = raw.and_then(|s| serde_json::from_str::<OnboardingRecord>(&s).ok());
        let completed = record
            .as_ref()
            .is_some_and(|r| r.version == ONBOARDING_TERMS_VERSION);
        Ok(OnboardingStatus {
            completed,
            terms_version: ONBOARDING_TERMS_VERSION,
            accepted_version: record.as_ref().map(|r| r.version.clone()),
            accepted_by: record.as_ref().map(|r| r.accepted_by.clone()),
            accepted_at: record.map(|r| r.accepted_at),
        })
    }

    /// Enregistre l'acceptation des conditions (humain uniquement, version exacte exigée).
    pub fn accept_onboarding(
        &self,
        actor: &ActorContext,
        terms_version: &str,
    ) -> Result<OnboardingStatus, LicensingError> {
        if actor.role != ActorRole::Human {
            return Err(LicensingError::Forbidden(
                "humain (un agent ne peut pas accepter les conditions)".to_string(),
            ));
        }
        if terms_version.trim() != ONBOARDING_TERMS_VERSION {
            return Err(LicensingError::Invalid(format!(
                "version des conditions attendue : {ONBOARDING_TERMS_VERSION}"
            )));
        }
        self.db.with_conn(|conn| {
            let now: String =
                conn.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')", [], |r| {
                    r.get(0)
                })?;
            let record = OnboardingRecord {
                version: ONBOARDING_TERMS_VERSION.to_string(),
                accepted_by: actor.actor.clone(),
                accepted_at: now,
            };
            let value = serde_json::to_string(&record)
                .map_err(|e| LicensingError::Invalid(e.to_string()))?;
            conn.execute(
                "INSERT INTO instance_settings (key, value, updated_by, updated_at)
                 VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                    updated_by = excluded.updated_by, updated_at = excluded.updated_at",
                params![SETTING_ONBOARDING, value, actor.actor],
            )?;
            Ok::<(), LicensingError>(())
        })?;
        self.onboarding_status()
    }

    pub fn reporting_links() -> ReportingLinks {
        ReportingLinks {
            repository: REPORT_REPOSITORY,
            issues_url: format!("https://github.com/{REPORT_REPOSITORY}/issues"),
            advisory_url: format!("https://github.com/{REPORT_REPOSITORY}/security/advisories/new"),
            security_policy_url: format!(
                "https://github.com/{REPORT_REPOSITORY}/blob/main/SECURITY.md"
            ),
        }
    }

    pub fn overview(&self, actor: &ActorContext) -> Result<LicensingOverview, LicensingError> {
        Ok(LicensingOverview {
            version: env!("CARGO_PKG_VERSION"),
            edition: self.license.edition,
            edition_label: self.license.edition.label(),
            license: self.license.clone(),
            flags: self.flag_states()?,
            onboarding: self.onboarding_status()?,
            viewer: ViewerInfo {
                actor: actor.actor.clone(),
                role: actor.role,
                is_admin: self.is_admin(actor),
                admin_group: self.admin_group.clone(),
            },
            reporting: Self::reporting_links(),
        })
    }

    pub fn health(&self) -> LicensingHealth {
        LicensingHealth {
            edition: self.license.edition,
            verification: self.license.verification,
            onboarding_completed: self
                .onboarding_status()
                .map(|s| s.completed)
                .unwrap_or(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn engine(license: LicenseInfo, oidc: bool) -> LicensingEngine {
        let db = Database::open_in_memory().expect("db");
        LicensingEngine::new(db, license, oidc, "administrateur")
    }

    fn admin() -> ActorContext {
        let mut a = ActorContext::human("alice");
        a.groups = vec!["Administrateur".to_string()];
        a
    }

    #[test]
    fn declared_provider_defaults_to_personal() {
        let env: HashMap<String, String> = HashMap::new();
        let lic = DeclaredLicenseProvider::new(|k| env.get(k).cloned()).load();
        assert_eq!(lic.edition, Edition::Personal);
        assert!(lic.has_entitlement("anything"));

        let mut env2 = HashMap::new();
        env2.insert("TRIMTAB_EDITION".to_string(), "Entreprise".to_string());
        env2.insert("TRIMTAB_LICENSEE".to_string(), "ACME".to_string());
        env2.insert(
            "TRIMTAB_LICENSE_ENTITLEMENTS".to_string(),
            "exec, design".to_string(),
        );
        let lic2 = DeclaredLicenseProvider::new(|k| env2.get(k).cloned()).load();
        assert_eq!(lic2.edition, Edition::Commercial);
        assert_eq!(lic2.licensee.as_deref(), Some("ACME"));
        assert!(lic2.has_entitlement("exec"));
        assert!(!lic2.has_entitlement("radar"));
    }

    #[test]
    fn personal_self_report_is_mandatory_and_locked() {
        let eng = engine(LicenseInfo::personal(), true);
        let st = eng.flag_state(flags::SELF_REPORT_BUGS).expect("flag");
        assert!(st.enabled && st.locked);
        let err = eng
            .set_flag(&admin(), flags::SELF_REPORT_BUGS, false, "test")
            .expect_err("locked");
        assert!(matches!(err, LicensingError::Locked { .. }));
    }

    #[test]
    fn commercial_self_report_off_by_default_and_admin_toggleable() {
        let eng = engine(LicenseInfo::commercial("ACME"), true);
        assert!(!eng.is_enabled(flags::SELF_REPORT_BUGS).expect("flag"));

        // Un humain hors groupe administrateur est refusé, un agent aussi.
        let bob = ActorContext::human("bob");
        assert!(matches!(
            eng.set_flag(&bob, flags::SELF_REPORT_BUGS, true, ""),
            Err(LicensingError::Forbidden(_))
        ));
        let agent = ActorContext::agent("bot", "s1");
        assert!(matches!(
            eng.set_flag(&agent, flags::SELF_REPORT_BUGS, true, ""),
            Err(LicensingError::Forbidden(_))
        ));

        let st = eng
            .set_flag(&admin(), flags::SELF_REPORT_BUGS, true, "politique interne")
            .expect("admin toggle");
        assert!(st.enabled);
        assert_eq!(st.source, FlagSource::AdminOverride);
    }

    #[test]
    fn local_mode_human_is_admin_agent_never() {
        let eng = engine(LicenseInfo::commercial("ACME"), false);
        assert!(eng.is_admin(&ActorContext::human("local")));
        assert!(!eng.is_admin(&ActorContext::agent("bot", "s")));
    }

    #[test]
    fn onboarding_requires_human_and_exact_version() {
        let eng = engine(LicenseInfo::personal(), false);
        assert!(!eng.onboarding_status().expect("st").completed);
        assert!(eng
            .accept_onboarding(&ActorContext::agent("bot", "s"), ONBOARDING_TERMS_VERSION)
            .is_err());
        assert!(eng
            .accept_onboarding(&ActorContext::human("t"), "0.0.1")
            .is_err());
        let st = eng
            .accept_onboarding(&ActorContext::human("t"), ONBOARDING_TERMS_VERSION)
            .expect("accept");
        assert!(st.completed);
        assert_eq!(st.accepted_by.as_deref(), Some("t"));
    }
}
