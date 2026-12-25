use crate::provider::{
    DriveDescriptor, ProgressFn, ProviderState, ProviderStatus, StorageProvider,
};
use aes::cipher::{KeyIvInit, StreamCipher};
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telefiles_core::config::atomic_write;
use telefiles_core::error::{AuthRejectReason, Result, TeleFilesError};
use telefiles_core::gdocs::{FOLDER_MIME, SHORTCUT_MIME, is_google_native_doc, lookup_google_doc};
use telefiles_core::index::{
    DriveKind, IndexNode, IndexStore, base_of, join_path, normalize_path, parent_of,
};
use telefiles_core::keyring_store::{SecretStore, mask_identifier, slots};
use telefiles_core::teledrive::sanitize_name;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

type Aes256Ctr = ctr::Ctr128BE<aes::Aes256>;

const API_BASE: &str = "https://www.googleapis.com/drive/v3";
const UPLOAD_BASE: &str = "https://www.googleapis.com/upload/drive/v3";
const OAUTH_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const FILE_FIELDS: &str = "id,name,mimeType,size,parents,modifiedTime,createdTime,starred,trashed,webViewLink,thumbnailLink,videoMediaMetadata(width,height,durationMillis),imageMediaMetadata(width,height),shortcutDetails(targetId,targetMimeType)";
const UPLOAD_CHUNK_BYTES: usize = 8 * 1024 * 1024; // 8 MiB (multiple of 256 KiB)
const CACHE_VERSION: u32 = 2;

/// Public fixed rclone obfuscation key (MIT, rclone) for importing rclone.conf tokens.
const RCLONE_CRYPT_KEY: [u8; 32] = [
    0x9c, 0x93, 0x5b, 0x48, 0x73, 0x0a, 0x55, 0x4d, 0x6b, 0xfd, 0x7c, 0x63, 0xc8, 0x86, 0xa9, 0x2b,
    0xd3, 0x90, 0x19, 0x8e, 0xb8, 0x12, 0x8a, 0xfb, 0xf4, 0xde, 0x16, 0x2b, 0x8b, 0x95, 0xf6, 0x38,
];

pub fn rclone_obscure_token(plain: &str) -> String {
    let mut iv = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut iv);
    let mut data = plain.as_bytes().to_vec();
    let mut cipher = Aes256Ctr::new(&RCLONE_CRYPT_KEY.into(), &iv.into());
    cipher.apply_keystream(&mut data);
    let mut out = Vec::with_capacity(16 + data.len());
    out.extend_from_slice(&iv);
    out.extend_from_slice(&data);
    URL_SAFE_NO_PAD.encode(out)
}

pub fn rclone_reveal_token(obscured: &str) -> Result<String> {
    let raw = URL_SAFE_NO_PAD
        .decode(obscured.trim_end_matches('='))
        .map_err(|_| TeleFilesError::Format("Invalid base64url rclone token".into()))?;
    if raw.len() < 16 {
        return Err(TeleFilesError::Format(
            "rclone obscured token too short".into(),
        ));
    }
    let mut iv = [0u8; 16];
    iv.copy_from_slice(&raw[..16]);
    let mut data = raw[16..].to_vec();
    let mut cipher = Aes256Ctr::new(&RCLONE_CRYPT_KEY.into(), &iv.into());
    cipher.apply_keystream(&mut data);
    String::from_utf8(data)
        .map_err(|_| TeleFilesError::Format("Invalid UTF-8 in revealed token".into()))
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GDriveAuthMeta {
    pub client_id: String,
    pub email: String,
    pub user_name: String,
    pub expiry_ms: i64,
    pub paused: bool,
    pub client_source: String,
    pub quota_used: Option<u64>,
    pub quota_total: Option<u64>,
    pub rejection_reason: Option<AuthRejectReason>,
    pub rejection_detail: Option<String>,
    pub last_rejection_check_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GDriveCachedItem {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub parents: Vec<String>,
    #[serde(default)]
    pub mtime_ms: i64,
    #[serde(default)]
    pub ctime_ms: i64,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub trashed: bool,
    #[serde(default)]
    pub web_view_link: Option<String>,
    #[serde(default)]
    pub shortcut_target_id: Option<String>,
    #[serde(default)]
    pub shortcut_target_mime: Option<String>,
    #[serde(default)]
    pub thumb_url: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GDriveCache {
    #[serde(default = "default_root")]
    pub root_id: String,
    #[serde(default)]
    pub start_page_token: String,
    #[serde(default)]
    pub synced_at_ms: i64,
    #[serde(default = "default_cache_ver")]
    pub version: u32,
    #[serde(default)]
    pub items: HashMap<String, GDriveCachedItem>,
}

fn default_root() -> String {
    "root".to_string()
}

fn default_cache_ver() -> u32 {
    CACHE_VERSION
}

impl Default for GDriveCache {
    fn default() -> Self {
        Self {
            root_id: default_root(),
            start_page_token: String::new(),
            synced_at_ms: 0,
            version: CACHE_VERSION,
            items: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PkceChallenge {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl PkceChallenge {
    pub fn generate() -> Self {
        let mut raw = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw);
        let verifier = URL_SAFE_NO_PAD.encode(raw);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut st = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut st);
        let state = URL_SAFE_NO_PAD.encode(st);
        Self {
            verifier,
            challenge,
            state,
        }
    }
}

struct InnerState {
    auth: GDriveAuthMeta,
    cache: GDriveCache,
    access_token: String,
    refresh_token: String,
    client_secret: String,
    last_error: String,
}

pub struct GoogleDriveProvider {
    pub drive_id: String,
    api_base: String,
    upload_base: String,
    token_url: String,
    data_dir: std::path::PathBuf,
    secrets: Arc<SecretStore>,
    http: Client,
    inner: Mutex<InnerState>,
}

impl GoogleDriveProvider {
    pub fn new(data_dir: &Path, secrets: Arc<SecretStore>) -> Self {
        Self::with_endpoints(data_dir, secrets, API_BASE, UPLOAD_BASE, OAUTH_TOKEN_URL)
    }

    pub fn with_endpoints(
        data_dir: &Path,
        secrets: Arc<SecretStore>,
        api_base: &str,
        upload_base: &str,
        token_url: &str,
    ) -> Self {
        let auth: GDriveAuthMeta = std::fs::read_to_string(data_dir.join("gdrive-meta.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut cache: GDriveCache = std::fs::read_to_string(data_dir.join("gdrive-cache.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if cache.version != CACHE_VERSION {
            cache.start_page_token.clear();
            cache.version = CACHE_VERSION;
        }
        let access_token = secrets
            .get(slots::GDRIVE_ACCESS_TOKEN)
            .ok()
            .flatten()
            .unwrap_or_default();
        let refresh_token = secrets
            .get(slots::GDRIVE_REFRESH_TOKEN)
            .ok()
            .flatten()
            .unwrap_or_default();
        let client_secret = secrets
            .get(slots::GDRIVE_CLIENT_SECRET)
            .ok()
            .flatten()
            .unwrap_or_default();
        let client_id = if !auth.client_id.is_empty() {
            auth.client_id.clone()
        } else {
            secrets
                .get(slots::GDRIVE_CLIENT_ID)
                .ok()
                .flatten()
                .unwrap_or_default()
        };
        let mut auth = auth;
        auth.client_id = client_id;

        let http = Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();

        Self {
            drive_id: "gdrive".to_string(),
            api_base: api_base.trim_end_matches('/').to_string(),
            upload_base: upload_base.trim_end_matches('/').to_string(),
            token_url: token_url.to_string(),
            data_dir: data_dir.to_path_buf(),
            secrets,
            http,
            inner: Mutex::new(InnerState {
                auth,
                cache,
                access_token,
                refresh_token,
                client_secret,
                last_error: String::new(),
            }),
        }
    }

    pub fn save_credentials(&self, client_id: &str, client_secret: &str) -> Result<()> {
        let cid = client_id.trim();
        let csec = client_secret.trim();
        if cid.is_empty() || csec.is_empty() {
            return Err(TeleFilesError::AuthRequired(
                "Both Google Client ID and Client Secret are required.".into(),
            ));
        }
        self.secrets.set(slots::GDRIVE_CLIENT_ID, cid)?;
        self.secrets.set(slots::GDRIVE_CLIENT_SECRET, csec)?;
        let mut st = self.inner.lock().unwrap();
        st.auth.client_id = cid.to_string();
        st.auth.client_source = "custom".to_string();
        st.auth.rejection_reason = None;
        st.auth.rejection_detail = None;
        st.client_secret = csec.to_string();
        self.persist_meta(&st.auth)
    }

    /// Sets tokens directly (used after OAuth callback, rclone import, or tests).
    pub fn set_tokens(
        &self,
        access_token: &str,
        refresh_token: &str,
        expiry_ms: i64,
        email: &str,
        source: &str,
    ) -> Result<()> {
        self.secrets.set(slots::GDRIVE_ACCESS_TOKEN, access_token)?;
        if !refresh_token.is_empty() {
            self.secrets
                .set(slots::GDRIVE_REFRESH_TOKEN, refresh_token)?;
        }
        let mut st = self.inner.lock().unwrap();
        st.access_token = access_token.to_string();
        if !refresh_token.is_empty() {
            st.refresh_token = refresh_token.to_string();
        }
        st.auth.expiry_ms = expiry_ms;
        if !email.is_empty() {
            st.auth.email = email.to_string();
        }
        st.auth.client_source = source.to_string();
        st.auth.rejection_reason = None;
        st.auth.rejection_detail = None;
        st.auth.paused = false;
        st.last_error.clear();
        self.persist_meta(&st.auth)
    }

    pub fn build_oauth_url(&self, redirect_uri: &str, pkce: &PkceChallenge) -> Result<String> {
        let client_id = self.inner.lock().unwrap().auth.client_id.clone();
        if client_id.is_empty() {
            return Err(TeleFilesError::AuthRequired(
                "Configure your Google OAuth Client ID and Client Secret first.".into(),
            ));
        }
        let mut url = url::Url::parse(OAUTH_AUTH_URL).unwrap();
        url.query_pairs_mut()
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_type", "code")
            .append_pair(
                "scope",
                "https://www.googleapis.com/auth/drive email profile",
            )
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent")
            .append_pair("code_challenge", &pkce.challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &pkce.state);
        Ok(url.to_string())
    }

    pub async fn exchange_oauth_code(
        &self,
        code: &str,
        redirect_uri: &str,
        pkce_verifier: &str,
    ) -> Result<()> {
        let (client_id, client_secret) = {
            let st = self.inner.lock().unwrap();
            (st.auth.client_id.clone(), st.client_secret.clone())
        };
        let resp = self
            .http
            .post(&self.token_url)
            .form(&[
                ("code", code),
                ("client_id", &client_id),
                ("client_secret", &client_secret),
                ("redirect_uri", redirect_uri),
                ("grant_type", "authorization_code"),
                ("code_verifier", pkce_verifier),
            ])
            .send()
            .await
            .map_err(|e| {
                TeleFilesError::Network(format!("Google OAuth token exchange failed: {e}"))
            })?;
        let status = resp.status();
        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Invalid OAuth JSON: {e}")))?;
        if !status.is_success() {
            let err_code = json
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("oauth_error");
            let desc = json
                .get("error_description")
                .and_then(|v| v.as_str())
                .unwrap_or(err_code);
            return Err(TeleFilesError::AuthRejected {
                reason: AuthRejectReason::InvalidCredentials,
                detail: desc.to_string(),
            });
        }
        let access = json
            .get("access_token")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let refresh = json
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let expires_in = json
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3600);
        let expiry_ms = chrono::Utc::now().timestamp_millis() + expires_in * 1000 - 60_000;
        self.set_tokens(access, refresh, expiry_ms, "", "custom")?;
        let _ = self.fetch_about().await;
        Ok(())
    }

    /// Binds a temporary `127.0.0.1:0` loopback listener for automatic Desktop OAuth sign-in
    /// (replacing deprecated `urn:ietf:wg:oauth:2.0:oob`). Returns `(auth_url, redirect_uri, pkce, listener)`.
    pub async fn bind_oauth_loopback(
        &self,
    ) -> Result<(String, String, PkceChallenge, tokio::net::TcpListener)> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| TeleFilesError::io("binding Google OAuth loopback port", e))?;
        let port = listener
            .local_addr()
            .map_err(|e| TeleFilesError::io("reading Google OAuth loopback port", e))?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}/oauth/callback");
        let pkce = PkceChallenge::generate();
        let auth_url = self.build_oauth_url(&redirect_uri, &pkce)?;
        Ok((auth_url, redirect_uri, pkce, listener))
    }

    /// Waits for Google's redirect on `listener`, validates `state` in constant time,
    /// renders a clean browser confirmation page, and exchanges the code for tokens.
    pub async fn complete_oauth_loopback(
        &self,
        listener: tokio::net::TcpListener,
        redirect_uri: &str,
        pkce: &PkceChallenge,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<()> {
        use subtle::ConstantTimeEq;
        use tokio::io::AsyncBufReadExt;

        let deadline = tokio::time::sleep(Duration::from_secs(300));
        tokio::pin!(deadline);

        loop {
            let (stream, _) = tokio::select! {
                _ = &mut deadline => {
                    return Err(TeleFilesError::AuthRequired("Google OAuth sign-in timed out after 5 minutes.".into()));
                }
                _ = cancel.changed() => {
                    if *cancel.borrow() {
                        return Err(TeleFilesError::Cancelled);
                    }
                    continue;
                }
                accepted = listener.accept() => {
                    accepted.map_err(|e| TeleFilesError::io("accepting Google OAuth callback", e))?
                }
            };

            let mut reader = tokio::io::BufReader::new(stream);
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).await.unwrap_or(0) == 0 {
                continue;
            }
            // Drain headers up to 16 KiB so the browser receives a clean HTTP response.
            let mut drained = 0usize;
            loop {
                let mut h = String::new();
                let n = reader.read_line(&mut h).await.unwrap_or(0);
                drained += n;
                if n == 0 || h == "\r\n" || h == "\n" || drained > 16384 {
                    break;
                }
            }
            let target = req_line.split_whitespace().nth(1).unwrap_or("/");
            if target.starts_with("/favicon") {
                let mut s = reader.into_inner();
                write_oauth_html(&mut s, "404 Not Found", "Not found", "No icon here.", false)
                    .await;
                continue;
            }
            let parsed = url::Url::parse(&format!("http://127.0.0.1{target}"))
                .map_err(|_| TeleFilesError::Format("Invalid OAuth callback URL.".into()))?;
            let mut code = None;
            let mut state = None;
            let mut oauth_err = None;
            for (k, v) in parsed.query_pairs() {
                match k.as_ref() {
                    "code" => code = Some(v.into_owned()),
                    "state" => state = Some(v.into_owned()),
                    "error" => oauth_err = Some(v.into_owned()),
                    "error_description" => {
                        oauth_err = Some(v.into_owned());
                    }
                    _ => {}
                }
            }
            let mut s = reader.into_inner();
            if let Some(err) = oauth_err {
                write_oauth_html(
                    &mut s,
                    "400 Bad Request",
                    "Google sign-in cancelled",
                    &format!("Google returned: {}", escape_html_text(&err)),
                    false,
                )
                .await;
                return Err(TeleFilesError::AuthRejected {
                    reason: AuthRejectReason::InvalidCredentials,
                    detail: err,
                });
            }
            let got_state = state.unwrap_or_default();
            if !bool::from(got_state.as_bytes().ct_eq(pkce.state.as_bytes())) {
                write_oauth_html(
                    &mut s,
                    "400 Bad Request",
                    "Security check failed",
                    "The OAuth state token did not match. Return to TeleFiles and try again.",
                    false,
                )
                .await;
                return Err(TeleFilesError::AuthRejected {
                    reason: AuthRejectReason::InvalidCredentials,
                    detail: "OAuth state mismatch (CSRF check failed).".into(),
                });
            }
            let Some(code) = code.filter(|c| !c.trim().is_empty()) else {
                write_oauth_html(
                    &mut s,
                    "400 Bad Request",
                    "Missing authorization code",
                    "Google did not return an authorization code. Please retry in TeleFiles.",
                    false,
                )
                .await;
                return Err(TeleFilesError::AuthRequired(
                    "OAuth callback did not contain a code.".into(),
                ));
            };

            let res = self
                .exchange_oauth_code(&code, redirect_uri, &pkce.verifier)
                .await;
            match res {
                Ok(()) => {
                    write_oauth_html(
                        &mut s,
                        "200 OK",
                        "TeleFiles is connected",
                        "Google Drive authorization succeeded. You can close this browser tab and return to TeleFiles.",
                        true,
                    )
                    .await;
                    return Ok(());
                }
                Err(e) => {
                    write_oauth_html(
                        &mut s,
                        "500 Internal Server Error",
                        "Could not finish sign-in",
                        &escape_html_text(&e.to_string()),
                        false,
                    )
                    .await;
                    return Err(e);
                }
            }
        }
    }

    pub fn disconnect(&self) -> Result<()> {
        let _ = self.secrets.delete(slots::GDRIVE_ACCESS_TOKEN);
        let _ = self.secrets.delete(slots::GDRIVE_REFRESH_TOKEN);
        let mut st = self.inner.lock().unwrap();
        st.access_token.clear();
        st.refresh_token.clear();
        st.auth.expiry_ms = 0;
        st.auth.email.clear();
        st.auth.user_name.clear();
        st.auth.quota_used = None;
        st.auth.quota_total = None;
        st.auth.rejection_reason = None;
        st.auth.rejection_detail = None;
        self.persist_meta(&st.auth)
    }

    pub fn masked_client_id(&self) -> String {
        mask_identifier(&self.inner.lock().unwrap().auth.client_id)
    }

    pub fn access_token_snapshot(&self) -> Option<String> {
        let tok = self.inner.lock().unwrap().access_token.clone();
        if tok.is_empty() { None } else { Some(tok) }
    }

    fn persist_meta(&self, auth: &GDriveAuthMeta) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(auth)
            .map_err(|e| TeleFilesError::json("serializing gdrive-meta.json", e))?;
        atomic_write(&self.data_dir.join("gdrive-meta.json"), &bytes, true)
    }

    fn persist_cache(&self, cache: &GDriveCache) {
        if let Ok(bytes) = serde_json::to_vec(cache) {
            let _ = atomic_write(&self.data_dir.join("gdrive-cache.json"), &bytes, false);
        }
    }

    async fn ensure_access_token(&self) -> Result<String> {
        let now = chrono::Utc::now().timestamp_millis();
        let (access, refresh, expiry, client_id, client_secret, rej_reason, rej_checked) = {
            let st = self.inner.lock().unwrap();
            (
                st.access_token.clone(),
                st.refresh_token.clone(),
                st.auth.expiry_ms,
                st.auth.client_id.clone(),
                st.client_secret.clone(),
                st.auth.rejection_reason,
                st.auth.last_rejection_check_ms,
            )
        };
        if let Some(reason) = rej_reason
            && now - rej_checked < 60_000
        {
            return Err(TeleFilesError::AuthRejected {
                reason,
                detail: "Reconnect Google Drive in Settings -> Accounts.".into(),
            });
        }
        if !access.is_empty() && expiry > now + 30_000 {
            return Ok(access);
        }
        if refresh.is_empty() {
            if !access.is_empty() {
                return Ok(access);
            }
            return Err(TeleFilesError::AuthRequired(
                "Google Drive is not signed in.".into(),
            ));
        }
        if client_id.is_empty() || client_secret.is_empty() {
            return Err(TeleFilesError::AuthRequired(
                "Missing Google OAuth Client ID/Secret to refresh session.".into(),
            ));
        }

        let resp = self
            .http
            .post(&self.token_url)
            .form(&[
                ("client_id", client_id.as_str()),
                ("client_secret", client_secret.as_str()),
                ("refresh_token", refresh.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Token refresh failed: {e}")))?;

        let status = resp.status();
        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Invalid token refresh JSON: {e}")))?;

        if !status.is_success() {
            let err_code = body.get("error").and_then(|v| v.as_str()).unwrap_or("");
            let detail = body
                .get("error_description")
                .and_then(|v| v.as_str())
                .unwrap_or(err_code)
                .to_string();
            let reason = match err_code {
                "invalid_client" | "unauthorized_client" | "deleted_client" | "disabled_client" => {
                    Some(AuthRejectReason::InvalidClient)
                }
                "invalid_grant" | "admin_policy_enforced" | "access_denied" => {
                    Some(AuthRejectReason::SessionRevoked)
                }
                _ => None,
            };
            if let Some(r) = reason {
                let mut st = self.inner.lock().unwrap();
                st.access_token.clear();
                st.auth.expiry_ms = 0;
                st.auth.rejection_reason = Some(r);
                st.auth.rejection_detail = Some(detail.clone());
                st.auth.last_rejection_check_ms = now;
                let _ = self.persist_meta(&st.auth);
                return Err(TeleFilesError::AuthRejected { reason: r, detail });
            }
            return Err(TeleFilesError::Network(format!(
                "Token refresh HTTP {status}: {detail}"
            )));
        }

        let new_access = body
            .get("access_token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let expires_in = body
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3600);
        let new_expiry = now + expires_in * 1000 - 60_000;
        let _ = self.secrets.set(slots::GDRIVE_ACCESS_TOKEN, &new_access);
        let mut st = self.inner.lock().unwrap();
        st.access_token = new_access.clone();
        st.auth.expiry_ms = new_expiry;
        st.auth.rejection_reason = None;
        st.auth.rejection_detail = None;
        let _ = self.persist_meta(&st.auth);
        Ok(new_access)
    }

    async fn fetch_about(&self) -> Result<()> {
        let token = self.ensure_access_token().await?;
        let resp = self
            .http
            .get(format!(
                "{}/about?fields=user(emailAddress,displayName),storageQuota(limit,usage)",
                self.api_base
            ))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Google Drive about failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Google Drive about returned {}",
                resp.status()
            )));
        }
        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Invalid about response: {e}")))?;
        let mut st = self.inner.lock().unwrap();
        if let Some(u) = json.get("user") {
            if let Some(email) = u.get("emailAddress").and_then(|v| v.as_str()) {
                st.auth.email = email.to_string();
            }
            if let Some(name) = u.get("displayName").and_then(|v| v.as_str()) {
                st.auth.user_name = name.to_string();
            }
        }
        if let Some(q) = json.get("storageQuota") {
            st.auth.quota_used = q
                .get("usage")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse().ok());
            st.auth.quota_total = q
                .get("limit")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse().ok());
        }
        let _ = self.persist_meta(&st.auth);
        Ok(())
    }

    fn parse_item(val: &serde_json::Value) -> Option<GDriveCachedItem> {
        let id = val.get("id")?.as_str()?.to_string();
        let name = val
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Untitled")
            .to_string();
        let mime_type = val
            .get("mimeType")
            .and_then(|v| v.as_str())
            .unwrap_or("application/octet-stream")
            .to_string();
        let size = val
            .get("size")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u64>().ok())
            .or_else(|| val.get("size").and_then(|v| v.as_u64()))
            .unwrap_or(0);
        let parents = val
            .get("parents")
            .and_then(|p| p.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let parse_ts = |k: &str| {
            val.get(k)
                .and_then(|v| v.as_str())
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.timestamp_millis())
                .unwrap_or(0)
        };
        let sc = val.get("shortcutDetails");
        let vm = val.get("videoMediaMetadata");
        let im = val.get("imageMediaMetadata");
        let duration_ms = vm.and_then(|v| v.get("durationMillis")).and_then(|d| {
            d.as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| d.as_u64())
        });
        let width = vm
            .and_then(|v| v.get("width"))
            .or_else(|| im.and_then(|i| i.get("width")))
            .and_then(|n| n.as_u64())
            .map(|n| n as u32);
        let height = vm
            .and_then(|v| v.get("height"))
            .or_else(|| im.and_then(|i| i.get("height")))
            .and_then(|n| n.as_u64())
            .map(|n| n as u32);
        Some(GDriveCachedItem {
            id,
            name,
            mime_type,
            size,
            parents,
            mtime_ms: parse_ts("modifiedTime"),
            ctime_ms: parse_ts("createdTime"),
            starred: val
                .get("starred")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            trashed: val
                .get("trashed")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            web_view_link: val
                .get("webViewLink")
                .and_then(|v| v.as_str())
                .map(String::from),
            shortcut_target_id: sc
                .and_then(|s| s.get("targetId"))
                .and_then(|v| v.as_str())
                .map(String::from),
            shortcut_target_mime: sc
                .and_then(|s| s.get("targetMimeType"))
                .and_then(|v| v.as_str())
                .map(String::from),
            thumb_url: val
                .get("thumbnailLink")
                .and_then(|v| v.as_str())
                .map(String::from),
            duration_ms,
            width,
            height,
        })
    }

    fn rebuild_index(&self, cache: &GDriveCache, index: &mut IndexStore) {
        index.reset();
        let root_id = cache.root_id.as_str();
        let mut path_cache: HashMap<String, String> = HashMap::new();
        path_cache.insert(root_id.to_string(), "/".to_string());

        fn resolve_path(
            id: &str,
            cache: &GDriveCache,
            memo: &mut HashMap<String, String>,
            visiting: &mut HashSet<String>,
        ) -> Option<String> {
            if let Some(p) = memo.get(id) {
                return Some(p.clone());
            }
            if !visiting.insert(id.to_string()) {
                return None;
            }
            let item = cache.items.get(id)?;
            if item.trashed {
                visiting.remove(id);
                return None;
            }
            let parent_path = match item.parents.first() {
                Some(pid) if pid == cache.root_id.as_str() => "/".to_string(),
                Some(pid) => resolve_path(pid, cache, memo, visiting)?,
                None => {
                    visiting.remove(id);
                    return None;
                }
            };
            visiting.remove(id);
            let mut safe = sanitize_name(&item.name);
            if is_google_native_doc(&item.mime_type) {
                let doc = lookup_google_doc(&item.mime_type);
                if let Some(ext) = doc.export_ext
                    && !safe.to_ascii_lowercase().ends_with(ext)
                {
                    safe.push_str(ext);
                }
            }
            let full = join_path(&parent_path, &safe);
            memo.insert(id.to_string(), full.clone());
            Some(full)
        }

        let mut visiting = HashSet::new();
        let mut items: Vec<&GDriveCachedItem> = cache.items.values().collect();
        items.sort_by_key(|it| it.mime_type != FOLDER_MIME);

        for item in items {
            if item.trashed {
                let mut node = if item.mime_type == FOLDER_MIME {
                    IndexNode::dir(
                        &self.drive_id,
                        &format!("/.trash/{}", sanitize_name(&item.name)),
                        item.mtime_ms,
                    )
                } else {
                    IndexNode::file(
                        &self.drive_id,
                        &format!("/.trash/{}", sanitize_name(&item.name)),
                        item.size,
                        item.mtime_ms,
                    )
                };
                node.trashed_at_ms = Some(item.mtime_ms.max(1));
                node.remote_id = Some(item.id.clone());
                node.favorite = item.starred;
                index.upsert(node);
                continue;
            }
            let Some(full_path) = resolve_path(&item.id, cache, &mut path_cache, &mut visiting)
            else {
                continue;
            };
            if item.mime_type == FOLDER_MIME {
                let mut node = IndexNode::dir(&self.drive_id, &full_path, item.mtime_ms);
                node.remote_id = Some(item.id.clone());
                node.favorite = item.starred;
                node.web_view_link = item.web_view_link.clone();
                index.upsert(node);
            } else {
                let is_shortcut = item.mime_type == SHORTCUT_MIME;
                let mut node =
                    IndexNode::file(&self.drive_id, &full_path, item.size, item.mtime_ms);
                node.ctime_ms = item.ctime_ms;
                node.remote_id = if is_shortcut {
                    item.shortcut_target_id
                        .clone()
                        .or_else(|| Some(item.id.clone()))
                } else {
                    Some(item.id.clone())
                };
                node.favorite = item.starred;
                node.web_view_link = item.web_view_link.clone();
                node.thumb_url = item.thumb_url.clone();
                node.duration_ms = item.duration_ms;
                node.width = item.width;
                node.height = item.height;
                if is_google_native_doc(&item.mime_type) {
                    node.google_mime = Some(item.mime_type.clone());
                } else {
                    node.mime = item.mime_type.clone();
                }
                index.upsert(node);
            }
        }
    }

    async fn resolve_remote_folder_id(&self, path: &str, index: &IndexStore) -> Result<String> {
        let norm = normalize_path(path);
        if norm == "/" {
            return Ok(self.inner.lock().unwrap().cache.root_id.clone());
        }
        if let Some(node) = index.get(&norm)
            && let Some(ref rid) = node.remote_id
        {
            return Ok(rid.clone());
        }
        Err(TeleFilesError::NotFound(format!(
            "Remote folder not found: {norm}"
        )))
    }

    fn require_remote_id(path: &str, index: &IndexStore) -> Result<String> {
        let norm = normalize_path(path);
        index
            .get(&norm)
            .and_then(|n| n.remote_id.clone())
            .ok_or_else(|| TeleFilesError::NotFound(format!("No Google Drive ID for {norm}")))
    }
}

#[async_trait]
impl StorageProvider for GoogleDriveProvider {
    fn descriptor(&self) -> DriveDescriptor {
        let st = self.inner.lock().unwrap();
        let connected = !st.refresh_token.is_empty() || !st.access_token.is_empty();
        DriveDescriptor {
            id: self.drive_id.clone(),
            kind: DriveKind::GoogleDrive,
            label: "Google Drive".to_string(),
            subtitle: if st.auth.email.is_empty() {
                "Not signed in".to_string()
            } else {
                st.auth.email.clone()
            },
            encrypted_default: false,
            connected,
            compatible_teledrive: false,
        }
    }

    fn status(&self) -> ProviderStatus {
        let st = self.inner.lock().unwrap();
        let has_account = !st.refresh_token.is_empty() || !st.access_token.is_empty();
        let state = if !has_account {
            ProviderState::Disconnected
        } else if st.auth.paused {
            ProviderState::Paused
        } else if st.auth.rejection_reason.is_some() {
            ProviderState::AuthRejected
        } else {
            ProviderState::Connected
        };
        let message = match state {
            ProviderState::Disconnected => {
                "Sign in with Google OAuth in Settings -> Accounts".into()
            }
            ProviderState::Paused => "Account paused".into(),
            ProviderState::AuthRejected => st
                .auth
                .rejection_detail
                .clone()
                .unwrap_or_else(|| "Google rejected the saved credentials".into()),
            ProviderState::Connected => {
                if st.last_error.is_empty() {
                    "Connected".into()
                } else {
                    st.last_error.clone()
                }
            }
            _ => String::new(),
        };
        ProviderStatus {
            state,
            message,
            account_label: st.auth.email.clone(),
            quota_used: st.auth.quota_used,
            quota_total: st.auth.quota_total,
        }
    }

    async fn sync(&self, index: &mut IndexStore, full: bool) -> Result<usize> {
        let token = self.ensure_access_token().await?;
        let start_token = {
            let st = self.inner.lock().unwrap();
            if full || st.cache.start_page_token.is_empty() {
                None
            } else {
                Some(st.cache.start_page_token.clone())
            }
        };

        let mut changes_applied = 0usize;
        if let Some(mut page_tok) = start_token {
            // Incremental delta sync via changes.list
            let mut updated_items = Vec::new();
            let mut removed_ids = Vec::new();
            let mut new_start = page_tok.clone();
            loop {
                let url = format!(
                    "{}/changes?pageToken={}&pageSize=1000&fields=nextPageToken,newStartPageToken,changes(fileId,removed,file({FILE_FIELDS}))",
                    self.api_base, page_tok
                );
                let resp = self
                    .http
                    .get(&url)
                    .bearer_auth(&token)
                    .send()
                    .await
                    .map_err(|e| {
                        TeleFilesError::Network(format!("Google Drive changes.list failed: {e}"))
                    })?;
                if !resp.status().is_success() {
                    return Err(TeleFilesError::Network(format!(
                        "Google Drive changes.list HTTP {}",
                        resp.status()
                    )));
                }
                let json: serde_json::Value = resp
                    .json()
                    .await
                    .map_err(|e| TeleFilesError::Network(format!("Invalid changes JSON: {e}")))?;
                if let Some(changes) = json.get("changes").and_then(|c| c.as_array()) {
                    for ch in changes {
                        let fid = ch.get("fileId").and_then(|v| v.as_str()).unwrap_or("");
                        let removed = ch.get("removed").and_then(|v| v.as_bool()).unwrap_or(false);
                        if removed {
                            removed_ids.push(fid.to_string());
                            changes_applied += 1;
                        } else if let Some(file) = ch.get("file").and_then(Self::parse_item) {
                            updated_items.push(file);
                            changes_applied += 1;
                        }
                    }
                }
                if let Some(next) = json.get("nextPageToken").and_then(|v| v.as_str()) {
                    page_tok = next.to_string();
                } else {
                    if let Some(nst) = json.get("newStartPageToken").and_then(|v| v.as_str()) {
                        new_start = nst.to_string();
                    }
                    break;
                }
            }
            let cache_clone = {
                let mut st = self.inner.lock().unwrap();
                for rid in removed_ids {
                    st.cache.items.remove(&rid);
                }
                for item in updated_items {
                    st.cache.items.insert(item.id.clone(), item);
                }
                st.cache.start_page_token = new_start;
                st.cache.synced_at_ms = chrono::Utc::now().timestamp_millis();
                st.last_error.clear();
                st.cache.clone()
            };
            self.persist_cache(&cache_clone);
            self.rebuild_index(&cache_clone, index);
        } else {
            // Full initial scan
            let root_resp = self
                .http
                .get(format!("{}/files/root?fields=id", self.api_base))
                .bearer_auth(&token)
                .send()
                .await
                .map_err(|e| {
                    TeleFilesError::Network(format!("Google Drive root lookup failed: {e}"))
                })?;
            let root_id = if root_resp.status().is_success() {
                root_resp
                    .json::<serde_json::Value>()
                    .await
                    .ok()
                    .and_then(|j| j.get("id").and_then(|v| v.as_str()).map(String::from))
                    .unwrap_or_else(|| "root".to_string())
            } else {
                "root".to_string()
            };

            let mut items = HashMap::new();
            let mut page_token: Option<String> = None;
            loop {
                let mut url = format!(
                    "{}/files?pageSize=1000&q=trashed%3Dfalse&fields=nextPageToken,files({FILE_FIELDS})",
                    self.api_base
                );
                if let Some(ref pt) = page_token {
                    url.push_str(&format!("&pageToken={pt}"));
                }
                let resp = self
                    .http
                    .get(&url)
                    .bearer_auth(&token)
                    .send()
                    .await
                    .map_err(|e| {
                        TeleFilesError::Network(format!("Google Drive list failed: {e}"))
                    })?;
                if !resp.status().is_success() {
                    return Err(TeleFilesError::Network(format!(
                        "Google Drive files.list HTTP {}",
                        resp.status()
                    )));
                }
                let json: serde_json::Value = resp
                    .json()
                    .await
                    .map_err(|e| TeleFilesError::Network(format!("Invalid files JSON: {e}")))?;
                if let Some(arr) = json.get("files").and_then(|f| f.as_array()) {
                    for val in arr {
                        if let Some(it) = Self::parse_item(val) {
                            items.insert(it.id.clone(), it);
                            changes_applied += 1;
                        }
                    }
                }
                page_token = json
                    .get("nextPageToken")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                if page_token.is_none() {
                    break;
                }
            }

            let tok_resp = self
                .http
                .get(format!("{}/changes/startPageToken", self.api_base))
                .bearer_auth(&token)
                .send()
                .await
                .map_err(|e| TeleFilesError::Network(format!("startPageToken failed: {e}")))?;
            let start_page_token = tok_resp
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|j| {
                    j.get("startPageToken")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                })
                .unwrap_or_default();

            let cache_clone = {
                let mut st = self.inner.lock().unwrap();
                st.cache = GDriveCache {
                    root_id,
                    start_page_token,
                    synced_at_ms: chrono::Utc::now().timestamp_millis(),
                    version: CACHE_VERSION,
                    items,
                };
                st.last_error.clear();
                st.cache.clone()
            };
            self.persist_cache(&cache_clone);
            self.rebuild_index(&cache_clone, index);
            let _ = self.fetch_about().await;
        }
        Ok(changes_applied)
    }

    async fn mkdir(&self, path: &str, index: &mut IndexStore) -> Result<IndexNode> {
        let norm = normalize_path(path);
        let name = base_of(&norm);
        let parent_id = self
            .resolve_remote_folder_id(&parent_of(&norm), index)
            .await?;
        let token = self.ensure_access_token().await?;
        let body = serde_json::json!({
            "name": name,
            "mimeType": FOLDER_MIME,
            "parents": [parent_id],
        });
        let resp = self
            .http
            .post(format!("{}/files?fields={FILE_FIELDS}", self.api_base))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Google Drive mkdir failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Google Drive mkdir HTTP {}",
                resp.status()
            )));
        }
        let val: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Invalid mkdir JSON: {e}")))?;
        let item = Self::parse_item(&val)
            .ok_or_else(|| TeleFilesError::Format("Missing created folder metadata".into()))?;
        let mut node = IndexNode::dir(&self.drive_id, &norm, item.mtime_ms);
        node.remote_id = Some(item.id.clone());
        let cache_clone = {
            let mut st = self.inner.lock().unwrap();
            st.cache.items.insert(item.id.clone(), item);
            st.cache.clone()
        };
        self.persist_cache(&cache_clone);
        index.upsert(node.clone());
        Ok(node)
    }

    async fn upload_file(
        &self,
        local_path: &Path,
        remote_dir: &str,
        file_name: &str,
        _encrypt: bool,
        index: &mut IndexStore,
        cancel: watch::Receiver<bool>,
        progress: ProgressFn,
    ) -> Result<IndexNode> {
        let meta = tokio::fs::metadata(local_path)
            .await
            .map_err(|e| TeleFilesError::io("stat upload file", e))?;
        let total = meta.len();
        let parent_id = self.resolve_remote_folder_id(remote_dir, index).await?;
        let token = self.ensure_access_token().await?;

        // 1. Initiate resumable upload session
        let init_body = serde_json::json!({
            "name": file_name,
            "parents": [parent_id],
        });
        let init_resp = self
            .http
            .post(format!(
                "{}/files?uploadType=resumable&fields={FILE_FIELDS}",
                self.upload_base
            ))
            .bearer_auth(&token)
            .header("X-Upload-Content-Length", total.to_string())
            .json(&init_body)
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Upload init failed: {e}")))?;
        if !init_resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Upload init HTTP {}",
                init_resp.status()
            )));
        }
        let session_url = init_resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(String::from)
            .ok_or_else(|| {
                TeleFilesError::Network("Missing Location header for resumable upload".into())
            })?;

        // 2. Stream 8 MiB chunks with bounded RAM and cancellation checks
        let mut file = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| TeleFilesError::io("opening upload source", e))?;
        let mut buf = vec![0u8; UPLOAD_CHUNK_BYTES.min((total as usize).max(1))];
        let mut offset = 0u64;
        let final_json: serde_json::Value = if total == 0 {
            let resp = self
                .http
                .put(&session_url)
                .header("Content-Range", "bytes */0")
                .body(Vec::new())
                .send()
                .await
                .map_err(|e| TeleFilesError::Network(format!("Empty upload failed: {e}")))?;
            resp.json()
                .await
                .map_err(|e| TeleFilesError::Network(format!("Invalid upload JSON: {e}")))?
        } else {
            loop {
                if *cancel.borrow() {
                    return Err(TeleFilesError::Cancelled);
                }
                let n = file
                    .read(&mut buf)
                    .await
                    .map_err(|e| TeleFilesError::io("reading upload chunk", e))?;
                if n == 0 {
                    return Err(TeleFilesError::Network(
                        "Unexpected EOF during upload".into(),
                    ));
                }
                let end = offset + n as u64 - 1;
                let resp = self
                    .http
                    .put(&session_url)
                    .header("Content-Range", format!("bytes {offset}-{end}/{total}"))
                    .header("Content-Length", n.to_string())
                    .body(buf[..n].to_vec())
                    .send()
                    .await
                    .map_err(|e| TeleFilesError::Network(format!("Chunk upload failed: {e}")))?;
                offset += n as u64;
                progress(offset, total);
                let status = resp.status().as_u16();
                if status == 200 || status == 201 {
                    break resp.json().await.map_err(|e| {
                        TeleFilesError::Network(format!("Invalid upload final JSON: {e}"))
                    })?;
                }
                if status != 308 {
                    return Err(TeleFilesError::Network(format!(
                        "Chunk upload HTTP {status}"
                    )));
                }
            }
        };

        let item = Self::parse_item(&final_json).ok_or_else(|| {
            TeleFilesError::Format("Upload response missing file metadata".into())
        })?;
        let full_path = join_path(remote_dir, file_name);
        let mut node = IndexNode::file(
            &self.drive_id,
            &full_path,
            item.size.max(total),
            item.mtime_ms,
        );
        node.remote_id = Some(item.id.clone());
        let cache_clone = {
            let mut st = self.inner.lock().unwrap();
            st.cache.items.insert(item.id.clone(), item);
            st.cache.clone()
        };
        self.persist_cache(&cache_clone);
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
        let rid = node
            .remote_id
            .as_deref()
            .ok_or_else(|| TeleFilesError::NotFound("Missing Google Drive file ID".into()))?;
        let token = self.ensure_access_token().await?;
        let url = if let Some(ref gmime) = node.google_mime {
            let doc = lookup_google_doc(gmime);
            let export_mime = doc.export_mime.ok_or_else(|| {
                TeleFilesError::Unsupported(
                    "This Google file type must be opened in a browser".into(),
                )
            })?;
            format!(
                "{}/files/{rid}/export?mimeType={}",
                self.api_base,
                url::form_urlencoded::byte_serialize(export_mime.as_bytes()).collect::<String>()
            )
        } else {
            format!("{}/files/{rid}?alt=media", self.api_base)
        };
        let mut resp = self
            .http
            .get(&url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Download failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Download HTTP {}",
                resp.status()
            )));
        }
        let total = resp.content_length().unwrap_or(node.size);
        let tmp = local_dest.with_extension("part");
        let mut out = tokio::fs::File::create(&tmp)
            .await
            .map_err(|e| TeleFilesError::io("creating download temp file", e))?;
        let mut written = 0u64;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Stream read error: {e}")))?
        {
            if *cancel.borrow() {
                drop(out);
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(TeleFilesError::Cancelled);
            }
            out.write_all(&chunk)
                .await
                .map_err(|e| TeleFilesError::io("writing downloaded chunk", e))?;
            written += chunk.len() as u64;
            progress(written, total.max(written));
        }
        out.flush()
            .await
            .map_err(|e| TeleFilesError::io("flushing download", e))?;
        drop(out);
        tokio::fs::rename(&tmp, local_dest)
            .await
            .map_err(|e| TeleFilesError::io("finalizing downloaded file", e))?;
        Ok(written)
    }

    async fn download_range(
        &self,
        node: &IndexNode,
        start: u64,
        end_inclusive: u64,
    ) -> Result<Vec<u8>> {
        let rid = node
            .remote_id
            .as_deref()
            .ok_or_else(|| TeleFilesError::NotFound("Missing Google Drive file ID".into()))?;
        let token = self.ensure_access_token().await?;
        let resp = self
            .http
            .get(format!("{}/files/{rid}?alt=media", self.api_base))
            .bearer_auth(token)
            .header("Range", format!("bytes={start}-{end_inclusive}"))
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Range download failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Range download HTTP {}",
                resp.status()
            )));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Reading range bytes failed: {e}")))?;
        Ok(bytes.to_vec())
    }

    async fn rename_or_move(&self, from: &str, to: &str, index: &mut IndexStore) -> Result<()> {
        let rid = Self::require_remote_id(from, index)?;
        let new_name = base_of(to);
        let old_parent = parent_of(from);
        let new_parent = parent_of(to);
        let token = self.ensure_access_token().await?;
        let mut url = format!("{}/files/{rid}?fields={FILE_FIELDS}", self.api_base);
        if old_parent != new_parent {
            let old_pid = self.resolve_remote_folder_id(&old_parent, index).await?;
            let new_pid = self.resolve_remote_folder_id(&new_parent, index).await?;
            url.push_str(&format!("&addParents={new_pid}&removeParents={old_pid}"));
        }
        let resp = self
            .http
            .patch(&url)
            .bearer_auth(token)
            .json(&serde_json::json!({ "name": new_name }))
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Rename/move failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Rename/move HTTP {}",
                resp.status()
            )));
        }
        if let Ok(val) = resp.json::<serde_json::Value>().await
            && let Some(item) = Self::parse_item(&val)
        {
            let cache_clone = {
                let mut st = self.inner.lock().unwrap();
                st.cache.items.insert(item.id.clone(), item);
                st.cache.clone()
            };
            self.persist_cache(&cache_clone);
        }
        index.rename_or_move(from, to, false)
    }

    async fn move_to_trash(&self, path: &str, index: &mut IndexStore) -> Result<()> {
        let rid = Self::require_remote_id(path, index)?;
        let token = self.ensure_access_token().await?;
        let resp = self
            .http
            .patch(format!(
                "{}/files/{rid}?fields={FILE_FIELDS}",
                self.api_base
            ))
            .bearer_auth(token)
            .json(&serde_json::json!({ "trashed": true }))
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Trash failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Trash HTTP {}",
                resp.status()
            )));
        }
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(n) = index.get_mut(path) {
            n.trashed_at_ms = Some(now);
        }
        let cache_clone = {
            let mut st = self.inner.lock().unwrap();
            if let Some(it) = st.cache.items.get_mut(&rid) {
                it.trashed = true;
            }
            st.cache.clone()
        };
        self.persist_cache(&cache_clone);
        Ok(())
    }

    async fn restore_from_trash(&self, path: &str, index: &mut IndexStore) -> Result<()> {
        let rid = Self::require_remote_id(path, index)?;
        let token = self.ensure_access_token().await?;
        let resp = self
            .http
            .patch(format!(
                "{}/files/{rid}?fields={FILE_FIELDS}",
                self.api_base
            ))
            .bearer_auth(token)
            .json(&serde_json::json!({ "trashed": false }))
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Restore failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Restore HTTP {}",
                resp.status()
            )));
        }
        let cache_clone = {
            let mut st = self.inner.lock().unwrap();
            if let Some(it) = st.cache.items.get_mut(&rid) {
                it.trashed = false;
            }
            st.cache.clone()
        };
        self.persist_cache(&cache_clone);
        self.rebuild_index(&cache_clone, index);
        Ok(())
    }

    async fn delete_permanent(&self, path: &str, index: &mut IndexStore) -> Result<()> {
        let rid = Self::require_remote_id(path, index)?;
        let token = self.ensure_access_token().await?;
        let resp = self
            .http
            .delete(format!("{}/files/{rid}", self.api_base))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Permanent delete failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Permanent delete HTTP {}",
                resp.status()
            )));
        }
        let cache_clone = {
            let mut st = self.inner.lock().unwrap();
            st.cache.items.remove(&rid);
            st.cache.clone()
        };
        self.persist_cache(&cache_clone);
        let _ = index.remove(path);
        Ok(())
    }

    async fn set_favorite(&self, path: &str, favorite: bool, index: &mut IndexStore) -> Result<()> {
        let rid = Self::require_remote_id(path, index)?;
        let token = self.ensure_access_token().await?;
        let resp = self
            .http
            .patch(format!(
                "{}/files/{rid}?fields={FILE_FIELDS}",
                self.api_base
            ))
            .bearer_auth(token)
            .json(&serde_json::json!({ "starred": favorite }))
            .send()
            .await
            .map_err(|e| TeleFilesError::Network(format!("Star toggle failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(TeleFilesError::Network(format!(
                "Star toggle HTTP {}",
                resp.status()
            )));
        }
        if let Some(n) = index.get_mut(path) {
            n.favorite = favorite;
        }
        let cache_clone = {
            let mut st = self.inner.lock().unwrap();
            if let Some(it) = st.cache.items.get_mut(&rid) {
                it.starred = favorite;
            }
            st.cache.clone()
        };
        self.persist_cache(&cache_clone);
        Ok(())
    }
}

fn escape_html_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

async fn write_oauth_html(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    title: &str,
    message: &str,
    ok: bool,
) {
    let accent = if ok { "#1B6EF3" } else { "#D14343" };
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>TeleFiles</title>\
<style>body{{font-family:system-ui,-apple-system,sans-serif;background:#F4F7FB;color:#111827;\
display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0}}\
.card{{background:#fff;border:1px solid #E2E8F0;border-radius:14px;padding:32px 36px;\
max-width:440px;text-align:center;box-shadow:0 4px 16px rgba(15,23,42,.06)}}\
.dot{{width:44px;height:44px;border-radius:22px;background:{accent};color:#fff;\
display:inline-flex;align-items:center;justify-content:center;font-size:22px;margin-bottom:14px}}\
h1{{font-size:20px;margin:0 0 10px}}p{{font-size:14px;color:#475569;line-height:1.5;margin:0}}</style>\
</head><body><div class=\"card\"><div class=\"dot\">{}</div><h1>{}</h1><p>{}</p></div></body></html>",
        if ok { "&#10003;" } else { "!" },
        title,
        message
    );
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rclone_obscure_and_reveal_roundtrip() {
        let secret = "ya29.a0AfH6SM_example_token_12345";
        let ob = rclone_obscure_token(secret);
        assert_ne!(ob, secret);
        assert_eq!(rclone_reveal_token(&ob).unwrap(), secret);
    }

    #[tokio::test]
    async fn oauth_loopback_validates_state_and_exchanges_code() {
        use tokio::io::{AsyncBufReadExt, BufReader};

        // Start a mock OAuth token endpoint.
        let tok_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tok_addr = tok_listener.local_addr().unwrap();
        let tok_task = tokio::spawn(async move {
            let (stream, _) = tok_listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            let mut content_len = 0usize;
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                if line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
                line.clear();
            }
            let mut body_buf = vec![0u8; content_len];
            let _ = reader.read_exact(&mut body_buf).await;
            let req_body = String::from_utf8_lossy(&body_buf);
            assert!(req_body.contains("code=test-auth-code"));
            assert!(req_body.contains("code_verifier="));
            let resp_body =
                r#"{"access_token":"acc-123","refresh_token":"ref-456","expires_in":3600}"#;
            let mut s = reader.into_inner();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            s.write_all(resp.as_bytes()).await.unwrap();
        });

        let tmp = tempfile::tempdir().unwrap();
        let secrets = Arc::new(SecretStore::new(tmp.path()));
        let gdrive = Arc::new(GoogleDriveProvider::with_endpoints(
            tmp.path(),
            secrets,
            &format!("http://{tok_addr}"),
            &format!("http://{tok_addr}"),
            &format!("http://{tok_addr}/token"),
        ));
        gdrive.save_credentials("cid-test", "csec-test").unwrap();

        let (auth_url, redirect_uri, pkce, listener) = gdrive.bind_oauth_loopback().await.unwrap();
        assert!(auth_url.contains("code_challenge_method=S256"));
        assert!(redirect_uri.starts_with("http://127.0.0.1:"));

        let (_tx, rx) = watch::channel(false);
        let gd_clone = Arc::clone(&gdrive);
        let redir_clone = redirect_uri.clone();
        let pkce_clone = pkce.clone();
        let cb_task = tokio::spawn(async move {
            gd_clone
                .complete_oauth_loopback(listener, &redir_clone, &pkce_clone, rx)
                .await
        });

        let callback_url = format!("{redirect_uri}?code=test-auth-code&state={}", pkce.state);
        let html = reqwest::get(callback_url)
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(html.contains("TeleFiles is connected"));
        cb_task.await.unwrap().unwrap();
        let _ = tok_task.await;
        assert_eq!(gdrive.access_token_snapshot().as_deref(), Some("acc-123"));

        // CSRF state mismatch must be rejected
        let (_url2, redir2, pkce2, listener2) = gdrive.bind_oauth_loopback().await.unwrap();
        let (_tx2, rx2) = watch::channel(false);
        let gd2 = Arc::clone(&gdrive);
        let r2 = redir2.clone();
        let cb2 = tokio::spawn(async move {
            gd2.complete_oauth_loopback(listener2, &r2, &pkce2, rx2)
                .await
        });
        let resp = reqwest::get(format!("{redir2}?code=evil&state=wrong-state"))
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400);
        assert!(cb2.await.unwrap().is_err());
    }
}
