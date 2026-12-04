use serde::{Deserialize, Serialize};

/// États du cycle de vie déterministe (Pilier 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Triage,
    Plan,
    Execution,
    Verification,
    Clos,
    Suspendue,
    EnAttenteUtilisateur,
}

/// Profils de rigueur du protocole (Pilier 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RigourProfile {
    Leger,
    Standard,
    Critique,
}

/// Types d'attente utilisateur bloquante ou informative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitKind {
    Validation,
    Secret,
    RevueVisuelle,
    Choix,
}

#[cfg(test)]
mod tests {
    use super::{RigourProfile, TaskState, WaitKind};

    #[test]
    fn serializes_canonical_snake_case() {
        assert_eq!(
            serde_json::to_string(&TaskState::EnAttenteUtilisateur).expect("ser"),
            "\"en_attente_utilisateur\""
        );
        assert_eq!(
            serde_json::to_string(&RigourProfile::Critique).expect("ser"),
            "\"critique\""
        );
        assert_eq!(
            serde_json::to_string(&WaitKind::RevueVisuelle).expect("ser"),
            "\"revue_visuelle\""
        );
    }
}
