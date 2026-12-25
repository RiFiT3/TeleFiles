use crate::config::atomic_write;
use crate::error::{Result, TeleFilesError};
use crate::index::{IndexStore, NodeKind, normalize_path};
use crate::teledrive::is_protected_internal;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub const DEFAULT_EXCLUSIONS: &[&str] = &[
    "Thumbs.db",
    "desktop.ini",
    ".DS_Store",
    "~$*",
    "*.tmp",
    ".~lock.*",
];

pub const DELETE_CONFIRM_RATIO: f64 = 0.10;
pub const MTIME_TOLERANCE_MS: i64 = 2_000;
pub const MAX_PLAN_PREVIEW_ITEMS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SyncMode {
    /// PC -> Drive. Matches the remote folder to the local folder; extras move to Recycle Bin.
    Mirror,
    /// PC -> Drive. Only uploads new and modified files; never deletes anything.
    #[default]
    Update,
}

impl std::fmt::Display for SyncMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mirror => write!(f, "Mirror (trash extras)"),
            Self::Update => write!(f, "Update (never delete)"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncEntry {
    pub rel_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime_ms: i64,
    #[serde(default)]
    pub incomplete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncMemoryItem {
    pub size: u64,
    pub mtime_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncPairConfig {
    pub id: String,
    pub name: String,
    pub local_dir: String,
    pub drive_id: String,
    pub remote_dir: String,
    pub mode: SyncMode,
    #[serde(default = "default_exclusions")]
    pub exclusions: Vec<String>,
    #[serde(default)]
    pub last_sync_ms: Option<i64>,
    #[serde(default)]
    pub memory: BTreeMap<String, SyncMemoryItem>,
}

fn default_exclusions() -> Vec<String> {
    DEFAULT_EXCLUSIONS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncUploadItem {
    pub rel_path: String,
    pub bytes: u64,
    pub reason: SyncUploadReason,
    pub local_mtime_ms: i64,
    pub remote_bytes: Option<u64>,
    pub remote_mtime_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncUploadReason {
    New,
    Modified,
    Incomplete,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncDeleteItem {
    pub rel_path: String,
    pub is_dir: bool,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncPlanSummary {
    pub new_files: usize,
    pub modified_files: usize,
    pub bytes_to_upload: u64,
    pub new_folders: usize,
    pub delete_files: usize,
    pub delete_items: usize,
    pub unchanged: usize,
    pub empty_skipped: usize,
    pub remote_files: usize,
    pub requires_delete_confirmation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncPlan {
    pub mode: SyncMode,
    pub uploads: Vec<SyncUploadItem>,
    pub new_folders: Vec<String>,
    pub deletes: Vec<SyncDeleteItem>,
    pub warnings: Vec<String>,
    pub summary: SyncPlanSummary,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncStateFile {
    pub version: u32,
    pub pairs: Vec<SyncPairConfig>,
}

impl SyncStateFile {
    pub fn load(data_dir: &Path) -> Self {
        let p = data_dir.join("sync-pairs.json");
        fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Self {
                version: 1,
                pairs: Vec::new(),
            })
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        let p = data_dir.join("sync-pairs.json");
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| TeleFilesError::json("serializing sync-pairs.json", e))?;
        atomic_write(&p, &bytes, false)
    }
}

fn is_os_system_entry(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "$recycle.bin"
            | "recycler"
            | "recycled"
            | "system volume information"
            | "config.msi"
            | ".trashes"
            | ".spotlight-v100"
            | ".fseventsd"
            | ".temporaryitems"
            | "lost+found"
            | "pagefile.sys"
            | "hiberfil.sys"
            | "swapfile.sys"
            | "dumpstack.log"
            | "dumpstack.log.tmp"
    ) || name.starts_with(".Trash-")
        || name.starts_with("found.")
}

fn compile_glob(pattern: &str) -> Option<(bool, Regex)> {
    let trimmed = pattern.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return None;
    }
    let has_slash = trimmed.contains('/');
    let mut rx = String::from("^");
    for ch in trimmed.chars() {
        match ch {
            '*' => rx.push_str(".*"),
            '?' => rx.push('.'),
            '.' | '+' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '[' | ']' | '\\' => {
                rx.push('\\');
                rx.push(ch);
            }
            other => rx.push(other),
        }
    }
    rx.push('$');
    Regex::new(&format!("(?i){rx}"))
        .ok()
        .map(|r| (has_slash, r))
}

pub fn build_exclusion_filter(patterns: &[String]) -> impl Fn(&str) -> bool {
    let rules: Vec<(bool, Regex)> = patterns.iter().filter_map(|p| compile_glob(p)).collect();
    move |rel: &str| {
        let base = rel.rsplit('/').next().unwrap_or(rel);
        rules
            .iter()
            .any(|(has_slash, re)| re.is_match(if *has_slash { rel } else { base }))
    }
}

/// Scans a local folder safely without following symlinks.
pub fn scan_local_folder(
    root: &Path,
    exclusions: &[String],
) -> Result<(BTreeMap<String, SyncEntry>, Vec<String>)> {
    if !root.is_dir() {
        return Err(TeleFilesError::NotFound(format!(
            "Local sync folder does not exist: {}",
            root.display()
        )));
    }
    let excluded = build_exclusion_filter(exclusions);
    let mut out = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(rel_dir) = stack.pop() {
        let abs_dir = if rel_dir.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&rel_dir)
        };
        let entries = match fs::read_dir(&abs_dir) {
            Ok(e) => e,
            Err(e) => {
                warnings.push(format!("Cannot read {}: {e}", abs_dir.display()));
                continue;
            }
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if is_os_system_entry(&name) {
                continue;
            }
            let rel = if rel_dir.is_empty() {
                name
            } else {
                format!("{rel_dir}/{name}")
            };
            if excluded(&rel) {
                continue;
            }
            let full = root.join(&rel);
            let Ok(meta) = fs::symlink_metadata(&full) else {
                warnings.push(format!("Cannot stat {rel}"));
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                out.insert(
                    rel.to_ascii_lowercase(),
                    SyncEntry {
                        rel_path: rel.clone(),
                        is_dir: true,
                        size: 0,
                        mtime_ms: 0,
                        incomplete: false,
                    },
                );
                stack.push(rel);
            } else if meta.is_file() {
                let mtime_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                out.insert(
                    rel.to_ascii_lowercase(),
                    SyncEntry {
                        rel_path: rel,
                        is_dir: false,
                        size: meta.len(),
                        mtime_ms,
                        incomplete: false,
                    },
                );
            }
        }
    }
    Ok((out, warnings))
}

/// Scans the remote local index tree under `remote_dir`.
pub fn scan_remote_folder(
    index: &IndexStore,
    remote_dir: &str,
    exclusions: &[String],
) -> BTreeMap<String, SyncEntry> {
    let excluded = build_exclusion_filter(exclusions);
    let root = normalize_path(remote_dir);
    let mut out = BTreeMap::new();
    let mut stack = vec![root.clone()];
    while let Some(cur) = stack.pop() {
        for node in index.list(&cur) {
            let rel = if root == "/" {
                node.path.trim_start_matches('/')
            } else {
                node.path
                    .strip_prefix(&root)
                    .unwrap_or(&node.path)
                    .trim_start_matches('/')
            };
            if rel.is_empty() || excluded(rel) || is_protected_internal(&node.name, "") {
                continue;
            }
            match node.kind {
                NodeKind::Dir => {
                    out.insert(
                        rel.to_ascii_lowercase(),
                        SyncEntry {
                            rel_path: rel.to_string(),
                            is_dir: true,
                            size: 0,
                            mtime_ms: node.mtime_ms,
                            incomplete: false,
                        },
                    );
                    stack.push(node.path.clone());
                }
                NodeKind::File => {
                    out.insert(
                        rel.to_ascii_lowercase(),
                        SyncEntry {
                            rel_path: rel.to_string(),
                            is_dir: false,
                            size: node.size,
                            mtime_ms: node.mtime_ms,
                            incomplete: node.incomplete,
                        },
                    );
                }
            }
        }
    }
    out
}

/// Pure function computing the exact preview plan before any files are uploaded or trashed.
pub fn compute_sync_plan(
    local: &BTreeMap<String, SyncEntry>,
    remote: &BTreeMap<String, SyncEntry>,
    memory: &BTreeMap<String, SyncMemoryItem>,
    mode: SyncMode,
) -> SyncPlan {
    let mut uploads = Vec::new();
    let mut new_folders = Vec::new();
    let mut deletes = Vec::new();
    let mut warnings = Vec::new();
    let mut unchanged = 0usize;
    let mut empty_skipped = 0usize;

    for (key, loc) in local {
        let rem = remote.get(key);
        if loc.is_dir {
            match rem {
                None => new_folders.push(loc.rel_path.clone()),
                Some(r) if !r.is_dir => {
                    warnings.push(format!(
                        "{}: folder locally, file on drive (left unchanged)",
                        loc.rel_path
                    ));
                }
                _ => {}
            }
            continue;
        }
        if loc.size == 0 {
            empty_skipped += 1;
            continue;
        }
        if let Some(r) = rem {
            if r.is_dir {
                warnings.push(format!(
                    "{}: file locally, folder on drive (left unchanged)",
                    loc.rel_path
                ));
                continue;
            }
            let modified = r.size != loc.size
                || r.incomplete
                || match memory.get(key) {
                    Some(mem) => {
                        mem.size != loc.size
                            || (mem.mtime_ms - loc.mtime_ms).abs() > MTIME_TOLERANCE_MS
                    }
                    None => loc.mtime_ms > r.mtime_ms + MTIME_TOLERANCE_MS,
                };
            if modified {
                let reason = if r.incomplete {
                    SyncUploadReason::Incomplete
                } else {
                    SyncUploadReason::Modified
                };
                uploads.push(SyncUploadItem {
                    rel_path: loc.rel_path.clone(),
                    bytes: loc.size,
                    reason,
                    local_mtime_ms: loc.mtime_ms,
                    remote_bytes: Some(r.size),
                    remote_mtime_ms: Some(r.mtime_ms),
                });
            } else {
                unchanged += 1;
            }
        } else {
            uploads.push(SyncUploadItem {
                rel_path: loc.rel_path.clone(),
                bytes: loc.size,
                reason: SyncUploadReason::New,
                local_mtime_ms: loc.mtime_ms,
                remote_bytes: None,
                remote_mtime_ms: None,
            });
        }
    }

    let remote_files = remote.values().filter(|r| !r.is_dir).count();
    let mut delete_files = 0usize;
    if mode == SyncMode::Mirror {
        let mut keys: Vec<(&String, &SyncEntry)> = remote.iter().collect();
        keys.sort_by_key(|(k, _)| k.len());
        let mut deleted_dirs: HashSet<String> = HashSet::new();
        for (k, r) in keys {
            if local.contains_key(k) {
                continue;
            }
            let inside_deleted = deleted_dirs.iter().any(|d| k.starts_with(&format!("{d}/")));
            if !r.is_dir {
                delete_files += 1;
            }
            if inside_deleted {
                continue;
            }
            if r.is_dir {
                deleted_dirs.insert(k.clone());
            }
            deletes.push(SyncDeleteItem {
                rel_path: r.rel_path.clone(),
                is_dir: r.is_dir,
                bytes: r.size,
            });
        }
    }

    let bytes_to_upload: u64 = uploads.iter().map(|u| u.bytes).sum();
    let new_files = uploads
        .iter()
        .filter(|u| u.reason == SyncUploadReason::New)
        .count();
    let modified_files = uploads.len() - new_files;
    let requires_delete_confirmation =
        delete_files > 0 && (delete_files as f64) > (remote_files as f64) * DELETE_CONFIRM_RATIO;

    SyncPlan {
        mode,
        uploads,
        new_folders,
        deletes,
        warnings,
        summary: SyncPlanSummary {
            new_files,
            modified_files,
            bytes_to_upload,
            new_folders: 0, // fixed below
            delete_files,
            delete_items: 0, // fixed below
            unchanged,
            empty_skipped,
            remote_files,
            requires_delete_confirmation,
        },
    }
    .finalize_counts()
}

impl SyncPlan {
    fn finalize_counts(mut self) -> Self {
        self.summary.new_folders = self.new_folders.len();
        self.summary.delete_items = self.deletes.len();
        self
    }
}

/// Identifies native DVD folders (`VIDEO_TS` or directories containing `.IFO` files)
/// that should be uploaded intact rather than converted.
pub fn dvd_directories(entries: &BTreeMap<String, SyncEntry>) -> HashSet<String> {
    let mut dirs = HashSet::new();
    for e in entries.values() {
        if e.is_dir {
            continue;
        }
        let dir = e.rel_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let leaf = dir.rsplit('/').next().unwrap_or(dir);
        if leaf.eq_ignore_ascii_case("VIDEO_TS")
            || e.rel_path.to_ascii_lowercase().ends_with(".ifo")
        {
            dirs.insert(dir.to_ascii_lowercase());
        }
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_and_update_plans_behave_safely() {
        let mut local = BTreeMap::new();
        local.insert(
            "a.txt".into(),
            SyncEntry {
                rel_path: "a.txt".into(),
                is_dir: false,
                size: 100,
                mtime_ms: 5000,
                incomplete: false,
            },
        );
        local.insert(
            "new.txt".into(),
            SyncEntry {
                rel_path: "new.txt".into(),
                is_dir: false,
                size: 50,
                mtime_ms: 6000,
                incomplete: false,
            },
        );
        let mut remote = BTreeMap::new();
        remote.insert(
            "a.txt".into(),
            SyncEntry {
                rel_path: "a.txt".into(),
                is_dir: false,
                size: 100,
                mtime_ms: 5000,
                incomplete: false,
            },
        );
        remote.insert(
            "old.txt".into(),
            SyncEntry {
                rel_path: "old.txt".into(),
                is_dir: false,
                size: 20,
                mtime_ms: 1000,
                incomplete: false,
            },
        );

        let update = compute_sync_plan(&local, &remote, &BTreeMap::new(), SyncMode::Update);
        assert_eq!(update.summary.new_files, 1);
        assert_eq!(update.summary.unchanged, 1);
        assert_eq!(update.summary.delete_files, 0);

        let mirror = compute_sync_plan(&local, &remote, &BTreeMap::new(), SyncMode::Mirror);
        assert_eq!(mirror.summary.delete_files, 1);
        assert!(mirror.summary.requires_delete_confirmation);
    }
}
