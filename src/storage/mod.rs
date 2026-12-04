pub mod protocol;

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection};
use thiserror::Error;

use crate::pack::{LoadedPack, PackRegistry};

const MIGRATION_0001: &str = include_str!("../../migrations/0001_init.sql");

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("erreur SQLite : {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("erreur d'entrée/sortie sur le répertoire de base : {0}")]
    Io(#[from] std::io::Error),
    #[error("verrou interne SQLite empoisonné")]
    LockPoisoned,
}

/// Couche de persistance SQLite en mode WAL, multi-projets dès le socle (D003, D011).
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }

        let conn = Connection::open(path)?;
        configure_connection(&conn)?;
        run_migrations(&conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Ouvre une base temporaire en mémoire (utile pour les tests unitaires).
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        configure_connection(&conn)?;
        run_migrations(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Synchronise les projets déclarés par les packs chargés dans la table `projects` (D011).
    pub fn sync_projects(&self, registry: &PackRegistry) -> Result<usize, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let tx = conn.unchecked_transaction()?;
        for pack in registry.projects.values() {
            upsert_project_tx(&tx, pack)?;
        }
        tx.commit()?;
        Ok(registry.len())
    }

    pub fn list_project_ids(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let mut stmt = conn.prepare("SELECT id FROM projects ORDER BY id")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?);
        }
        Ok(ids)
    }

    pub fn journal_mode(&self) -> Result<String, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let mode: String = conn.query_row("PRAGMA journal_mode;", [], |row| row.get(0))?;
        Ok(mode)
    }

    pub fn foreign_keys_enabled(&self) -> Result<bool, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let enabled: i64 = conn.query_row("PRAGMA foreign_keys;", [], |row| row.get(0))?;
        Ok(enabled == 1)
    }

    pub fn list_tables(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut tables = Vec::new();
        for row in rows {
            tables.push(row?);
        }
        Ok(tables)
    }

    pub fn table_columns(&self, table: &str) -> Result<Vec<String>, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let pragma = format!("PRAGMA table_info({table});");
        let mut stmt = conn.prepare(&pragma)?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        let mut cols = Vec::new();
        for row in rows {
            cols.push(row?);
        }
        Ok(cols)
    }

    pub fn applied_migrations(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let mut stmt = conn.prepare("SELECT version FROM schema_migrations ORDER BY version")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut versions = Vec::new();
        for row in rows {
            versions.push(row?);
        }
        Ok(versions)
    }

    pub fn health_check(&self) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let probe: i64 = conn.query_row("SELECT 1;", [], |row| row.get(0))?;
        if probe == 1 {
            Ok(())
        } else {
            Err(StorageError::Sqlite(rusqlite::Error::InvalidQuery))
        }
    }

    pub(crate) fn with_conn<T, E>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<StorageError>,
    {
        let mut conn = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        f(&mut conn)
    }
}

fn upsert_project_tx(
    tx: &rusqlite::Transaction<'_>,
    pack: &LoadedPack,
) -> Result<(), StorageError> {
    tx.execute(
        "INSERT INTO projects (id, name, pack_id, pack_sha256, qdrant_prefix)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            pack_id = excluded.pack_id,
            pack_sha256 = excluded.pack_sha256,
            qdrant_prefix = excluded.qdrant_prefix,
            updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            pack.project_id,
            pack.manifest.name,
            pack.manifest.id,
            pack.sha256,
            pack.qdrant_prefix
        ],
    )?;
    Ok(())
}

fn configure_connection(conn: &Connection) -> Result<(), StorageError> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

fn run_migrations(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version TEXT PRIMARY KEY,
            applied_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
        );",
    )?;

    let migrations: &[(&str, &str)] = &[("0001_init", MIGRATION_0001)];
    for (version, sql) in migrations {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(1) FROM schema_migrations WHERE version = ?1",
            [version],
            |row| row.get(0),
        )?;
        if exists == 0 {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(sql)?;
            tx.execute(
                "INSERT INTO schema_migrations (version) VALUES (?1)",
                [version],
            )?;
            tx.commit()?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Database;
    use rusqlite::params;
    use tempfile::tempdir;

    #[test]
    fn initializes_wal_multi_project_tables_and_columns() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("trimtab.db");
        let db = Database::open(&db_path).expect("open db");

        assert_eq!(
            db.journal_mode().expect("journal_mode").to_lowercase(),
            "wal"
        );
        assert!(db.foreign_keys_enabled().expect("fk"));
        db.health_check().expect("health");

        let tables = db.list_tables().expect("tables");
        let project_scoped_tables = [
            "audit_events",
            "code_edges",
            "code_files",
            "code_symbols",
            "inbox_items",
            "index_cursors",
            "replication_jobs",
            "repo_sync_state",
            "task_evidences",
            "tasks",
            "user_waits",
        ];

        assert!(tables.iter().any(|t| t == "projects"));
        for table in project_scoped_tables {
            assert!(
                tables.iter().any(|t| t == table),
                "table manquante : {table}"
            );
            let cols = db.table_columns(table).expect("table_columns");
            assert!(
                cols.iter().any(|c| c == "project_id"),
                "colonne project_id manquante sur {table}"
            );
        }

        // Vérifie les colonnes D013 sur tasks (`owner_session` + `version`).
        let task_cols = db.table_columns("tasks").expect("tasks cols");
        assert!(task_cols.iter().any(|c| c == "owner_session"));
        assert!(task_cols.iter().any(|c| c == "version"));

        // Vérifie la contrainte SQLite D010 : un agent ne peut pas résoudre une user_wait bloquante.
        {
            let conn = db.conn.lock().expect("lock");
            conn.execute(
                "INSERT INTO projects (id, name, pack_id, pack_sha256, qdrant_prefix)
                 VALUES ('p1', 'Projet 1', 'pack-1', 'sha', 'trimtab_p1')",
                [],
            )
            .expect("insert project");
            let err = conn.execute(
                "INSERT INTO user_waits (id, project_id, kind, blocking, prompt, status, resolved_by_role)
                 VALUES ('W-1', 'p1', 'validation', 1, 'Confirmer ?', 'resolved', 'agent')",
                params![],
            );
            assert!(
                err.is_err(),
                "SQLite doit rejeter la résolution d'une user_wait bloquante par un agent"
            );
        }

        // Réouverture idempotente.
        let db2 = Database::open(&db_path).expect("reopen db");
        assert_eq!(
            db2.applied_migrations().expect("migrations"),
            vec!["0001_init".to_string()]
        );
    }
}
