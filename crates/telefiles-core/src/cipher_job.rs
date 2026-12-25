use crate::config::atomic_write;
use crate::error::{Result, TeleFilesError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

pub const MAX_CONSECUTIVE_ERRORS: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CipherJobKind {
    /// Re-encrypt files from retired keys to the current key.
    Rotate,
    /// Remove encryption from all encrypted files in a drive.
    Strip,
    /// Re-encrypt selected files to the drive's current key (e.g. mobile TeleDrive compatibility).
    Refresh,
    /// Switch a drive onto its own per-drive key.
    RotateDrive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CipherJobState {
    Running,
    Paused,
    Error,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CipherItemState {
    Pending,
    Done,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CipherJobItem {
    pub drive_id: String,
    pub file_id: String,
    pub name: String,
    pub bytes: u64,
    #[serde(default)]
    pub msg_ids: Vec<i64>,
    #[serde(default)]
    pub new_file_id: Option<String>,
    #[serde(default)]
    pub target_key_id: Option<String>,
    pub state: CipherItemState,
    #[serde(default)]
    pub error: Option<String>,
}

/// Resumable background encryption/rotation/decryption task (`cifra-tarefas.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CipherJob {
    pub id: String,
    pub kind: CipherJobKind,
    pub drive_id: Option<String>,
    pub state: CipherJobState,
    pub created_ms: i64,
    pub finished_ms: Option<i64>,
    pub items: Vec<CipherJobItem>,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub current_item: Option<String>,
    pub message: Option<String>,
    pub target_key_id: Option<String>,
}

impl CipherJob {
    pub fn new(
        kind: CipherJobKind,
        drive_id: Option<String>,
        target_key_id: Option<String>,
        items: Vec<CipherJobItem>,
    ) -> Self {
        let bytes_total = items.iter().map(|i| i.bytes).sum();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            kind,
            drive_id,
            state: CipherJobState::Running,
            created_ms: chrono::Utc::now().timestamp_millis(),
            finished_ms: None,
            items,
            bytes_total,
            bytes_done: 0,
            current_item: None,
            message: None,
            target_key_id,
        }
    }

    pub fn load(data_dir: &Path) -> Option<Self> {
        let p = data_dir.join("cifra-tarefas.json");
        fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        let p = data_dir.join("cifra-tarefas.json");
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| TeleFilesError::json("serializing cifra-tarefas.json", e))?;
        atomic_write(&p, &bytes, false)
    }

    pub fn clear_file(data_dir: &Path) {
        let _ = fs::remove_file(data_dir.join("cifra-tarefas.json"));
    }

    pub fn pause(&mut self) {
        if self.state == CipherJobState::Running {
            self.state = CipherJobState::Paused;
            self.message = Some("Paused. Stops after the current file finishes.".into());
        }
    }

    pub fn resume(&mut self) {
        if matches!(self.state, CipherJobState::Paused | CipherJobState::Error) {
            for it in &mut self.items {
                if it.state == CipherItemState::Error {
                    it.state = CipherItemState::Pending;
                    it.error = None;
                }
            }
            self.state = CipherJobState::Running;
            self.message = None;
            self.finished_ms = None;
        }
    }

    pub fn cancel(&mut self) {
        if matches!(
            self.state,
            CipherJobState::Running | CipherJobState::Paused | CipherJobState::Error
        ) {
            self.state = CipherJobState::Cancelled;
            self.finished_ms = Some(chrono::Utc::now().timestamp_millis());
            self.message = Some("Cancelled. Already processed files keep their new state; remaining files stay untouched.".into());
        }
    }

    pub fn mark_item_done(&mut self, index: usize) {
        if let Some(it) = self.items.get_mut(index) {
            it.state = CipherItemState::Done;
            it.error = None;
        }
        self.recompute_bytes_done();
        if self.items.iter().all(|i| i.state == CipherItemState::Done) {
            self.state = CipherJobState::Completed;
            self.finished_ms = Some(chrono::Utc::now().timestamp_millis());
            self.current_item = None;
        }
    }

    pub fn mark_item_error(&mut self, index: usize, err: String, consecutive: u32) {
        if let Some(it) = self.items.get_mut(index) {
            it.state = CipherItemState::Error;
            it.error = Some(err.clone());
        }
        self.recompute_bytes_done();
        if consecutive >= MAX_CONSECUTIVE_ERRORS {
            self.state = CipherJobState::Error;
            self.current_item = None;
            self.message = Some(format!(
                "Stopped after {consecutive} consecutive errors (last: {err}). Check connection and click Resume."
            ));
        }
    }

    fn recompute_bytes_done(&mut self) {
        self.bytes_done = self
            .items
            .iter()
            .filter(|i| i.state == CipherItemState::Done)
            .map(|i| i.bytes)
            .sum();
    }

    pub fn summary(&self) -> (usize, usize, usize) {
        let mut done = 0;
        let mut err = 0;
        let mut pending = 0;
        for it in &self.items {
            match it.state {
                CipherItemState::Done => done += 1,
                CipherItemState::Error => err += 1,
                CipherItemState::Pending => pending += 1,
            }
        }
        (done, err, pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cipher_job_pause_resume_error_limit_and_persist() {
        let tmp = tempfile::tempdir().unwrap();
        let items = vec![
            CipherJobItem {
                drive_id: "tg-1".into(),
                file_id: "f1".into(),
                name: "a.pdf".into(),
                bytes: 100,
                msg_ids: vec![1],
                new_file_id: None,
                target_key_id: Some("k2".into()),
                state: CipherItemState::Pending,
                error: None,
            },
            CipherJobItem {
                drive_id: "tg-1".into(),
                file_id: "f2".into(),
                name: "b.pdf".into(),
                bytes: 200,
                msg_ids: vec![2],
                new_file_id: None,
                target_key_id: Some("k2".into()),
                state: CipherItemState::Pending,
                error: None,
            },
        ];
        let mut job = CipherJob::new(
            CipherJobKind::Rotate,
            Some("tg-1".into()),
            Some("k2".into()),
            items,
        );
        job.mark_item_done(0);
        assert_eq!(job.bytes_done, 100);
        job.pause();
        job.save(tmp.path()).unwrap();

        let mut loaded = CipherJob::load(tmp.path()).unwrap();
        assert_eq!(loaded.state, CipherJobState::Paused);
        loaded.resume();
        loaded.mark_item_error(1, "network".into(), MAX_CONSECUTIVE_ERRORS);
        assert_eq!(loaded.state, CipherJobState::Error);
        loaded.resume();
        loaded.mark_item_done(1);
        assert_eq!(loaded.state, CipherJobState::Completed);
        assert_eq!(loaded.summary(), (2, 0, 0));
    }
}
