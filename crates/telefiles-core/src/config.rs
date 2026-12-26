use crate::cache::CacheConfig;
use crate::error::{Result, TeleFilesError};
use crate::i18n::Language;
use crate::proxy::ProxyConfig;
use crate::rate_limit::RateConfig;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "TeleFiles";
pub const CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    Light,
    Dark,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    #[default]
    Details,
    Thumbnails,
    Icons,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SortField {
    #[default]
    Name,
    Size,
    Modified,
    Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveMountConfig {
    pub drive_id: String,
    pub label: String,
    /// `"auto"` or explicit path / Windows drive letter (e.g. `"T:"`).
    pub mount_point: String,
    pub auto_mount: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TelegramAccountConfig {
    /// API ID from https://my.telegram.org (api_hash is stored in keyring / restricted file).
    pub api_id: Option<i32>,
    pub phone_masked: String,
    pub user_display: String,
    pub active_channel_id: Option<i64>,
    pub enabled_channel_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GDriveAccountConfig {
    /// Masked display only; real secrets live in keyring / restricted credential store.
    pub client_id_masked: String,
    pub email: String,
    pub user_name: String,
    pub paused: bool,
    pub client_source: String,
    pub poll_interval_secs: u64,
}

impl Default for GDriveAccountConfig {
    fn default() -> Self {
        Self {
            client_id_masked: String::new(),
            email: String::new(),
            user_name: String::new(),
            paused: false,
            client_source: String::new(),
            poll_interval_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub language: Language,
    pub theme: ThemePreference,
    pub view_mode: ViewMode,
    pub sort_field: SortField,
    pub sort_order: SortOrder,
    pub autostart: bool,
    pub minimize_to_tray: bool,
    pub show_inspector: bool,
    pub max_concurrent_transfers: usize,
    pub cache: CacheConfig,
    pub rate: RateConfig,
    pub proxy: ProxyConfig,
    pub telegram: TelegramAccountConfig,
    pub gdrive: GDriveAccountConfig,
    pub mounts: Vec<DriveMountConfig>,
    pub window_width: f32,
    pub window_height: f32,
    pub window_x: Option<f32>,
    pub window_y: Option<f32>,
    pub window_maximized: bool,
    pub migrated_from_teldra: bool,
    /// Conservative background refresh interval in seconds (0 disables automatic polling).
    pub background_poll_secs: u64,
    pub external_vlc_path: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            language: Language::detect_system(),
            theme: ThemePreference::Light,
            view_mode: ViewMode::Details,
            sort_field: SortField::Name,
            sort_order: SortOrder::Asc,
            autostart: false,
            minimize_to_tray: false,
            show_inspector: true,
            max_concurrent_transfers: 2,
            cache: CacheConfig::default(),
            rate: RateConfig::default(),
            proxy: ProxyConfig::default(),
            telegram: TelegramAccountConfig::default(),
            gdrive: GDriveAccountConfig::default(),
            mounts: Vec::new(),
            window_width: 1240.0,
            window_height: 780.0,
            window_x: None,
            window_y: None,
            window_maximized: false,
            migrated_from_teldra: false,
            background_poll_secs: 60,
            external_vlc_path: String::new(),
        }
    }
}

impl AppConfig {
    pub fn config_path(data_dir: &Path) -> PathBuf {
        data_dir.join("config.json")
    }

    pub fn load(data_dir: &Path) -> Result<Self> {
        let path = Self::config_path(data_dir);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| TeleFilesError::io(format!("reading {}", path.display()), e))?;
        match serde_json::from_str::<AppConfig>(&raw) {
            Ok(mut cfg) => {
                cfg.normalize();
                Ok(cfg)
            }
            Err(e) => {
                // Preserve corrupted config before returning defaults so user data is never lost.
                let backup = path
                    .with_extension(format!("json.corrupted-{}", chrono::Utc::now().timestamp()));
                let _ = fs::copy(&path, &backup);
                Err(TeleFilesError::json(
                    format!(
                        "parsing {} (backup saved to {})",
                        path.display(),
                        backup.display()
                    ),
                    e,
                ))
            }
        }
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        let mut copy = self.clone();
        copy.normalize();
        let path = Self::config_path(data_dir);
        let bytes = serde_json::to_vec_pretty(&copy)
            .map_err(|e| TeleFilesError::json("serializing config.json", e))?;
        atomic_write(&path, &bytes, true)
    }

    pub fn normalize(&mut self) {
        self.version = CONFIG_VERSION;
        self.max_concurrent_transfers = self.max_concurrent_transfers.clamp(1, 6);
        self.cache = self.cache.normalized();
        self.rate = self.rate.normalized();
        self.proxy = self.proxy.clone().normalized();
        self.window_width = self.window_width.clamp(560.0, 4096.0);
        self.window_height = self.window_height.clamp(420.0, 2560.0);
        self.window_x = self
            .window_x
            .filter(|v| v.is_finite() && *v > -4000.0 && *v < 8192.0);
        self.window_y = self
            .window_y
            .filter(|v| v.is_finite() && *v > -4000.0 && *v < 8192.0);
        if self.background_poll_secs > 0 {
            self.background_poll_secs = self.background_poll_secs.clamp(15, 3600);
        }
        self.gdrive.poll_interval_secs = self.gdrive.poll_interval_secs.clamp(15, 3600);
    }
}

/// Platform-appropriate data/cache directories for TeleFiles.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub thumbnails_dir: PathBuf,
    pub previews_dir: PathBuf,
    pub offline_dir: PathBuf,
    pub temp_dir: PathBuf,
    pub backups_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        if let Ok(custom) = std::env::var("TELEFILES_DATA_DIR") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return Ok(Self::from_root(PathBuf::from(trimmed)));
            }
        }
        let proj = ProjectDirs::from("io", "RiFiT3", "TeleFiles")
            .ok_or_else(|| TeleFilesError::Other("Could not determine OS data directory".into()))?;
        Ok(Self::from_root(proj.data_local_dir().to_path_buf()))
    }

    pub fn from_root(data_dir: PathBuf) -> Self {
        Self {
            cache_dir: data_dir.join("cache"),
            thumbnails_dir: data_dir.join("thumbnails"),
            previews_dir: data_dir.join("previews"),
            offline_dir: data_dir.join("offline"),
            temp_dir: data_dir.join("temp"),
            backups_dir: data_dir.join("backups"),
            data_dir,
        }
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            &self.data_dir,
            &self.cache_dir,
            &self.thumbnails_dir,
            &self.previews_dir,
            &self.offline_dir,
            &self.temp_dir,
            &self.backups_dir,
        ] {
            fs::create_dir_all(dir)
                .map_err(|e| TeleFilesError::io(format!("creating {}", dir.display()), e))?;
        }
        restrict_dir_permissions(&self.data_dir);
        Ok(())
    }
}

/// Atomically writes bytes to `target` using a sibling temp file, fsync, and rename.
pub fn atomic_write(target: &Path, bytes: &[u8], secret_permissions: bool) -> Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| TeleFilesError::io(format!("creating {}", parent.display()), e))?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        uuid::Uuid::new_v4()
    );
    let tmp_path = target.with_file_name(tmp_name);
    let write_res = (|| -> Result<()> {
        let mut file = File::create(&tmp_path)
            .map_err(|e| TeleFilesError::io(format!("creating {}", tmp_path.display()), e))?;
        if secret_permissions {
            restrict_file_permissions(&tmp_path);
        }
        file.write_all(bytes)
            .map_err(|e| TeleFilesError::io(format!("writing {}", tmp_path.display()), e))?;
        file.sync_all()
            .map_err(|e| TeleFilesError::io(format!("syncing {}", tmp_path.display()), e))?;
        drop(file);
        fs::rename(&tmp_path, target).map_err(|e| {
            TeleFilesError::io(
                format!("renaming {} -> {}", tmp_path.display(), target.display()),
                e,
            )
        })?;
        if secret_permissions {
            restrict_file_permissions(target);
        }
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

#[cfg(unix)]
pub fn restrict_file_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
pub fn restrict_file_permissions(_path: &Path) {}

#[cfg(unix)]
pub fn restrict_dir_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
pub fn restrict_dir_permissions(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_normalize() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = AppConfig {
            max_concurrent_transfers: 99,
            background_poll_secs: 2,
            theme: ThemePreference::Dark,
            ..Default::default()
        };
        cfg.save(tmp.path()).unwrap();

        let loaded = AppConfig::load(tmp.path()).unwrap();
        assert_eq!(loaded.max_concurrent_transfers, 6);
        assert_eq!(loaded.background_poll_secs, 15);
        assert_eq!(loaded.theme, ThemePreference::Dark);
    }

    #[test]
    fn corrupted_config_is_backed_up() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = AppConfig::config_path(tmp.path());
        fs::write(&cfg_path, "{ not valid json").unwrap();
        let err = AppConfig::load(tmp.path()).unwrap_err();
        assert!(err.to_string().contains("backup saved"));
        let entries: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(entries.iter().any(|n| n.contains("corrupted-")));
    }
}
