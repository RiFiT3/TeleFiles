use std::fmt;
use thiserror::Error;

/// Unified typed error for TeleFiles core, provider, and platform operations.
/// Secret values (tokens, API hashes, passphrases, encryption keys) must never
/// be interpolated into error messages.
#[derive(Debug, Error)]
pub enum TeleFilesError {
    #[error("I/O error: {context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("Invalid path or filename: {0}")]
    InvalidPath(String),

    #[error("Serialization error: {context}: {source}")]
    Serialization {
        context: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("Database error: {context}: {source}")]
    Database {
        context: String,
        #[source]
        source: rusqlite::Error,
    },

    #[error("Encryption error: {0}")]
    Crypto(String),

    #[error("Key missing: {0}")]
    MissingKey(String),

    #[error("Invalid passphrase or corrupted key backup")]
    InvalidPassphrase,

    #[error("Format error: {0}")]
    Format(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Protected internal item cannot be modified or deleted: {0}")]
    Protected(String),

    #[error("Operation cancelled")]
    Cancelled,

    #[error("Rate limit exceeded; retry after {seconds}s")]
    RateLimited { seconds: u64 },

    #[error("Authentication required: {0}")]
    AuthRequired(String),

    #[error("Authentication rejected by provider ({reason}): {detail}")]
    AuthRejected {
        reason: AuthRejectReason,
        detail: String,
    },

    #[error("Network error: {0}")]
    Network(String),

    #[error("Proxy error: {0}")]
    Proxy(String),

    #[error("Mount error: {0}")]
    Mount(String),

    #[error("External tool unavailable ({tool}): {install_hint}")]
    ToolMissing { tool: String, install_hint: String },

    #[error("External process failed ({tool}): {message}")]
    ProcessFailed { tool: String, message: String },

    #[error("Migration error: {0}")]
    Migration(String),

    #[error("Another TeleFiles instance is already running (PID {pid})")]
    AlreadyRunning { pid: u32 },

    #[error("Unsupported on this platform: {0}")]
    Unsupported(String),

    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthRejectReason {
    InvalidClient,
    SessionRevoked,
    InvalidCredentials,
}

impl fmt::Display for AuthRejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidClient => write!(f, "invalid client credentials"),
            Self::SessionRevoked => write!(f, "session expired or revoked"),
            Self::InvalidCredentials => write!(f, "invalid credentials"),
        }
    }
}

impl TeleFilesError {
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    pub fn json(context: impl Into<String>, source: serde_json::Error) -> Self {
        Self::Serialization {
            context: context.into(),
            source,
        }
    }

    pub fn db(context: impl Into<String>, source: rusqlite::Error) -> Self {
        Self::Database {
            context: context.into(),
            source,
        }
    }

    /// True if the error is likely transient due to connectivity loss.
    pub fn is_network_transient(&self) -> bool {
        matches!(self, Self::Network(_) | Self::RateLimited { .. })
    }

    /// Actionable user-facing guidance paired with the error.
    pub fn user_hint(&self) -> &'static str {
        match self {
            Self::MissingKey(_) => "Import or restore the encryption key in Encryption settings.",
            Self::InvalidPassphrase => "Check spelling, keyboard layout, and try again.",
            Self::RateLimited { .. } => "TeleFiles will pause and retry automatically.",
            Self::AuthRequired(_) | Self::AuthRejected { .. } => {
                "Open Settings -> Accounts to reconnect."
            }
            Self::Network(_) => "Check your internet connection or Telegram proxy settings.",
            Self::Proxy(_) => "Verify the proxy host, port, and secret in Settings -> Proxy.",
            Self::ToolMissing { .. } => "Install the optional tool or leave this feature unused.",
            Self::Mount(_) => {
                "Ensure FUSE/WinFsp and rclone are available and the mount path is free."
            }
            Self::Conflict(_) => "Choose Replace, Keep both, or Skip to resolve the conflict.",
            Self::Protected(_) => {
                "Internal TeleDrive metadata files are protected to prevent data loss."
            }
            Self::AlreadyRunning { .. } => {
                "Close the existing TeleFiles window before launching a new instance."
            }
            _ => "Check Diagnostics in Settings if the problem persists.",
        }
    }
}

pub type Result<T> = std::result::Result<T, TeleFilesError>;
