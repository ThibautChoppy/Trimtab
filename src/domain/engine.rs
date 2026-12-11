use std::sync::Arc;

use rusqlite::{params, Transaction, TransactionBehavior};
use serde_json::json;

use crate::domain::state_machine::{requires_gate_check, validate_transition};
use crate::domain::{
    ActorContext, AuditEvent, ClaimTaskCmd, CreateTaskCmd, DomainError, EvidenceKind,
    EvidenceSource, EvidenceStatus, GateCheck, OpenWaitCmd, RecordEvidenceCmd, ReleaseTaskCmd,
    ResolveWaitCmd, Task, TaskEvidence, TaskState, TransitionReadiness, TransitionTaskCmd,
    UserWait, WaitStatus,
};
use crate::pack::{GateKind, LoadedPack, PackStore, ProtocolSpec, RuleDef};
use crate::security::ActorRole;
use crate::storage::protocol::{
    clamp_limit, fetch_task, fetch_wait, insert_audit, latest_gate_status, map_audit_row,
    map_evidence_row, map_task_row, map_wait_row, next_scoped_id, open_blocking_wait_ids,
    AuditEntry,
};
use crate::storage::{Database, StorageError};

/// Moteur déterministe du Pilier 1 (multi-projets, verrou optimiste, portes et attentes).
#[derive(Clone)]
pub struct ProtocolEngine {
    pub(crate) db: Database,
    pub(crate) packs: PackStore,
}

impl ProtocolEngine {
    pub fn new(db: Database, packs: impl Into<PackStore>) -> Self {
        Self {
            db,
            packs: packs.into(),
        }
    }

    /// Crée une nouvelle tâche dans l'état initial `triage` (version = 1) et trace l'audit.
    pub fn create_task(
        &self,
        actor: &ActorContext,
        cmd: CreateTaskCmd,
    ) -> Result<Task, DomainError> {
        if cmd.title.trim().is_empty() {
            return Err(DomainError::InvalidInput(
                "le titre de la tâche ne peut pas être vide".to_string(),
            ));
        }
        let pack = self.require_pack(&cmd.project_id)?;
        let domains_json = serde_json::to_string(&cmd.domains)
            .map_err(|e| DomainError::InvalidInput(e.to_string()))?;

        self.db.with_conn(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(StorageError::from)?;
            let task_id = next_scoped_id(&tx, "tasks", &cmd.project_id, "T")?;
            tx.execute(
                "INSERT INTO tasks (
                    id, project_id, title, description, profile, state,
                    parent_task_id, owner_session, version, domains_json,
                    git_branch, base_commit, next_action
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 'triage', ?6, ?7, 1, ?8, ?9, ?10, ?11)",
                params![
                    task_id,
                    cmd.project_id,
                    cmd.title,
                    cmd.description,
                    cmd.profile.as_str(),
                    cmd.parent_task_id,
                    actor.session_id,
                    domains_json,
                    cmd.git_branch,
                    cmd.base_commit,
                    cmd.next_action,
                ],
            )
            .map_err(StorageError::from)?;

            let details = json!({
                "profile": cmd.profile.as_str(),
                "title": cmd.title,
            })
            .to_string();
            insert_audit(
                &tx,
                &AuditEntry {
                    project_id: &cmd.project_id,
                    entity_type: "task",
                    entity_id: &task_id,
                    action: "task_created",
                    actor,
                    pack_sha256: Some(&pack.sha256),
                    details_json: &details,
                },
            )?;

            let task = fetch_task(&tx, &cmd.project_id, &task_id)?.ok_or_else(|| {
                DomainError::TaskNotFound {
                    project_id: cmd.project_id.clone(),
                    task_id: task_id.clone(),
                }
            })?;
            tx.commit().map_err(StorageError::from)?;
            Ok(task)
        })
    }

    pub fn get_task(&self, project_id: &str, task_id: &str) -> Result<Task, DomainError> {
        let _ = self.require_pack(project_id)?;
        self.db.with_conn(|conn| {
            let tx = conn.transaction().map_err(StorageError::from)?;
            fetch_task(&tx, project_id, task_id)?.ok_or_else(|| DomainError::TaskNotFound {
                project_id: project_id.to_string(),
                task_id: task_id.to_string(),
            })
        })
    }

    pub fn list_tasks(
        &self,
        project_id: &str,
        state: Option<TaskState>,
        limit: usize,
    ) -> Result<Vec<Task>, DomainError> {
        let _ = self.require_pack(project_id)?;
        let max_rows = clamp_limit(limit);
        self.db.with_conn(|conn| {
            let mut tasks = Vec::new();
            match state {
                Some(filter) => {
                    let mut stmt = conn
                        .prepare_cached(
                            "SELECT id, project_id, title, description, profile, state, previous_state,
                                    parent_task_id, owner_session, version, domains_json, git_branch,
                                    base_commit, next_action, created_at, updated_at, closed_at
                             FROM tasks
                             WHERE project_id = ?1 AND state = ?2
                             ORDER BY created_at DESC
                             LIMIT ?3",
                        )
                        .map_err(StorageError::from)?;
                    let rows = stmt
                        .query_map(params![project_id, filter.as_str(), max_rows], map_task_row)
                        .map_err(StorageError::from)?;
                    for row in rows {
                        tasks.push(row.map_err(StorageError::from)?);
                    }
                }
                None => {
                    let mut stmt = conn
                        .prepare_cached(
                            "SELECT id, project_id, title, description, profile, state, previous_state,
                                    parent_task_id, owner_session, version, domains_json, git_branch,
                                    base_commit, next_action, created_at, updated_at, closed_at
                             FROM tasks
                             WHERE project_id = ?1
                             ORDER BY created_at DESC
                             LIMIT ?2",
                        )
                        .map_err(StorageError::from)?;
                    let rows = stmt
                        .query_map(params![project_id, max_rows], map_task_row)
                        .map_err(StorageError::from)?;
                    for row in rows {
                        tasks.push(row.map_err(StorageError::from)?);
                    }
                }
            }
            Ok(tasks)
        })
    }

    /// Revendique une tâche pour une session agent/humain avec verrou optimiste (D013).
    pub fn claim_task(&self, actor: &ActorContext, cmd: ClaimTaskCmd) -> Result<Task, DomainError> {
        if cmd.session_id.trim().is_empty() {
            return Err(DomainError::InvalidInput(
                "session_id ne peut pas être vide".to_string(),
            ));
        }
        let pack = self.require_pack(&cmd.project_id)?;

        self.db.with_conn(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(StorageError::from)?;
            let task = require_task_tx(&tx, &cmd.project_id, &cmd.task_id)?;
            check_version(&task, cmd.expected_version)?;

            if let Some(current) = &task.owner_session {
                if current != &cmd.session_id && actor.role != ActorRole::Human {
                    return Err(DomainError::TaskOwnedByAnotherSession {
                        task_id: task.id,
                        current_owner: current.clone(),
                    });
                }
            }

            let updated = tx
                .execute(
                    "UPDATE tasks
                     SET owner_session = ?1,
                         version = version + 1,
                         updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                     WHERE project_id = ?2 AND id = ?3 AND version = ?4",
                    params![
                        cmd.session_id,
                        cmd.project_id,
                        cmd.task_id,
                        cmd.expected_version
                    ],
                )
                .map_err(StorageError::from)?;
            if updated == 0 {
                return Err(DomainError::OptimisticLockConflict {
                    task_id: cmd.task_id,
                    expected_version: cmd.expected_version,
                    actual_version: task.version,
                });
            }

            let details = json!({ "owner_session": cmd.session_id }).to_string();
            insert_audit(
                &tx,
                &AuditEntry {
                    project_id: &cmd.project_id,
                    entity_type: "task",
                    entity_id: &cmd.task_id,
                    action: "task_claimed",
                    actor,
                    pack_sha256: Some(&pack.sha256),
                    details_json: &details,
                },
            )?;

            let refreshed = require_task_tx(&tx, &cmd.project_id, &cmd.task_id)?;
            tx.commit().map_err(StorageError::from)?;
            Ok(refreshed)
        })
    }

    /// Libère la propriété `owner_session` d'une tâche (D013).
    pub fn release_task(
        &self,
        actor: &ActorContext,
        cmd: ReleaseTaskCmd,
    ) -> Result<Task, DomainError> {
        let pack = self.require_pack(&cmd.project_id)?;

        self.db.with_conn(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(StorageError::from)?;
            let task = require_task_tx(&tx, &cmd.project_id, &cmd.task_id)?;
            check_version(&task, cmd.expected_version)?;
            check_owner(&task, actor)?;

            tx.execute(
                "UPDATE tasks
                 SET owner_session = NULL,
                     version = version + 1,
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                 WHERE project_id = ?1 AND id = ?2 AND version = ?3",
                params![cmd.project_id, cmd.task_id, cmd.expected_version],
            )
            .map_err(StorageError::from)?;

            insert_audit(
                &tx,
                &AuditEntry {
                    project_id: &cmd.project_id,
                    entity_type: "task",
                    entity_id: &cmd.task_id,
                    action: "task_released",
                    actor,
                    pack_sha256: Some(&pack.sha256),
                    details_json: "{}",
                },
            )?;

            let refreshed = require_task_tx(&tx, &cmd.project_id, &cmd.task_id)?;
            tx.commit().map_err(StorageError::from)?;
            Ok(refreshed)
        })
    }

    /// Enregistre une preuve de porte. Les portes `user_wait` exigent le rôle `human` (D010).
    pub fn record_evidence(
        &self,
        actor: &ActorContext,
        cmd: RecordEvidenceCmd,
    ) -> Result<TaskEvidence, DomainError> {
        let pack = self.require_pack(&cmd.project_id)?;
        let protocol = protocol_of(&pack)?;
        let gate = protocol
            .gate(&cmd.gate_id)
            .ok_or_else(|| DomainError::GateNotDefined {
                gate_id: cmd.gate_id.clone(),
                valid_gates: protocol.gate_ids_joined(),
            })?;

        if gate.kind == GateKind::UserWait && actor.role != ActorRole::Human {
            return Err(DomainError::ForbiddenRole {
                action: "record_user_wait_gate_evidence",
                role: actor.role,
            });
        }

        self.db.with_conn(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(StorageError::from)?;
            let _ = require_task_tx(&tx, &cmd.project_id, &cmd.task_id)?;
            let ev = insert_evidence_tx(&tx, actor, &pack.sha256, &cmd)?;
            tx.commit().map_err(StorageError::from)?;
            Ok(ev)
        })
    }

    /// Ouvre une attente utilisateur typée. Si `blocking` est vrai sur une tâche active,
    /// bascule automatiquement la tâche en `en_attente_utilisateur` en mémorisant `previous_state`.
    pub fn open_wait(
        &self,
        actor: &ActorContext,
        cmd: OpenWaitCmd,
    ) -> Result<UserWait, DomainError> {
        if cmd.prompt.trim().is_empty() {
            return Err(DomainError::InvalidInput(
                "le prompt de l'attente utilisateur ne peut pas être vide".to_string(),
            ));
        }
        let pack = self.require_pack(&cmd.project_id)?;

        self.db.with_conn(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(StorageError::from)?;

            let wait_id = next_scoped_id(&tx, "user_waits", &cmd.project_id, "W")?;
            if let Some(task_id) = &cmd.task_id {
                let task = require_task_tx(&tx, &cmd.project_id, task_id)?;
                if cmd.blocking && task.state.is_active() {
                    tx.execute(
                        "UPDATE tasks
                         SET previous_state = state,
                             state = 'en_attente_utilisateur',
                             version = version + 1,
                             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                         WHERE project_id = ?1 AND id = ?2",
                        params![cmd.project_id, task_id],
                    )
                    .map_err(StorageError::from)?;
                }
            }

            tx.execute(
                "INSERT INTO user_waits
                    (id, project_id, task_id, kind, blocking, prompt, options_json, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'open')",
                params![
                    wait_id,
                    cmd.project_id,
                    cmd.task_id,
                    cmd.kind.as_str(),
                    i64::from(cmd.blocking),
                    cmd.prompt,
                    cmd.options_json,
                ],
            )
            .map_err(StorageError::from)?;

            let details = json!({
                "task_id": cmd.task_id,
                "kind": cmd.kind.as_str(),
                "blocking": cmd.blocking,
            })
            .to_string();
            insert_audit(
                &tx,
                &AuditEntry {
                    project_id: &cmd.project_id,
                    entity_type: "wait",
                    entity_id: &wait_id,
                    action: "wait_opened",
                    actor,
                    pack_sha256: Some(&pack.sha256),
                    details_json: &details,
                },
            )?;

            let wait = fetch_wait(&tx, &cmd.project_id, &wait_id)?.ok_or_else(|| {
                DomainError::WaitNotFound {
                    project_id: cmd.project_id.clone(),
                    wait_id: wait_id.clone(),
                }
            })?;
            tx.commit().map_err(StorageError::from)?;
            Ok(wait)
        })
    }

    /// Résout une attente utilisateur. Refuse strictement tout rôle non-`human` si `blocking` (D010).
    pub fn resolve_wait(
        &self,
        actor: &ActorContext,
        cmd: ResolveWaitCmd,
    ) -> Result<UserWait, DomainError> {
        let pack = self.require_pack(&cmd.project_id)?;

        self.db.with_conn(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(StorageError::from)?;

            let wait = fetch_wait(&tx, &cmd.project_id, &cmd.wait_id)?.ok_or_else(|| {
                DomainError::WaitNotFound {
                    project_id: cmd.project_id.clone(),
                    wait_id: cmd.wait_id.clone(),
                }
            })?;

            if wait.status != WaitStatus::Open {
                return Err(DomainError::WaitAlreadyClosed {
                    wait_id: wait.id,
                    status: wait.status,
                });
            }
            if !actor.role.can_resolve_wait(wait.blocking) {
                return Err(DomainError::ForbiddenRole {
                    action: "resolve_blocking_wait",
                    role: actor.role,
                });
            }

            tx.execute(
                "UPDATE user_waits
                 SET status = 'resolved',
                     resolved_by_actor = ?1,
                     resolved_by_role = ?2,
                     resolution_note = ?3,
                     resolved_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                 WHERE project_id = ?4 AND id = ?5",
                params![
                    actor.actor,
                    actor.role.as_str(),
                    cmd.resolution_note,
                    cmd.project_id,
                    cmd.wait_id,
                ],
            )
            .map_err(StorageError::from)?;

            let details = json!({
                "task_id": wait.task_id,
                "satisfies_gate_id": cmd.satisfies_gate_id,
            })
            .to_string();
            insert_audit(
                &tx,
                &AuditEntry {
                    project_id: &cmd.project_id,
                    entity_type: "wait",
                    entity_id: &cmd.wait_id,
                    action: "wait_resolved",
                    actor,
                    pack_sha256: Some(&pack.sha256),
                    details_json: &details,
                },
            )?;

            if let Some(task_id) = &wait.task_id {
                self.after_wait_resolved_tx(&tx, actor, &pack, task_id, &cmd)?;
            }

            let refreshed = fetch_wait(&tx, &cmd.project_id, &cmd.wait_id)?.ok_or_else(|| {
                DomainError::WaitNotFound {
                    project_id: cmd.project_id.clone(),
                    wait_id: cmd.wait_id.clone(),
                }
            })?;
            tx.commit().map_err(StorageError::from)?;
            Ok(refreshed)
        })
    }

    /// Annule une attente utilisateur (ex. refus ou expiration d'une approbation `exec`) et reprend
    /// automatiquement la tâche liée si aucune autre attente bloquante ne demeure ouverte.
    pub fn cancel_wait(
        &self,
        actor: &ActorContext,
        project_id: &str,
        wait_id: &str,
        note: &str,
    ) -> Result<UserWait, DomainError> {
        let pack = self.require_pack(project_id)?;

        self.db.with_conn(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(StorageError::from)?;

            let wait =
                fetch_wait(&tx, project_id, wait_id)?.ok_or_else(|| DomainError::WaitNotFound {
                    project_id: project_id.to_string(),
                    wait_id: wait_id.to_string(),
                })?;

            if wait.status != WaitStatus::Open {
                return Err(DomainError::WaitAlreadyClosed {
                    wait_id: wait.id,
                    status: wait.status,
                });
            }
            if !actor.role.can_resolve_wait(wait.blocking) {
                return Err(DomainError::ForbiddenRole {
                    action: "cancel_blocking_wait",
                    role: actor.role,
                });
            }

            tx.execute(
                "UPDATE user_waits
                 SET status = 'cancelled',
                     resolved_by_actor = ?1,
                     resolved_by_role = ?2,
                     resolution_note = ?3,
                     resolved_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                 WHERE project_id = ?4 AND id = ?5",
                params![actor.actor, actor.role.as_str(), note, project_id, wait_id,],
            )
            .map_err(StorageError::from)?;

            let details = json!({
                "task_id": wait.task_id,
                "cancelled": true,
            })
            .to_string();
            insert_audit(
                &tx,
                &AuditEntry {
                    project_id,
                    entity_type: "wait",
                    entity_id: wait_id,
                    action: "wait_cancelled",
                    actor,
                    pack_sha256: Some(&pack.sha256),
                    details_json: &details,
                },
            )?;

            if let Some(task_id) = &wait.task_id {
                let dummy = ResolveWaitCmd {
                    project_id: project_id.to_string(),
                    wait_id: wait_id.to_string(),
                    resolution_note: note.to_string(),
                    satisfies_gate_id: None,
                };
                self.after_wait_resolved_tx(&tx, actor, &pack, task_id, &dummy)?;
            }

            let refreshed =
                fetch_wait(&tx, project_id, wait_id)?.ok_or_else(|| DomainError::WaitNotFound {
                    project_id: project_id.to_string(),
                    wait_id: wait_id.to_string(),
                })?;
            tx.commit().map_err(StorageError::from)?;
            Ok(refreshed)
        })
    }

    fn after_wait_resolved_tx(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        pack: &LoadedPack,
        task_id: &str,
        cmd: &ResolveWaitCmd,
    ) -> Result<(), DomainError> {
        if let Some(gate_id) = &cmd.satisfies_gate_id {
            let protocol = pack
                .protocol
                .as_ref()
                .ok_or_else(|| DomainError::ProtocolNotConfigured(cmd.project_id.clone()))?;
            if protocol.gate(gate_id).is_none() {
                return Err(DomainError::GateNotDefined {
                    gate_id: gate_id.clone(),
                    valid_gates: protocol.gate_ids_joined(),
                });
            }
            let ev_cmd = RecordEvidenceCmd {
                project_id: cmd.project_id.clone(),
                task_id: task_id.to_string(),
                gate_id: gate_id.clone(),
                kind: EvidenceKind::Manual,
                status: EvidenceStatus::Passed,
                summary: format!("Validé via résolution de l'attente {}", cmd.wait_id),
                payload_json: json!({ "wait_id": cmd.wait_id }).to_string(),
                source: EvidenceSource::Api,
            };
            let _ = insert_evidence_tx(tx, actor, &pack.sha256, &ev_cmd)?;
        }

        let task = require_task_tx(tx, &cmd.project_id, task_id)?;
        if task.state == TaskState::EnAttenteUtilisateur {
            let remaining = open_blocking_wait_ids(tx, &cmd.project_id, task_id)?;
            if remaining.is_empty() {
                if let Some(prev) = task.previous_state {
                    tx.execute(
                        "UPDATE tasks
                         SET state = ?1,
                             previous_state = NULL,
                             version = version + 1,
                             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                         WHERE project_id = ?2 AND id = ?3",
                        params![prev.as_str(), cmd.project_id, task_id],
                    )
                    .map_err(StorageError::from)?;

                    let resume_details = json!({ "resumed_state": prev.as_str() }).to_string();
                    insert_audit(
                        tx,
                        &AuditEntry {
                            project_id: &cmd.project_id,
                            entity_type: "task",
                            entity_id: task_id,
                            action: "task_resumed_from_wait",
                            actor,
                            pack_sha256: Some(&pack.sha256),
                            details_json: &resume_details,
                        },
                    )?;
                }
            }
        }

        Ok(())
    }

    /// Exécute une transition d'état en garantissant tous les invariants (portes, attentes, version, session).
    pub fn transition_task(
        &self,
        actor: &ActorContext,
        cmd: TransitionTaskCmd,
    ) -> Result<Task, DomainError> {
        let pack = self.require_pack(&cmd.project_id)?;
        let protocol = protocol_of(&pack)?;

        self.db.with_conn(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(StorageError::from)?;

            let task = require_task_tx(&tx, &cmd.project_id, &cmd.task_id)?;
            check_version(&task, cmd.expected_version)?;
            check_owner(&task, actor)?;

            let new_previous =
                validate_transition(task.state, task.previous_state, cmd.target_state).ok_or(
                    DomainError::InvalidTransition {
                        from: task.state,
                        to: cmd.target_state,
                    },
                )?;

            // Invariant non négociable : impossible de clore ou de quitter EnAttenteUtilisateur
            // tant qu'une attente bloquante reste ouverte.
            if cmd.target_state == TaskState::Clos || task.state == TaskState::EnAttenteUtilisateur
            {
                let blocking = open_blocking_wait_ids(&tx, &cmd.project_id, &cmd.task_id)?;
                if !blocking.is_empty() {
                    return Err(DomainError::BlockingWaitsOpen {
                        task_id: cmd.task_id,
                        wait_ids: blocking,
                    });
                }
            }

            if requires_gate_check(task.state, cmd.target_state) {
                let required = protocol.required_gates(task.profile, task.state, cmd.target_state);
                let mut missing = Vec::new();
                for gate_id in required {
                    let status = latest_gate_status(&tx, &cmd.project_id, &cmd.task_id, gate_id)?;
                    if status != EvidenceStatus::Passed {
                        missing.push(gate_id.clone());
                    }
                }
                if !missing.is_empty() {
                    return Err(DomainError::MissingGates {
                        to: cmd.target_state,
                        missing,
                    });
                }
            }

            let closed_at_sql = if cmd.target_state == TaskState::Clos {
                "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')"
            } else {
                "closed_at"
            };
            let sql = format!(
                "UPDATE tasks
                 SET state = ?1,
                     previous_state = ?2,
                     next_action = COALESCE(?3, next_action),
                     version = version + 1,
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                     closed_at = {closed_at_sql}
                 WHERE project_id = ?4 AND id = ?5 AND version = ?6"
            );
            let updated = tx
                .execute(
                    &sql,
                    params![
                        cmd.target_state.as_str(),
                        new_previous.map(TaskState::as_str),
                        cmd.next_action,
                        cmd.project_id,
                        cmd.task_id,
                        cmd.expected_version,
                    ],
                )
                .map_err(StorageError::from)?;
            if updated == 0 {
                return Err(DomainError::OptimisticLockConflict {
                    task_id: cmd.task_id,
                    expected_version: cmd.expected_version,
                    actual_version: task.version,
                });
            }

            let details = json!({
                "from": task.state.as_str(),
                "to": cmd.target_state.as_str(),
                "version": task.version + 1,
            })
            .to_string();
            insert_audit(
                &tx,
                &AuditEntry {
                    project_id: &cmd.project_id,
                    entity_type: "task",
                    entity_id: &cmd.task_id,
                    action: "task_transitioned",
                    actor,
                    pack_sha256: Some(&pack.sha256),
                    details_json: &details,
                },
            )?;

            let refreshed = require_task_tx(&tx, &cmd.project_id, &cmd.task_id)?;
            if cmd.target_state == TaskState::Clos {
                if let Some(parent_id) = &refreshed.parent_task_id {
                    maybe_resume_parent_tx(&tx, actor, &pack, &cmd.project_id, parent_id)?;
                }
            }
            tx.commit().map_err(StorageError::from)?;
            Ok(refreshed)
        })
    }

    /// Évalue sans muter si une tâche est prête à franchir une transition vers `target_state`.
    pub fn evaluate_transition(
        &self,
        project_id: &str,
        task_id: &str,
        target_state: TaskState,
    ) -> Result<TransitionReadiness, DomainError> {
        let pack = self.require_pack(project_id)?;
        let protocol = protocol_of(&pack)?;

        self.db.with_conn(|conn| {
            let tx = conn.transaction().map_err(StorageError::from)?;
            let task = require_task_tx(&tx, project_id, task_id)?;
            let blocking_wait_ids = open_blocking_wait_ids(&tx, project_id, task_id)?;
            let required = protocol.required_gates(task.profile, task.state, target_state);

            let mut gates = Vec::with_capacity(required.len());
            let mut all_passed = true;
            for gate_id in required {
                let status = latest_gate_status(&tx, project_id, task_id, gate_id)?;
                if status != EvidenceStatus::Passed {
                    all_passed = false;
                }
                gates.push(GateCheck {
                    gate_id: gate_id.clone(),
                    status,
                    required: true,
                });
            }

            let transition_ok =
                validate_transition(task.state, task.previous_state, target_state).is_some();
            let waits_ok = (target_state != TaskState::Clos
                && task.state != TaskState::EnAttenteUtilisateur)
                || blocking_wait_ids.is_empty();

            Ok(TransitionReadiness {
                target_state,
                ready: transition_ok && waits_ok && all_passed,
                blocking_wait_ids,
                gates,
            })
        })
    }

    /// Retourne les règles atomiques applicables *Just-In-Time* à une tâche.
    pub fn matching_rules_for_task(&self, task: &Task) -> Result<Vec<RuleDef>, DomainError> {
        let pack = self.require_pack(&task.project_id)?;
        let Some(rules_spec) = pack.rules.as_ref() else {
            return Ok(Vec::new());
        };
        Ok(rules_spec
            .matching(task.state, task.profile, &task.domains)
            .cloned()
            .collect())
    }

    pub fn list_open_waits(
        &self,
        project_id: &str,
        task_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<UserWait>, DomainError> {
        let _ = self.require_pack(project_id)?;
        let max_rows = clamp_limit(limit);
        self.db.with_conn(|conn| {
            let mut waits = Vec::new();
            match task_id {
                Some(tid) => {
                    let mut stmt = conn
                        .prepare_cached(
                            "SELECT id, project_id, task_id, kind, blocking, prompt, options_json,
                                    status, resolved_by_actor, resolved_by_role, resolution_note,
                                    created_at, resolved_at
                             FROM user_waits
                             WHERE project_id = ?1 AND task_id = ?2 AND status = 'open'
                             ORDER BY created_at ASC
                             LIMIT ?3",
                        )
                        .map_err(StorageError::from)?;
                    let rows = stmt
                        .query_map(params![project_id, tid, max_rows], map_wait_row)
                        .map_err(StorageError::from)?;
                    for row in rows {
                        waits.push(row.map_err(StorageError::from)?);
                    }
                }
                None => {
                    let mut stmt = conn
                        .prepare_cached(
                            "SELECT id, project_id, task_id, kind, blocking, prompt, options_json,
                                    status, resolved_by_actor, resolved_by_role, resolution_note,
                                    created_at, resolved_at
                             FROM user_waits
                             WHERE project_id = ?1 AND status = 'open'
                             ORDER BY created_at ASC
                             LIMIT ?2",
                        )
                        .map_err(StorageError::from)?;
                    let rows = stmt
                        .query_map(params![project_id, max_rows], map_wait_row)
                        .map_err(StorageError::from)?;
                    for row in rows {
                        waits.push(row.map_err(StorageError::from)?);
                    }
                }
            }
            Ok(waits)
        })
    }

    /// Journal d'audit du projet. Avec `entity_id` : l'historique de l'entité, dans l'ordre
    /// chronologique. Sans : les `limit` événements les plus récents, du plus récent au plus
    /// ancien (un journal borné doit montrer la fin de l'histoire, pas son début).
    pub fn list_audit_events(
        &self,
        project_id: &str,
        entity_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AuditEvent>, DomainError> {
        let _ = self.require_pack(project_id)?;
        let max_rows = clamp_limit(limit);
        self.db.with_conn(|conn| {
            let mut events = Vec::new();
            match entity_id {
                Some(eid) => {
                    let mut stmt = conn
                        .prepare_cached(
                            "SELECT id, project_id, entity_type, entity_id, action, actor,
                                    actor_role, pack_sha256, details_json, created_at
                             FROM audit_events
                             WHERE project_id = ?1 AND entity_id = ?2
                             ORDER BY id ASC
                             LIMIT ?3",
                        )
                        .map_err(StorageError::from)?;
                    let rows = stmt
                        .query_map(params![project_id, eid, max_rows], map_audit_row)
                        .map_err(StorageError::from)?;
                    for row in rows {
                        events.push(row.map_err(StorageError::from)?);
                    }
                }
                None => {
                    let mut stmt = conn
                        .prepare_cached(
                            "SELECT id, project_id, entity_type, entity_id, action, actor,
                                    actor_role, pack_sha256, details_json, created_at
                             FROM audit_events
                             WHERE project_id = ?1
                             ORDER BY id DESC
                             LIMIT ?2",
                        )
                        .map_err(StorageError::from)?;
                    let rows = stmt
                        .query_map(params![project_id, max_rows], map_audit_row)
                        .map_err(StorageError::from)?;
                    for row in rows {
                        events.push(row.map_err(StorageError::from)?);
                    }
                }
            }
            Ok(events)
        })
    }

    pub(crate) fn require_pack(&self, project_id: &str) -> Result<Arc<LoadedPack>, DomainError> {
        self.packs
            .get(project_id)
            .ok_or_else(|| DomainError::ProjectNotFound(project_id.to_string()))
    }
}

fn protocol_of(pack: &LoadedPack) -> Result<&ProtocolSpec, DomainError> {
    pack.protocol
        .as_ref()
        .ok_or_else(|| DomainError::ProtocolNotConfigured(pack.project_id.clone()))
}

pub(crate) fn require_task_tx(
    tx: &Transaction<'_>,
    project_id: &str,
    task_id: &str,
) -> Result<Task, DomainError> {
    fetch_task(tx, project_id, task_id)?.ok_or_else(|| DomainError::TaskNotFound {
        project_id: project_id.to_string(),
        task_id: task_id.to_string(),
    })
}

pub(crate) fn check_version(task: &Task, expected_version: i64) -> Result<(), DomainError> {
    if task.version != expected_version {
        return Err(DomainError::OptimisticLockConflict {
            task_id: task.id.clone(),
            expected_version,
            actual_version: task.version,
        });
    }
    Ok(())
}

pub(crate) fn check_owner(task: &Task, actor: &ActorContext) -> Result<(), DomainError> {
    if actor.role == ActorRole::Human {
        return Ok(());
    }
    if let Some(current) = &task.owner_session {
        if actor.session_id.as_deref() != Some(current.as_str()) {
            return Err(DomainError::TaskOwnedByAnotherSession {
                task_id: task.id.clone(),
                current_owner: current.clone(),
            });
        }
    }
    Ok(())
}

/// Remontée automatique (Pop) de la tâche parent suspendue lors de la clôture d'une urgence.
fn maybe_resume_parent_tx(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    pack: &LoadedPack,
    project_id: &str,
    parent_id: &str,
) -> Result<(), DomainError> {
    let Some(parent) = fetch_task(tx, project_id, parent_id)? else {
        return Ok(());
    };
    if parent.state != TaskState::Suspendue {
        return Ok(());
    }
    let Some(prev) = parent.previous_state else {
        return Ok(());
    };
    tx.execute(
        "UPDATE tasks
         SET state = ?1,
             previous_state = NULL,
             version = version + 1,
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
         WHERE project_id = ?2 AND id = ?3",
        params![prev.as_str(), project_id, parent_id],
    )
    .map_err(StorageError::from)?;

    let details = json!({ "resumed_state": prev.as_str() }).to_string();
    insert_audit(
        tx,
        &AuditEntry {
            project_id,
            entity_type: "task",
            entity_id: parent_id,
            action: "task_auto_resumed_after_urgent",
            actor,
            pack_sha256: Some(&pack.sha256),
            details_json: &details,
        },
    )?;
    Ok(())
}

fn insert_evidence_tx(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    pack_sha256: &str,
    cmd: &RecordEvidenceCmd,
) -> Result<TaskEvidence, DomainError> {
    tx.execute(
        "INSERT INTO task_evidences
            (project_id, task_id, gate_id, kind, status, summary, payload_json, source)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            cmd.project_id,
            cmd.task_id,
            cmd.gate_id,
            cmd.kind.as_str(),
            cmd.status.as_str(),
            cmd.summary,
            cmd.payload_json,
            cmd.source.as_str(),
        ],
    )
    .map_err(StorageError::from)?;
    let row_id = tx.last_insert_rowid();

    let details = json!({
        "gate_id": cmd.gate_id,
        "status": cmd.status.as_str(),
        "source": cmd.source.as_str(),
    })
    .to_string();
    insert_audit(
        tx,
        &AuditEntry {
            project_id: &cmd.project_id,
            entity_type: "task",
            entity_id: &cmd.task_id,
            action: "evidence_recorded",
            actor,
            pack_sha256: Some(pack_sha256),
            details_json: &details,
        },
    )?;

    let ev = tx
        .query_row(
            "SELECT id, project_id, task_id, gate_id, kind, status, summary, payload_json, source, verified_at
             FROM task_evidences
             WHERE id = ?1",
            [row_id],
            map_evidence_row,
        )
        .map_err(StorageError::from)?;
    Ok(ev)
}
