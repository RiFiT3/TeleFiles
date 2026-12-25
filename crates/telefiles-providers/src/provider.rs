use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use telefiles_core::error::Result;
use telefiles_core::index::{DriveKind, IndexNode, IndexStore};
use tokio::sync::watch;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveDescriptor {
    pub id: String,
    pub kind: DriveKind,
    pub label: String,
    pub subtitle: String,
    pub encrypted_default: bool,
    pub connected: bool,
    pub compatible_teledrive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderState {
    Disconnected,
    Connecting,
    Connected,
    AuthRejected,
    Paused,
    Offline,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderStatus {
    pub state: ProviderState,
    pub message: String,
    pub account_label: String,
    pub quota_used: Option<u64>,
    pub quota_total: Option<u64>,
}

impl ProviderStatus {
    pub fn disconnected(message: impl Into<String>) -> Self {
        Self {
            state: ProviderState::Disconnected,
            message: message.into(),
            account_label: String::new(),
            quota_used: None,
            quota_total: None,
        }
    }
}

pub type ProgressFn = Arc<dyn Fn(u64, u64) + Send + Sync>;

#[async_trait]
pub trait StorageProvider: Send + Sync {
    fn descriptor(&self) -> DriveDescriptor;
    fn status(&self) -> ProviderStatus;

    /// Synchronizes remote state (incremental when cursor exists) into `index`.
    async fn sync(&self, index: &mut IndexStore, full: bool) -> Result<usize>;

    /// Creates a remote directory at normalized virtual path `path`.
    async fn mkdir(&self, path: &str, index: &mut IndexStore) -> Result<IndexNode>;

    /// Streams a local file to `remote_dir/name` with bounded buffers, progress, and cancellation.
    #[allow(clippy::too_many_arguments)]
    async fn upload_file(
        &self,
        local_path: &Path,
        remote_dir: &str,
        file_name: &str,
        encrypt: bool,
        index: &mut IndexStore,
        cancel: watch::Receiver<bool>,
        progress: ProgressFn,
    ) -> Result<IndexNode>;

    /// Downloads a remote file (or decrypts TDE1 stream) to `local_dest`.
    async fn download_file(
        &self,
        node: &IndexNode,
        local_dest: &Path,
        cancel: watch::Receiver<bool>,
        progress: ProgressFn,
    ) -> Result<u64>;

    /// Downloads a byte range `[start, end_inclusive]` for previews or streaming.
    async fn download_range(
        &self,
        node: &IndexNode,
        start: u64,
        end_inclusive: u64,
    ) -> Result<Vec<u8>>;

    /// Renames or moves a file/folder inside the same drive.
    async fn rename_or_move(&self, from: &str, to: &str, index: &mut IndexStore) -> Result<()>;

    /// Moves a file or folder into the drive's Recycle Bin / Trash.
    async fn move_to_trash(&self, path: &str, index: &mut IndexStore) -> Result<()>;

    /// Restores a trashed file or folder.
    async fn restore_from_trash(&self, path: &str, index: &mut IndexStore) -> Result<()>;

    /// Permanently deletes a trashed item.
    async fn delete_permanent(&self, path: &str, index: &mut IndexStore) -> Result<()>;

    /// Toggles favorite/starred status (synced in native TeleDrive `fv` or Drive `starred`).
    async fn set_favorite(&self, path: &str, favorite: bool, index: &mut IndexStore) -> Result<()>;
}
