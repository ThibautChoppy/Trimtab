-- Migration 0004 : Moteur d'exécution de commandes distantes Zero Trust (V1.6.0)
-- Aligné sur D010 (rôle human obligatoire pour approbations/become), D011 (multi-projets), D015 (indexation & sobriété).

CREATE TABLE IF NOT EXISTS exec_runs (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    wait_id TEXT REFERENCES user_waits(id) ON DELETE SET NULL,
    target_id TEXT NOT NULL,
    cwd TEXT,
    command TEXT NOT NULL,
    command_sha256 TEXT NOT NULL,
    become INTEGER NOT NULL DEFAULT 0 CHECK (become IN (0, 1)),
    classification TEXT NOT NULL CHECK (classification IN ('read_only', 'write', 'privileged')),
    reason TEXT NOT NULL DEFAULT '',
    timeout_secs INTEGER NOT NULL DEFAULT 60 CHECK (timeout_secs >= 1),
    status TEXT NOT NULL CHECK (
        status IN (
            'pending_approval',
            'approved',
            'running',
            'succeeded',
            'failed',
            'rejected',
            'expired',
            'denied'
        )
    ),
    requested_by TEXT NOT NULL,
    requested_by_role TEXT NOT NULL DEFAULT 'agent' CHECK (
        requested_by_role IN ('human', 'agent', 'system')
    ),
    approved_by TEXT,
    approved_by_role TEXT CHECK (
        approved_by_role IS NULL OR approved_by_role = 'human'
    ),
    rejection_reason TEXT,
    exit_code INTEGER,
    stdout_redacted TEXT NOT NULL DEFAULT '',
    stderr_redacted TEXT NOT NULL DEFAULT '',
    duration_ms INTEGER,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    approved_at TEXT,
    consumed_at TEXT,
    finished_at TEXT,
    expires_at TEXT,
    -- Garde-fou SQLite Zero Trust (D010) : seule une identité de rôle 'human' peut approuver une exécution.
    CHECK (approved_by IS NULL OR approved_by_role = 'human')
);

CREATE INDEX IF NOT EXISTS idx_exec_runs_project_status
    ON exec_runs(project_id, status, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_exec_runs_project_task
    ON exec_runs(project_id, task_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_exec_runs_wait
    ON exec_runs(wait_id);
