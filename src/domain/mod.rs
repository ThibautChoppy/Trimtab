pub mod engine;
pub mod errors;
pub mod interruptions;
pub mod models;
pub mod state_machine;

use serde::{Deserialize, Serialize};

pub use engine::ProtocolEngine;
pub use errors::DomainError;
pub use models::{
    ActorContext, AmendTaskCmd, AuditEvent, CaptureInboxCmd, ClaimTaskCmd, CreateTaskCmd,
    GateCheck, InboxItem, JitRule, JitTaskSummary, OpenWaitCmd, PromoteInboxCmd, PushUrgentCmd,
    RecordEvidenceCmd, ReleaseTaskCmd, ResolveWaitCmd, Task, TaskContextPacket, TaskEvidence,
    TransitionReadiness, TransitionTaskCmd, UserWait,
};

/// États du cycle de vie déterministe (Pilier 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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

impl TaskState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Triage => "triage",
            Self::Plan => "plan",
            Self::Execution => "execution",
            Self::Verification => "verification",
            Self::Clos => "clos",
            Self::Suspendue => "suspendue",
            Self::EnAttenteUtilisateur => "en_attente_utilisateur",
        }
    }

    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value {
            "triage" => Some(Self::Triage),
            "plan" => Some(Self::Plan),
            "execution" => Some(Self::Execution),
            "verification" => Some(Self::Verification),
            "clos" => Some(Self::Clos),
            "suspendue" => Some(Self::Suspendue),
            "en_attente_utilisateur" => Some(Self::EnAttenteUtilisateur),
            _ => None,
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Triage | Self::Plan | Self::Execution | Self::Verification
        )
    }
}

/// Profils de rigueur du protocole (Pilier 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RigourProfile {
    Leger,
    Standard,
    Critique,
}

impl RigourProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Leger => "leger",
            Self::Standard => "standard",
            Self::Critique => "critique",
        }
    }

    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value {
            "leger" => Some(Self::Leger),
            "standard" => Some(Self::Standard),
            "critique" => Some(Self::Critique),
            _ => None,
        }
    }
}

/// Types d'attente utilisateur bloquante ou informative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitKind {
    Validation,
    Secret,
    RevueVisuelle,
    Choix,
}

impl WaitKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Validation => "validation",
            Self::Secret => "secret",
            Self::RevueVisuelle => "revue_visuelle",
            Self::Choix => "choix",
        }
    }

    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value {
            "validation" => Some(Self::Validation),
            "secret" => Some(Self::Secret),
            "revue_visuelle" => Some(Self::RevueVisuelle),
            "choix" => Some(Self::Choix),
            _ => None,
        }
    }
}

/// Statut d'une attente utilisateur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitStatus {
    Open,
    Resolved,
    Cancelled,
}

impl WaitStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value {
            "open" => Some(Self::Open),
            "resolved" => Some(Self::Resolved),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// Nature d'une preuve de porte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Test,
    Ci,
    Diff,
    Probe,
    Manual,
}

impl EvidenceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Ci => "ci",
            Self::Diff => "diff",
            Self::Probe => "probe",
            Self::Manual => "manual",
        }
    }

    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value {
            "test" => Some(Self::Test),
            "ci" => Some(Self::Ci),
            "diff" => Some(Self::Diff),
            "probe" => Some(Self::Probe),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
}

/// Statut d'une preuve enregistrée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    Passed,
    Failed,
    Pending,
}

impl EvidenceStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Pending => "pending",
        }
    }

    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value {
            "passed" => Some(Self::Passed),
            "failed" => Some(Self::Failed),
            "pending" => Some(Self::Pending),
            _ => None,
        }
    }
}

/// Origine technique d'une preuve enregistrée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceSource {
    Cli,
    Webhook,
    Probe,
    #[serde(alias = "ui")]
    Api,
    Mcp,
}

impl EvidenceSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Webhook => "webhook",
            Self::Probe => "probe",
            Self::Api => "api",
            Self::Mcp => "mcp",
        }
    }

    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value {
            "cli" => Some(Self::Cli),
            "webhook" => Some(Self::Webhook),
            "probe" => Some(Self::Probe),
            "api" => Some(Self::Api),
            "mcp" => Some(Self::Mcp),
            _ => None,
        }
    }
}

/// Statut d'un élément de l'Inbox (capture rapide sans dérive).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxStatus {
    New,
    Triaged,
    Promoted,
    Dismissed,
}

impl InboxStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Triaged => "triaged",
            Self::Promoted => "promoted",
            Self::Dismissed => "dismissed",
        }
    }

    pub fn from_str_slug(value: &str) -> Option<Self> {
        match value {
            "new" => Some(Self::New),
            "triaged" => Some(Self::Triaged),
            "promoted" => Some(Self::Promoted),
            "dismissed" => Some(Self::Dismissed),
            _ => None,
        }
    }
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
