use crate::config::atomic_write;
use crate::error::{Result, TeleFilesError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

pub const MAX_HISTORY_ITEMS: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferDirection {
    #[serde(rename = "envio")]
    Upload,
    #[serde(rename = "descarga")]
    Download,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferState {
    #[serde(rename = "pendente")]
    Queued,
    #[serde(rename = "em_curso")]
    Running,
    #[serde(rename = "concluida")]
    Completed,
    #[serde(rename = "falhada")]
    Failed,
    #[serde(rename = "cancelada")]
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictStrategy {
    Ask,
    Replace,
    KeepBoth,
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferItem {
    pub id: String,
    pub direction: TransferDirection,
    pub state: TransferState,
    pub name: String,
    pub drive_id: String,
    pub remote_path: String,
    pub local_path: Option<String>,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub speed_bps: u64,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    pub error: Option<String>,
    pub retries: u32,
}

impl TransferItem {
    pub fn progress_fraction(&self) -> f32 {
        if self.bytes_total == 0 {
            if self.state == TransferState::Completed {
                1.0
            } else {
                0.0
            }
        } else {
            (self.bytes_done as f32 / self.bytes_total as f32).clamp(0.0, 1.0)
        }
    }

    pub fn eta_seconds(&self) -> Option<u64> {
        if self.speed_bps == 0 || self.bytes_done >= self.bytes_total {
            return None;
        }
        Some((self.bytes_total - self.bytes_done) / self.speed_bps)
    }
}

/// Persisted transfer history compatible with Teldra's `historico-transferencias.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    #[serde(rename = "sentido")]
    pub direction: TransferDirection,
    #[serde(rename = "estado")]
    pub state: TransferState,
    #[serde(rename = "nome")]
    pub name: String,
    pub bytes: u64,
    #[serde(default, rename = "feitos", skip_serializing_if = "Option::is_none")]
    pub bytes_done: Option<u64>,
    #[serde(rename = "inicio")]
    pub started_ms: i64,
    #[serde(rename = "fim")]
    pub finished_ms: i64,
    #[serde(default, rename = "erro", skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, rename = "caminho", skip_serializing_if = "Option::is_none")]
    pub remote_path: Option<String>,
    #[serde(default, rename = "disco", skip_serializing_if = "Option::is_none")]
    pub drive_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferHistory {
    #[serde(default = "default_v1", rename = "versao")]
    pub version: u32,
    #[serde(default, rename = "itens")]
    pub items: Vec<HistoryEntry>,
}

fn default_v1() -> u32 {
    1
}

impl Default for TransferHistory {
    fn default() -> Self {
        Self {
            version: 1,
            items: Vec::new(),
        }
    }
}

impl TransferHistory {
    pub fn load(data_dir: &Path) -> Self {
        let p = data_dir.join("historico-transferencias.json");
        let mut h: Self = fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        h.items.truncate(MAX_HISTORY_ITEMS);
        h
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        let p = data_dir.join("historico-transferencias.json");
        let bytes = serde_json::to_vec(&self)
            .map_err(|e| TeleFilesError::json("serializing transfer history", e))?;
        atomic_write(&p, &bytes, false)
    }

    pub fn record(&mut self, item: &TransferItem) {
        let now = chrono::Utc::now().timestamp_millis();
        let state = match item.state {
            TransferState::Completed => TransferState::Completed,
            TransferState::Cancelled => TransferState::Cancelled,
            _ => TransferState::Failed,
        };
        let entry = HistoryEntry {
            id: item.id.clone(),
            direction: item.direction,
            state,
            name: item.name.clone(),
            bytes: item.bytes_total,
            bytes_done: if state == TransferState::Completed {
                None
            } else {
                Some(item.bytes_done)
            },
            started_ms: item.started_ms,
            finished_ms: item.finished_ms.unwrap_or(now),
            error: item.error.as_deref().map(|s| s.chars().take(300).collect()),
            remote_path: Some(item.remote_path.clone()),
            drive_id: Some(item.drive_id.clone()),
        };
        self.items.insert(0, entry);
        self.items.truncate(MAX_HISTORY_ITEMS);
    }

    pub fn clear_finished(&mut self) -> usize {
        let before = self.items.len();
        self.items.retain(|i| i.state == TransferState::Failed);
        before - self.items.len()
    }

    pub fn clear_all(&mut self) -> usize {
        let before = self.items.len();
        self.items.clear();
        before
    }
}

/// Persisted unfinished queue snapshot so interrupted transfers can be offered for retry on restart.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PendingQueueSnapshot {
    pub items: Vec<TransferItem>,
}

impl PendingQueueSnapshot {
    pub fn load(data_dir: &Path) -> Self {
        let p = data_dir.join("transfer-queue.json");
        let mut snap: Self = fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // Mark any previously running items as failed/interrupted so user can explicitly retry.
        for it in &mut snap.items {
            if matches!(it.state, TransferState::Running | TransferState::Queued) {
                it.state = TransferState::Failed;
                it.speed_bps = 0;
                it.error = Some("Interrupted when TeleFiles closed — click Retry to resume".into());
            }
        }
        snap
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        let p = data_dir.join("transfer-queue.json");
        let bytes = serde_json::to_vec(self)
            .map_err(|e| TeleFilesError::json("serializing transfer queue", e))?;
        atomic_write(&p, &bytes, false)
    }
}

/// Generates a non-conflicting `"name (2).ext"` filename when the user chooses Keep Both.
pub fn unique_copy_name(existing_names: &[String], original: &str) -> String {
    let lower: Vec<String> = existing_names
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if !lower.contains(&original.to_ascii_lowercase()) {
        return original.to_string();
    }
    let (stem, ext) = match original.rfind('.') {
        Some(idx) if idx > 0 => (&original[..idx], &original[idx..]),
        _ => (original, ""),
    };
    for i in 2..10_000 {
        let candidate = format!("{stem} ({i}){ext}");
        if !lower.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    format!("{stem} ({}){ext}", uuid::Uuid::new_v4())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_caps_and_unique_names() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = TransferHistory::default();
        let it = TransferItem {
            id: "1".into(),
            direction: TransferDirection::Upload,
            state: TransferState::Completed,
            name: "doc.pdf".into(),
            drive_id: "d1".into(),
            remote_path: "/doc.pdf".into(),
            local_path: Some("/tmp/doc.pdf".into()),
            bytes_total: 100,
            bytes_done: 100,
            speed_bps: 50,
            started_ms: 1,
            finished_ms: Some(3),
            error: None,
            retries: 0,
        };
        h.record(&it);
        h.save(tmp.path()).unwrap();
        let loaded = TransferHistory::load(tmp.path());
        assert_eq!(loaded.items.len(), 1);
        assert_eq!(loaded.items[0].name, "doc.pdf");

        let next = unique_copy_name(&["photo.jpg".into(), "photo (2).jpg".into()], "photo.jpg");
        assert_eq!(next, "photo (3).jpg");
    }
}
