use crate::provider::{
    DriveDescriptor, ProgressFn, ProviderState, ProviderStatus, StorageProvider,
};
use async_trait::async_trait;
use grammers_client::client::{ClientConfiguration, LoginToken, PasswordToken};
use grammers_client::media::Media;
use grammers_client::message::InputMessage;
use grammers_client::{Client, SignInError};
use grammers_mtsender::{ConnectionParams, InvocationError, SenderPool};
use grammers_session::types::{
    ChannelState, DcOption, PeerAuth, PeerId, PeerInfo, PeerRef, UpdateState, UpdatesState,
};
use grammers_session::{BoxFuture, Session, SessionData};
use grammers_tl_types as tl;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telefiles_core::config::atomic_write;
use telefiles_core::crypto::{
    EncryptionKeyring, decrypt_all, decrypt_caption_with_keys, decrypt_range_from_chunks,
    encrypt_caption, encrypt_reader_to_writer, encrypted_caption_prefix, key_id, open_folders_json,
    parse_tde_header, plain_size, seal_folders_json, stored_range_for_plain,
};
use telefiles_core::error::{AuthRejectReason, Result, TeleFilesError};
use telefiles_core::i18n::Language;
use telefiles_core::index::{
    DriveKind, FilePartRef, IndexNode, IndexStore, NodeKind, base_of, join_path, normalize_path,
    parent_of,
};
use telefiles_core::keyring_store::{SecretStore, slots};
use telefiles_core::proxy::{ProxyKind, ProxyServer};
use telefiles_core::rate_limit::{RateConfig, RateLimiter};
use telefiles_core::teledrive::{
    CHANNEL_STORAGE_MARKER, FOLDERS_JSON_FILE, FOLDERS_MARKER, FileManifest, FolderEntry,
    FolderTombstone, RemoteFolderState, build_folder_map, display_name_from_channel_title,
    format_channel_title, is_protected_internal, is_teledrive_channel_title, merge_folder_states,
    mime_for_name, relative_folder_path, split_plan,
};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex as AsyncMutex, watch};

/// Lightweight pure-Rust JSON session implementing `grammers_session::Session`
/// (avoids pulling in `libsql`/C build dependencies).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PersistedSessionData {
    home_dc: i32,
    dc_options: Vec<DcOption>,
    peer_infos: Vec<PeerInfo>,
    updates_state: UpdatesState,
}

impl From<&SessionData> for PersistedSessionData {
    fn from(d: &SessionData) -> Self {
        Self {
            home_dc: d.home_dc,
            dc_options: d.dc_options.values().cloned().collect(),
            peer_infos: d.peer_infos.values().cloned().collect(),
            updates_state: d.updates_state.clone(),
        }
    }
}

impl PersistedSessionData {
    fn into_session_data(self) -> SessionData {
        let mut s = SessionData::default();
        if self.home_dc != 0 {
            s.home_dc = self.home_dc;
        }
        for dc in self.dc_options {
            s.dc_options.insert(dc.id, dc);
        }
        for p in self.peer_infos {
            s.peer_infos.insert(p.id(), p);
        }
        s.updates_state = self.updates_state;
        s
    }
}

pub struct JsonSession {
    file: PathBuf,
    data: Mutex<SessionData>,
}

#[derive(Debug, thiserror::Error)]
#[error("session storage error: {0}")]
pub struct JsonSessionError(String);

impl JsonSession {
    pub fn load_or_new(file: PathBuf) -> Self {
        let data = std::fs::read_to_string(&file)
            .ok()
            .and_then(|s| serde_json::from_str::<PersistedSessionData>(&s).ok())
            .map(PersistedSessionData::into_session_data)
            .unwrap_or_default();
        Self {
            file,
            data: Mutex::new(data),
        }
    }

    pub fn save(&self) -> Result<()> {
        let snap = {
            let guard = self
                .data
                .lock()
                .map_err(|_| TeleFilesError::Other("Session lock poisoned".into()))?;
            PersistedSessionData::from(&*guard)
        };
        let bytes = serde_json::to_vec(&snap)
            .map_err(|e| TeleFilesError::json("serializing telegram session", e))?;
        atomic_write(&self.file, &bytes, true)
    }
}

impl Session for JsonSession {
    type Error = JsonSessionError;

    fn home_dc_id(&self) -> std::result::Result<i32, Self::Error> {
        Ok(self
            .data
            .lock()
            .map_err(|_| JsonSessionError("poisoned".into()))?
            .home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, std::result::Result<(), Self::Error>> {
        Box::pin(async move {
            self.data
                .lock()
                .map_err(|_| JsonSessionError("poisoned".into()))?
                .home_dc = dc_id;
            let _ = self.save();
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> std::result::Result<Option<DcOption>, Self::Error> {
        Ok(self
            .data
            .lock()
            .map_err(|_| JsonSessionError("poisoned".into()))?
            .dc_options
            .get(&dc_id)
            .cloned())
    }

    fn set_dc_option(
        &self,
        dc_option: &DcOption,
    ) -> BoxFuture<'_, std::result::Result<(), Self::Error>> {
        let dc = dc_option.clone();
        Box::pin(async move {
            self.data
                .lock()
                .map_err(|_| JsonSessionError("poisoned".into()))?
                .dc_options
                .insert(dc.id, dc);
            let _ = self.save();
            Ok(())
        })
    }

    fn peer(
        &self,
        peer: PeerId,
    ) -> BoxFuture<'_, std::result::Result<Option<PeerInfo>, Self::Error>> {
        Box::pin(async move {
            Ok(self
                .data
                .lock()
                .map_err(|_| JsonSessionError("poisoned".into()))?
                .peer_infos
                .get(&peer)
                .cloned())
        })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, std::result::Result<(), Self::Error>> {
        Box::pin(async move {
            self.data
                .lock()
                .map_err(|_| JsonSessionError("poisoned".into()))?
                .peer_infos
                .insert(peer.id(), peer);
            let _ = self.save();
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, std::result::Result<UpdatesState, Self::Error>> {
        Box::pin(async move {
            Ok(self
                .data
                .lock()
                .map_err(|_| JsonSessionError("poisoned".into()))?
                .updates_state
                .clone())
        })
    }

    fn set_update_state(
        &self,
        update: UpdateState,
    ) -> BoxFuture<'_, std::result::Result<(), Self::Error>> {
        Box::pin(async move {
            let mut guard = self
                .data
                .lock()
                .map_err(|_| JsonSessionError("poisoned".into()))?;
            match update {
                UpdateState::All(all) => guard.updates_state = all,
                UpdateState::Primary { pts, date, seq } => {
                    guard.updates_state.pts = pts;
                    guard.updates_state.date = date;
                    guard.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => {
                    guard.updates_state.qts = qts;
                }
                UpdateState::Channel { id, pts } => {
                    if let Some(c) = guard.updates_state.channels.iter_mut().find(|c| c.id == id) {
                        c.pts = pts;
                    } else {
                        guard.updates_state.channels.push(ChannelState { id, pts });
                    }
                }
            }
            drop(guard);
            let _ = self.save();
            Ok(())
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramChannelInfo {
    pub id: i64,
    pub access_hash: i64,
    pub title: String,
    pub display_name: String,
    pub compatible_teledrive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChannelSyncMeta {
    pub channel_id: i64,
    pub access_hash: i64,
    pub title: String,
    pub last_msg_id: i32,
    pub folder_msg_ids: Vec<i32>,
    pub folder_state: RemoteFolderState,
    pub keybackup_msg_id: Option<i32>,
    pub drivekey_msg_id: Option<i32>,
}

/// Shared native Rust Telegram MTProto session manager.
pub struct TelegramClientManager {
    data_dir: PathBuf,
    secrets: Arc<SecretStore>,
    session: Arc<JsonSession>,
    client: AsyncMutex<Option<Client>>,
    runner_abort: Mutex<Option<tokio::task::JoinHandle<()>>>,
    proxy_bridge: Mutex<Option<crate::proxy_bridge::LocalSocksBridge>>,
    rate_limiter: Arc<RateLimiter>,
    login_token: AsyncMutex<Option<LoginToken>>,
    pending_2fa: AsyncMutex<Option<PasswordToken>>,
}

impl TelegramClientManager {
    pub fn new(data_dir: &Path, secrets: Arc<SecretStore>, rate_cfg: RateConfig) -> Self {
        let session_path = data_dir.join("telegram.session.json");
        Self {
            data_dir: data_dir.to_path_buf(),
            secrets,
            session: Arc::new(JsonSession::load_or_new(session_path)),
            client: AsyncMutex::new(None),
            runner_abort: Mutex::new(None),
            proxy_bridge: Mutex::new(None),
            rate_limiter: Arc::new(RateLimiter::new(rate_cfg)),
            login_token: AsyncMutex::new(None),
            pending_2fa: AsyncMutex::new(None),
        }
    }

    pub fn has_saved_session(&self) -> bool {
        self.data_dir.join("telegram.session.json").exists()
    }

    pub fn save_api_credentials(&self, api_id: i32, api_hash: &str) -> Result<()> {
        let hash = api_hash.trim();
        if api_id <= 0 || hash.len() < 16 {
            return Err(TeleFilesError::AuthRequired(
                "Enter a valid Telegram api_id and api_hash from https://my.telegram.org.".into(),
            ));
        }
        self.secrets.set(slots::TELEGRAM_API_HASH, hash)?;
        Ok(())
    }

    pub fn get_api_hash(&self) -> Option<String> {
        self.secrets.get(slots::TELEGRAM_API_HASH).ok().flatten()
    }

    pub async fn connect(&self, api_id: i32, proxy: Option<&ProxyServer>) -> Result<bool> {
        let mut params = ConnectionParams {
            device_model: "TeleFiles Desktop".to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            system_lang_code: "en".to_string(),
            lang_code: "en".to_string(),
            retry_policy: Box::new(grammers_mtsender::AutoSleep {
                tries: NonZeroU32::new(4).unwrap(),
                threshold: Duration::from_secs(60),
                io_errors_as_flood_of: Some(Duration::from_secs(10)),
            }),
            ..Default::default()
        };

        // Tear down any previous proxy bridge before starting a new one.
        if let Some(old_bridge) = self.proxy_bridge.lock().unwrap().take() {
            old_bridge.stop();
        }

        if let Some(px) = proxy {
            match px.kind {
                ProxyKind::Socks5 => {
                    let url = if !px.username.is_empty() || !px.password.is_empty() {
                        format!(
                            "socks5://{}:{}@{}:{}",
                            px.username, px.password, px.host, px.port
                        )
                    } else {
                        format!("socks5://{}:{}", px.host, px.port)
                    };
                    params.proxy_url = Some(url);
                }
                ProxyKind::Http => {
                    let bridge =
                        crate::proxy_bridge::LocalSocksBridge::start(px.clone(), HashMap::new())
                            .await?;
                    params.proxy_url = Some(bridge.socks5_url());
                    *self.proxy_bridge.lock().unwrap() = Some(bridge);
                }
                ProxyKind::Mtproto => {
                    let mut dc_map = HashMap::new();
                    if let Ok(guard) = self.session.data.lock() {
                        for dc in guard.dc_options.values() {
                            dc_map.insert(dc.ipv4.ip().to_string(), dc.id as i16);
                            dc_map.insert(dc.ipv6.ip().to_string(), dc.id as i16);
                        }
                    }
                    let bridge =
                        crate::proxy_bridge::LocalSocksBridge::start(px.clone(), dc_map).await?;
                    params.proxy_url = Some(bridge.socks5_url());
                    params.transport =
                        Box::new(|| Box::new(grammers_mtproto::transport::Abridged::new()));
                    *self.proxy_bridge.lock().unwrap() = Some(bridge);
                }
            }
        }

        let pool = SenderPool::with_configuration(Arc::clone(&self.session), api_id, params);
        let client = Client::with_configuration(pool.handle, ClientConfiguration::default());
        let handle = tokio::spawn(async move {
            let _ = pool.runner.run().await;
        });
        if let Some(old) = self.runner_abort.lock().unwrap().replace(handle) {
            old.abort();
        }
        let authorized = client.is_authorized().await.map_err(map_invocation_err)?;
        *self.client.lock().await = Some(client);
        Ok(authorized)
    }

    pub async fn client(&self) -> Result<Client> {
        self.client
            .lock()
            .await
            .clone()
            .ok_or_else(|| TeleFilesError::AuthRequired("Telegram is not connected.".into()))
    }

    pub async fn request_phone_code(&self, phone: &str, api_hash: &str) -> Result<()> {
        let client = self.client().await?;
        let token = client
            .request_login_code(phone.trim(), api_hash.trim())
            .await
            .map_err(map_invocation_err)?;
        *self.login_token.lock().await = Some(token);
        Ok(())
    }

    /// Completes phone login; returns `Ok(true)` if signed in, `Ok(false)` if 2FA password is needed.
    pub async fn submit_login_code(&self, code: &str) -> Result<bool> {
        let client = self.client().await?;
        let token =
            self.login_token.lock().await.take().ok_or_else(|| {
                TeleFilesError::AuthRequired("Request a login code first.".into())
            })?;
        match client.sign_in(&token, code.trim()).await {
            Ok(_) => {
                let _ = self.session.save();
                Ok(true)
            }
            Err(SignInError::PasswordRequired(pw_tok)) => {
                *self.pending_2fa.lock().await = Some(pw_tok);
                Ok(false)
            }
            Err(SignInError::InvalidCode) => Err(TeleFilesError::AuthRejected {
                reason: AuthRejectReason::InvalidCredentials,
                detail: "Invalid Telegram verification code.".into(),
            }),
            Err(e) => Err(TeleFilesError::AuthRejected {
                reason: AuthRejectReason::InvalidCredentials,
                detail: e.to_string(),
            }),
        }
    }

    pub async fn submit_2fa_password(&self, password: &str) -> Result<()> {
        let client = self.client().await?;
        let pw_tok = self
            .pending_2fa
            .lock()
            .await
            .take()
            .ok_or_else(|| TeleFilesError::AuthRequired("No 2FA prompt active.".into()))?;
        client
            .check_password(pw_tok, password.as_bytes())
            .await
            .map_err(|e| TeleFilesError::AuthRejected {
                reason: AuthRejectReason::InvalidCredentials,
                detail: format!("2FA check failed: {e}"),
            })?;
        let _ = self.session.save();
        Ok(())
    }

    /// Exports a `tg://login?token=...` URL for QR code login.
    pub async fn export_qr_login_url(&self, api_id: i32, api_hash: &str) -> Result<String> {
        let client = self.client().await?;
        let res = client
            .invoke(&tl::functions::auth::ExportLoginToken {
                api_id,
                api_hash: api_hash.to_string(),
                except_ids: Vec::new(),
            })
            .await
            .map_err(map_invocation_err)?;
        match res {
            tl::enums::auth::LoginToken::Token(tok) => {
                use base64::Engine;
                let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(tok.token);
                Ok(format!("tg://login?token={encoded}"))
            }
            tl::enums::auth::LoginToken::Success(_) => Ok("SUCCESS".to_string()),
            tl::enums::auth::LoginToken::MigrateTo(_) => Err(TeleFilesError::Network(
                "Telegram requested DC migration for QR login; retry once.".into(),
            )),
        }
    }

    pub async fn list_drive_channels(&self) -> Result<Vec<TelegramChannelInfo>> {
        let client = self.client().await?;
        let mut dialogs = client.iter_dialogs();
        let mut out = Vec::new();
        while let Some(dialog) = dialogs.next().await.map_err(map_invocation_err)? {
            let peer = dialog.peer();
            if let grammers_client::peer::Peer::Channel(ch) = peer {
                let raw = &ch.raw;
                if !raw.broadcast || !raw.creator || raw.left || raw.username.is_some() {
                    continue;
                }
                let compatible = is_teledrive_channel_title(&raw.title);
                if compatible {
                    out.push(TelegramChannelInfo {
                        id: raw.id,
                        access_hash: raw.access_hash.unwrap_or(0),
                        title: raw.title.clone(),
                        display_name: display_name_from_channel_title(&raw.title),
                        compatible_teledrive: true,
                    });
                }
            }
        }
        Ok(out)
    }

    pub async fn create_drive_channel(
        &self,
        name: &str,
        lang: Language,
    ) -> Result<TelegramChannelInfo> {
        let client = self.client().await?;
        let title = format_channel_title(name, true, lang)?;
        let res = client
            .invoke(&tl::functions::channels::CreateChannel {
                broadcast: true,
                megagroup: false,
                for_import: false,
                forum: false,
                title: title.clone(),
                about: CHANNEL_STORAGE_MARKER.to_string(),
                geo_point: None,
                address: None,
                ttl_period: None,
            })
            .await
            .map_err(map_invocation_err)?;
        let chats = match res {
            tl::enums::Updates::Updates(u) => u.chats,
            tl::enums::Updates::Combined(u) => u.chats,
            _ => Vec::new(),
        };
        for c in chats {
            if let tl::enums::Chat::Channel(ch) = c {
                return Ok(TelegramChannelInfo {
                    id: ch.id,
                    access_hash: ch.access_hash.unwrap_or(0),
                    title: ch.title.clone(),
                    display_name: display_name_from_channel_title(&ch.title),
                    compatible_teledrive: true,
                });
            }
        }
        Err(TeleFilesError::Other(
            "Telegram did not return the created channel.".into(),
        ))
    }

    pub fn shutdown(&self) {
        let _ = self.session.save();
        if let Some(handle) = self.runner_abort.lock().unwrap().take() {
            handle.abort();
        }
        if let Some(bridge) = self.proxy_bridge.lock().unwrap().take() {
            bridge.stop();
        }
    }
}

impl Drop for TelegramClientManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn map_invocation_err(err: InvocationError) -> TeleFilesError {
    let msg = err.to_string();
    if let InvocationError::Rpc(ref rpc) = err {
        if rpc.name == "FLOOD_WAIT" || rpc.name == "FLOOD_PREMIUM_WAIT" {
            return TeleFilesError::RateLimited {
                seconds: rpc.value.unwrap_or(30) as u64,
            };
        }
        if rpc.name == "AUTH_KEY_UNREGISTERED" || rpc.name == "SESSION_REVOKED" {
            return TeleFilesError::AuthRejected {
                reason: AuthRejectReason::SessionRevoked,
                detail: msg,
            };
        }
    }
    TeleFilesError::Network(msg)
}

/// Real TeleDrive-compatible Telegram channel storage provider backed by `grammers-client`.
pub struct TelegramDriveProvider {
    pub channel: TelegramChannelInfo,
    pub drive_id: String,
    manager: Arc<TelegramClientManager>,
    data_dir: PathBuf,
    keyring: Arc<Mutex<EncryptionKeyring>>,
    sync_meta: Mutex<ChannelSyncMeta>,
}

impl TelegramDriveProvider {
    pub fn new(
        channel: TelegramChannelInfo,
        manager: Arc<TelegramClientManager>,
        data_dir: &Path,
        keyring: Arc<Mutex<EncryptionKeyring>>,
    ) -> Self {
        let drive_id = format!("tg-{}", channel.id);
        let meta_path = data_dir.join(format!("teledrive-meta-{}.json", channel.id));
        let mut meta: ChannelSyncMeta = std::fs::read_to_string(&meta_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        meta.channel_id = channel.id;
        meta.access_hash = channel.access_hash;
        meta.title = channel.title.clone();
        Self {
            channel,
            drive_id,
            manager,
            data_dir: data_dir.to_path_buf(),
            keyring,
            sync_meta: Mutex::new(meta),
        }
    }

    fn peer_ref(&self) -> PeerRef {
        PeerRef {
            id: PeerId::channel(self.channel.id).expect("Telegram channel id must be valid"),
            auth: PeerAuth::from_hash(self.channel.access_hash),
        }
    }

    fn save_meta(&self, meta: &ChannelSyncMeta) {
        let path = self
            .data_dir
            .join(format!("teledrive-meta-{}.json", self.channel.id));
        if let Ok(bytes) = serde_json::to_vec(meta) {
            let _ = atomic_write(&path, &bytes, false);
        }
    }

    async fn publish_folder_state(&self, state: &RemoteFolderState) -> Result<()> {
        let client = self.manager.client().await?;
        let json = serde_json::to_vec(state)
            .map_err(|e| TeleFilesError::json("encoding folder state", e))?;
        let enc_opt = {
            let kr = self.keyring.lock().unwrap();
            if kr.encrypt_uploads_enabled(&self.drive_id) {
                kr.effective_key(&self.drive_id)
            } else {
                None
            }
        };
        let payload = if let Some(key) = enc_opt {
            seal_folders_json(&key, &json)?
        } else {
            json
        };
        let mut cursor = std::io::Cursor::new(payload);
        let len = cursor.get_ref().len();
        self.manager.rate_limiter.acquire(1.0).await;
        let uploaded = client
            .upload_stream(&mut cursor, len, FOLDERS_JSON_FILE.to_string())
            .await
            .map_err(|e| TeleFilesError::Network(format!("Uploading folders.json failed: {e}")))?;
        let msg = client
            .send_message(
                self.peer_ref(),
                InputMessage::new().text(FOLDERS_MARKER).document(uploaded),
            )
            .await
            .map_err(map_invocation_err)?;

        let old_ids = {
            let mut meta = self.sync_meta.lock().unwrap();
            let prev = std::mem::take(&mut meta.folder_msg_ids);
            meta.folder_msg_ids.push(msg.id());
            meta.folder_state = state.clone();
            self.save_meta(&meta);
            prev
        };
        if !old_ids.is_empty() {
            let _ = client.delete_messages(self.peer_ref(), &old_ids).await;
        }
        Ok(())
    }

    fn apply_folder_nodes(&self, index: &mut IndexStore) {
        let state = self.sync_meta.lock().unwrap().folder_state.clone();
        let fmap = build_folder_map(&state);
        for folder in fmap.active {
            let mut node = IndexNode::dir(&self.drive_id, &folder.path, folder.mtime_ms);
            node.folder_id = Some(folder.id);
            node.favorite = folder.favorite;
            index.upsert(node);
        }
    }
}

#[async_trait]
impl StorageProvider for TelegramDriveProvider {
    fn descriptor(&self) -> DriveDescriptor {
        let encrypted_default = self
            .keyring
            .lock()
            .unwrap()
            .encrypt_uploads_enabled(&self.drive_id);
        DriveDescriptor {
            id: self.drive_id.clone(),
            kind: DriveKind::Telegram,
            label: self.channel.display_name.clone(),
            subtitle: format!("Telegram channel #{}", self.channel.id),
            encrypted_default,
            connected: self.manager.has_saved_session(),
            compatible_teledrive: self.channel.compatible_teledrive,
        }
    }

    fn status(&self) -> ProviderStatus {
        let connected = self.manager.has_saved_session();
        ProviderStatus {
            state: if connected {
                ProviderState::Connected
            } else {
                ProviderState::Disconnected
            },
            message: if connected {
                "Telegram session ready".into()
            } else {
                "Sign in to Telegram in Settings -> Accounts".into()
            },
            account_label: self.channel.display_name.clone(),
            quota_used: None,
            quota_total: None,
        }
    }

    async fn sync(&self, index: &mut IndexStore, full: bool) -> Result<usize> {
        let client = self.manager.client().await?;
        let min_id = {
            let meta = self.sync_meta.lock().unwrap();
            if full { 0 } else { meta.last_msg_id }
        };
        if full {
            index.reset();
        }
        let mut iter = client.iter_messages(self.peer_ref()).limit(500);
        let mut max_id = min_id;
        let mut count = 0usize;
        let mut multi_parts: HashMap<String, (FileManifest, Option<String>, Vec<FilePartRef>)> =
            HashMap::new();
        let keys = self.keyring.lock().unwrap().all_keys();

        while let Some(msg) = iter.next().await.map_err(map_invocation_err)? {
            if msg.id() <= min_id && min_id > 0 {
                break;
            }
            if msg.id() > max_id {
                max_id = msg.id();
            }
            let Some(Media::Document(doc)) = msg.media() else {
                continue;
            };
            let fname = doc.name().unwrap_or("").to_string();
            let caption = msg.text().to_string();
            let doc_size = doc.size().unwrap_or(0) as u64;

            if fname.eq_ignore_ascii_case(FOLDERS_JSON_FILE) || caption.starts_with(FOLDERS_MARKER)
            {
                let mut dl = client.iter_download(&doc);
                let mut raw = Vec::new();
                while let Some(chunk) = dl.next().await.map_err(map_invocation_err)? {
                    raw.extend_from_slice(&chunk);
                }
                if let Ok(plain) = open_folders_json(&keys, &raw)
                    && let Ok(remote_state) = serde_json::from_slice::<RemoteFolderState>(&plain)
                {
                    let mut meta = self.sync_meta.lock().unwrap();
                    meta.folder_state = merge_folder_states(&remote_state, &meta.folder_state);
                    if !meta.folder_msg_ids.contains(&msg.id()) {
                        meta.folder_msg_ids.push(msg.id());
                    }
                    self.save_meta(&meta);
                }
                continue;
            }

            if is_protected_internal(&fname, &caption) {
                continue;
            }

            let parsed_manifest = if encrypted_caption_prefix(&caption).is_some() {
                decrypt_caption_with_keys(&keys, &caption).and_then(|(json, k)| {
                    FileManifest::decode_json(&json)
                        .ok()
                        .map(|mf| (mf, Some(key_id(&k))))
                })
            } else {
                FileManifest::decode_caption(&caption).map(|mf| (mf, None))
            };

            if let Some((mf, kid)) = parsed_manifest {
                let pt = FilePartRef {
                    msg_id: msg.id() as i64,
                    size: mf.ps.unwrap_or(mf.s),
                    offset: mf.po.unwrap_or(0),
                    stored_size: doc_size,
                };
                let entry = multi_parts
                    .entry(mf.id.clone())
                    .or_insert_with(|| (mf.clone(), kid, Vec::new()));
                entry.2.push(pt);
                count += 1;
            } else if !fname.is_empty() && !fname.ends_with(".part") {
                let full_path = join_path("/", &fname);
                let mut node = IndexNode::file(
                    &self.drive_id,
                    &full_path,
                    doc_size,
                    msg.date().as_millisecond(),
                );
                node.parts.push(FilePartRef {
                    msg_id: msg.id() as i64,
                    size: doc_size,
                    offset: 0,
                    stored_size: doc_size,
                });
                index.upsert(node);
                count += 1;
            }
        }

        self.apply_folder_nodes(index);
        let fmap = build_folder_map(&self.sync_meta.lock().unwrap().folder_state);
        for (_id, (mf, kid, mut parts)) in multi_parts {
            parts.sort_by_key(|p| p.offset);
            let folder_path = mf
                .fid
                .as_deref()
                .and_then(|fid| fmap.id_to_path.get(fid).map(String::as_str))
                .unwrap_or(if mf.p.is_empty() { "/" } else { &mf.p });
            let full_path = join_path(folder_path, &mf.n);
            let mut node = IndexNode::file(&self.drive_id, &full_path, mf.s, mf.mt);
            node.ctime_ms = mf.ct;
            node.mime = if mf.m.is_empty() {
                mime_for_name(&mf.n).to_string()
            } else {
                mf.m
            };
            node.favorite = mf.fv;
            node.trashed_at_ms = mf.tr;
            node.encrypted = mf.e || kid.is_some();
            node.key_id = kid;
            node.folder_id = mf.fid;
            node.remote_id = Some(mf.id);
            node.parts = parts;
            index.upsert(node);
        }

        {
            let mut meta = self.sync_meta.lock().unwrap();
            meta.last_msg_id = max_id;
            self.save_meta(&meta);
        }
        Ok(count)
    }

    async fn mkdir(&self, path: &str, index: &mut IndexStore) -> Result<IndexNode> {
        let norm = normalize_path(path);
        let parent_path = parent_of(&norm);
        let name = base_of(&norm);
        let now = chrono::Utc::now().timestamp_millis();
        let folder_id = uuid::Uuid::new_v4().to_string();
        let mut state = self.sync_meta.lock().unwrap().folder_state.clone();
        let parent_id = if parent_path == "/" {
            None
        } else {
            let fmap = build_folder_map(&state);
            fmap.path_to_id
                .get(&parent_path.to_ascii_lowercase())
                .cloned()
        };
        state.f.push(FolderEntry {
            id: folder_id.clone(),
            n: name,
            p: parent_id,
            hd: None,
            ar: None,
            fv: None,
            tr: None,
            pt: None,
            ct: now,
            mt: now,
            ca: now,
            extra: Default::default(),
        });
        self.publish_folder_state(&state).await?;
        let mut node = IndexNode::dir(&self.drive_id, &norm, now);
        node.folder_id = Some(folder_id);
        index.upsert(node.clone());
        Ok(node)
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
        let client = self.manager.client().await?;
        let meta = tokio::fs::metadata(local_path)
            .await
            .map_err(|e| TeleFilesError::io("stat upload file", e))?;
        let total_size = meta.len();
        let parts_plan = split_plan(total_size);
        let file_id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        let rel_dir = relative_folder_path(remote_dir);
        let folder_id = {
            let state = self.sync_meta.lock().unwrap().folder_state.clone();
            let fmap = build_folder_map(&state);
            fmap.path_to_id
                .get(&normalize_path(remote_dir).to_ascii_lowercase())
                .cloned()
        };
        let enc_key_and_prefix = if encrypt {
            let kr = self.keyring.lock().unwrap();
            let k = kr.effective_key(&self.drive_id).ok_or_else(|| {
                TeleFilesError::MissingKey(
                    "Create or restore an encryption key before uploading encrypted files.".into(),
                )
            })?;
            Some((k, kr.caption_prefix_for(&self.drive_id)))
        } else {
            None
        };

        let mut uploaded_parts = Vec::new();
        let mut uploaded_total = 0u64;
        for (pi, (offset, len)) in parts_plan.iter().enumerate() {
            if *cancel.borrow() {
                return Err(TeleFilesError::Cancelled);
            }
            let part_name = if parts_plan.len() > 1 {
                format!("{file_id}.{pi}.part")
            } else {
                file_name.to_string()
            };

            let (upload_path, cleanup_temp, stored_size) =
                if let Some((ref key, _)) = enc_key_and_prefix {
                    let tmp = self
                        .data_dir
                        .join("temp")
                        .join(format!("enc-{file_id}-{pi}.part"));
                    let _ = std::fs::create_dir_all(tmp.parent().unwrap());
                    let src_path = local_path.to_path_buf();
                    let tmp_clone = tmp.clone();
                    let key_copy = *key;
                    let off = *offset;
                    let plen = *len;
                    let written = tokio::task::spawn_blocking(move || -> Result<u64> {
                        use std::io::{Seek, SeekFrom};
                        let mut src = std::fs::File::open(&src_path)
                            .map_err(|e| TeleFilesError::io("opening upload source", e))?;
                        src.seek(SeekFrom::Start(off))
                            .map_err(|e| TeleFilesError::io("seeking upload part", e))?;
                        let mut dst = std::fs::File::create(&tmp_clone)
                            .map_err(|e| TeleFilesError::io("creating encrypted temp part", e))?;
                        encrypt_reader_to_writer(&key_copy, &mut src, &mut dst, plen)
                    })
                    .await
                    .map_err(|e| TeleFilesError::Other(e.to_string()))??;
                    (tmp, true, written)
                } else {
                    (local_path.to_path_buf(), false, *len)
                };

            self.manager.rate_limiter.acquire(1.0).await;
            let mut src_file = tokio::fs::File::open(&upload_path)
                .await
                .map_err(|e| TeleFilesError::io("opening part for upload", e))?;
            let uploaded = client
                .upload_stream(&mut src_file, stored_size as usize, part_name)
                .await;
            if cleanup_temp {
                let _ = tokio::fs::remove_file(&upload_path).await;
            }
            let uploaded = uploaded
                .map_err(|e| TeleFilesError::Network(format!("Telegram upload failed: {e}")))?;

            let mut mf = FileManifest::single(
                file_id.clone(),
                file_name.to_string(),
                &rel_dir,
                folder_id.clone(),
                total_size,
                now,
            );
            if parts_plan.len() > 1 {
                mf.v = 2;
                mf.pc = Some(parts_plan.len() as u32);
                mf.pi = Some(pi as u32);
                mf.po = Some(*offset);
                mf.ps = Some(*len);
            }
            let caption = if let Some((ref key, pfx)) = enc_key_and_prefix {
                mf.e = true;
                encrypt_caption(key, &mf.encode_json()?, pfx)?
            } else {
                mf.encode_caption()?
            };
            let msg = client
                .send_message(
                    self.peer_ref(),
                    InputMessage::new().text(&caption).document(uploaded),
                )
                .await
                .map_err(map_invocation_err)?;
            uploaded_parts.push(FilePartRef {
                msg_id: msg.id() as i64,
                size: *len,
                offset: *offset,
                stored_size,
            });
            uploaded_total += *len;
            progress(uploaded_total, total_size);
        }

        let full_path = join_path(remote_dir, file_name);
        let mut node = IndexNode::file(&self.drive_id, &full_path, total_size, now);
        node.encrypted = enc_key_and_prefix.is_some();
        node.key_id = enc_key_and_prefix.map(|(k, _)| key_id(&k));
        node.remote_id = Some(file_id);
        node.folder_id = folder_id;
        node.parts = uploaded_parts;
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
        let client = self.manager.client().await?;
        let tmp = local_dest.with_extension("part");
        let mut out = tokio::fs::File::create(&tmp)
            .await
            .map_err(|e| TeleFilesError::io("creating download destination", e))?;
        let mut total_written = 0u64;
        let keys = self
            .keyring
            .lock()
            .unwrap()
            .keys_for_kid(node.key_id.as_deref());

        for pt in &node.parts {
            let msgs = client
                .get_messages_by_id(self.peer_ref(), &[pt.msg_id as i32])
                .await
                .map_err(map_invocation_err)?;
            let Some(Some(msg)) = msgs.into_iter().next() else {
                return Err(TeleFilesError::NotFound(format!(
                    "Telegram message {} missing",
                    pt.msg_id
                )));
            };
            let Some(Media::Document(doc)) = msg.media() else {
                return Err(TeleFilesError::Format(
                    "Telegram message has no document media".into(),
                ));
            };
            let mut dl = client.iter_download(&doc);
            if node.encrypted {
                let mut enc_buf = Vec::with_capacity(doc.size().unwrap_or(0));
                while let Some(chunk) = dl.next().await.map_err(map_invocation_err)? {
                    if *cancel.borrow() {
                        drop(out);
                        let _ = tokio::fs::remove_file(&tmp).await;
                        return Err(TeleFilesError::Cancelled);
                    }
                    enc_buf.extend_from_slice(&chunk);
                }
                let (plain, _) = decrypt_all(&keys, &enc_buf)?;
                out.write_all(&plain)
                    .await
                    .map_err(|e| TeleFilesError::io("writing decrypted bytes", e))?;
                total_written += plain.len() as u64;
                progress(total_written, node.size.max(total_written));
            } else {
                while let Some(chunk) = dl.next().await.map_err(map_invocation_err)? {
                    if *cancel.borrow() {
                        drop(out);
                        let _ = tokio::fs::remove_file(&tmp).await;
                        return Err(TeleFilesError::Cancelled);
                    }
                    out.write_all(&chunk)
                        .await
                        .map_err(|e| TeleFilesError::io("writing downloaded bytes", e))?;
                    total_written += chunk.len() as u64;
                    progress(total_written, node.size.max(total_written));
                }
            }
        }
        out.flush()
            .await
            .map_err(|e| TeleFilesError::io("flushing download", e))?;
        drop(out);
        tokio::fs::rename(&tmp, local_dest)
            .await
            .map_err(|e| TeleFilesError::io("finalizing downloaded file", e))?;
        Ok(total_written)
    }

    async fn download_range(
        &self,
        node: &IndexNode,
        start: u64,
        end_inclusive: u64,
    ) -> Result<Vec<u8>> {
        let pt = node
            .parts
            .first()
            .ok_or_else(|| TeleFilesError::NotFound("No message parts for file".into()))?;
        let client = self.manager.client().await?;
        let msgs = client
            .get_messages_by_id(self.peer_ref(), &[pt.msg_id as i32])
            .await
            .map_err(map_invocation_err)?;
        let Some(Some(msg)) = msgs.into_iter().next() else {
            return Err(TeleFilesError::NotFound("Telegram message missing".into()));
        };
        let Some(Media::Document(doc)) = msg.media() else {
            return Err(TeleFilesError::Format("Message has no document".into()));
        };
        let mut dl = client.iter_download(&doc);
        let mut raw = Vec::new();
        let cap = if node.encrypted {
            doc.size().unwrap_or(0)
        } else {
            (end_inclusive + 1) as usize
        };
        while let Some(chunk) = dl.next().await.map_err(map_invocation_err)? {
            raw.extend_from_slice(&chunk);
            if !node.encrypted && raw.len() >= cap {
                break;
            }
        }
        if node.encrypted {
            let keys = self
                .keyring
                .lock()
                .unwrap()
                .keys_for_kid(node.key_id.as_deref());
            let salt = parse_tde_header(&raw)?;
            let stored = raw.len() as u64;
            let ptotal = plain_size(stored);
            let end = end_inclusive.min(ptotal.saturating_sub(1));
            let Some((_, _, gs, ge)) = stored_range_for_plain(stored, start, end) else {
                return Ok(Vec::new());
            };
            let (plain, _) = decrypt_range_from_chunks(
                &keys,
                &salt,
                stored,
                start,
                end,
                &raw[gs as usize..=ge as usize],
            )?;
            Ok(plain)
        } else {
            let s = (start as usize).min(raw.len());
            let e = ((end_inclusive + 1) as usize).min(raw.len());
            Ok(raw[s..e].to_vec())
        }
    }

    async fn rename_or_move(&self, from: &str, to: &str, index: &mut IndexStore) -> Result<()> {
        let node = index
            .get(from)
            .cloned()
            .ok_or_else(|| TeleFilesError::NotFound(from.to_string()))?;
        let new_name = base_of(to);
        if node.kind == NodeKind::Dir {
            let fid = node
                .folder_id
                .ok_or_else(|| TeleFilesError::NotFound("Folder ID missing".into()))?;
            let mut state = self.sync_meta.lock().unwrap().folder_state.clone();
            if let Some(entry) = state.f.iter_mut().find(|e| e.id == fid) {
                entry.n = new_name;
                let now = chrono::Utc::now().timestamp_millis();
                entry.mt = now;
                entry.ca = now;
            }
            self.publish_folder_state(&state).await?;
            return index.rename_or_move(from, to, false);
        }
        let client = self.manager.client().await?;
        let now = chrono::Utc::now().timestamp_millis();
        let rel_dir = relative_folder_path(&parent_of(to));
        let mut mf = FileManifest::single(
            node.remote_id
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            new_name,
            &rel_dir,
            node.folder_id.clone(),
            node.size,
            now,
        );
        mf.fv = node.favorite;
        mf.tr = node.trashed_at_ms;
        mf.e = node.encrypted;
        let caption = if node.encrypted {
            let kr = self.keyring.lock().unwrap();
            let k = kr.effective_key(&self.drive_id).ok_or_else(|| {
                TeleFilesError::MissingKey(
                    "Encryption key required to rename encrypted file".into(),
                )
            })?;
            encrypt_caption(
                &k,
                &mf.encode_json()?,
                kr.caption_prefix_for(&self.drive_id),
            )?
        } else {
            mf.encode_caption()?
        };
        for pt in &node.parts {
            client
                .edit_message(
                    self.peer_ref(),
                    pt.msg_id as i32,
                    InputMessage::new().text(&caption),
                )
                .await
                .map_err(map_invocation_err)?;
        }
        index.rename_or_move(from, to, false)
    }

    async fn move_to_trash(&self, path: &str, index: &mut IndexStore) -> Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(node) = index.get(path).cloned() {
            if node.kind == NodeKind::Dir
                && let Some(fid) = node.folder_id
            {
                let mut state = self.sync_meta.lock().unwrap().folder_state.clone();
                if let Some(e) = state.f.iter_mut().find(|e| e.id == fid) {
                    e.tr = Some(now);
                    e.mt = now;
                    e.ca = now;
                }
                self.publish_folder_state(&state).await?;
            }
            if let Some(n) = index.get_mut(path) {
                n.trashed_at_ms = Some(now);
            }
            Ok(())
        } else {
            Err(TeleFilesError::NotFound(path.to_string()))
        }
    }

    async fn restore_from_trash(&self, path: &str, index: &mut IndexStore) -> Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(node) = index.get(path).cloned() {
            if node.kind == NodeKind::Dir
                && let Some(fid) = node.folder_id
            {
                let mut state = self.sync_meta.lock().unwrap().folder_state.clone();
                if let Some(e) = state.f.iter_mut().find(|e| e.id == fid) {
                    e.tr = None;
                    e.mt = now;
                    e.ca = now;
                }
                self.publish_folder_state(&state).await?;
            }
            if let Some(n) = index.get_mut(path) {
                n.trashed_at_ms = None;
            }
            Ok(())
        } else {
            Err(TeleFilesError::NotFound(path.to_string()))
        }
    }

    async fn delete_permanent(&self, path: &str, index: &mut IndexStore) -> Result<()> {
        let node = index
            .get(path)
            .cloned()
            .ok_or_else(|| TeleFilesError::NotFound(path.to_string()))?;
        if is_protected_internal(&node.name, "") {
            return Err(TeleFilesError::Protected(node.name));
        }
        let protected: Vec<i32> = self.sync_meta.lock().unwrap().folder_msg_ids.clone();
        let client = self.manager.client().await?;
        let ids: Vec<i32> = node
            .parts
            .iter()
            .map(|p| p.msg_id as i32)
            .filter(|id| !protected.contains(id))
            .collect();
        if !ids.is_empty() {
            client
                .delete_messages(self.peer_ref(), &ids)
                .await
                .map_err(map_invocation_err)?;
        }
        if let Some(fid) = node.folder_id {
            let mut state = self.sync_meta.lock().unwrap().folder_state.clone();
            state.f.retain(|e| e.id != fid);
            state.d.push(FolderTombstone {
                id: fid,
                at: chrono::Utc::now().timestamp_millis(),
            });
            self.publish_folder_state(&state).await?;
        }
        let _ = index.remove(path);
        Ok(())
    }

    async fn set_favorite(&self, path: &str, favorite: bool, index: &mut IndexStore) -> Result<()> {
        let node = index
            .get(path)
            .cloned()
            .ok_or_else(|| TeleFilesError::NotFound(path.to_string()))?;
        let now = chrono::Utc::now().timestamp_millis();
        if node.kind == NodeKind::Dir
            && let Some(fid) = node.folder_id
        {
            let mut state = self.sync_meta.lock().unwrap().folder_state.clone();
            if let Some(e) = state.f.iter_mut().find(|e| e.id == fid) {
                e.fv = if favorite { Some(true) } else { None };
                e.mt = now;
                e.ca = now;
            }
            self.publish_folder_state(&state).await?;
        }
        if let Some(n) = index.get_mut(path) {
            n.favorite = favorite;
            n.mtime_ms = now;
        }
        Ok(())
    }
}
