//! Commandes CLI `trimtab backup` et `trimtab restore` (D389).
//! Garantissent une sauvegarde atomique à chaud (`VACUUM INTO`), des packs `/data/packs`
//! et un export/import JSON portable vérifié par SHA-256 + `PRAGMA integrity_check`.

use std::fs;
use std::path::PathBuf;

use clap::{Args, ValueEnum};

use crate::config::AppConfig;
use crate::storage::backup::{
    create_backup_bundle, restore_backup_bundle, restore_sqlite_file, BackupSnapshot,
};
use crate::storage::Database;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum BackupFormat {
    /// Dossier complet : `trimtab.db` (`VACUUM INTO`) + `snapshot.json` + `data_packs/` + `manifest.json`.
    Bundle,
    /// Fichier SQLite autonome cohérent à chaud (`VACUUM INTO`).
    Sqlite,
    /// Instantané JSON portable (tâches, preuves, attentes, inbox, audit, radar + `/data/packs`).
    Json,
}

#[derive(Debug, Args)]
pub struct BackupArgs {
    /// Répertoire cible (format `bundle`) ou chemin de fichier (formats `sqlite` / `json`).
    #[arg(long, short = 'o')]
    pub output: PathBuf,

    /// Format de sauvegarde (`bundle` par défaut).
    #[arg(long, value_enum, default_value_t = BackupFormat::Bundle)]
    pub format: BackupFormat,

    /// Sortie JSON structurée sur stdout.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RestoreArgs {
    /// Chemin source (dossier bundle avec `manifest.json`, fichier `.json` ou base `.db`).
    #[arg(long, short = 'i')]
    pub input: PathBuf,

    /// En mode import JSON, vide d'abord les tables avant de restaurer (actif par défaut).
    #[arg(long, default_value_t = true)]
    pub replace: bool,

    /// Sortie JSON structurée sur stdout.
    #[arg(long)]
    pub json: bool,
}

pub fn handle_backup_cmd(
    config: &AppConfig,
    args: BackupArgs,
) -> Result<(), Box<dyn std::error::Error>> {
    let db = Database::open(&config.db_path)?;
    let data_packs = config.data_packs_dir();

    match args.format {
        BackupFormat::Bundle => {
            let manifest = create_backup_bundle(&db, Some(&data_packs), &args.output)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&manifest)?);
            } else {
                println!(
                    "Sauvegarde bundle complète OK -> {} (SQLite={} o, sha256={}, tâches={}, preuves={}, attentes={}, inbox={}, audit={}, packs={})",
                    manifest.output_dir,
                    manifest.sqlite_size_bytes,
                    manifest.sqlite_sha256.get(..12).unwrap_or(&manifest.sqlite_sha256),
                    manifest.counts.tasks,
                    manifest.counts.task_evidences,
                    manifest.counts.user_waits,
                    manifest.counts.inbox_items,
                    manifest.counts.audit_events,
                    manifest.counts.data_pack_files
                );
            }
        }
        BackupFormat::Sqlite => {
            let report = db.backup_sqlite_to(&args.output)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Sauvegarde SQLite à chaud OK -> {} ({} o, integrity_ok={}, sha256={})",
                    report.path,
                    report.size_bytes,
                    report.integrity_ok,
                    report.sha256.get(..12).unwrap_or(&report.sha256)
                );
            }
        }
        BackupFormat::Json => {
            let snapshot = db.export_json_snapshot(Some(&data_packs))?;
            if let Some(parent) = args.output.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            let payload = serde_json::to_string_pretty(&snapshot)?;
            fs::write(&args.output, payload)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&snapshot.counts)?);
            } else {
                println!(
                    "Export JSON complet OK -> {} (projets={}, tâches={}, preuves={}, attentes={}, inbox={}, audit={}, packs={}, sha256={})",
                    args.output.display(),
                    snapshot.counts.projects,
                    snapshot.counts.tasks,
                    snapshot.counts.task_evidences,
                    snapshot.counts.user_waits,
                    snapshot.counts.inbox_items,
                    snapshot.counts.audit_events,
                    snapshot.counts.data_pack_files,
                    snapshot
                        .payload_sha256
                        .get(..12)
                        .unwrap_or(&snapshot.payload_sha256)
                );
            }
        }
    }
    Ok(())
}

pub fn handle_restore_cmd(
    config: &AppConfig,
    args: RestoreArgs,
) -> Result<(), Box<dyn std::error::Error>> {
    let data_packs = config.data_packs_dir();

    if args.input.is_dir() {
        let report = restore_backup_bundle(&args.input, &config.db_path, Some(&data_packs))?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            println!(
                "Restauration bundle OK <- {} -> {} (integrity_ok={}, packs_restaurés={})",
                report.bundle_dir,
                report.target_db_path,
                report.integrity_ok,
                report.data_packs_restored
            );
        }
        return Ok(());
    }

    let is_json = args
        .input
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));

    if is_json {
        let raw = fs::read_to_string(&args.input)?;
        let snapshot: BackupSnapshot = serde_json::from_str(&raw)?;
        let db = Database::open(&config.db_path)?;
        let summary = db.import_json_snapshot(&snapshot, Some(&data_packs), args.replace)?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&summary)?);
        } else {
            println!(
                "Restauration JSON OK <- {} (tâches={}, preuves={}, attentes={}, inbox={}, audit={}, packs={}, integrity_ok={}, fk_ok={})",
                args.input.display(),
                summary.counts.tasks,
                summary.counts.task_evidences,
                summary.counts.user_waits,
                summary.counts.inbox_items,
                summary.counts.audit_events,
                summary.data_packs_restored,
                summary.integrity_ok,
                summary.foreign_keys_ok
            );
        }
        return Ok(());
    }

    let report = restore_sqlite_file(&args.input, &config.db_path)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "Restauration SQLite OK <- {} -> {} ({} o, integrity_ok={}, sha256={})",
            args.input.display(),
            report.path,
            report.size_bytes,
            report.integrity_ok,
            report.sha256.get(..12).unwrap_or(&report.sha256)
        );
    }
    Ok(())
}
