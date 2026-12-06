-- Migration 0002 : Catalogue de Ressources & Agent de Veille Technologique (Pilier 3, advisory_only = 1)
-- Aligné sur D003, D010, D011, D015.

CREATE TABLE IF NOT EXISTS radar_findings (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('release_update', 'emerging_repo', 'activity_signal')),
    source_provider TEXT NOT NULL,
    external_id TEXT NOT NULL,
    resource_id TEXT,
    title TEXT NOT NULL,
    url TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT '',
    tags_json TEXT NOT NULL DEFAULT '[]',
    stars INTEGER,
    latest_release TEXT,
    published_at TEXT,
    summary TEXT NOT NULL DEFAULT '',
    advisor_synthesis TEXT NOT NULL DEFAULT '',
    advisory_only INTEGER NOT NULL DEFAULT 1 CHECK (advisory_only = 1),
    status TEXT NOT NULL DEFAULT 'new' CHECK (
        status IN ('new', 'promoted_resource', 'promoted_task', 'dismissed')
    ),
    promoted_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    promoted_resource_id TEXT,
    exported_note_path TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (project_id, external_id)
);

CREATE INDEX IF NOT EXISTS idx_radar_findings_project_status
    ON radar_findings(project_id, status, created_at DESC);
