use crate::config::{atomic_write, restrict_file_permissions};
use crate::error::{Result, TeleFilesError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const SERVICE_NAME: &str = "io.rifit3.telefiles";

/// Logical credential slot identifiers (never include secret values in names).
pub mod slots {
    pub const TELEGRAM_API_HASH: &str = "telegram_api_hash";
    pub const TELEGRAM_SESSION: &str = "telegram_session";
    pub const GDRIVE_CLIENT_ID: &str = "gdrive_client_id";
    pub const GDRIVE_CLIENT_SECRET: &str = "gdrive_client_secret";
    pub const GDRIVE_REFRESH_TOKEN: &str = "gdrive_refresh_token";
    pub const GDRIVE_ACCESS_TOKEN: &str = "gdrive_access_token";
    pub const ENCRYPTION_KEYRING: &str = "encryption_keyring";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretBackendKind {
    OsKeyring,
    RestrictedFile,
}

impl std::fmt::Display for SecretBackendKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OsKeyring => write!(f, "OS secure keyring"),
            Self::RestrictedFile => write!(f, "local file (0600 permissions)"),
        }
    }
}

/// Platform-appropriate secret storage with safe fallback to a 0600 JSON file
/// when no OS keyring daemon is available (for example, headless Linux sessions).
/// Secret values are never logged or returned inside error messages.
pub struct SecretStore {
    fallback_path: PathBuf,
    prefer_keyring: bool,
}

impl SecretStore {
    pub fn new(data_dir: &Path) -> Self {
        let prefer_keyring = std::env::var("TELEFILES_DISABLE_KEYRING")
            .map(|v| v != "1" && !v.eq_ignore_ascii_case("true"))
            .unwrap_or(true);
        Self {
            fallback_path: data_dir.join("secrets.local.json"),
            prefer_keyring,
        }
    }

    /// Force file-only mode (useful for deterministic unit tests).
    pub fn file_only(data_dir: &Path) -> Self {
        Self {
            fallback_path: data_dir.join("secrets.local.json"),
            prefer_keyring: false,
        }
    }

    pub fn backend_kind(&self) -> SecretBackendKind {
        if self.prefer_keyring && self.probe_keyring() {
            SecretBackendKind::OsKeyring
        } else {
            SecretBackendKind::RestrictedFile
        }
    }

    fn probe_keyring(&self) -> bool {
        keyring::Entry::new(SERVICE_NAME, "__probe__").is_ok()
            && !matches!(
                keyring::Entry::new(SERVICE_NAME, "__probe__").and_then(|e| e.get_password()),
                Err(keyring::Error::PlatformFailure(_)) | Err(keyring::Error::NoStorageAccess(_))
            )
    }

    pub fn set(&self, slot: &str, secret: &str) -> Result<SecretBackendKind> {
        if self.prefer_keyring
            && let Ok(entry) = keyring::Entry::new(SERVICE_NAME, slot)
            && entry.set_password(secret).is_ok()
        {
            // Clean up any stale fallback copy for this slot once moved to OS keyring.
            let _ = self.remove_from_file(slot);
            return Ok(SecretBackendKind::OsKeyring);
        }
        self.write_to_file(slot, secret)?;
        Ok(SecretBackendKind::RestrictedFile)
    }

    pub fn get(&self, slot: &str) -> Result<Option<String>> {
        if self.prefer_keyring
            && let Ok(entry) = keyring::Entry::new(SERVICE_NAME, slot)
        {
            match entry.get_password() {
                Ok(v) => return Ok(Some(v)),
                Err(keyring::Error::NoEntry) => {}
                Err(_) => {}
            }
        }
        self.read_from_file(slot)
    }

    pub fn delete(&self, slot: &str) -> Result<()> {
        if self.prefer_keyring
            && let Ok(entry) = keyring::Entry::new(SERVICE_NAME, slot)
        {
            let _ = entry.delete_credential();
        }
        self.remove_from_file(slot)
    }

    fn load_map(&self) -> Result<BTreeMap<String, String>> {
        if !self.fallback_path.exists() {
            return Ok(BTreeMap::new());
        }
        let raw = fs::read_to_string(&self.fallback_path)
            .map_err(|e| TeleFilesError::io("reading local secrets store", e))?;
        serde_json::from_str(&raw)
            .map_err(|e| TeleFilesError::json("parsing local secrets store", e))
    }

    fn save_map(&self, map: &BTreeMap<String, String>) -> Result<()> {
        let bytes = serde_json::to_vec(map)
            .map_err(|e| TeleFilesError::json("serializing local secrets store", e))?;
        atomic_write(&self.fallback_path, &bytes, true)?;
        restrict_file_permissions(&self.fallback_path);
        Ok(())
    }

    fn write_to_file(&self, slot: &str, secret: &str) -> Result<()> {
        let mut map = self.load_map()?;
        map.insert(slot.to_string(), secret.to_string());
        self.save_map(&map)
    }

    fn read_from_file(&self, slot: &str) -> Result<Option<String>> {
        let map = self.load_map()?;
        Ok(map.get(slot).cloned())
    }

    fn remove_from_file(&self, slot: &str) -> Result<()> {
        if !self.fallback_path.exists() {
            return Ok(());
        }
        let mut map = self.load_map()?;
        if map.remove(slot).is_some() {
            if map.is_empty() {
                let _ = fs::remove_file(&self.fallback_path);
            } else {
                self.save_map(&map)?;
            }
        }
        Ok(())
    }
}

/// Mask an identifier/client ID/phone for safe display and logging.
pub fn mask_identifier(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_store_roundtrip_and_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SecretStore::file_only(tmp.path());
        assert_eq!(store.get("test_slot").unwrap(), None);
        store.set("test_slot", "super-secret-value").unwrap();
        assert_eq!(
            store.get("test_slot").unwrap().as_deref(),
            Some("super-secret-value")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&store.fallback_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        store.delete("test_slot").unwrap();
        assert_eq!(store.get("test_slot").unwrap(), None);
    }

    #[test]
    fn mask_identifier_hides_middle() {
        assert_eq!(mask_identifier(""), "");
        assert_eq!(mask_identifier("short"), "****");
        assert_eq!(mask_identifier("1234567890abcdef"), "1234…cdef");
    }
}
