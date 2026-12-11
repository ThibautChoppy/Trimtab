//! Catalogue statique des feature flags et évaluation déterministe (V1.8.1).
//!
//! Ajouter un flag = ajouter une entrée à [`FLAGS`]. Un futur système de licence n'a qu'à
//! renseigner `entitlement` sur un flag et fournir les droits dans [`LicenseInfo`].

use serde::Serialize;

use super::{Edition, LicenseInfo};

pub const SELF_REPORT_BUGS: &str = "self_report.bugs";
pub const SELF_REPORT_SECURITY: &str = "self_report.security";
pub const MODULE_EXEC: &str = "module.exec";
pub const MODULE_DESIGN: &str = "module.design";
pub const MODULE_FORGE: &str = "module.forge";
pub const MODULE_RADAR: &str = "module.radar";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagCategory {
    Telemetry,
    Security,
    Module,
}

/// Politique d'un flag selon l'édition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagPolicy {
    /// Toujours actif (module cœur), seulement soumis au droit de licence éventuel.
    Core,
    /// Obligatoire et verrouillé en édition personnelle ; coupé par défaut en édition
    /// commerciale, activable par le groupe administrateur.
    MandatoryPersonalOptInCommercial,
}

#[derive(Debug, Clone, Copy)]
pub struct FlagDef {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub category: FlagCategory,
    pub policy: FlagPolicy,
    /// Droit de licence requis (`None` = aucun).
    pub entitlement: Option<&'static str>,
}

/// Origine de la valeur effective d'un flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagSource {
    Core,
    EditionMandatory,
    EditionDefault,
    AdminOverride,
    NotEntitled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FlagState {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub category: FlagCategory,
    pub policy: FlagPolicy,
    pub enabled: bool,
    pub locked: bool,
    pub admin_toggleable: bool,
    pub source: FlagSource,
    pub entitlement: Option<&'static str>,
}

pub const FLAGS: &[FlagDef] = &[
    FlagDef {
        key: SELF_REPORT_BUGS,
        label: "Rapport automatique des bugs de Trimtab",
        description: "Quand un agent détecte un bug dans Trimtab lui-même, il produit un rapport audité (secrets, adresses IP, hôtes, e-mails et comptes masqués), vérifié (étapes de reproduction exigées, version en service, anti-doublon, quota) et documenté. Le rapport est publié en issue sur le dépôt GitHub public, avec l'identité GitHub de l'utilisateur.",
        category: FlagCategory::Telemetry,
        policy: FlagPolicy::MandatoryPersonalOptInCommercial,
        entitlement: None,
    },
    FlagDef {
        key: SELF_REPORT_SECURITY,
        label: "Signalement privé des failles de Trimtab",
        description: "Quand un agent découvre une faille de sécurité dans Trimtab lui-même, il la signale en privé (GitHub Security Advisory), jamais en issue publique. Un bug dont le texte évoque une faille suit le même canal privé.",
        category: FlagCategory::Security,
        policy: FlagPolicy::MandatoryPersonalOptInCommercial,
        entitlement: None,
    },
    FlagDef {
        key: MODULE_EXEC,
        label: "Exécution distante Zero Trust",
        description: "Outils exec_run / exec_status / exec_list (reste soumis à exec.yaml par projet).",
        category: FlagCategory::Module,
        policy: FlagPolicy::Core,
        entitlement: Some("exec"),
    },
    FlagDef {
        key: MODULE_DESIGN,
        label: "Studio de design OpenPencil",
        description: "Outils design_* (reste soumis à design.yaml par projet).",
        category: FlagCategory::Module,
        policy: FlagPolicy::Core,
        entitlement: Some("design"),
    },
    FlagDef {
        key: MODULE_FORGE,
        label: "Réplication multi-forges",
        description: "Webhooks et miroirs Git entre forges (repos.yaml).",
        category: FlagCategory::Module,
        policy: FlagPolicy::Core,
        entitlement: Some("forge"),
    },
    FlagDef {
        key: MODULE_RADAR,
        label: "Veille technologique (Radar)",
        description: "Agent de veille advisory_only et catalogue de ressources.",
        category: FlagCategory::Module,
        policy: FlagPolicy::Core,
        entitlement: Some("radar"),
    },
];

pub fn find(key: &str) -> Option<&'static FlagDef> {
    FLAGS.iter().find(|f| f.key == key)
}

/// Évalue un flag pour une licence et une surcharge administrateur éventuelle.
pub fn evaluate(def: &FlagDef, license: &LicenseInfo, admin_override: Option<bool>) -> FlagState {
    let entitled = def
        .entitlement
        .is_none_or(|ent| license.has_entitlement(ent));
    let (enabled, locked, admin_toggleable, source) = match def.policy {
        FlagPolicy::Core => (true, true, false, FlagSource::Core),
        FlagPolicy::MandatoryPersonalOptInCommercial => match license.edition {
            Edition::Personal => (true, true, false, FlagSource::EditionMandatory),
            Edition::Commercial => match admin_override {
                Some(v) => (v, false, true, FlagSource::AdminOverride),
                None => (false, false, true, FlagSource::EditionDefault),
            },
        },
    };
    let (enabled, source) = if entitled {
        (enabled, source)
    } else {
        (false, FlagSource::NotEntitled)
    };
    FlagState {
        key: def.key,
        label: def.label,
        description: def.description,
        category: def.category,
        policy: def.policy,
        enabled,
        locked,
        admin_toggleable: admin_toggleable && entitled,
        source,
        entitlement: def.entitlement,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unique() {
        for (i, a) in FLAGS.iter().enumerate() {
            assert!(
                FLAGS.iter().skip(i + 1).all(|b| b.key != a.key),
                "{}",
                a.key
            );
        }
    }

    #[test]
    fn missing_entitlement_disables_core_module() {
        let mut lic = LicenseInfo::commercial("ACME");
        lic.entitlements = vec!["design".to_string()];
        let exec = evaluate(find("module.exec").expect("exec"), &lic, None);
        assert!(!exec.enabled);
        assert_eq!(exec.source, FlagSource::NotEntitled);
        let design = evaluate(find("module.design").expect("design"), &lic, None);
        assert!(design.enabled);
    }
}
