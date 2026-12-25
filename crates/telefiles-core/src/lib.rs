pub mod cache;
pub mod cipher_job;
pub mod config;
pub mod crypto;
pub mod error;
pub mod gdocs;
pub mod i18n;
pub mod index;
pub mod instance;
pub mod keyring_store;
pub mod migration;
pub mod offline;
pub mod proxy;
pub mod rate_limit;
pub mod subtitles;
pub mod sync;
pub mod teledrive;
pub mod transfers;

pub use config::{AppConfig, AppPaths, SortField, SortOrder, ThemePreference, ViewMode};
pub use error::{AuthRejectReason, Result, TeleFilesError};
pub use index::{DriveKind, IndexNode, IndexStore, NodeKind, SqliteIndexCache};
pub use keyring_store::{SecretBackendKind, SecretStore};

/// Formats byte sizes cleanly for UI display (binary units KiB/MiB/GiB).
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MIB {
        format!("{:.1} KiB", b / KIB)
    } else if b < GIB {
        format!("{:.1} MiB", b / MIB)
    } else if b < TIB {
        format!("{:.2} GiB", b / GIB)
    } else {
        format!("{:.2} TiB", b / TIB)
    }
}

pub fn format_timestamp_ms(ms: i64) -> String {
    if ms <= 0 {
        return "—".to_string();
    }
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "—".to_string())
}
