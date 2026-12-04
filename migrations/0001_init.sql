-- Migration 0001 : socle SQLite WAL multi-projets pour les 4 piliers Trimtab
-- Aligné sur D003, D007, D008, D010, D011, D012, D013.

-- ---------------------------------------------------------------------------
-- Multi-projets (D011)
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    pack_id TEXT NOT NULL,
    pack_sha256 TEXT NOT NULL,
    qdrant_prefix TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ---------------------------------------------------------------------------
-- Pilier 1 : Noyau Protocole (tâches, preuves, boîte d'attentes, Inbox, audit)
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    profile TEXT NOT NULL CHECK (profile IN ('leger', 'standard', 'critique')),
    state TEXT NOT NULL CHECK (
        state IN (
            'triage',
            'plan',
            'execution',
            'verification',
            'clos',
            'suspendue',
            'en_attente_utilisateur'
        )
    ),
    previous_state TEXT CHECK (
        previous_state IS NULL OR previous_state IN (
            'triage',
            'plan',
            'execution',
            'verification',
            'suspendue',
            'en_attente_utilisateur'
        )
    ),
    parent_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    -- Concurrence multi-agents : session propriétaire + verrou optimiste (D013)
    owner_session TEXT,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    domains_json TEXT NOT NULL DEFAULT '[]',
    git_branch TEXT,
    base_commit TEXT,
    next_action TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    closed_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_tasks_project_state ON tasks(project_id, state);
CREATE INDEX IF NOT EXISTS idx_tasks_project_owner ON tasks(project_id, owner_session);
CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_task_id);

CREATE TABLE IF NOT EXISTS task_evidences (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    gate_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('test', 'ci', 'diff', 'probe', 'manual')),
    status TEXT NOT NULL CHECK (status IN ('passed', 'failed', 'pending')),
    summary TEXT NOT NULL DEFAULT '',
    payload_json TEXT NOT NULL DEFAULT '{}',
    source TEXT NOT NULL CHECK (source IN ('cli', 'webhook', 'probe', 'api', 'mcp')),
    verified_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_task_evidences_project_task_gate
    ON task_evidences(project_id, task_id, gate_id);

CREATE TABLE IF NOT EXISTS user_waits (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('validation', 'secret', 'revue_visuelle', 'choix')),
    blocking INTEGER NOT NULL DEFAULT 1 CHECK (blocking IN (0, 1)),
    prompt TEXT NOT NULL,
    options_json TEXT,
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved', 'cancelled')),
    -- D010 : un agent ne peut jamais résoudre une user_wait bloquante (rôle 'human' obligatoire).
    resolved_by_actor TEXT,
    resolved_by_role TEXT CHECK (
        resolved_by_role IS NULL OR resolved_by_role IN ('human', 'agent', 'system')
    ),
    resolution_note TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    resolved_at TEXT,
    CHECK (status != 'resolved' OR blocking = 0 OR resolved_by_role = 'human')
);

CREATE INDEX IF NOT EXISTS idx_user_waits_project_task_status
    ON user_waits(project_id, task_id, status, blocking);

CREATE TABLE IF NOT EXISTS inbox_items (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    source TEXT NOT NULL DEFAULT 'user',
    status TEXT NOT NULL DEFAULT 'new' CHECK (status IN ('new', 'triaged', 'promoted', 'dismissed')),
    promoted_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_inbox_items_project_status ON inbox_items(project_id, status);

CREATE TABLE IF NOT EXISTS audit_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    entity_type TEXT NOT NULL CHECK (
        entity_type IN ('project', 'task', 'wait', 'inbox', 'repo', 'replication', 'codegraph', 'index', 'system')
    ),
    entity_id TEXT NOT NULL,
    action TEXT NOT NULL,
    actor TEXT NOT NULL,
    actor_role TEXT NOT NULL CHECK (actor_role IN ('human', 'agent', 'system', 'webhook')),
    pack_sha256 TEXT,
    details_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_audit_events_project_entity
    ON audit_events(project_id, entity_type, entity_id);

-- ---------------------------------------------------------------------------
-- Pilier 2 : Graphe de code managé par Trimtab & curseurs d'indexation (D007, D011)
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS code_files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    path TEXT NOT NULL,
    language TEXT NOT NULL,
    blob_sha TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    line_count INTEGER NOT NULL DEFAULT 0,
    indexed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (project_id, repo_id, path)
);

CREATE INDEX IF NOT EXISTS idx_code_files_project_repo_sha
    ON code_files(project_id, repo_id, blob_sha);

CREATE TABLE IF NOT EXISTS code_symbols (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    file_id INTEGER NOT NULL REFERENCES code_files(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (
        kind IN (
            'module',
            'struct',
            'class',
            'trait',
            'interface',
            'enum',
            'function',
            'method',
            'const',
            'type'
        )
    ),
    name TEXT NOT NULL,
    qualified_name TEXT NOT NULL,
    signature TEXT NOT NULL DEFAULT '',
    visibility TEXT NOT NULL DEFAULT 'private',
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    doc_comment TEXT,
    qdrant_point_id TEXT
);

CREATE INDEX IF NOT EXISTS idx_code_symbols_project_repo_qname
    ON code_symbols(project_id, repo_id, qualified_name);
CREATE INDEX IF NOT EXISTS idx_code_symbols_file ON code_symbols(file_id);

CREATE TABLE IF NOT EXISTS code_edges (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    src_symbol_id INTEGER NOT NULL REFERENCES code_symbols(id) ON DELETE CASCADE,
    dst_symbol_id INTEGER REFERENCES code_symbols(id) ON DELETE SET NULL,
    dst_target TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (
        kind IN ('imports', 'calls', 'implements', 'extends', 'uses_type', 'defines', 'tests')
    ),
    line INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_code_edges_src ON code_edges(project_id, src_symbol_id, kind);
CREATE INDEX IF NOT EXISTS idx_code_edges_dst ON code_edges(project_id, dst_symbol_id, kind);
CREATE INDEX IF NOT EXISTS idx_code_edges_target ON code_edges(project_id, repo_id, dst_target);

CREATE TABLE IF NOT EXISTS index_cursors (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_id TEXT NOT NULL,
    source_kind TEXT NOT NULL CHECK (source_kind IN ('code', 'vault')),
    collection_alias TEXT NOT NULL,
    active_collection TEXT NOT NULL,
    model_fingerprint TEXT NOT NULL,
    last_fingerprint TEXT NOT NULL,
    indexed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (project_id, source_id)
);

-- ---------------------------------------------------------------------------
-- Pilier 4 : Gestionnaire de dépôts & réplication événementielle (D005, D008, D011, D013)
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS repo_sync_state (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    local_provider TEXT NOT NULL,
    mirror_target TEXT NOT NULL,
    last_local_ref TEXT,
    last_local_sha TEXT,
    last_local_release TEXT,
    last_ci_status TEXT,
    last_synced_sha TEXT,
    last_synced_release TEXT,
    sync_status TEXT NOT NULL DEFAULT 'idle' CHECK (
        sync_status IN ('idle', 'queued', 'syncing', 'synced', 'error', 'diverged')
    ),
    -- D013 : en cas de divergence, aucun force-push auto ; une user_wait bloquante est liée.
    blocking_wait_id TEXT REFERENCES user_waits(id) ON DELETE SET NULL,
    retry_count INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (project_id, repo_id)
);

CREATE TABLE IF NOT EXISTS replication_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    mirror_id TEXT NOT NULL,
    trigger_event TEXT NOT NULL CHECK (
        trigger_event IN ('push', 'ci_success', 'tag', 'release', 'pr_merged', 'manual')
    ),
    ref_name TEXT NOT NULL,
    commit_sha TEXT NOT NULL,
    dedupe_key TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (
        status IN ('pending', 'running', 'succeeded', 'failed', 'blocked_diverged')
    ),
    attempts INTEGER NOT NULL DEFAULT 0,
    next_retry_at TEXT,
    last_error TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    finished_at TEXT,
    UNIQUE (project_id, dedupe_key)
);

CREATE INDEX IF NOT EXISTS idx_replication_jobs_project_status
    ON replication_jobs(project_id, status, next_retry_at);
