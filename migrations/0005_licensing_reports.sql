-- Migration 0005 : édition de licence, feature flags, onboarding et rapports automatiques (V1.8.1)
-- Réglages globaux d'instance (non scopés projet) : onboarding accepté, version des conditions.

CREATE TABLE IF NOT EXISTS instance_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- Surcharges administrateur des feature flags (jamais pour un flag verrouillé par l'édition).
CREATE TABLE IF NOT EXISTS feature_flag_overrides (
    flag_key TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    updated_by TEXT NOT NULL,
    updated_by_role TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- Rapports automatiques sur Trimtab lui-même : audités (masquage des secrets), vérifiés
-- (reproduction + version), documentés (corps GitHub prêt), puis publiés par l'agent.
CREATE TABLE IF NOT EXISTS trimtab_reports (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('bug', 'security')),
    status TEXT NOT NULL CHECK (status IN ('verified', 'rejected', 'duplicate', 'published')),
    fingerprint TEXT NOT NULL,
    title TEXT NOT NULL,
    component TEXT NOT NULL,
    severity TEXT NOT NULL CHECK (severity IN ('low', 'medium', 'high', 'critical')),
    trimtab_version TEXT NOT NULL,
    edition TEXT NOT NULL,
    body_markdown TEXT NOT NULL,
    redactions INTEGER NOT NULL DEFAULT 0,
    audit_json TEXT NOT NULL DEFAULT '{}',
    project_id TEXT,
    task_id TEXT,
    duplicate_of TEXT,
    created_by TEXT NOT NULL,
    created_by_role TEXT NOT NULL,
    published_url TEXT,
    published_by TEXT,
    published_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_trimtab_reports_fingerprint ON trimtab_reports(fingerprint);
CREATE INDEX IF NOT EXISTS idx_trimtab_reports_status ON trimtab_reports(status, created_at DESC);
