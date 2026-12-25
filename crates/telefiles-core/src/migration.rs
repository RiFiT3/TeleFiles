use crate::config::{AppConfig, atomic_write, restrict_file_permissions};
use crate::error::{Result, TeleFilesError};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Summary of a non-destructive Teldra -> TeleFiles migration.
/// Teldra source directories are NEVER modified or deleted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationReport {
    pub source_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub copied_files: Vec<String>,
    pub skipped_files: Vec<String>,
    pub timestamp: i64,
}

/// Discovers an existing Teldra data directory if one exists on this machine.
pub fn detect_teldra_data_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) {
        #[cfg(target_os = "linux")]
        {
            candidates.push(home.join(".local/share/teldra"));
        }
        #[cfg(target_os = "windows")]
        {
            if let Ok(local) = std::env::var("LOCALAPPDATA") {
                candidates.push(PathBuf::from(local).join("Teldra"));
            }
        }
        #[cfg(target_os = "macos")]
        {
            candidates.push(home.join("Library/Application Support/Teldra"));
            candidates.push(home.join(".local/share/teldra"));
        }
    }
    candidates.into_iter().find(|p| p.is_dir())
}

/// Known compatible data files from Teldra that can be copied safely without altering the source.
const MIGRATABLE_FILES: &[&str] = &[
    "cifra.json",
    "historico-transferencias.json",
    "offline.json",
    "gdrive-cache.json",
];

/// Performs a backed-up, non-destructive import of compatible Teldra metadata into `target_dir`.
/// Before copying any file into `target_dir`, existing TeleFiles files are snapshotted into
/// `target_dir/backups/pre-migration-<ts>/` so `rollback_backup` can restore them cleanly.
pub fn migrate_from_teldra_readonly(
    source_dir: &Path,
    target_dir: &Path,
    cfg: &mut AppConfig,
) -> Result<MigrationReport> {
    if !source_dir.is_dir() {
        return Err(TeleFilesError::Migration(format!(
            "Source directory does not exist: {}",
            source_dir.display()
        )));
    }
    let ts = Utc::now().timestamp();
    let backup_dir = target_dir
        .join("backups")
        .join(format!("pre-migration-{ts}"));
    fs::create_dir_all(&backup_dir)
        .map_err(|e| TeleFilesError::io(format!("creating {}", backup_dir.display()), e))?;

    // Backup any existing TeleFiles files before touching them.
    for name in MIGRATABLE_FILES
        .iter()
        .copied()
        .chain(std::iter::once("config.json"))
    {
        let existing = target_dir.join(name);
        if existing.is_file() {
            let dst = backup_dir.join(name);
            fs::copy(&existing, &dst).map_err(|e| {
                TeleFilesError::io(
                    format!("backing up {} -> {}", existing.display(), dst.display()),
                    e,
                )
            })?;
            restrict_file_permissions(&dst);
        }
    }

    let mut copied_files = Vec::new();
    let mut skipped_files = Vec::new();

    for name in MIGRATABLE_FILES {
        let src = source_dir.join(name);
        let dst = target_dir.join(name);
        if !src.is_file() {
            continue;
        }
        if dst.exists() {
            // Never overwrite existing TeleFiles user data silently.
            skipped_files.push((*name).to_string());
            continue;
        }
        let data = fs::read(&src)
            .map_err(|e| TeleFilesError::io(format!("reading {}", src.display()), e))?;
        // Verify JSON parses before committing.
        serde_json::from_slice::<serde_json::Value>(&data)
            .map_err(|e| TeleFilesError::json(format!("validating {}", src.display()), e))?;
        let is_secret = *name == "cifra.json";
        atomic_write(&dst, &data, is_secret)?;
        copied_files.push((*name).to_string());
    }

    // Copy per-channel teledrive-*.json index caches safely if absent.
    if let Ok(entries) = fs::read_dir(source_dir) {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if fname.starts_with("teledrive-") && fname.ends_with(".json") {
                let dst = target_dir.join(&fname);
                if dst.exists() {
                    skipped_files.push(fname);
                    continue;
                }
                if let Ok(data) = fs::read(entry.path())
                    && serde_json::from_slice::<serde_json::Value>(&data).is_ok()
                {
                    atomic_write(&dst, &data, false)?;
                    copied_files.push(fname);
                }
            }
        }
    }

    cfg.migrated_from_teldra = true;
    cfg.save(target_dir)?;

    let report = MigrationReport {
        source_dir: source_dir.to_path_buf(),
        backup_dir,
        copied_files,
        skipped_files,
        timestamp: ts,
    };
    let report_bytes = serde_json::to_vec_pretty(&report)
        .map_err(|e| TeleFilesError::json("serializing migration report", e))?;
    atomic_write(&report.backup_dir.join("report.json"), &report_bytes, false)?;
    Ok(report)
}

/// Restores all files captured in a backup directory back into `target_dir`.
pub fn rollback_backup(backup_dir: &Path, target_dir: &Path) -> Result<Vec<String>> {
    if !backup_dir.is_dir() {
        return Err(TeleFilesError::Migration(format!(
            "Backup directory does not exist: {}",
            backup_dir.display()
        )));
    }
    let mut restored = Vec::new();
    for entry in fs::read_dir(backup_dir)
        .map_err(|e| TeleFilesError::io(format!("reading {}", backup_dir.display()), e))?
    {
        let entry = entry.map_err(|e| TeleFilesError::io("reading backup entry", e))?;
        let fname = entry.file_name().to_string_lossy().to_string();
        if fname == "report.json" || !entry.path().is_file() {
            continue;
        }
        let data = fs::read(entry.path())
            .map_err(|e| TeleFilesError::io(format!("reading {}", entry.path().display()), e))?;
        let secret = fname == "cifra.json" || fname == "config.json";
        atomic_write(&target_dir.join(&fname), &data, secret)?;
        restored.push(fname);
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_preserves_source_skips_existing_and_rolls_back() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        fs::write(src.path().join("cifra.json"), r#"{"v":1,"chave":null}"#).unwrap();
        fs::write(
            src.path().join("offline.json"),
            r#"{"versao":1,"discos":{}}"#,
        )
        .unwrap();
        fs::write(src.path().join("teledrive-123.json"), r#"{"ficheiros":{}}"#).unwrap();

        // Pre-existing TeleFiles file must NOT be overwritten, only backed up.
        fs::write(
            dst.path().join("offline.json"),
            r#"{"versao":1,"discos":{"keep":{}}}"#,
        )
        .unwrap();
        let mut cfg = AppConfig::default();
        cfg.save(dst.path()).unwrap();

        let report = migrate_from_teldra_readonly(src.path(), dst.path(), &mut cfg).unwrap();
        assert!(report.copied_files.contains(&"cifra.json".to_string()));
        assert!(
            report
                .copied_files
                .contains(&"teledrive-123.json".to_string())
        );
        assert!(report.skipped_files.contains(&"offline.json".to_string()));
        assert!(
            src.path().join("cifra.json").exists(),
            "source must stay untouched"
        );

        let kept = fs::read_to_string(dst.path().join("offline.json")).unwrap();
        assert!(kept.contains("keep"));

        // Mutate config and test rollback restores original.
        cfg.background_poll_secs = 999;
        cfg.save(dst.path()).unwrap();
        let restored = rollback_backup(&report.backup_dir, dst.path()).unwrap();
        assert!(restored.contains(&"config.json".to_string()));
        let after = AppConfig::load(dst.path()).unwrap();
        assert_eq!(after.background_poll_secs, 60);
    }
}
