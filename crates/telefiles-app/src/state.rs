use crate::messages::{
    ActiveSection, DriveListEntry, ModalState, ProxyDraft, SettingsTab, SyncPreviewState,
    TransfersTab,
};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use telefiles_core::cache::{CacheStats, PendingRcloneUpload, cache_stats};
use telefiles_core::cipher_job::CipherJob;
use telefiles_core::config::{
    AppConfig, AppPaths, SortField, SortOrder, ThemePreference, ViewMode,
};
use telefiles_core::crypto::EncryptionKeyring;
use telefiles_core::index::{DriveKind, IndexNode, IndexStore, NodeKind, SqliteIndexCache};
use telefiles_core::keyring_store::{SecretBackendKind, SecretStore, slots};
use telefiles_core::migration::detect_teldra_data_dir;
use telefiles_core::offline::OfflineIndex;
use telefiles_core::sync::{SyncMode, SyncStateFile};
use telefiles_core::transfers::{PendingQueueSnapshot, TransferHistory, TransferItem};
use telefiles_platform::{MediaCapabilities, is_autostart_enabled, thumb_cache_key};
use telefiles_providers::{
    GoogleDriveProvider, PkceChallenge, ProviderState, ProviderStatus, StorageProvider,
    TelegramChannelInfo, TelegramClientManager, TelegramDriveProvider,
};
use tokio::sync::watch;

pub const MAX_THUMB_CACHE_BYTES: usize = 48 * 1024 * 1024;
pub const MAX_CONCURRENT_THUMBS: usize = 4;

#[derive(Clone)]
pub enum ThumbHandle {
    Raster(iced::widget::image::Handle),
    Svg(iced::widget::svg::Handle),
}

pub struct ThumbEntry {
    pub handle: ThumbHandle,
    pub bytes: usize,
}

pub struct StatusBanner {
    pub text: String,
    pub is_error: bool,
}

pub struct TeleFilesState {
    pub paths: AppPaths,
    pub config: AppConfig,
    pub secret_backend: SecretBackendKind,
    pub keyring: Arc<Mutex<EncryptionKeyring>>,
    pub sqlite: Option<SqliteIndexCache>,
    pub tg_manager: Arc<TelegramClientManager>,
    pub gdrive: Arc<GoogleDriveProvider>,
    pub tg_providers: BTreeMap<String, Arc<TelegramDriveProvider>>,
    pub tg_channels: Vec<TelegramChannelInfo>,

    pub indices: BTreeMap<String, IndexStore>,
    pub drives: Vec<DriveListEntry>,
    pub active_section: ActiveSection,
    pub active_drive_id: String,
    pub current_path: String,
    pub nav_history: Vec<(String, String)>,
    pub selected_path: Option<String>,
    pub search_query: String,
    pub browser_scroll_y: f32,
    pub browser_viewport_h: f32,
    pub window_live_width: f32,
    pub window_live_height: f32,
    pub window_last_normal_size: (f32, f32),
    pub window_last_normal_pos: Option<(f32, f32)>,
    pub window_is_maximized: bool,
    pub window_dirty_since: Option<Instant>,
    pub dragging_files: bool,
    pub loading_drives: HashMap<String, bool>,

    pub modal: ModalState,
    pub banner: Option<StatusBanner>,

    // Thumbnails & rich previews (bounded LRU in memory + disk cache in data_dir/thumbnails)
    pub thumb_handles: HashMap<String, ThumbEntry>,
    pub thumb_lru: VecDeque<String>,
    pub thumb_bytes: usize,
    pub thumb_inflight: HashSet<String>,
    pub thumb_failed: HashMap<String, Instant>,
    pub thumb_generation: u64,
    pub inspector_preview_text: Option<(String, String)>,

    // Transfers & history
    pub transfers_tab: TransfersTab,
    pub transfers: Vec<TransferItem>,
    pub transfer_cancels: HashMap<String, watch::Sender<bool>>,
    pub live_progress: Arc<Mutex<HashMap<String, (u64, u64)>>>,
    pub history: TransferHistory,
    pub pending_rclone: Vec<PendingRcloneUpload>,

    // Offline index
    pub offline: OfflineIndex,

    // Folder sync
    pub sync_state: SyncStateFile,
    pub sync_draft_name: String,
    pub sync_draft_local: String,
    pub sync_draft_remote: String,
    pub sync_draft_mode: SyncMode,
    pub sync_draft_exclusions: String,
    pub sync_preview: Option<SyncPreviewState>,
    pub sync_running: bool,

    // Encryption UI state
    pub last_recovery_code: Option<String>,
    pub last_keyreq_code: Option<String>,
    pub last_keyreq_msg: Option<String>,
    pub cipher_job: Option<CipherJob>,
    pub cipher_cancel: Option<watch::Sender<bool>>,

    // Settings UI state
    pub settings_tab: SettingsTab,
    pub cache_stats: CacheStats,
    pub capabilities: MediaCapabilities,
    pub autostart_enabled: bool,
    pub teldra_detected: Option<PathBuf>,
    pub last_backup_dir: Option<PathBuf>,
    pub mount_drafts: HashMap<String, String>,
    pub active_mounts: HashMap<String, telefiles_platform::ManagedMount>,
    pub active_webdavs: HashMap<String, telefiles_providers::LoopbackWebDav>,
    pub mount_driver_error: Option<String>,
    pub rclone_found: Option<PathBuf>,
    pub rclone_downloading: bool,

    // Embedded native player & loopback stream server
    pub loopback_stream: Option<Arc<telefiles_providers::StreamServer>>,
    pub player: Option<telefiles_platform::EmbeddedPlayer>,
    pub player_frame: Option<iced::widget::image::Handle>,
    pub player_volume_pct: u32,
    pub player_muted: bool,
    pub player_speed: f32,
    pub player_sub_cues: Vec<telefiles_core::subtitles::SubtitleCue>,
    pub player_sub_enabled: bool,
    pub player_sub_label: String,
    pub player_stream_token: Option<String>,
    pub media_compat_hint: Option<(String, telefiles_platform::CastCompatReport)>,

    // Video conversion to MP4 (H.264 + AAC)
    pub convert_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub convert_progress: Arc<Mutex<Option<(String, f32)>>>,

    // Chromecast & DLNA/UPnP TV casting
    pub cast_devices: Vec<telefiles_platform::CastDevice>,
    pub cast_scanning: bool,
    pub cast_stream: Option<Arc<telefiles_providers::StreamServer>>,
    pub cast_stream_token: Option<String>,
    pub cast_session: Option<telefiles_platform::ActiveCastSession>,
    pub cast_status: Option<telefiles_platform::CastPlaybackState>,
    pub cast_subs_enabled: bool,

    // Telegram login form
    pub tg_api_id_input: String,
    pub tg_api_hash_input: String,
    pub tg_phone_input: String,
    pub tg_code_input: String,
    pub tg_password_input: String,
    pub tg_awaiting_2fa: bool,
    pub tg_connected: bool,
    pub tg_qr_data: Option<iced::widget::qr_code::Data>,
    pub tg_qr_url: Option<String>,

    // Google Drive login form
    pub gd_client_id_input: String,
    pub gd_client_secret_input: String,
    pub gd_oauth_url: Option<String>,
    pub gd_oauth_code_input: String,
    pub gd_pending_pkce: Option<(PkceChallenge, String)>,
    pub gd_oauth_cancel: Option<watch::Sender<bool>>,

    // Proxy & rate limit drafts
    pub proxy_draft: ProxyDraft,
    pub proxy_probe_results: HashMap<String, (telefiles_providers::ProxyProbeStatus, u64, String)>,
    pub proxy_probing: HashSet<String>,
    pub rate_interval_input: String,
    pub rate_burst_input: String,
    pub rate_workers_input: String,
    pub bg_poll_input: String,
    pub max_concurrent_input: String,
}

impl TeleFilesState {
    /// Fast startup loader: reads config and compact local SQLite index ONLY.
    /// Zero network calls, zero full-disk scans, zero thumbnail generation before window opens.
    pub fn bootstrap(paths: AppPaths, config: AppConfig) -> Self {
        let _ = paths.ensure_dirs();
        let secrets = Arc::new(SecretStore::new(&paths.data_dir));
        let secret_backend = secrets.backend_kind();
        let keyring = Arc::new(Mutex::new(EncryptionKeyring::load(&paths.data_dir)));
        let sqlite = SqliteIndexCache::open(&paths.data_dir).ok();
        let tg_manager = Arc::new(TelegramClientManager::new(
            &paths.data_dir,
            Arc::clone(&secrets),
            config.rate,
        ));
        let gdrive = Arc::new(GoogleDriveProvider::new(
            &paths.data_dir,
            Arc::clone(&secrets),
        ));

        // Load compact local cached indices immediately
        let mut indices = sqlite
            .as_ref()
            .and_then(|db| db.load_all().ok())
            .unwrap_or_default();

        // Ensure Google Drive always has an entry in the drive list so users can browse/connect it.
        indices
            .entry("gdrive".to_string())
            .or_insert_with(|| IndexStore::new("gdrive"));

        let offline = OfflineIndex::load(&paths.data_dir);
        let history = TransferHistory::load(&paths.data_dir);
        let pending_snap = PendingQueueSnapshot::load(&paths.data_dir);
        let sync_state = SyncStateFile::load(&paths.data_dir);
        let cstats = cache_stats(&paths.data_dir, &config.cache);
        let capabilities = MediaCapabilities {
            ffmpeg: None,
            ffprobe: None,
            vlc: None,
        };
        let tg_api_id_input = config
            .telegram
            .api_id
            .map(|id| id.to_string())
            .unwrap_or_default();
        let tg_api_hash_input = secrets
            .get(slots::TELEGRAM_API_HASH)
            .ok()
            .flatten()
            .unwrap_or_default();
        let gd_client_id_input = secrets
            .get(slots::GDRIVE_CLIENT_ID)
            .ok()
            .flatten()
            .unwrap_or_default();
        let gd_client_secret_input = secrets
            .get(slots::GDRIVE_CLIENT_SECRET)
            .ok()
            .flatten()
            .unwrap_or_default();

        let rate_interval_input = config.rate.interval_ms.to_string();
        let rate_burst_input = config.rate.burst.to_string();
        let rate_workers_input = config.rate.workers.to_string();
        let bg_poll_input = config.background_poll_secs.to_string();
        let max_concurrent_input = config.max_concurrent_transfers.to_string();

        let teldra_detected = detect_teldra_data_dir();
        let rclone_found = None;
        let mount_driver_error = None;
        let autostart_enabled = is_autostart_enabled();

        let init_win_w = config.window_width;
        let init_win_h = config.window_height;
        let init_win_pos = config.window_x.zip(config.window_y);
        let init_win_max = config.window_maximized;

        let mut state = Self {
            paths,
            config,
            secret_backend,
            keyring,
            sqlite,
            tg_manager,
            gdrive,
            tg_providers: BTreeMap::new(),
            tg_channels: Vec::new(),
            indices,
            drives: Vec::new(),
            active_section: ActiveSection::Drive,
            active_drive_id: "gdrive".to_string(),
            current_path: "/".to_string(),
            nav_history: Vec::new(),
            selected_path: None,
            search_query: String::new(),
            browser_scroll_y: 0.0,
            browser_viewport_h: init_win_h.max(240.0),
            window_live_width: init_win_w,
            window_live_height: init_win_h,
            window_last_normal_size: (init_win_w, init_win_h),
            window_last_normal_pos: init_win_pos,
            window_is_maximized: init_win_max,
            window_dirty_since: None,
            dragging_files: false,
            loading_drives: HashMap::new(),
            modal: ModalState::None,
            banner: None,
            thumb_handles: HashMap::new(),
            thumb_lru: VecDeque::new(),
            thumb_bytes: 0,
            thumb_inflight: HashSet::new(),
            thumb_failed: HashMap::new(),
            thumb_generation: 0,
            inspector_preview_text: None,
            transfers_tab: TransfersTab::Active,
            transfers: pending_snap.items,
            transfer_cancels: HashMap::new(),
            live_progress: Arc::new(Mutex::new(HashMap::new())),
            history,
            pending_rclone: Vec::new(),
            offline,
            sync_state,
            sync_draft_name: String::new(),
            sync_draft_local: String::new(),
            sync_draft_remote: "/Backup".to_string(),
            sync_draft_mode: SyncMode::Update,
            sync_draft_exclusions: telefiles_core::sync::DEFAULT_EXCLUSIONS.join(", "),
            sync_preview: None,
            sync_running: false,
            last_recovery_code: None,
            last_keyreq_code: None,
            last_keyreq_msg: None,
            cipher_job: None,
            cipher_cancel: None,
            settings_tab: SettingsTab::Accounts,
            cache_stats: cstats,
            capabilities,
            autostart_enabled,
            teldra_detected,
            last_backup_dir: None,
            mount_drafts: HashMap::new(),
            active_mounts: HashMap::new(),
            active_webdavs: HashMap::new(),
            mount_driver_error,
            rclone_found,
            rclone_downloading: false,
            loopback_stream: None,
            player: None,
            player_frame: None,
            player_volume_pct: 85,
            player_muted: false,
            player_speed: 1.0,
            player_sub_cues: Vec::new(),
            player_sub_enabled: true,
            player_sub_label: String::new(),
            player_stream_token: None,
            media_compat_hint: None,
            convert_cancel: None,
            convert_progress: Arc::new(Mutex::new(None)),
            cast_devices: Vec::new(),
            cast_scanning: false,
            cast_stream: None,
            cast_stream_token: None,
            cast_session: None,
            cast_status: None,
            cast_subs_enabled: true,
            tg_api_id_input,
            tg_api_hash_input,
            tg_phone_input: String::new(),
            tg_code_input: String::new(),
            tg_password_input: String::new(),
            tg_awaiting_2fa: false,
            tg_connected: false,
            tg_qr_data: None,
            tg_qr_url: None,
            gd_client_id_input,
            gd_client_secret_input,
            gd_oauth_url: None,
            gd_oauth_code_input: String::new(),
            gd_pending_pkce: None,
            gd_oauth_cancel: None,
            proxy_draft: ProxyDraft::default(),
            proxy_probe_results: HashMap::new(),
            proxy_probing: HashSet::new(),
            rate_interval_input,
            rate_burst_input,
            rate_workers_input,
            bg_poll_input,
            max_concurrent_input,
        };
        state.rebuild_drive_entries();
        if let Some(first) = state.drives.first() {
            state.active_drive_id = first.descriptor.id.clone();
        }
        state
    }

    pub fn is_dark_theme(&self) -> bool {
        matches!(self.config.theme, ThemePreference::Dark)
    }

    pub fn palette(&self) -> crate::theme::Palette {
        crate::theme::Palette::from_dark(self.is_dark_theme())
    }

    pub fn save_config(&mut self) {
        if let Err(e) = self.config.save(&self.paths.data_dir) {
            self.set_error(e.to_string());
        }
    }

    pub fn set_info(&mut self, text: impl Into<String>) {
        self.banner = Some(StatusBanner {
            text: text.into(),
            is_error: false,
        });
    }

    pub fn set_error(&mut self, text: impl Into<String>) {
        self.banner = Some(StatusBanner {
            text: text.into(),
            is_error: true,
        });
    }

    pub fn persist_queue(&self) {
        let snap = PendingQueueSnapshot {
            items: self.transfers.clone(),
        };
        let _ = snap.save(&self.paths.data_dir);
    }

    pub fn rebuild_drive_entries(&mut self) {
        let mut entries = Vec::new();
        for (id, prov) in &self.tg_providers {
            let stats = self
                .indices
                .get(id)
                .map(IndexStore::stats)
                .unwrap_or_default();
            entries.push(DriveListEntry {
                descriptor: prov.descriptor(),
                status: prov.status(),
                kind: DriveKind::Telegram,
                file_count: stats.files,
                total_bytes: stats.bytes,
            });
        }
        // If no Telegram channels loaded yet, still show cached tg-* drives from SQLite.
        if self.tg_providers.is_empty() {
            let labels: HashMap<String, String> = self
                .sqlite
                .as_ref()
                .and_then(|db| db.list_drives().ok())
                .map(|rows| {
                    rows.into_iter()
                        .map(|(id, _, label, _)| (id, label))
                        .collect()
                })
                .unwrap_or_default();
            for (id, store) in &self.indices {
                if id.starts_with("tg-") {
                    let stats = store.stats();
                    let label = labels
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| format!("Telegram ({})", id.trim_start_matches("tg-")));
                    entries.push(DriveListEntry {
                        descriptor: telefiles_providers::DriveDescriptor {
                            id: id.clone(),
                            kind: DriveKind::Telegram,
                            label,
                            subtitle: "Cached index (offline)".into(),
                            encrypted_default: self
                                .keyring
                                .lock()
                                .unwrap()
                                .encrypt_uploads_enabled(id),
                            connected: false,
                            compatible_teledrive: true,
                        },
                        status: ProviderStatus {
                            state: ProviderState::Disconnected,
                            message: "Connect Telegram to sync".into(),
                            account_label: String::new(),
                            quota_used: None,
                            quota_total: None,
                        },
                        kind: DriveKind::Telegram,
                        file_count: stats.files,
                        total_bytes: stats.bytes,
                    });
                }
            }
        }
        let gd_stats = self
            .indices
            .get("gdrive")
            .map(IndexStore::stats)
            .unwrap_or_default();
        entries.push(DriveListEntry {
            descriptor: self.gdrive.descriptor(),
            status: self.gdrive.status(),
            kind: DriveKind::GoogleDrive,
            file_count: gd_stats.files,
            total_bytes: gd_stats.bytes,
        });
        self.drives = entries;
    }

    pub fn active_drive_entry(&self) -> Option<&DriveListEntry> {
        self.drives
            .iter()
            .find(|d| d.descriptor.id == self.active_drive_id)
    }

    pub fn active_index(&self) -> Option<&IndexStore> {
        self.indices.get(&self.active_drive_id)
    }

    pub fn visible_node_refs(&self) -> Vec<&IndexNode> {
        let mut nodes: Vec<&IndexNode> = match self.active_section {
            ActiveSection::Drive => {
                let Some(idx) = self.active_index() else {
                    return Vec::new();
                };
                if !self.search_query.trim().is_empty() {
                    idx.search(&self.search_query, 500)
                } else {
                    idx.list(&self.current_path)
                }
            }
            ActiveSection::Favorites => self
                .indices
                .values()
                .flat_map(|idx| idx.list_favorites())
                .collect(),
            ActiveSection::Offline => self
                .indices
                .iter()
                .flat_map(|(did, idx)| {
                    idx.all_nodes().filter(|n| {
                        n.path != "/" && !n.is_trashed() && self.offline.is_marked(did, &n.path)
                    })
                })
                .collect(),
            ActiveSection::Trash => self
                .indices
                .values()
                .flat_map(|idx| idx.list_trashed())
                .collect(),
            _ => Vec::new(),
        };

        let q = self.search_query.trim().to_ascii_lowercase();
        if !q.is_empty() && self.active_section != ActiveSection::Drive {
            nodes.retain(|n| n.name.to_ascii_lowercase().contains(&q));
        }

        let order = self.config.sort_order;
        let field = self.config.sort_field;
        nodes.sort_by(|a, b| {
            // Keep folders grouped ahead of files in normal listings.
            let dir_cmp = (a.kind != NodeKind::Dir).cmp(&(b.kind != NodeKind::Dir));
            if dir_cmp != std::cmp::Ordering::Equal {
                return dir_cmp;
            }
            let ord = match field {
                SortField::Name => a
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase()),
                SortField::Size => a.size.cmp(&b.size),
                SortField::Modified => a.mtime_ms.cmp(&b.mtime_ms),
                SortField::Kind => a.mime.cmp(&b.mime),
            };
            if order == SortOrder::Desc {
                ord.reverse()
            } else {
                ord
            }
        });
        nodes
    }

    pub fn visible_nodes(&self) -> Vec<IndexNode> {
        self.visible_node_refs().into_iter().cloned().collect()
    }

    pub fn selected_node(&self) -> Option<IndexNode> {
        let target = self.selected_path.as_deref()?;
        if let Some(idx) = self.active_index()
            && let Some(n) = idx.get(target)
        {
            return Some(n.clone());
        }
        for idx in self.indices.values() {
            if let Some(n) = idx.get(target) {
                return Some(n.clone());
            }
        }
        None
    }

    pub fn active_transfer_count(&self) -> usize {
        self.transfers
            .iter()
            .filter(|t| {
                matches!(
                    t.state,
                    telefiles_core::transfers::TransferState::Running
                        | telefiles_core::transfers::TransferState::Queued
                )
            })
            .count()
    }

    pub fn is_view_mode(&self, m: ViewMode) -> bool {
        self.config.view_mode == m
    }

    pub fn thumb_key_for(node: &IndexNode) -> String {
        thumb_cache_key(&node.drive_id, &node.path, &node.etag())
    }

    pub fn thumb_handle_for(&self, node: &IndexNode) -> Option<&ThumbHandle> {
        let key = Self::thumb_key_for(node);
        self.thumb_handles.get(&key).map(|e| &e.handle)
    }

    pub fn insert_thumb(&mut self, key: String, handle: ThumbHandle, bytes: usize) {
        if let Some(prev) = self.thumb_handles.remove(&key) {
            self.thumb_bytes = self.thumb_bytes.saturating_sub(prev.bytes);
            self.thumb_lru.retain(|k| k != &key);
        }
        self.thumb_bytes = self.thumb_bytes.saturating_add(bytes);
        self.thumb_lru.push_back(key.clone());
        self.thumb_handles.insert(key, ThumbEntry { handle, bytes });
        while self.thumb_bytes > MAX_THUMB_CACHE_BYTES && self.thumb_lru.len() > 1 {
            if let Some(oldest) = self.thumb_lru.pop_front()
                && let Some(evicted) = self.thumb_handles.remove(&oldest)
            {
                self.thumb_bytes = self.thumb_bytes.saturating_sub(evicted.bytes);
            }
        }
    }

    pub fn bump_thumb_generation(&mut self) {
        self.thumb_generation = self.thumb_generation.wrapping_add(1);
        self.thumb_inflight.clear();
    }

    pub fn clear_thumb_memory(&mut self) {
        self.thumb_handles.clear();
        self.thumb_lru.clear();
        self.thumb_bytes = 0;
        self.thumb_inflight.clear();
        self.thumb_failed.clear();
        self.bump_thumb_generation();
    }

    pub fn stop_player(&mut self) {
        if let Some(p) = self.player.take() {
            p.stop();
        }
        if let (Some(srv), Some(tok)) = (&self.loopback_stream, self.player_stream_token.take()) {
            srv.unregister(&tok);
        }
        self.player_frame = None;
        self.player_sub_cues.clear();
        self.player_sub_label.clear();
        self.media_compat_hint = None;
    }

    pub fn stop_cast(&mut self) {
        if let Some(sess) = self.cast_session.take() {
            sess.stop();
        }
        if let (Some(srv), Some(tok)) = (&self.cast_stream, self.cast_stream_token.take()) {
            srv.unregister(&tok);
        }
        self.cast_stream = None;
        self.cast_status = None;
    }

    pub fn active_subtitle_text(&self) -> Option<String> {
        if !self.player_sub_enabled || self.player_sub_cues.is_empty() {
            return None;
        }
        let pos = self.player.as_ref()?.shared.pos_ms() as i64;
        let lines: Vec<&str> = self
            .player_sub_cues
            .iter()
            .filter(|c| pos >= c.start_ms && pos <= c.end_ms)
            .map(|c| c.text.as_str())
            .collect();
        if lines.is_empty() {
            None
        } else {
            Some(lines.join("\n"))
        }
    }

    pub fn is_converting(&self) -> bool {
        self.convert_cancel.is_some()
    }
}

pub fn format_duration_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}
