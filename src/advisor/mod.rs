//! Conseiller cognitif LLM optionnel, strictement en lecture seule (Pilier 3 — D002, D006).
//!
//! Invariant architectural : `AdvisorEngine` n'expose ni n'appelle aucune opération de mutation
//! sur SQLite, les portes du Pilier 1 ou la résolution des `user_waits`. Chaque réponse porte
//! explicitement `"advisory_only": true`.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::codegraph::MemoryEngine;
use crate::domain::{DomainError, InboxStatus, ProtocolEngine, TaskState};
use crate::inference::{ChatClient, ChatProvider, ChatRequest, ChatUsage, InferenceError};
use crate::pack::{LoadedPack, PackStore};

#[derive(Debug, Error)]
pub enum AdvisorError {
    #[error("projet introuvable : '{0}'")]
    ProjectNotFound(String),
    #[error("erreur domaine : {0}")]
    Domain(#[from] DomainError),
    #[error("erreur d'inférence conseiller : {0}")]
    Inference(#[from] InferenceError),
}

/// Rôle cognitif invoqué sur le conseiller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdvisorRoleKind {
    TriageInbox,
    Contradictions,
    DevilsAdvocate,
    ResumeBrief,
    JitCatchingTests,
}

/// Réponse non contraignante du conseiller cognitif (zéro pouvoir de bypass).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvisorReport {
    /// Toujours `true` : le conseiller ne valide ni ne bloque jamais une porte du Pilier 1.
    pub advisory_only: bool,
    pub enabled: bool,
    pub role: AdvisorRoleKind,
    pub project_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub model: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<ChatUsage>,
}

/// Moteur du Pilier 3 strictement lecture seule.
#[derive(Clone)]
pub struct AdvisorEngine {
    packs: PackStore,
    protocol: ProtocolEngine,
    memory: MemoryEngine,
}

impl AdvisorEngine {
    pub fn new(
        packs: impl Into<PackStore>,
        protocol: ProtocolEngine,
        memory: MemoryEngine,
    ) -> Self {
        Self {
            packs: packs.into(),
            protocol,
            memory,
        }
    }

    /// 1. Triage et dédoublonnage suggérés de l'Inbox (lecture seule).
    pub async fn triage_inbox(&self, project_id: &str) -> Result<AdvisorReport, AdvisorError> {
        let pack = self.require_pack(project_id)?;
        let items = self.protocol.list_inbox(project_id, None, 30)?;
        let open_items: Vec<_> = items
            .into_iter()
            .filter(|i| matches!(i.status, InboxStatus::New | InboxStatus::Triaged))
            .collect();

        if open_items.is_empty() {
            return Ok(self.static_report(
                &pack,
                AdvisorRoleKind::TriageInbox,
                None,
                "Aucun élément Inbox en attente de triage.".to_string(),
            ));
        }

        let Some(client) = self.build_client_if_enabled(&pack)? else {
            let mut summary = format!(
                "Conseiller désactivé (mode off). {} à trier manuellement :",
                count_label(
                    open_items.len(),
                    "élément Inbox ouvert",
                    "éléments Inbox ouverts"
                )
            );
            for item in &open_items {
                summary.push_str(&format!("\n- [{}] {}", item.id, item.title));
            }
            return Ok(self.disabled_report(
                project_id,
                AdvisorRoleKind::TriageInbox,
                None,
                summary,
            ));
        };

        let mut prompt = String::from("Éléments Inbox ouverts :\n");
        for item in &open_items {
            prompt.push_str(&format!("- [{}] {} : {}\n", item.id, item.title, item.body));
        }

        let req = ChatRequest {
            system_prompt: "Tu es le conseiller Trimtab en lecture seule. Propose un triage concis en français : doublons potentiels, ordre de priorité et profil suggéré (leger/standard/critique).".to_string(),
            user_prompt: prompt,
        };
        let resp = client.complete(&req).await?;
        Ok(AdvisorReport {
            advisory_only: true,
            enabled: true,
            role: AdvisorRoleKind::TriageInbox,
            project_id: project_id.to_string(),
            task_id: None,
            model: resp.model,
            summary: resp.content,
            usage: Some(resp.usage),
        })
    }

    /// 2. Détection de décisions potentiellement contradictoires entre une tâche et le vault.
    pub async fn check_contradictions(
        &self,
        project_id: &str,
        task_id: &str,
    ) -> Result<AdvisorReport, AdvisorError> {
        let pack = self.require_pack(project_id)?;
        let task = self.protocol.get_task(project_id, task_id)?;
        let query = format!("{} {}", task.title, task.description);
        let hybrid = self.memory.hybrid_search(project_id, &query, 5).await.ok();

        let Some(client) = self.build_client_if_enabled(&pack)? else {
            let hits = hybrid
                .as_ref()
                .map(|h| h.vault_hits.as_slice())
                .unwrap_or_default();
            let mut summary = format!(
                "Conseiller désactivé (mode off). {} pour vérification manuelle{}",
                count_label(
                    hits.len(),
                    "extrait du vault rapproché",
                    "extraits du vault rapprochés"
                ),
                if hits.is_empty() { "." } else { " :" }
            );
            for hit in hits {
                summary.push_str(&format!(
                    "\n- {}#{} : {}",
                    hit.path,
                    hit.heading,
                    one_line_excerpt(&hit.excerpt, 160)
                ));
            }
            return Ok(self.disabled_report(
                project_id,
                AdvisorRoleKind::Contradictions,
                Some(task.id),
                summary,
            ));
        };

        let mut prompt = format!(
            "Tâche {} ({}, état={}) : {}\nDescription : {}\n\nNotes/Décisions du vault liées :\n",
            task.id,
            task.profile.as_str(),
            task.state.as_str(),
            task.title,
            task.description
        );
        if let Some(h) = &hybrid {
            for hit in &h.vault_hits {
                prompt.push_str(&format!(
                    "- {}#{} : {}\n",
                    hit.path, hit.heading, hit.excerpt
                ));
            }
        }

        let req = ChatRequest {
            system_prompt: "Tu es le conseiller Trimtab (lecture seule). Signale en français toute contradiction potentielle entre cette tâche et les décisions/notes fournies, ou indique qu'aucune contradiction manifeste n'apparaît.".to_string(),
            user_prompt: prompt,
        };
        let resp = client.complete(&req).await?;
        Ok(AdvisorReport {
            advisory_only: true,
            enabled: true,
            role: AdvisorRoleKind::Contradictions,
            project_id: project_id.to_string(),
            task_id: Some(task.id),
            model: resp.model,
            summary: resp.content,
            usage: Some(resp.usage),
        })
    }

    /// 3. Revue « avocat du diable » avant clôture (lecture seule, aucun droit de bypass).
    pub async fn devils_advocate_review(
        &self,
        project_id: &str,
        task_id: &str,
    ) -> Result<AdvisorReport, AdvisorError> {
        let pack = self.require_pack(project_id)?;
        let task = self.protocol.get_task(project_id, task_id)?;
        let readiness = self
            .protocol
            .evaluate_transition(project_id, task_id, TaskState::Clos)?;
        let rules = self.protocol.matching_rules_for_task(&task)?;

        let blocking_waits = if readiness.blocking_wait_ids.is_empty() {
            "aucune".to_string()
        } else {
            readiness.blocking_wait_ids.join(", ")
        };

        let Some(client) = self.build_client_if_enabled(&pack)? else {
            let mut summary = format!(
                "Conseiller désactivé (mode off). Clôture prête : {} • {} • {}.",
                if readiness.ready { "oui" } else { "non" },
                count_label(readiness.gates.len(), "porte évaluée", "portes évaluées"),
                count_label(
                    readiness.blocking_wait_ids.len(),
                    "attente bloquante",
                    "attentes bloquantes"
                )
            );
            for gate in &readiness.gates {
                summary.push_str(&format!(
                    "\n- porte {} : {}",
                    gate.gate_id,
                    gate.status.as_str()
                ));
            }
            if !readiness.blocking_wait_ids.is_empty() {
                summary.push_str(&format!("\n- attentes bloquantes : {blocking_waits}"));
            }
            return Ok(self.disabled_report(
                project_id,
                AdvisorRoleKind::DevilsAdvocate,
                Some(task.id),
                summary,
            ));
        };

        let mut prompt = format!(
            "Tâche {} [{} | {}] : {}\nDescription : {}\nClôture prête (moteur déterministe) : {}\nAttentes bloquantes ouvertes : {}\nRègles actives :\n",
            task.id,
            task.profile.as_str(),
            task.state.as_str(),
            task.title,
            task.description,
            if readiness.ready { "oui" } else { "non" },
            blocking_waits
        );
        for rule in rules {
            prompt.push_str(&format!("- [{}] {}\n", rule.id, rule.instruction));
        }

        let req = ChatRequest {
            system_prompt: "Tu es l'avocat du diable Trimtab (lecture seule, sans pouvoir de blocage). Identifie en 3 à 5 points concis en français les risques, cas limites ou oublis possibles avant clôture.".to_string(),
            user_prompt: prompt,
        };
        let resp = client.complete(&req).await?;
        Ok(AdvisorReport {
            advisory_only: true,
            enabled: true,
            role: AdvisorRoleKind::DevilsAdvocate,
            project_id: project_id.to_string(),
            task_id: Some(task.id),
            model: resp.model,
            summary: resp.content,
            usage: Some(resp.usage),
        })
    }

    /// 4. Synthèse de reprise pour une tâche suspendue ou en attente.
    pub async fn resume_brief(
        &self,
        project_id: &str,
        task_id: &str,
    ) -> Result<AdvisorReport, AdvisorError> {
        let pack = self.require_pack(project_id)?;
        let task = self.protocol.get_task(project_id, task_id)?;
        let waits = self
            .protocol
            .list_open_waits(project_id, Some(task_id), 20)?;

        let deterministic_summary = format!(
            "Reprise {} — état : {} (précédent : {})\nBranche : {} • commit de base : {}\nProchaine action : {}\nAttentes ouvertes : {}",
            task.id,
            task.state.as_str(),
            task.previous_state.map_or("aucun", TaskState::as_str),
            task.git_branch.as_deref().unwrap_or("non renseignée"),
            task.base_commit.as_deref().unwrap_or("non renseigné"),
            task.next_action.as_deref().unwrap_or("non renseignée"),
            waits.len()
        );

        let Some(client) = self.build_client_if_enabled(&pack)? else {
            return Ok(self.disabled_report(
                project_id,
                AdvisorRoleKind::ResumeBrief,
                Some(task.id),
                deterministic_summary,
            ));
        };

        let req = ChatRequest {
            system_prompt: "Tu es le conseiller Trimtab (lecture seule). Rédige une synthèse de reprise ultra-courte en français (état, branche/commit, prochaine action immédiate).".to_string(),
            user_prompt: format!("{deterministic_summary}\nTitre : {}\nDescription : {}", task.title, task.description),
        };
        let resp = client.complete(&req).await?;
        Ok(AdvisorReport {
            advisory_only: true,
            enabled: true,
            role: AdvisorRoleKind::ResumeBrief,
            project_id: project_id.to_string(),
            task_id: Some(task.id),
            model: resp.model,
            summary: resp.content,
            usage: Some(resp.usage),
        })
    }

    /// Plan de *Catching Just-in-Time Tests* (paradigme Meta Engineering 2026, lecture seule) :
    /// cible les frontières à risque (sécurité, concurrence, isolation, cas limites) et propose
    /// des tests éphémères conçus pour échouer en cas de régression sur le diff courant.
    pub async fn generate_jit_catching_tests(
        &self,
        project_id: &str,
        task_id: &str,
    ) -> Result<AdvisorReport, AdvisorError> {
        let pack = self.require_pack(project_id)?;
        let task = self.protocol.get_task(project_id, task_id)?;
        let rules = self.protocol.matching_rules_for_task(&task)?;
        let query = format!("{} {}", task.title, task.description);
        let search = self.memory.hybrid_search(project_id, &query, 6).await.ok();

        let symbol_lines: Vec<String> = search
            .as_ref()
            .map(|s| {
                s.symbols
                    .iter()
                    .take(6)
                    .map(|sym| {
                        format!(
                            "- `{}` ({}:{}-{})",
                            sym.qualified_name, sym.file_path, sym.start_line, sym.end_line
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let test_lines: Vec<String> = search
            .as_ref()
            .map(|s| {
                s.related_tests
                    .iter()
                    .take(6)
                    .map(|t| format!("- `{}` ({})", t.qualified_name, t.file_path))
                    .collect()
            })
            .unwrap_or_default();

        let deterministic_plan = format!(
            "Plan JiT Catching Tests pour {} ({}, profil {}) :\n\
             1. Frontières de sécurité & rôles (D010) : tenter l'opération avec rôle `agent` sans privilège `human` et sans jeton Bearer OIDC → doit échouer (401/403).\n\
             2. Isolation multi-projets (D011) : tenter d'accéder ou muter cette ressource via un autre `project_id` → doit renvoyer 404 sans effet de bord.\n\
             3. Concurrence & invariants (D013) : soumettre 2 mutations parallèles avec la même `expected_version` → exactement 1 succès, 1 conflit 409.\n\
             4. Entrées adverses & fuzz : chaînes vides, caractères de contrôle, path traversal (`../`), wildcards glob multiples (`a*b*c`).\n\
             Règles actives ({}) : {}\n\
             Symboles impactés détectés ({}) :\n{}\n\
             Tests existants liés ({}) :\n{}",
            task.id,
            task.state.as_str(),
            task.profile.as_str(),
            rules.len(),
            rules
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            symbol_lines.len(),
            if symbol_lines.is_empty() {
                "- (aucun symbole indexé pour cette requête)".to_string()
            } else {
                symbol_lines.join("\n")
            },
            test_lines.len(),
            if test_lines.is_empty() {
                "- (aucun test lié identifié — risque de régression silencieux élevé)".to_string()
            } else {
                test_lines.join("\n")
            }
        );

        let Some(client) = self.build_client_if_enabled(&pack)? else {
            return Ok(self.disabled_report(
                project_id,
                AdvisorRoleKind::JitCatchingTests,
                Some(task.id),
                deterministic_plan,
            ));
        };

        let req = ChatRequest {
            system_prompt: "Tu es le générateur de Catching Just-in-Time Tests (JiTTests) de Trimtab en lecture seule. Conçois 3 à 5 scénarios de tests éphémères spécifiquement faits pour ÉCHOUER si le code viole une frontière (sécurité, concurrence, isolation, cas limites). Réponds en français structuré avec vecteur d'attaque, signal d'échec attendu et squelette de test.".to_string(),
            user_prompt: format!(
                "Tâche {} : {}\nDescription : {}\n\nContexte déterministe :\n{}",
                task.id, task.title, task.description, deterministic_plan
            ),
        };
        let resp = client.complete(&req).await?;
        Ok(AdvisorReport {
            advisory_only: true,
            enabled: true,
            role: AdvisorRoleKind::JitCatchingTests,
            project_id: project_id.to_string(),
            task_id: Some(task.id),
            model: resp.model,
            summary: resp.content,
            usage: Some(resp.usage),
        })
    }

    fn require_pack(&self, project_id: &str) -> Result<Arc<LoadedPack>, AdvisorError> {
        self.packs
            .get(project_id)
            .ok_or_else(|| AdvisorError::ProjectNotFound(project_id.to_string()))
    }

    fn build_client_if_enabled(
        &self,
        pack: &LoadedPack,
    ) -> Result<Option<ChatClient>, AdvisorError> {
        if !pack.inference.advisor.is_enabled() {
            return Ok(None);
        }
        Ok(Some(ChatClient::from_profile(
            pack.inference.advisor.clone(),
        )?))
    }

    fn disabled_report(
        &self,
        project_id: &str,
        role: AdvisorRoleKind,
        task_id: Option<String>,
        summary: String,
    ) -> AdvisorReport {
        AdvisorReport {
            advisory_only: true,
            enabled: false,
            role,
            project_id: project_id.to_string(),
            task_id,
            model: "off".to_string(),
            summary,
            usage: None,
        }
    }

    fn static_report(
        &self,
        pack: &LoadedPack,
        role: AdvisorRoleKind,
        task_id: Option<String>,
        summary: String,
    ) -> AdvisorReport {
        AdvisorReport {
            advisory_only: true,
            enabled: pack.inference.advisor.is_enabled(),
            role,
            project_id: pack.project_id.clone(),
            task_id,
            model: pack
                .inference
                .advisor
                .model
                .clone()
                .unwrap_or_else(|| "off".to_string()),
            summary,
            usage: None,
        }
    }
}

/// Accord en nombre des synthèses déterministes : « 1 porte évaluée », « 2 portes évaluées »
/// (en français, 0 et 1 restent au singulier).
fn count_label(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count > 1 { many } else { one })
}

/// Ramène un extrait sur une seule ligne, bornée à `max_chars` caractères : la synthèse est
/// affichée telle quelle dans l'interface et renvoyée aux agents.
fn one_line_excerpt(text: &str, max_chars: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max_chars {
        return line;
    }
    let mut short: String = line.chars().take(max_chars).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::{count_label, one_line_excerpt};

    #[test]
    fn count_label_agrees_in_number() {
        assert_eq!(count_label(0, "porte", "portes"), "0 porte");
        assert_eq!(count_label(1, "porte", "portes"), "1 porte");
        assert_eq!(count_label(2, "porte", "portes"), "2 portes");
    }

    #[test]
    fn one_line_excerpt_flattens_and_bounds_text() {
        assert_eq!(
            one_line_excerpt("  une\n ligne\t courte ", 40),
            "une ligne courte"
        );
        let long = "é".repeat(50);
        let short = one_line_excerpt(&long, 10);
        assert_eq!(short.chars().count(), 11);
        assert!(short.ends_with('…'));
    }
}
