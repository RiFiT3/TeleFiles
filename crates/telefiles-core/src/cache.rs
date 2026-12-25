use crate::error::{Result, TeleFilesError};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const VALID_VFS_SIZES: &[&str] = &["256M", "512M", "1G", "2G", "4G", "8G", "16G"];
pub const VALID_VFS_AGES: &[&str] = &["2m", "5m", "15m", "30m", "1h"];
pub const VALID_THUMB_LIMITS_MB: &[u64] = &[0, 512, 1024, 2048, 5120, 10240];
pub const HELD_DIR_NAME: &str = "telefiles-held";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheConfig {
    pub vfs_max_size: String,
    pub vfs_max_age: String,
    pub previews_max_mb: u64,
    /// 0 means no automatic eviction (only user clears thumbnails).
    pub thumbnails_max_mb: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            vfs_max_size: "1G".to_string(),
            vfs_max_age: "5m".to_string(),
            previews_max_mb: 512,
            thumbnails_max_mb: 0,
        }
    }
}

impl CacheConfig {
    pub fn normalized(&self) -> Self {
        let upper = self.vfs_max_size.to_ascii_uppercase();
        let vfs_max_size = VALID_VFS_SIZES
            .iter()
            .find(|v| **v == upper)
            .copied()
            .unwrap_or("1G")
            .to_string();
        let lower = self.vfs_max_age.to_ascii_lowercase();
        let vfs_max_age = VALID_VFS_AGES
            .iter()
            .find(|v| **v == lower)
            .copied()
            .unwrap_or("5m")
            .to_string();
        let previews_max_mb = self.previews_max_mb.clamp(64, 4096);
        let thumbnails_max_mb = if VALID_THUMB_LIMITS_MB.contains(&self.thumbnails_max_mb) {
            self.thumbnails_max_mb
        } else {
            0
        };
        Self {
            vfs_max_size,
            vfs_max_age,
            previews_max_mb,
            thumbnails_max_mb,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DirUsage {
    pub bytes: u64,
    pub files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheStats {
    pub vfs_bytes: u64,
    pub vfs_files: usize,
    pub pending_upload_bytes: u64,
    pub pending_upload_files: usize,
    pub previews_bytes: u64,
    pub previews_files: usize,
    pub temp_bytes: u64,
    pub temp_files: usize,
    pub thumbnails_bytes: u64,
    pub thumbnails_files: usize,
    pub read_cache_bytes: u64,
    pub limits: CacheConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingRcloneUpload {
    pub sub: String,
    pub rel_path: String,
    pub bytes: u64,
    pub data_path: PathBuf,
    pub meta_path: PathBuf,
    pub held: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CleanupResult {
    pub removed_files: usize,
    pub freed_bytes: u64,
}

pub fn measure_dir(dir: &Path) -> DirUsage {
    let mut usage = DirUsage::default();
    if !dir.exists() {
        return usage;
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else {
                usage.bytes = usage.bytes.saturating_add(meta.len());
                usage.files += 1;
            }
        }
    }
    usage
}

/// Removes orphan temp files older than `min_age` from `dir`.
pub fn clean_temp_orphans(dir: &Path, min_age: Duration) -> CleanupResult {
    let mut res = CleanupResult::default();
    if !dir.exists() {
        return res;
    }
    let now = SystemTime::now();
    let Ok(entries) = fs::read_dir(dir) else {
        return res;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !min_age.is_zero()
            && let Ok(mtime) = meta.modified()
            && now.duration_since(mtime).unwrap_or_default() < min_age
        {
            continue;
        }
        if meta.is_dir() {
            let sub = measure_dir(&path);
            if fs::remove_dir_all(&path).is_ok() {
                res.freed_bytes = res.freed_bytes.saturating_add(sub.bytes);
                res.removed_files += sub.files.max(1);
            }
        } else if fs::remove_file(&path).is_ok() {
            res.freed_bytes = res.freed_bytes.saturating_add(meta.len());
            res.removed_files += 1;
        }
    }
    res
}

fn rclone_cache_bases(cache_dir: &Path) -> Vec<PathBuf> {
    let mut bases = vec![cache_dir.to_path_buf()];
    if let Ok(entries) = fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if entry.path().is_dir() && name != "vfs" && name != "vfsMeta" {
                bases.push(entry.path());
            }
        }
    }
    bases
}

/// Inspects rclone `vfsMeta` directories for Dirty files waiting to upload.
pub fn dirty_uploads_in(base: &Path, sub: &str, held: bool) -> Vec<PendingRcloneUpload> {
    let meta_root = base.join("vfsMeta");
    let Ok(remotes) = fs::read_dir(&meta_root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for rem in remotes.flatten() {
        if !rem.path().is_dir() {
            continue;
        }
        let remote_name = rem.file_name().to_string_lossy().to_string();
        let mut stack = vec![(rem.path(), String::new())];
        while let Some((dir, rel)) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                let child_rel = if rel.is_empty() {
                    format!("/{name}")
                } else {
                    format!("{rel}/{name}")
                };
                if p.is_dir() {
                    stack.push((p, child_rel));
                    continue;
                }
                let Ok(raw) = fs::read_to_string(&p) else {
                    continue;
                };
                let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) else {
                    continue;
                };
                if json.get("Dirty").and_then(|v| v.as_bool()).unwrap_or(false) {
                    let bytes = json.get("Size").and_then(|v| v.as_u64()).unwrap_or(0);
                    let mut data_path = base.join("vfs").join(&remote_name);
                    for seg in child_rel.split('/').filter(|s| !s.is_empty()) {
                        data_path.push(seg);
                    }
                    out.push(PendingRcloneUpload {
                        sub: sub.to_string(),
                        rel_path: child_rel,
                        bytes,
                        data_path,
                        meta_path: p,
                        held,
                    });
                }
            }
        }
    }
    out
}

pub fn list_pending_rclone_uploads(data_dir: &Path) -> Vec<PendingRcloneUpload> {
    let cache_root = data_dir.join("cache");
    let mut out = Vec::new();
    for base in rclone_cache_bases(&cache_root) {
        let sub = base
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("root")
            .to_string();
        out.extend(dirty_uploads_in(&base, &sub, false));
        out.extend(dirty_uploads_in(&base.join(HELD_DIR_NAME), &sub, true));
    }
    out
}

/// Moves dirty rclone cache files aside before mounting so unfinished uploads from a
/// previous session wait for user confirmation instead of silently re-uploading.
pub fn hold_pending_rclone_uploads(cache_dir: &Path) -> Vec<PendingRcloneUpload> {
    let sub = cache_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("root");
    let mut held = Vec::new();
    for f in dirty_uploads_in(cache_dir, sub, false) {
        let Some(remote_rel) = f.meta_path.strip_prefix(cache_dir.join("vfsMeta")).ok() else {
            continue;
        };
        let meta_dst = cache_dir
            .join(HELD_DIR_NAME)
            .join("vfsMeta")
            .join(remote_rel);
        let data_dst = cache_dir.join(HELD_DIR_NAME).join("vfs").join(remote_rel);
        if let Some(parent) = meta_dst.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Some(parent) = data_dst.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if f.data_path.exists() {
            let _ = fs::remove_file(&data_dst);
            if fs::rename(&f.data_path, &data_dst).is_err() {
                continue;
            }
        }
        if fs::rename(&f.meta_path, &meta_dst).is_ok() {
            held.push(f);
        }
    }
    held
}

/// Discards selected pending rclone cache files (user confirmed).
pub fn discard_pending_uploads(items: &[PendingRcloneUpload]) -> u64 {
    let mut freed = 0u64;
    for it in items {
        if let Ok(meta) = fs::metadata(&it.data_path)
            && fs::remove_file(&it.data_path).is_ok()
        {
            freed = freed.saturating_add(meta.len());
        }
        let _ = fs::remove_file(&it.meta_path);
    }
    freed
}

/// Clears rclone reading caches while strictly preserving Dirty/held pending uploads.
pub fn clean_rclone_read_cache(cache_dir: &Path) -> CleanupResult {
    let mut res = CleanupResult::default();
    for base in rclone_cache_bases(cache_dir) {
        let mut protected = HashSet::new();
        for f in dirty_uploads_in(&base, "", false) {
            protected.insert(f.data_path);
            protected.insert(f.meta_path);
        }
        for sub in ["vfs", "vfsMeta"] {
            let dir = base.join(sub);
            if !dir.exists() {
                continue;
            }
            clean_except(&dir, &protected, &mut res);
        }
    }
    res
}

fn clean_except(dir: &Path, protected: &HashSet<PathBuf>, res: &mut CleanupResult) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            clean_except(&p, protected, res);
            let _ = fs::remove_dir(&p);
        } else if !protected.contains(&p)
            && let Ok(meta) = entry.metadata()
            && fs::remove_file(&p).is_ok()
        {
            res.freed_bytes = res.freed_bytes.saturating_add(meta.len());
            res.removed_files += 1;
        }
    }
}

pub fn cache_stats(data_dir: &Path, cfg: &CacheConfig) -> CacheStats {
    let vfs = measure_dir(&data_dir.join("cache"));
    let pending = list_pending_rclone_uploads(data_dir);
    let pending_bytes: u64 = pending.iter().map(|p| p.bytes).sum();
    let previews = measure_dir(&data_dir.join("previews"));
    let temp = measure_dir(&data_dir.join("temp"));
    let thumbs = measure_dir(&data_dir.join("thumbnails"));
    let read_cache_bytes = vfs
        .bytes
        .saturating_sub(pending_bytes)
        .saturating_add(previews.bytes);
    CacheStats {
        vfs_bytes: vfs.bytes,
        vfs_files: vfs.files,
        pending_upload_bytes: pending_bytes,
        pending_upload_files: pending.len(),
        previews_bytes: previews.bytes,
        previews_files: previews.files,
        temp_bytes: temp.bytes,
        temp_files: temp.files,
        thumbnails_bytes: thumbs.bytes,
        thumbnails_files: thumbs.files,
        read_cache_bytes,
        limits: cfg.normalized(),
    }
}

/// Clears read caches (rclone non-dirty cache + previews), never touching thumbnails,
/// offline files, or pending uploads waiting to reach the cloud.
pub fn clear_read_cache(data_dir: &Path) -> CleanupResult {
    let r1 = clean_temp_orphans(&data_dir.join("previews"), Duration::ZERO);
    let r2 = clean_rclone_read_cache(&data_dir.join("cache"));
    CleanupResult {
        removed_files: r1.removed_files + r2.removed_files,
        freed_bytes: r1.freed_bytes.saturating_add(r2.freed_bytes),
    }
}

pub fn clear_thumbnails(data_dir: &Path) -> CleanupResult {
    clean_temp_orphans(&data_dir.join("thumbnails"), Duration::ZERO)
}

/// Enforces `max_bytes` on a cache directory by evicting oldest-modified files first.
pub fn enforce_dir_budget(dir: &Path, max_bytes: u64) -> Result<CleanupResult> {
    if max_bytes == 0 || !dir.exists() {
        return Ok(CleanupResult::default());
    }
    let mut files = Vec::new();
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(p);
            } else {
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                total = total.saturating_add(meta.len());
                files.push((mtime, meta.len(), p));
            }
        }
    }
    if total <= max_bytes {
        return Ok(CleanupResult::default());
    }
    files.sort_by_key(|(mtime, _, _)| *mtime);
    let mut res = CleanupResult::default();
    for (_, len, path) in files {
        if total <= max_bytes {
            break;
        }
        fs::remove_file(&path)
            .map_err(|e| TeleFilesError::io(format!("evicting {}", path.display()), e))?;
        total = total.saturating_sub(len);
        res.freed_bytes = res.freed_bytes.saturating_add(len);
        res.removed_files += 1;
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_rclone_uploads_are_never_cleared_by_read_cache_clean() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache").join("telegram");
        let meta_dirty = cache.join("vfsMeta/telefiles/video.mp4");
        let data_dirty = cache.join("vfs/telefiles/video.mp4");
        let meta_clean = cache.join("vfsMeta/telefiles/old.txt");
        let data_clean = cache.join("vfs/telefiles/old.txt");
        fs::create_dir_all(meta_dirty.parent().unwrap()).unwrap();
        fs::create_dir_all(data_dirty.parent().unwrap()).unwrap();
        fs::write(&meta_dirty, r#"{"Dirty":true,"Size":12}"#).unwrap();
        fs::write(&data_dirty, b"0123456789ab").unwrap();
        fs::write(&meta_clean, r#"{"Dirty":false,"Size":3}"#).unwrap();
        fs::write(&data_clean, b"abc").unwrap();

        let res = clean_rclone_read_cache(&tmp.path().join("cache"));
        assert_eq!(res.removed_files, 2);
        assert!(
            data_dirty.exists(),
            "dirty pending upload must be preserved"
        );
        assert!(!data_clean.exists(), "clean cache copy should be removed");
    }
}
