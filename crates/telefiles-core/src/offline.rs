use crate::config::atomic_write;
use crate::error::{Result, TeleFilesError};
use crate::index::parent_of;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineCopyMeta {
    #[serde(rename = "ficheiro")]
    pub file_rel: String,
    pub etag: String,
    pub bytes: u64,
    #[serde(rename = "quando")]
    pub saved_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiskOfflineState {
    #[serde(default, rename = "marcas")]
    pub marks: BTreeMap<String, bool>,
    #[serde(default, rename = "copias")]
    pub copies: BTreeMap<String, OfflineCopyMeta>,
}

/// Compatible with Teldra's `offline.json` schema (`versao`, `discos`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineIndex {
    #[serde(default = "default_version", rename = "versao")]
    pub version: u32,
    #[serde(default, rename = "discos")]
    pub drives: BTreeMap<String, DiskOfflineState>,
}

fn default_version() -> u32 {
    1
}

impl Default for OfflineIndex {
    fn default() -> Self {
        Self {
            version: 1,
            drives: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfflineStatus {
    Ready,
    Missing,
    Downloading,
    Error,
}

impl OfflineIndex {
    pub fn load(data_dir: &Path) -> Self {
        let p = data_dir.join("offline.json");
        fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        let p = data_dir.join("offline.json");
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| TeleFilesError::json("serializing offline.json", e))?;
        atomic_write(&p, &bytes, false)
    }

    pub fn is_marked(&self, drive_id: &str, path: &str) -> bool {
        let Some(disk) = self.drives.get(drive_id) else {
            return false;
        };
        let mut cur = path.to_string();
        loop {
            if disk.marks.get(&cur).copied().unwrap_or(false) {
                return true;
            }
            if cur == "/" || cur.is_empty() {
                return false;
            }
            cur = parent_of(&cur);
        }
    }

    pub fn set_mark(&mut self, drive_id: &str, path: &str, enabled: bool) {
        let disk = self.drives.entry(drive_id.to_string()).or_default();
        if enabled {
            disk.marks.insert(path.to_string(), true);
        } else {
            disk.marks.remove(path);
            let prefix = if path.ends_with('/') {
                path.to_string()
            } else {
                format!("{path}/")
            };
            disk.marks.retain(|k, _| !k.starts_with(&prefix));
        }
    }

    pub fn rename_path(&mut self, drive_id: &str, from: &str, to: &str) {
        let Some(disk) = self.drives.get_mut(drive_id) else {
            return;
        };
        let prefix = if from.ends_with('/') {
            from.to_string()
        } else {
            format!("{from}/")
        };
        let remap = |k: &str| -> Option<String> {
            if k == from {
                Some(to.to_string())
            } else {
                k.strip_prefix(&prefix)
                    .map(|rest| format!("{}/{rest}", to.trim_end_matches('/')))
            }
        };
        let old_marks: Vec<_> = disk.marks.iter().map(|(k, v)| (k.clone(), *v)).collect();
        for (k, v) in old_marks {
            if let Some(nk) = remap(&k) {
                disk.marks.remove(&k);
                disk.marks.insert(nk, v);
            }
        }
        let old_copies: Vec<_> = disk
            .copies
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (k, v) in old_copies {
            if let Some(nk) = remap(&k) {
                disk.copies.remove(&k);
                disk.copies.insert(nk, v);
            }
        }
    }

    pub fn valid_local_copy(
        &self,
        offline_dir: &Path,
        drive_id: &str,
        remote_path: &str,
        expected_etag: &str,
        expected_size: u64,
    ) -> Option<PathBuf> {
        let disk = self.drives.get(drive_id)?;
        let copy = disk.copies.get(remote_path)?;
        if copy.etag != expected_etag {
            return None;
        }
        let local = offline_dir.join(&copy.file_rel);
        let meta = fs::metadata(&local).ok()?;
        if meta.len() == expected_size {
            Some(local)
        } else {
            None
        }
    }

    pub fn local_rel_path(drive_id: &str, remote_path: &str) -> String {
        let safe_drive: String = drive_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let mut h = Sha1::new();
        h.update(remote_path.as_bytes());
        let digest = hex::encode(h.finalize());
        let ext = Path::new(remote_path)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| e.len() <= 12)
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        format!("{safe_drive}/{}{ext}", &digest[..20])
    }

    pub fn usage(&self, offline_dir: &Path) -> (u64, usize) {
        let mut bytes = 0u64;
        let mut files = 0usize;
        for disk in self.drives.values() {
            for copy in disk.copies.values() {
                if let Ok(meta) = fs::metadata(offline_dir.join(&copy.file_rel)) {
                    bytes = bytes.saturating_add(meta.len());
                    files += 1;
                }
            }
        }
        (bytes, files)
    }

    pub fn clear_all(&mut self, data_dir: &Path) -> Result<(u64, usize)> {
        let offline_dir = data_dir.join("offline");
        let before = self.usage(&offline_dir);
        if offline_dir.exists() {
            fs::remove_dir_all(&offline_dir)
                .map_err(|e| TeleFilesError::io("removing offline directory", e))?;
        }
        self.drives.clear();
        self.save(data_dir)?;
        Ok(before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_mark_inheritance_and_rename() {
        let mut idx = OfflineIndex::default();
        idx.set_mark("d1", "/Photos", true);
        assert!(idx.is_marked("d1", "/Photos/2026/img.jpg"));
        idx.rename_path("d1", "/Photos", "/Pictures");
        assert!(!idx.is_marked("d1", "/Photos/2026/img.jpg"));
        assert!(idx.is_marked("d1", "/Pictures/2026/img.jpg"));
        idx.set_mark("d1", "/Pictures", false);
        assert!(!idx.is_marked("d1", "/Pictures/2026/img.jpg"));
    }
}
