use crate::error::{Result, TeleFilesError};
use crate::i18n::Language;
use crate::index::normalize_path;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

pub const TD1_PREFIX: &str = "td1:";
pub const TDE1_PREFIX: &str = "tde1:";
pub const TDK1_PREFIX: &str = "tdk1:";

/// TeleDrive part size for files exceeding `SINGLE_PART_LIMIT` (512 MiB).
pub const PART_SIZE_512M: u64 = 512 * 1024 * 1024;
/// Maximum single Telegram document size in TeleDrive format (2000 MiB).
pub const SINGLE_PART_LIMIT: u64 = 2000 * 1024 * 1024;

pub const FOLDERS_JSON_FILE: &str = "teledrive.folders.json";
pub const FOLDERS_MARKER: &str = "#teledrive-folders";
pub const CHANNEL_DEFAULT_TITLE: &str = "TeleDrive";
pub const CHANNEL_STORAGE_MARKER: &str = "#teledrive-storage";
pub const CHANNEL_CUSTOM_MARKER: &str = "#teldra-storage";
pub const CHANNEL_PIN_MARKER: &str = "#telefiles-warning";

const INTERNAL_FILES: &[&str] = &[
    "teledrive.index.json.gz",
    "teledrive.folders.json",
    "teledrive.keybackup",
    "teldra.keybackup",
    "teledisco-indice.json",
];

const INTERNAL_MARKERS: &[&str] = &[
    "#teledrive-index",
    "#teledrive-folders",
    "#teledrive-keybackup",
    "#teldra-keybackup",
    "#teledrive-icon",
    "#teledisco-v1",
];

/// Returns true if a Telegram document filename or caption belongs to internal metadata
/// that must never be exposed or deleted by normal file operations.
pub fn is_protected_internal(name: &str, caption: &str) -> bool {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    if !base.is_empty()
        && (INTERNAL_FILES.contains(&base.as_str()) || base.starts_with("teledrive."))
    {
        return true;
    }
    let cap = caption.trim();
    !cap.is_empty() && INTERNAL_MARKERS.iter().any(|m| cap.starts_with(m))
}

pub fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'..='\x1f' => '_',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "teledrive".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn relative_folder_path(path: &str) -> String {
    let norm = normalize_path(path);
    if norm == "/" {
        String::new()
    } else {
        norm[1..].to_string()
    }
}

pub fn mime_for_name(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "3gp" => "video/3gpp",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "opus" => "audio/opus",
        "aac" => "audio/aac",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "xml" => "application/xml",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "tar" => "application/x-tar",
        "gz" => "application/gzip",
        "iso" => "application/x-iso9660-image",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "srt" => "application/x-subrip",
        "vtt" => "text/vtt",
        _ => "application/octet-stream",
    }
}

/// TeleDrive `td1:` JSON manifest (compatible with TeleDrive v1.6/v1.8 and Teldra).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileManifest {
    pub v: u8,
    pub id: String,
    pub n: String,
    #[serde(default)]
    pub p: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fid: Option<String>,
    #[serde(default)]
    pub m: String,
    #[serde(default)]
    pub s: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub e: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub fv: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tr: Option<i64>,
    #[serde(default)]
    pub ct: i64,
    #[serde(default)]
    pub mt: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pi: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub po: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ps: Option<u64>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl FileManifest {
    pub fn single(
        id: String,
        name: String,
        folder_path: &str,
        folder_id: Option<String>,
        size: u64,
        now_ms: i64,
    ) -> Self {
        let m = mime_for_name(&name).to_string();
        Self {
            v: 1,
            id,
            n: name,
            p: relative_folder_path(folder_path),
            fid: folder_id,
            m,
            s: size,
            e: false,
            fv: false,
            tr: None,
            ct: now_ms,
            mt: now_ms,
            pc: None,
            pi: None,
            po: None,
            ps: None,
        }
    }

    pub fn encode_json(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| TeleFilesError::json("encoding td1 manifest", e))
    }

    pub fn encode_caption(&self) -> Result<String> {
        Ok(format!("{TD1_PREFIX}{}", self.encode_json()?))
    }

    pub fn decode_caption(caption: &str) -> Option<Self> {
        let json = caption.strip_prefix(TD1_PREFIX)?;
        let mf: Self = serde_json::from_str(json).ok()?;
        if mf.id.is_empty() || mf.n.is_empty() {
            return None;
        }
        Some(mf)
    }

    pub fn decode_json(json: &str) -> Result<Self> {
        let mf: Self = serde_json::from_str(json)
            .map_err(|e| TeleFilesError::json("decoding manifest JSON", e))?;
        if mf.id.is_empty() || mf.n.is_empty() {
            return Err(TeleFilesError::Format("Manifest missing id or name".into()));
        }
        Ok(mf)
    }
}

/// Computes `(offset, length)` slices for a file upload respecting TeleDrive 512 MiB chunking.
pub fn split_plan(file_size: u64) -> Vec<(u64, u64)> {
    if file_size <= SINGLE_PART_LIMIT {
        return vec![(0, file_size)];
    }
    let mut parts = Vec::new();
    let mut offset = 0u64;
    while offset < file_size {
        let len = PART_SIZE_512M.min(file_size - offset);
        parts.push((offset, len));
        offset += len;
    }
    parts
}

// ---------------- TeleDrive RemoteFolderState CRDT merge ----------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderEntry {
    pub id: String,
    pub n: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hd: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ar: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fv: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tr: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pt: Option<String>,
    #[serde(default)]
    pub ct: i64,
    #[serde(default)]
    pub mt: i64,
    #[serde(default)]
    pub ca: i64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl FolderEntry {
    pub fn clock(&self) -> i64 {
        if self.ca > 0 {
            self.ca
        } else if self.mt > 0 {
            self.mt
        } else {
            self.ct
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderTombstone {
    pub id: String,
    pub at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RemoteFolderState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v: Option<u32>,
    #[serde(default)]
    pub f: Vec<FolderEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub d: Vec<FolderTombstone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ix: Option<serde_json::Value>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Merges remote and local `RemoteFolderState` using `ca` logical clock and `d` tombstones.
pub fn merge_folder_states(
    remote: &RemoteFolderState,
    local: &RemoteFolderState,
) -> RemoteFolderState {
    let mut tombs: HashMap<String, i64> = HashMap::new();
    for list in [&remote.d, &local.d] {
        for t in list {
            if t.id.is_empty() {
                continue;
            }
            let entry = tombs.entry(t.id.clone()).or_insert(0);
            if t.at >= *entry {
                *entry = t.at;
            }
        }
    }

    let mut folders: HashMap<String, FolderEntry> = HashMap::new();
    for list in [&remote.f, &local.f] {
        for f in list {
            if f.id.is_empty() || f.n.is_empty() {
                continue;
            }
            let replace = match folders.get(&f.id) {
                None => true,
                Some(prev) => f.clock() >= prev.clock(),
            };
            if replace {
                folders.insert(f.id.clone(), f.clone());
            }
        }
    }

    let mut f_out: Vec<FolderEntry> = folders
        .into_values()
        .filter(|e| {
            let del_at = tombs.get(&e.id).copied();
            !matches!(del_at, Some(at) if at >= e.clock())
        })
        .collect();
    f_out.sort_by(|a, b| a.id.cmp(&b.id));

    let live_ids: HashSet<&str> = f_out.iter().map(|e| e.id.as_str()).collect();
    let mut d_out: Vec<FolderTombstone> = tombs
        .into_iter()
        .filter(|(id, _)| !live_ids.contains(id.as_str()))
        .map(|(id, at)| FolderTombstone { id, at })
        .collect();
    d_out.sort_by(|a, b| a.id.cmp(&b.id));

    let mut extra = local.extra.clone();
    for (k, v) in &remote.extra {
        extra.insert(k.clone(), v.clone());
    }

    RemoteFolderState {
        v: remote.v.or(local.v),
        f: f_out,
        d: d_out,
        ix: remote.ix.clone().or_else(|| local.ix.clone()),
        extra,
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedFolder {
    pub id: String,
    pub path: String,
    pub rel_path: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub favorite: bool,
    pub mtime_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct FolderMap {
    pub id_to_path: HashMap<String, String>,
    pub path_to_id: HashMap<String, String>,
    pub active: Vec<ResolvedFolder>,
}

pub fn build_folder_map(state: &RemoteFolderState) -> FolderMap {
    let by_id: HashMap<&str, &FolderEntry> = state
        .f
        .iter()
        .filter(|f| !f.id.is_empty() && !f.n.is_empty())
        .map(|f| (f.id.as_str(), f))
        .collect();
    let mut map = FolderMap::default();
    for f in &state.f {
        if f.id.is_empty() || f.n.is_empty() || f.tr.unwrap_or(0) > 0 {
            continue;
        }
        let mut segs = Vec::new();
        let mut cur = Some(f);
        let mut visited = HashSet::new();
        let mut trashed_ancestor = false;
        for _ in 0..64 {
            let Some(node) = cur else { break };
            if !visited.insert(node.id.as_str()) {
                break;
            }
            if node.tr.unwrap_or(0) > 0 {
                trashed_ancestor = true;
                break;
            }
            segs.push(sanitize_name(&node.n));
            cur = node.p.as_deref().and_then(|pid| by_id.get(pid).copied());
        }
        if trashed_ancestor || segs.is_empty() {
            continue;
        }
        segs.reverse();
        let rel_path = segs.join("/");
        let full_path = format!("/{rel_path}");
        map.id_to_path.insert(f.id.clone(), full_path.clone());
        map.path_to_id
            .insert(full_path.to_ascii_lowercase(), f.id.clone());
        map.active.push(ResolvedFolder {
            id: f.id.clone(),
            path: full_path,
            rel_path,
            parent_id: f.p.clone(),
            name: f.n.clone(),
            favorite: f.fv.unwrap_or(false),
            mtime_ms: f.mt.max(f.ct),
        });
    }
    map.active.sort_by(|a, b| {
        a.path
            .len()
            .cmp(&b.path.len())
            .then_with(|| a.path.cmp(&b.path))
    });
    map
}

// ---------------- Channel Naming Rules & Multi-Language Warnings ----------------

pub fn channel_title_suffix(lang: Language) -> &'static str {
    match lang {
        Language::Pt => " (NÃO APAGAR NO TELEGRAM)",
        Language::PtBr => " (NÃO APAGUE NO TELEGRAM)",
        Language::En => " (DO NOT DELETE IN TELEGRAM)",
        Language::Zh => "（请勿在 Telegram 中删除）",
        Language::Es => " (NO BORRAR EN TELEGRAM)",
        Language::It => " (NON ELIMINARE SU TELEGRAM)",
        Language::Id => " (JANGAN HAPUS DI TELEGRAM)",
        Language::Ru => " (НЕ УДАЛЯТЬ В TELEGRAM)",
    }
}

pub fn format_channel_title(name: &str, compatible: bool, lang: Language) -> Result<String> {
    let suffix = channel_title_suffix(lang);
    let clean = strip_channel_suffix(name.trim());
    let base = if compatible {
        if clean.is_empty() {
            CHANNEL_DEFAULT_TITLE.to_string()
        } else if clean.starts_with(CHANNEL_DEFAULT_TITLE) {
            clean
        } else {
            format!("{CHANNEL_DEFAULT_TITLE} {clean}")
        }
    } else {
        clean
    };
    if base.is_empty() {
        return Err(TeleFilesError::Format("Drive name cannot be empty".into()));
    }
    let max_chars = 128usize.saturating_sub(suffix.chars().count());
    if base.chars().count() > max_chars {
        return Err(TeleFilesError::Format(format!(
            "Drive name is too long (maximum {max_chars} characters)"
        )));
    }
    Ok(format!("{base}{suffix}"))
}

pub fn strip_channel_suffix(title: &str) -> String {
    let mut s = title.trim();
    for lang in Language::ALL {
        let suf = channel_title_suffix(*lang);
        if let Some(stripped) = s.strip_suffix(suf) {
            s = stripped.trim();
            break;
        }
        if let Some(stripped) = s.strip_suffix(suf.trim()) {
            s = stripped.trim();
            break;
        }
    }
    s.to_string()
}

pub fn display_name_from_channel_title(title: &str) -> String {
    let clean = strip_channel_suffix(title);
    if clean == CHANNEL_DEFAULT_TITLE {
        CHANNEL_DEFAULT_TITLE.to_string()
    } else if let Some(rest) = clean.strip_prefix(CHANNEL_DEFAULT_TITLE) {
        let trimmed = rest.trim();
        if trimmed.is_empty() {
            CHANNEL_DEFAULT_TITLE.to_string()
        } else {
            trimmed.to_string()
        }
    } else {
        clean
    }
}

pub fn is_teledrive_channel_title(title: &str) -> bool {
    let clean = strip_channel_suffix(title);
    clean.eq_ignore_ascii_case(CHANNEL_DEFAULT_TITLE)
        || clean
            .to_ascii_lowercase()
            .starts_with(&format!("{} ", CHANNEL_DEFAULT_TITLE.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_v1_v2_and_protected_checks() {
        let mf = FileManifest::single(
            "u1".into(),
            "report.pdf".into(),
            "/Work/2026",
            Some("f1".into()),
            1024,
            100,
        );
        let cap = mf.encode_caption().unwrap();
        assert!(cap.starts_with("td1:"));
        let dec = FileManifest::decode_caption(&cap).unwrap();
        assert_eq!(dec.p, "Work/2026");
        assert_eq!(dec.m, "application/pdf");

        assert!(is_protected_internal("teledrive.folders.json", ""));
        assert!(is_protected_internal("x", "#teledrive-keybackup"));
        assert!(!is_protected_internal("notes.txt", "td1:{}"));

        let parts = split_plan(SINGLE_PART_LIMIT + 10);
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], (0, PART_SIZE_512M));
    }

    #[test]
    fn folder_state_merge_respects_tombstones_and_clocks() {
        let remote = RemoteFolderState {
            f: vec![
                FolderEntry {
                    id: "f1".into(),
                    n: "OldName".into(),
                    p: None,
                    hd: None,
                    ar: None,
                    fv: None,
                    tr: None,
                    pt: None,
                    ct: 1,
                    mt: 1,
                    ca: 10,
                    extra: BTreeMap::new(),
                },
                FolderEntry {
                    id: "f2".into(),
                    n: "Deleted".into(),
                    p: None,
                    hd: None,
                    ar: None,
                    fv: None,
                    tr: None,
                    pt: None,
                    ct: 1,
                    mt: 1,
                    ca: 5,
                    extra: BTreeMap::new(),
                },
            ],
            d: vec![],
            ..Default::default()
        };
        let local = RemoteFolderState {
            f: vec![FolderEntry {
                id: "f1".into(),
                n: "Renamed".into(),
                p: None,
                hd: None,
                ar: None,
                fv: Some(true),
                tr: None,
                pt: None,
                ct: 1,
                mt: 2,
                ca: 20,
                extra: BTreeMap::new(),
            }],
            d: vec![FolderTombstone {
                id: "f2".into(),
                at: 15,
            }],
            ..Default::default()
        };
        let merged = merge_folder_states(&remote, &local);
        assert_eq!(merged.f.len(), 1);
        assert_eq!(merged.f[0].n, "Renamed");
        assert_eq!(merged.d.len(), 1);
        let fmap = build_folder_map(&merged);
        assert_eq!(
            fmap.id_to_path.get("f1").map(String::as_str),
            Some("/Renamed")
        );
    }

    #[test]
    fn channel_titles_preserve_compatibility() {
        let t = format_channel_title("Photos", true, Language::En).unwrap();
        assert!(t.starts_with("TeleDrive Photos"));
        assert!(is_teledrive_channel_title(&t));
        assert_eq!(display_name_from_channel_title(&t), "Photos");
    }
}
