use crate::error::{Result, TeleFilesError};
use crate::teledrive::mime_for_name;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    File,
    Dir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveKind {
    Telegram,
    GoogleDrive,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePartRef {
    pub msg_id: i64,
    pub size: u64,
    pub offset: u64,
    #[serde(default)]
    pub stored_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexNode {
    pub drive_id: String,
    pub path: String,
    pub name: String,
    pub kind: NodeKind,
    pub size: u64,
    pub mime: String,
    pub mtime_ms: i64,
    pub ctime_ms: i64,
    pub favorite: bool,
    pub trashed_at_ms: Option<i64>,
    pub encrypted: bool,
    pub key_id: Option<String>,
    pub incomplete: bool,
    pub remote_id: Option<String>,
    pub google_mime: Option<String>,
    pub web_view_link: Option<String>,
    pub folder_id: Option<String>,
    pub parts: Vec<FilePartRef>,
    #[serde(default)]
    pub thumb_url: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

impl IndexNode {
    pub fn file(drive_id: impl Into<String>, path: &str, size: u64, mtime_ms: i64) -> Self {
        let norm = normalize_path(path);
        let name = base_of(&norm);
        let mime = mime_for_name(&name).to_string();
        Self {
            drive_id: drive_id.into(),
            path: norm,
            name,
            kind: NodeKind::File,
            size,
            mime,
            mtime_ms,
            ctime_ms: mtime_ms,
            favorite: false,
            trashed_at_ms: None,
            encrypted: false,
            key_id: None,
            incomplete: false,
            remote_id: None,
            google_mime: None,
            web_view_link: None,
            folder_id: None,
            parts: Vec::new(),
            thumb_url: None,
            duration_ms: None,
            width: None,
            height: None,
        }
    }

    pub fn dir(drive_id: impl Into<String>, path: &str, mtime_ms: i64) -> Self {
        let norm = normalize_path(path);
        let name = if norm == "/" {
            "/".to_string()
        } else {
            base_of(&norm)
        };
        Self {
            drive_id: drive_id.into(),
            path: norm,
            name,
            kind: NodeKind::Dir,
            size: 0,
            mime: "inode/directory".to_string(),
            mtime_ms,
            ctime_ms: mtime_ms,
            favorite: false,
            trashed_at_ms: None,
            encrypted: false,
            key_id: None,
            incomplete: false,
            remote_id: None,
            google_mime: None,
            web_view_link: None,
            folder_id: None,
            parts: Vec::new(),
            thumb_url: None,
            duration_ms: None,
            width: None,
            height: None,
        }
    }

    pub fn etag(&self) -> String {
        if !self.parts.is_empty() {
            let p: Vec<String> = self
                .parts
                .iter()
                .map(|pt| format!("p{}", pt.msg_id))
                .collect();
            format!("{}-{}", p.join("-"), self.size)
        } else if let Some(ref rid) = self.remote_id {
            format!("gd:{rid}-{}-{}", self.size, self.mtime_ms)
        } else {
            format!("{}-{}", self.size, self.mtime_ms)
        }
    }

    pub fn is_trashed(&self) -> bool {
        self.trashed_at_ms.unwrap_or(0) > 0
    }

    pub fn category(&self) -> FileCategory {
        if self.kind == NodeKind::Dir {
            return FileCategory::Folder;
        }
        if self.mime.starts_with("image/") {
            FileCategory::Image
        } else if self.mime.starts_with("video/") {
            FileCategory::Video
        } else if self.mime.starts_with("audio/") {
            FileCategory::Audio
        } else if self.mime.starts_with("text/")
            || self.mime == "application/pdf"
            || self.mime == "application/json"
            || self.mime.contains("document")
            || self.mime.contains("sheet")
            || self.mime.contains("presentation")
            || self.google_mime.is_some()
        {
            FileCategory::Document
        } else if self.mime.contains("zip")
            || self.mime.contains("rar")
            || self.mime.contains("7z")
            || self.mime.contains("tar")
            || self.mime.contains("gzip")
            || self.mime.contains("iso9660")
        {
            FileCategory::Archive
        } else {
            FileCategory::Other
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCategory {
    Folder,
    Image,
    Video,
    Audio,
    Document,
    Archive,
    Other,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexStats {
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    pub trashed: usize,
    pub favorites: usize,
    pub encrypted: usize,
}

/// Normalizes a virtual drive path (`/`-rooted, no `..`, no trailing slash except root).
pub fn normalize_path(raw: &str) -> String {
    let mut parts = Vec::new();
    let replaced = raw.replace('\\', "/");
    for seg in replaced.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            parts.pop();
        } else {
            parts.push(seg);
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// Validates a single user-supplied file or folder name (no slashes, NUL, `.`, `..`).
pub fn validate_entry_name(name: &str) -> Result<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(TeleFilesError::InvalidPath("Name cannot be empty".into()));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(TeleFilesError::InvalidPath(
            "Name cannot be '.' or '..'".into(),
        ));
    }
    if trimmed.contains(['/', '\\', '\0']) || trimmed.chars().any(|c| c.is_control()) {
        return Err(TeleFilesError::InvalidPath(
            "Name contains invalid path separator or control characters".into(),
        ));
    }
    if trimmed.chars().count() > 240 {
        return Err(TeleFilesError::InvalidPath(
            "Name is too long (max 240 chars)".into(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn key_of(path: &str) -> String {
    normalize_path(path).to_ascii_lowercase()
}

pub fn parent_of(path: &str) -> String {
    let n = normalize_path(path);
    match n.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(idx) => n[..idx].to_string(),
    }
}

pub fn base_of(path: &str) -> String {
    let n = normalize_path(path);
    match n.rfind('/') {
        Some(idx) => n[idx + 1..].to_string(),
        None => n,
    }
}

pub fn join_path(parent: &str, name: &str) -> String {
    let p = normalize_path(parent);
    if p == "/" {
        normalize_path(&format!("/{name}"))
    } else {
        normalize_path(&format!("{p}/{name}"))
    }
}

/// Fast in-memory directory tree for a single drive, indexed case-insensitively.
#[derive(Debug, Clone)]
pub struct IndexStore {
    pub drive_id: String,
    nodes: HashMap<String, IndexNode>,
    children: HashMap<String, BTreeSet<String>>,
    pub rev: u64,
}

impl IndexStore {
    pub fn new(drive_id: impl Into<String>) -> Self {
        let drive_id = drive_id.into();
        let mut store = Self {
            drive_id: drive_id.clone(),
            nodes: HashMap::new(),
            children: HashMap::new(),
            rev: 0,
        };
        store.reset();
        store
    }

    pub fn reset(&mut self) {
        self.nodes.clear();
        self.children.clear();
        let now = chrono::Utc::now().timestamp_millis();
        self.nodes
            .insert("/".into(), IndexNode::dir(&self.drive_id, "/", now));
        self.children.insert("/".into(), BTreeSet::new());
        self.rev = self.rev.wrapping_add(1);
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() <= 1
    }

    pub fn get(&self, path: &str) -> Option<&IndexNode> {
        self.nodes.get(&key_of(path))
    }

    pub fn get_mut(&mut self, path: &str) -> Option<&mut IndexNode> {
        self.nodes.get_mut(&key_of(path))
    }

    pub fn all_nodes(&self) -> impl Iterator<Item = &IndexNode> {
        self.nodes.values()
    }

    pub fn list(&self, dir_path: &str) -> Vec<&IndexNode> {
        let Some(kids) = self.children.get(&key_of(dir_path)) else {
            return Vec::new();
        };
        kids.iter()
            .filter_map(|k| self.nodes.get(k))
            .filter(|n| !n.is_trashed())
            .collect()
    }

    pub fn list_trashed(&self) -> Vec<&IndexNode> {
        self.nodes
            .values()
            .filter(|n| n.path != "/" && n.is_trashed())
            .collect()
    }

    pub fn list_favorites(&self) -> Vec<&IndexNode> {
        self.nodes
            .values()
            .filter(|n| n.path != "/" && n.favorite && !n.is_trashed())
            .collect()
    }

    pub fn search(&self, query: &str, max_results: usize) -> Vec<&IndexNode> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for node in self.nodes.values() {
            if node.path == "/" || node.is_trashed() {
                continue;
            }
            if node.name.to_ascii_lowercase().contains(&needle)
                || node.path.to_ascii_lowercase().contains(&needle)
            {
                out.push(node);
                if out.len() >= max_results {
                    break;
                }
            }
        }
        out
    }

    pub fn mkdirp(&mut self, path: &str) -> Result<()> {
        let norm = normalize_path(path);
        if norm == "/" {
            return Ok(());
        }
        let k = key_of(&norm);
        if let Some(existing) = self.nodes.get(&k) {
            if existing.kind != NodeKind::Dir {
                return Err(TeleFilesError::Conflict(format!(
                    "A file already exists at {norm}"
                )));
            }
            return Ok(());
        }
        let parent = parent_of(&norm);
        self.mkdirp(&parent)?;
        let now = chrono::Utc::now().timestamp_millis();
        self.insert_raw(IndexNode::dir(&self.drive_id, &norm, now));
        self.rev = self.rev.wrapping_add(1);
        Ok(())
    }

    pub fn upsert(&mut self, mut node: IndexNode) {
        node.drive_id = self.drive_id.clone();
        node.path = normalize_path(&node.path);
        if node.path == "/" {
            return;
        }
        let parent = parent_of(&node.path);
        let _ = self.mkdirp(&parent);
        self.insert_raw(node);
        self.rev = self.rev.wrapping_add(1);
    }

    fn insert_raw(&mut self, node: IndexNode) {
        let k = key_of(&node.path);
        let pk = key_of(&parent_of(&node.path));
        if node.kind == NodeKind::Dir {
            self.children.entry(k.clone()).or_default();
        }
        self.children.entry(pk).or_default().insert(k.clone());
        self.nodes.insert(k, node);
    }

    pub fn remove(&mut self, path: &str) -> Result<Vec<IndexNode>> {
        let norm = normalize_path(path);
        let k = key_of(&norm);
        if k == "/" {
            return Err(TeleFilesError::Protected("Cannot remove drive root".into()));
        }
        if !self.nodes.contains_key(&k) {
            return Err(TeleFilesError::NotFound(norm));
        }
        let mut removed = Vec::new();
        let mut stack = vec![k.clone()];
        while let Some(cur) = stack.pop() {
            if let Some(kids) = self.children.remove(&cur) {
                for child in kids {
                    stack.push(child);
                }
            }
            if let Some(node) = self.nodes.remove(&cur) {
                removed.push(node);
            }
        }
        if let Some(pk) = self.children.get_mut(&key_of(&parent_of(&norm))) {
            pk.remove(&k);
        }
        self.rev = self.rev.wrapping_add(1);
        Ok(removed)
    }

    pub fn rename_or_move(&mut self, from: &str, to: &str, overwrite: bool) -> Result<()> {
        let src_norm = normalize_path(from);
        let dst_norm = normalize_path(to);
        let src_key = key_of(&src_norm);
        let dst_key = key_of(&dst_norm);
        if src_key == "/" {
            return Err(TeleFilesError::Protected("Cannot move drive root".into()));
        }
        if !self.nodes.contains_key(&src_key) {
            return Err(TeleFilesError::NotFound(src_norm));
        }
        if src_key == dst_key {
            if let Some(node) = self.nodes.get_mut(&src_key) {
                node.path = dst_norm.clone();
                node.name = base_of(&dst_norm);
            }
            self.rev = self.rev.wrapping_add(1);
            return Ok(());
        }
        if dst_key.starts_with(&format!("{src_key}/")) {
            return Err(TeleFilesError::InvalidPath(
                "Cannot move a folder into itself".into(),
            ));
        }
        if self.nodes.contains_key(&dst_key) {
            if !overwrite {
                return Err(TeleFilesError::Conflict(format!(
                    "Already exists: {dst_norm}"
                )));
            }
            self.remove(&dst_norm)?;
        }
        let parent_dst = parent_of(&dst_norm);
        self.mkdirp(&parent_dst)?;

        let mut collected = Vec::new();
        let mut stack = vec![src_key.clone()];
        while let Some(cur) = stack.pop() {
            if let Some(kids) = self.children.remove(&cur) {
                for child in kids {
                    stack.push(child);
                }
            }
            if let Some(node) = self.nodes.remove(&cur) {
                collected.push(node);
            }
        }
        if let Some(pk) = self.children.get_mut(&key_of(&parent_of(&src_norm))) {
            pk.remove(&src_key);
        }
        let src_len = src_norm.len();
        collected.sort_by_key(|n| n.path.len());
        for mut node in collected {
            let suffix = &node.path[src_len..];
            node.path = normalize_path(&format!("{dst_norm}{suffix}"));
            node.name = base_of(&node.path);
            self.insert_raw(node);
        }
        self.rev = self.rev.wrapping_add(1);
        Ok(())
    }

    pub fn stats(&self) -> IndexStats {
        let mut s = IndexStats::default();
        for n in self.nodes.values() {
            if n.path == "/" {
                continue;
            }
            if n.is_trashed() {
                s.trashed += 1;
                continue;
            }
            match n.kind {
                NodeKind::File => {
                    s.files += 1;
                    s.bytes = s.bytes.saturating_add(n.size);
                    if n.encrypted {
                        s.encrypted += 1;
                    }
                }
                NodeKind::Dir => s.dirs += 1,
            }
            if n.favorite {
                s.favorites += 1;
            }
        }
        s
    }

    pub fn list_with_counts(&self, dir_path: &str) -> Vec<(IndexNode, Option<usize>)> {
        self.list(dir_path)
            .into_iter()
            .map(|n| {
                let child_count = if n.kind == NodeKind::Dir {
                    Some(
                        self.children
                            .get(&key_of(&n.path))
                            .map(|c| c.len())
                            .unwrap_or(0),
                    )
                } else {
                    None
                };
                (n.clone(), child_count)
            })
            .collect()
    }
}

/// Compact SQLite cache so TeleFiles displays local drive listings immediately
/// before connecting to Telegram or Google Drive.
pub struct SqliteIndexCache {
    conn: Connection,
}

impl SqliteIndexCache {
    pub fn open(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join("index.sqlite");
        let conn = Connection::open(&path)
            .map_err(|e| TeleFilesError::db(format!("opening {}", path.display()), e))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS drives (
                 drive_id TEXT PRIMARY KEY,
                 kind TEXT NOT NULL,
                 label TEXT NOT NULL,
                 sync_cursor TEXT NOT NULL DEFAULT '',
                 updated_ms INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS nodes (
                 drive_id TEXT NOT NULL,
                 path_key TEXT NOT NULL,
                 payload TEXT NOT NULL,
                 PRIMARY KEY (drive_id, path_key)
             );
             CREATE INDEX IF NOT EXISTS idx_nodes_drive ON nodes(drive_id);",
        )
        .map_err(|e| TeleFilesError::db("initializing index schema", e))?;
        Ok(Self { conn })
    }

    pub fn save_drive_meta(
        &self,
        drive_id: &str,
        kind: DriveKind,
        label: &str,
        sync_cursor: &str,
    ) -> Result<()> {
        let kind_s = match kind {
            DriveKind::Telegram => "telegram",
            DriveKind::GoogleDrive => "gdrive",
        };
        let now = chrono::Utc::now().timestamp_millis();
        self.conn
            .execute(
                "INSERT INTO drives (drive_id, kind, label, sync_cursor, updated_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(drive_id) DO UPDATE SET
                   kind = excluded.kind,
                   label = excluded.label,
                   sync_cursor = excluded.sync_cursor,
                   updated_ms = excluded.updated_ms",
                params![drive_id, kind_s, label, sync_cursor, now],
            )
            .map_err(|e| TeleFilesError::db("saving drive metadata", e))?;
        Ok(())
    }

    pub fn list_drives(&self) -> Result<Vec<(String, DriveKind, String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT drive_id, kind, label, sync_cursor FROM drives ORDER BY label")
            .map_err(|e| TeleFilesError::db("preparing drive list", e))?;
        let rows = stmt
            .query_map([], |row| {
                let id: String = row.get(0)?;
                let kind_s: String = row.get(1)?;
                let label: String = row.get(2)?;
                let cursor: String = row.get(3)?;
                let kind = if kind_s == "gdrive" {
                    DriveKind::GoogleDrive
                } else {
                    DriveKind::Telegram
                };
                Ok((id, kind, label, cursor))
            })
            .map_err(|e| TeleFilesError::db("querying drives", e))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| TeleFilesError::db("reading drive row", e))?);
        }
        Ok(out)
    }

    pub fn replace_drive_nodes(&mut self, store: &IndexStore) -> Result<()> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| TeleFilesError::db("starting index transaction", e))?;
        tx.execute(
            "DELETE FROM nodes WHERE drive_id = ?1",
            params![store.drive_id],
        )
        .map_err(|e| TeleFilesError::db("clearing old drive nodes", e))?;
        {
            let mut stmt = tx
                .prepare("INSERT INTO nodes (drive_id, path_key, payload) VALUES (?1, ?2, ?3)")
                .map_err(|e| TeleFilesError::db("preparing node insert", e))?;
            for node in store.all_nodes() {
                if node.path == "/" {
                    continue;
                }
                let payload = serde_json::to_string(node)
                    .map_err(|e| TeleFilesError::json("serializing index node", e))?;
                stmt.execute(params![store.drive_id, key_of(&node.path), payload])
                    .map_err(|e| TeleFilesError::db("inserting index node", e))?;
            }
        }
        tx.commit()
            .map_err(|e| TeleFilesError::db("committing index transaction", e))?;
        Ok(())
    }

    pub fn load_drive(&self, drive_id: &str) -> Result<IndexStore> {
        let mut store = IndexStore::new(drive_id);
        let mut stmt = self
            .conn
            .prepare("SELECT payload FROM nodes WHERE drive_id = ?1")
            .map_err(|e| TeleFilesError::db("preparing node load", e))?;
        let rows = stmt
            .query_map(params![drive_id], |row| row.get::<_, String>(0))
            .map_err(|e| TeleFilesError::db("querying nodes", e))?;
        let mut nodes = Vec::new();
        for r in rows {
            let payload = r.map_err(|e| TeleFilesError::db("reading node row", e))?;
            if let Ok(node) = serde_json::from_str::<IndexNode>(&payload) {
                nodes.push(node);
            }
        }
        nodes.sort_by_key(|n| n.path.len());
        for n in nodes {
            store.upsert(n);
        }
        Ok(store)
    }

    pub fn load_all(&self) -> Result<BTreeMap<String, IndexStore>> {
        let mut map = BTreeMap::new();
        for (id, _, _, _) in self.list_drives()? {
            map.insert(id.clone(), self.load_drive(&id)?);
        }
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_tree_move_search_and_sqlite_roundtrip() {
        let mut idx = IndexStore::new("tg-1");
        idx.mkdirp("/Projects/Rust").unwrap();
        let mut f = IndexNode::file("tg-1", "/Projects/Rust/main.rs", 2048, 1_700_000_000_000);
        f.favorite = true;
        f.encrypted = true;
        idx.upsert(f);

        assert_eq!(idx.list("/Projects/Rust").len(), 1);
        assert_eq!(idx.search("main", 10).len(), 1);
        idx.rename_or_move("/Projects", "/Archive", false).unwrap();
        assert!(idx.get("/Archive/Rust/main.rs").is_some());
        assert!(idx.get("/Projects/Rust/main.rs").is_none());

        let tmp = tempfile::tempdir().unwrap();
        let mut db = SqliteIndexCache::open(tmp.path()).unwrap();
        db.save_drive_meta("tg-1", DriveKind::Telegram, "Main Drive", "42")
            .unwrap();
        db.replace_drive_nodes(&idx).unwrap();
        let loaded = db.load_drive("tg-1").unwrap();
        assert_eq!(loaded.stats().files, 1);
        assert_eq!(loaded.stats().favorites, 1);
        assert_eq!(loaded.stats().encrypted, 1);
    }

    #[test]
    fn path_validation_blocks_traversal_and_separators() {
        assert_eq!(normalize_path("/a/../b//./c/"), "/b/c");
        assert!(validate_entry_name("..").is_err());
        assert!(validate_entry_name("a/b").is_err());
        assert!(validate_entry_name("ok-file.txt").is_ok());
    }
}
