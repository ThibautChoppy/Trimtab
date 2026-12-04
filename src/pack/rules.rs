use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::domain::{RigourProfile, TaskState};
use crate::pack::PackError;

/// Niveau de contrainte d'une règle atomique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleLevel {
    Must,
    Should,
    Info,
}

/// Portée d'application *Just-In-Time* d'une règle atomique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleScope {
    pub stages: Vec<TaskState>,
    #[serde(default)]
    pub domains: Vec<String>,
    pub profiles: Vec<RigourProfile>,
}

/// Règle atomique déclarative issue de `rules.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDef {
    pub id: String,
    pub title: String,
    pub level: RuleLevel,
    pub scope: RuleScope,
    pub instruction: String,
}

impl RuleDef {
    /// Vérifie si la règle s'applique au contexte `(stage, profile, domains)` sans allouer.
    pub fn matches(&self, stage: TaskState, profile: RigourProfile, domains: &[String]) -> bool {
        if !self.scope.stages.contains(&stage) || !self.scope.profiles.contains(&profile) {
            return false;
        }
        if self.scope.domains.is_empty() || self.scope.domains.iter().any(|d| d == "*") {
            return true;
        }
        domains.iter().any(|active| {
            self.scope
                .domains
                .iter()
                .any(|scoped| scoped.eq_ignore_ascii_case(active))
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RawRulesFile {
    version: u32,
    #[serde(default)]
    rules: Vec<RuleDef>,
}

/// Catalogue validé de règles atomiques d'un projet.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RulesSpec {
    pub rules: Vec<RuleDef>,
}

impl RulesSpec {
    pub fn load_from_file(path: &Path) -> Result<Self, PackError> {
        let bytes = std::fs::read(path)?;
        let raw: RawRulesFile =
            serde_yaml_ng::from_slice(&bytes).map_err(|source| PackError::Yaml {
                path: path.to_path_buf(),
                source,
            })?;
        Self::from_raw(raw)
    }

    pub fn parse_str(content: &str, source_path: &Path) -> Result<Self, PackError> {
        let raw: RawRulesFile =
            serde_yaml_ng::from_str(content).map_err(|source| PackError::Yaml {
                path: source_path.to_path_buf(),
                source,
            })?;
        Self::from_raw(raw)
    }

    fn from_raw(raw: RawRulesFile) -> Result<Self, PackError> {
        if raw.version != 1 {
            return Err(PackError::InvalidRules(format!(
                "version de règles non supportée : {} (attendu : 1)",
                raw.version
            )));
        }

        let mut seen_ids = BTreeSet::new();
        for rule in &raw.rules {
            if rule.id.trim().is_empty() {
                return Err(PackError::InvalidRules(
                    "une règle possède un 'id' vide".to_string(),
                ));
            }
            if !seen_ids.insert(rule.id.as_str()) {
                return Err(PackError::InvalidRules(format!(
                    "identifiant de règle dupliqué : '{}'",
                    rule.id
                )));
            }
            if rule.instruction.trim().is_empty() {
                return Err(PackError::InvalidRules(format!(
                    "la règle '{}' doit définir une 'instruction' non vide",
                    rule.id
                )));
            }
            if rule.scope.stages.is_empty() || rule.scope.profiles.is_empty() {
                return Err(PackError::InvalidRules(format!(
                    "la règle '{}' doit cibler au moins un stage et un profil",
                    rule.id
                )));
            }
        }

        Ok(Self { rules: raw.rules })
    }

    /// Itérateur paresseux sur les règles pertinentes *Just-In-Time* (zéro allocation).
    pub fn matching<'a>(
        &'a self,
        stage: TaskState,
        profile: RigourProfile,
        domains: &'a [String],
    ) -> impl Iterator<Item = &'a RuleDef> + 'a {
        self.rules
            .iter()
            .filter(move |rule| rule.matches(stage, profile, domains))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::domain::{RigourProfile, TaskState};

    use super::RulesSpec;

    #[test]
    fn filters_rules_just_in_time_by_stage_profile_and_domain() {
        let yaml = r#"
version: 1
rules:
  - id: R-GLOBAL
    title: "Globale"
    level: must
    scope:
      stages: [execution]
      domains: ["*"]
      profiles: [leger, standard]
    instruction: "Règle globale."
  - id: R-RUST
    title: "Rust"
    level: must
    scope:
      stages: [execution]
      domains: [rust]
      profiles: [standard]
    instruction: "Règle Rust."
"#;
        let spec = RulesSpec::parse_str(yaml, Path::new("rules.yaml")).expect("parse");

        let rust_domains = vec!["rust".to_string()];
        let matched: Vec<&str> = spec
            .matching(TaskState::Execution, RigourProfile::Standard, &rust_domains)
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(matched, vec!["R-GLOBAL", "R-RUST"]);

        let web_domains = vec!["frontend".to_string()];
        let matched_web: Vec<&str> = spec
            .matching(TaskState::Execution, RigourProfile::Standard, &web_domains)
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(matched_web, vec!["R-GLOBAL"]);

        assert!(spec
            .matching(TaskState::Triage, RigourProfile::Standard, &rust_domains)
            .next()
            .is_none());
    }

    #[test]
    fn rejects_duplicate_rule_ids() {
        let yaml = r#"
version: 1
rules:
  - id: R-1
    title: "A"
    level: must
    scope:
      stages: [plan]
      domains: ["*"]
      profiles: [standard]
    instruction: "A"
  - id: R-1
    title: "B"
    level: must
    scope:
      stages: [plan]
      domains: ["*"]
      profiles: [standard]
    instruction: "B"
"#;
        assert!(RulesSpec::parse_str(yaml, Path::new("rules.yaml")).is_err());
    }
}
