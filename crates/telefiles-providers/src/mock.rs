use crate::provider::{
    DriveDescriptor, ProgressFn, ProviderState, ProviderStatus, StorageProvider,
};
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use telefiles_core::crypto::{decrypt_all, encrypt_all, key_id};
use telefiles_core::error::{Result, TeleFilesError};
use telefiles_core::index::{
    DriveKind, FilePartRef, IndexNode, IndexStore, join_path, normalize_path,
};
use tokio::sync::watch;

/// Deterministic in-memory storage provider used exclusively by automated tests.
pub struct MockStorageProvider {
    pub descriptor: DriveDescriptor,
    blobs: Mutex<HashMap<String, Vec<u8>>>,
    encryption_key: Option<[u8; 32]>,
    next_msg_id: Mutex<i64>,
}

impl MockStorageProvider {
    pub fn new(id: &str, label: &str, kind: DriveKind, key: Option<[u8; 32]>) -> Self {
        Self {
            descriptor: DriveDescriptor {
                id: id.to_string(),
                kind,
                label: label.to_string(),
                subtitle: "Mock Test Provider".to_string(),
                encrypted_default: key.is_some(),
                connected: true,
                compatible_teledrive: kind == DriveKind::Telegram,
            },
            blobs: Mutex::new(HashMap::new()),
            encryption_key: key,
            next_msg_id: Mutex::new(1),
        }
    }

    pub fn raw_blob(&self, remote_path: &str) -> Option<Vec<u8>> {
        self.blobs
            .lock()
            .unwrap()
            .get(&normalize_path(remote_path))
            .cloned()
    }
}

#[async_trait]
impl StorageProvider for MockStorageProvider {
    fn descriptor(&self) -> DriveDescriptor {
        self.descriptor.clone()
    }

    fn status(&self) -> ProviderStatus {
        ProviderStatus {
            state: ProviderState::Connected,
            message: "Mock connected".into(),
            account_label: "test@example.invalid".into(),
            quota_used: Some(0),
            quota_total: Some(15 * 1024 * 1024 * 1024),
        }
    }

    async fn sync(&self, _index: &mut IndexStore, _full: bool) -> Result<usize> {
        Ok(0)
    }

    async fn mkdir(&self, path: &str, index: &mut IndexStore) -> Result<IndexNode> {
        let norm = normalize_path(path);
        index.mkdirp(&norm)?;
        Ok(index.get(&norm).unwrap().clone())
    }

    async fn upload_file(
        &self,
        local_path: &Path,
        remote_dir: &str,
        file_name: &str,
        encrypt: bool,
        index: &mut IndexStore,
        cancel: watch::Receiver<bool>,
        progress: ProgressFn,
    ) -> Result<IndexNode> {
        if *cancel.borrow() {
            return Err(TeleFilesError::Cancelled);
        }
        let plain = std::fs::read(local_path)
            .map_err(|e| TeleFilesError::io("reading mock upload file", e))?;
        let plain_len = plain.len() as u64;
        let stored = if encrypt {
            let k = self
                .encryption_key
                .ok_or_else(|| TeleFilesError::MissingKey("Mock encryption key missing".into()))?;
            encrypt_all(&k, &plain)?
        } else {
            plain
        };
        let full = join_path(remote_dir, file_name);
        let msg_id = {
            let mut n = self.next_msg_id.lock().unwrap();
            let id = *n;
            *n += 1;
            id
        };
        self.blobs
            .lock()
            .unwrap()
            .insert(full.clone(), stored.clone());
        let mut node = IndexNode::file(
            &self.descriptor.id,
            &full,
            plain_len,
            chrono::Utc::now().timestamp_millis(),
        );
        node.encrypted = encrypt;
        node.key_id = if encrypt {
            self.encryption_key.map(|k| key_id(&k))
        } else {
            None
        };
        node.parts.push(FilePartRef {
            msg_id,
            size: plain_len,
            offset: 0,
            stored_size: stored.len() as u64,
        });
        progress(plain_len, plain_len);
        index.upsert(node.clone());
        Ok(node)
    }

    async fn download_file(
        &self,
        node: &IndexNode,
        local_dest: &Path,
        cancel: watch::Receiver<bool>,
        progress: ProgressFn,
    ) -> Result<u64> {
        if *cancel.borrow() {
            return Err(TeleFilesError::Cancelled);
        }
        let stored = self
            .blobs
            .lock()
            .unwrap()
            .get(&normalize_path(&node.path))
            .cloned()
            .ok_or_else(|| TeleFilesError::NotFound(node.path.clone()))?;
        let plain = if node.encrypted {
            let k = self
                .encryption_key
                .ok_or_else(|| TeleFilesError::MissingKey("Mock key missing".into()))?;
            decrypt_all(&[k], &stored)?.0
        } else {
            stored
        };
        std::fs::write(local_dest, &plain)
            .map_err(|e| TeleFilesError::io("writing mock download", e))?;
        progress(plain.len() as u64, plain.len() as u64);
        Ok(plain.len() as u64)
    }

    async fn download_range(
        &self,
        node: &IndexNode,
        start: u64,
        end_inclusive: u64,
    ) -> Result<Vec<u8>> {
        let stored = self
            .blobs
            .lock()
            .unwrap()
            .get(&normalize_path(&node.path))
            .cloned()
            .ok_or_else(|| TeleFilesError::NotFound(node.path.clone()))?;
        let plain = if node.encrypted {
            let k = self
                .encryption_key
                .ok_or_else(|| TeleFilesError::MissingKey("Mock key missing".into()))?;
            decrypt_all(&[k], &stored)?.0
        } else {
            stored
        };
        let s = (start as usize).min(plain.len());
        let e = ((end_inclusive + 1) as usize).min(plain.len());
        Ok(plain[s..e].to_vec())
    }

    async fn rename_or_move(&self, from: &str, to: &str, index: &mut IndexStore) -> Result<()> {
        let f_norm = normalize_path(from);
        let t_norm = normalize_path(to);
        if let Some(blob) = self.blobs.lock().unwrap().remove(&f_norm) {
            self.blobs.lock().unwrap().insert(t_norm.clone(), blob);
        }
        index.rename_or_move(&f_norm, &t_norm, false)
    }

    async fn move_to_trash(&self, path: &str, index: &mut IndexStore) -> Result<()> {
        let n = index
            .get_mut(path)
            .ok_or_else(|| TeleFilesError::NotFound(path.to_string()))?;
        n.trashed_at_ms = Some(chrono::Utc::now().timestamp_millis());
        Ok(())
    }

    async fn restore_from_trash(&self, path: &str, index: &mut IndexStore) -> Result<()> {
        let n = index
            .get_mut(path)
            .ok_or_else(|| TeleFilesError::NotFound(path.to_string()))?;
        n.trashed_at_ms = None;
        Ok(())
    }

    async fn delete_permanent(&self, path: &str, index: &mut IndexStore) -> Result<()> {
        self.blobs.lock().unwrap().remove(&normalize_path(path));
        index.remove(path)?;
        Ok(())
    }

    async fn set_favorite(&self, path: &str, favorite: bool, index: &mut IndexStore) -> Result<()> {
        let n = index
            .get_mut(path)
            .ok_or_else(|| TeleFilesError::NotFound(path.to_string()))?;
        n.favorite = favorite;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use telefiles_core::crypto::generate_key;

    #[tokio::test]
    async fn encrypted_upload_range_download_trash_and_restore() {
        let key = *generate_key();
        let prov = MockStorageProvider::new("tg-1", "Test Drive", DriveKind::Telegram, Some(key));
        let mut idx = IndexStore::new("tg-1");
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("secret.txt");
        let dst = tmp.path().join("out.txt");
        std::fs::write(&src, b"Hello encrypted TeleFiles world!").unwrap();

        let (_tx, rx) = watch::channel(false);
        let prog = Arc::new(|_d, _t| {});
        let node = prov
            .upload_file(
                &src,
                "/Docs",
                "secret.txt",
                true,
                &mut idx,
                rx.clone(),
                prog.clone(),
            )
            .await
            .unwrap();
        assert!(node.encrypted);
        let raw = prov.raw_blob("/Docs/secret.txt").unwrap();
        assert!(raw.starts_with(b"TDE1"));

        let slice = prov.download_range(&node, 6, 14).await.unwrap();
        assert_eq!(slice, b"encrypted");

        prov.download_file(&node, &dst, rx, prog).await.unwrap();
        assert_eq!(
            std::fs::read(&dst).unwrap(),
            b"Hello encrypted TeleFiles world!"
        );

        prov.move_to_trash("/Docs/secret.txt", &mut idx)
            .await
            .unwrap();
        assert_eq!(idx.list("/Docs").len(), 0);
        assert_eq!(idx.list_trashed().len(), 1);
        prov.restore_from_trash("/Docs/secret.txt", &mut idx)
            .await
            .unwrap();
        assert_eq!(idx.list("/Docs").len(), 1);
    }
}
