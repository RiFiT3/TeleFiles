use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use telefiles_core::config::{SortField, ThemePreference, ViewMode};
use telefiles_core::i18n::Language;
use telefiles_core::index::{DriveKind, IndexNode};
use telefiles_core::proxy::{ProxyKind, ProxyServer};
use telefiles_core::subtitles::SubtitleCue;
use telefiles_core::sync::{SyncMode, SyncPlan};
use telefiles_core::transfers::ConflictStrategy;
use telefiles_platform::{ActiveCastSession, CastCompatReport, CastDevice, MediaCapabilities};
use telefiles_providers::{
    DriveDescriptor, ProviderStatus, ProxyProbeStatus, StreamServer, TelegramChannelInfo,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveSection {
    Drive,
    Favorites,
    Offline,
    Trash,
    Transfers,
    Sync,
    Encryption,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Accounts,
    Mounts,
    Cache,
    Proxy,
    RateLimits,
    General,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransfersTab {
    Active,
    History,
    PendingMounts,
}

#[derive(Debug, Clone)]
pub enum ModalState {
    None,
    NewFolder {
        name: String,
    },
    Rename {
        path: String,
        name: String,
    },
    ConfirmTrash {
        path: String,
        name: String,
    },
    ConfirmPermanentDelete {
        path: String,
        name: String,
    },
    ConfirmForgetKey,
    ConfirmClearOffline,
    NewTelegramDrive {
        name: String,
    },
    Conflict {
        local_path: PathBuf,
        remote_dir: String,
        file_name: String,
    },
    ImportKeyBackup {
        file_path: PathBuf,
        passphrase: String,
        is_drive_key: bool,
    },
    ExportKeyBackup {
        passphrase: String,
        hint: String,
        is_drive_key: bool,
    },
    SubtitleViewer {
        name: String,
        cue_count: usize,
        preview_vtt: String,
    },
    MediaPreview {
        node: IndexNode,
        text_content: Option<String>,
        editable: bool,
        dirty: bool,
        loading: bool,
        error: Option<String>,
    },
    CopyToDrive {
        node: IndexNode,
        target_drive_id: String,
    },
    Cast {
        node: IndexNode,
    },
}

#[derive(Debug, Clone)]
pub enum Message {
    // Lifecycle & background results
    WindowEvent(iced::Event),
    DismissBanner,
    PeriodicTick,
    SyncCurrentDrive {
        full: bool,
    },
    SyncCompleted {
        drive_id: String,
        result: Result<usize, String>,
    },
    CapabilitiesLoaded(MediaCapabilities),
    ThumbnailReady {
        generation: u64,
        key: String,
        is_svg: bool,
        bytes: Option<Vec<u8>>,
    },
    InspectorTextReady {
        path: String,
        text: Option<String>,
    },

    // Navigation & views
    SelectSection(ActiveSection),
    SelectDrive(String),
    NavigateTo(String),
    NavigateUp,
    NavigateBack,
    ToggleInspector,
    SetViewMode(ViewMode),
    SetSortField(SortField),
    ToggleSortOrder,
    SearchChanged(String),
    SelectItem(Option<String>),
    OpenItem(IndexNode),
    ToggleTheme,
    BrowserScrolled(iced::widget::scrollable::Viewport),
    WindowMaximizedChanged(bool),

    // File operations & previews
    OpenPreview(IndexNode),
    PreviewLoaded {
        path: String,
        text: Result<Option<String>, String>,
        editable: bool,
    },
    PreviewStep(i32),
    PreviewTextChanged(String),
    SavePreviewText,
    OpenCopyToDrive(IndexNode),
    CopyTargetChanged(String),
    ConfirmCopyToDrive,
    PickUploadFiles,
    FilesDropped(Vec<PathBuf>),
    StartUpload {
        local_path: PathBuf,
        remote_dir: String,
        file_name: String,
        conflict: ConflictStrategy,
    },
    UploadFinished {
        id: String,
        result: Result<IndexNode, String>,
    },
    DownloadSelected(IndexNode),
    DownloadFinished {
        id: String,
        result: Result<PathBuf, String>,
    },
    ToggleFavorite(IndexNode),
    ToggleOffline(IndexNode),
    OpenNewFolderModal,
    OpenRenameModal(IndexNode),
    OpenTrashConfirm(IndexNode),
    OpenPermanentDeleteConfirm(IndexNode),
    RestoreItem(IndexNode),
    ModalInputChanged(String),
    ModalSecondaryInputChanged(String),
    ModalClose,
    ModalSubmit,
    ResolveConflict(ConflictStrategy),
    ProviderOpFinished {
        message: Result<String, String>,
        refresh: bool,
    },
    OpenExternalUrl(String),
    OpenInVlc(IndexNode),

    // Transfers
    SetTransfersTab(TransfersTab),
    CancelTransfer(String),
    RetryTransfer(String),
    ClearFinishedHistory,
    ClearAllHistory,
    DiscardPendingRclone,

    // Folder Sync
    SyncPickLocalFolder,
    SyncNameChanged(String),
    SyncRemoteDirChanged(String),
    SyncModeSelected(SyncMode),
    SyncExclusionsChanged(String),
    SyncAddPair,
    SyncRemovePair(String),
    SyncPreviewPair(String),
    SyncToggleDeleteConfirm(bool),
    SyncExecutePair(String),
    SyncRunFinished(Result<String, String>),

    // Encryption
    GenerateSharedKey,
    GenerateDriveKey,
    OpenExportKeyModal {
        is_drive_key: bool,
    },
    PickImportKeyBackup {
        is_drive_key: bool,
    },
    ToggleDriveEncryption(bool),
    GenerateRecoveryCode,
    GenerateKeyRequest,
    OpenForgetKeyModal,
    ConfirmForgetKey,
    ForgetRetiredKey(String),
    StartBatchEncrypt,
    BatchCipherTogglePause,
    BatchCipherCancel,
    BatchCipherDone(Result<String, String>),

    // Settings
    SetSettingsTab(SettingsTab),
    SetLanguage(Language),
    SetThemePreference(ThemePreference),
    ToggleAutostart(bool),
    VlcPathChanged(String),
    SaveGeneralSettings,
    RunTeldraMigration,
    RollbackLastMigration,

    // Telegram setup
    TgApiIdChanged(String),
    TgApiHashChanged(String),
    TgPhoneChanged(String),
    TgCodeChanged(String),
    TgPasswordChanged(String),
    TgConnect,
    TgConnected(Result<bool, String>),
    TgRequestQr,
    TgQrReady(Result<String, String>),
    TgSendPhoneCode,
    TgPhoneCodeSent(Result<(), String>),
    TgSubmitCode,
    TgCodeVerified(Result<bool, String>),
    TgSubmit2fa,
    Tg2faVerified(Result<(), String>),
    TgRefreshChannels,
    TgChannelsLoaded(Result<Vec<TelegramChannelInfo>, String>),
    OpenNewTelegramDriveModal,
    TgCreateDriveDone(Result<TelegramChannelInfo, String>),
    TgDisconnect,

    // Google Drive setup
    GdClientIdChanged(String),
    GdClientSecretChanged(String),
    GdSaveCredentials,
    GdStartOAuth,
    GdOAuthCodeChanged(String),
    GdExchangeCode,
    GdOAuthFinished(Result<(), String>),
    GdDisconnect,
    GdImportRclonePath,

    // Mounts
    MountPointChanged(String, String),
    MountDrive(String),
    MountReady {
        drive_id: String,
        label: String,
        mount_point: String,
        result: Result<MountHandles, String>,
    },
    UnmountDrive(String),
    CleanupOrphanMounts,

    // Cache
    CacheMaxSizeChanged(String),
    CacheMaxAgeChanged(String),
    CacheThumbLimitChanged(u64),
    ClearReadCache,
    ClearThumbnails,
    OpenClearOfflineModal,
    ConfirmClearOffline,
    CleanTempOrphans,

    // Proxy
    ProxyLinkInputChanged(String),
    ParseAndAddProxyLink,
    ProxyNameChanged(String),
    ProxyHostChanged(String),
    ProxyPortChanged(String),
    ProxyKindChanged(ProxyKind),
    ProxyUserChanged(String),
    ProxyPassChanged(String),
    ProxySecretChanged(String),
    AddManualProxy,
    ToggleProxyEnabled(bool),
    SelectActiveProxy(String),
    DeleteProxy(String),

    // Rate limits
    RateIntervalChanged(String),
    RateBurstChanged(String),
    RateWorkersChanged(String),
    BgPollSecsChanged(String),
    MaxConcurrentChanged(String),
    SaveRateLimits,

    // Embedded native player & loopback streaming
    PlayerTick,
    PlayerTogglePause,
    PlayerSeek(f64),
    PlayerJumpSecs(i64),
    PlayerVolumeChanged(f32),
    PlayerToggleMute,
    PlayerSpeedChanged(f32),
    PlayerToggleSubtitles,
    PlayerStreamReady {
        path: String,
        result: Result<PlayerStreamInfo, String>,
    },
    VlcStreamReady(Result<(Arc<StreamServer>, String), String>),

    // Video conversion to MP4 (H.264 + AAC)
    ConvertToMp4(IndexNode),
    ConvertCancel,
    ConvertDone(Result<PathBuf, String>),

    // Chromecast & DLNA/UPnP TV casting
    OpenCastModal(IndexNode),
    CastScanDevices,
    CastDevicesFound(Vec<CastDevice>),
    CastStartOn(CastDevice),
    CastStarted(Result<CastHandles, String>),
    CastPlay,
    CastPause,
    CastStop,
    CastSeekSecs(f64),
    CastVolumeChanged(f32),
    CastToggleMute,
    CastToggleSubtitles(bool),

    // OAuth loopback & Proxy probe & Tool download
    GdLoopbackStarted(Result<OAuthLoopbackInfo, String>),
    GdCancelOAuth,
    TestProxy(String),
    ProxyTested {
        id: String,
        status: ProxyProbeStatus,
        latency_ms: u64,
        detail: String,
    },
    DownloadRclone,
    DownloadRcloneDone(Result<PathBuf, String>),
    OpenMountDriverHelp,
}

/// Snapshot metadata for drives shown in sidebar.
#[derive(Debug, Clone)]
pub struct DriveListEntry {
    pub descriptor: DriveDescriptor,
    pub status: ProviderStatus,
    pub kind: DriveKind,
    pub file_count: usize,
    pub total_bytes: u64,
}

/// Draft proxy form state.
#[derive(Debug, Clone)]
pub struct ProxyDraft {
    pub link_input: String,
    pub name: String,
    pub host: String,
    pub port: String,
    pub kind: ProxyKind,
    pub user: String,
    pub pass: String,
    pub secret: String,
}

impl Default for ProxyDraft {
    fn default() -> Self {
        Self {
            link_input: String::new(),
            name: String::new(),
            host: String::new(),
            port: "1080".into(),
            kind: ProxyKind::Socks5,
            user: String::new(),
            pass: String::new(),
            secret: String::new(),
        }
    }
}

impl ProxyDraft {
    pub fn build_server(&self) -> Result<ProxyServer, String> {
        let port: u16 = self
            .port
            .trim()
            .parse()
            .map_err(|_| "Port must be a number between 1 and 65535.".to_string())?;
        ProxyServer {
            id: uuid::Uuid::new_v4().to_string(),
            name: self.name.trim().to_string(),
            kind: self.kind,
            host: self.host.trim().to_string(),
            port,
            username: self.user.trim().to_string(),
            password: self.pass.clone(),
            secret: self.secret.trim().to_string(),
        }
        .validate()
        .map_err(|e| e.to_string())
    }
}

/// Preview state for a pending sync operation.
#[derive(Debug, Clone)]
pub struct SyncPreviewState {
    pub pair_id: String,
    pub plan: SyncPlan,
    pub confirm_large_delete: bool,
    pub warnings: Vec<String>,
}

/// One-shot transfer slot so async mount tasks can hand live handles into Iced state.
#[derive(Clone)]
pub struct MountHandles {
    inner: Arc<
        Mutex<
            Option<(
                telefiles_providers::LoopbackWebDav,
                telefiles_platform::ManagedMount,
            )>,
        >,
    >,
}

impl MountHandles {
    pub fn new(
        webdav: telefiles_providers::LoopbackWebDav,
        mount: telefiles_platform::ManagedMount,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Some((webdav, mount)))),
        }
    }

    pub fn take(
        &self,
    ) -> Option<(
        telefiles_providers::LoopbackWebDav,
        telefiles_platform::ManagedMount,
    )> {
        self.inner.lock().ok().and_then(|mut g| g.take())
    }
}

impl std::fmt::Debug for MountHandles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MountHandles(..)")
    }
}

#[derive(Debug, Clone)]
pub struct PlayerStreamInfo {
    pub source: String,
    pub stream_token: Option<String>,
    pub loopback: Option<Arc<StreamServer>>,
    pub is_audio: bool,
    pub sub_cues: Vec<SubtitleCue>,
    pub sub_label: String,
    pub compat_hint: Option<CastCompatReport>,
}

type CastSlot = (Arc<StreamServer>, String, ActiveCastSession);

#[derive(Clone)]
pub struct CastHandles {
    inner: Arc<Mutex<Option<CastSlot>>>,
}

impl CastHandles {
    pub fn new(server: Arc<StreamServer>, token: String, session: ActiveCastSession) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Some((server, token, session)))),
        }
    }

    pub fn take(&self) -> Option<CastSlot> {
        self.inner.lock().ok().and_then(|mut g| g.take())
    }
}

impl std::fmt::Debug for CastHandles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CastHandles(..)")
    }
}

#[derive(Clone)]
pub struct OAuthLoopbackInfo {
    pub auth_url: String,
    pub redirect_uri: String,
    pub pkce: telefiles_providers::PkceChallenge,
    listener: Arc<Mutex<Option<tokio::net::TcpListener>>>,
}

impl OAuthLoopbackInfo {
    pub fn new(
        auth_url: String,
        redirect_uri: String,
        pkce: telefiles_providers::PkceChallenge,
        listener: tokio::net::TcpListener,
    ) -> Self {
        Self {
            auth_url,
            redirect_uri,
            pkce,
            listener: Arc::new(Mutex::new(Some(listener))),
        }
    }

    pub fn take_listener(&self) -> Option<tokio::net::TcpListener> {
        self.listener.lock().ok().and_then(|mut g| g.take())
    }
}

impl std::fmt::Debug for OAuthLoopbackInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OAuthLoopbackInfo(..)")
    }
}
