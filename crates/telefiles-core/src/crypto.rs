use crate::config::atomic_write;
use crate::error::{Result, TeleFilesError};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use hmac::Hmac;
use p256::PublicKey;
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use pbkdf2::pbkdf2;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use zeroize::Zeroizing;

pub const TDE_MAGIC: &[u8; 4] = b"TDE1";
pub const TDE_VERSION: u8 = 1;
pub const TDE_SALT_LEN: usize = 8;
pub const TDE_CHUNK_SIZE: usize = 1024 * 1024; // 1 MiB
pub const TDE_TAG_LEN: usize = 16;
pub const TDE_HEADER_LEN: usize = 4 + 1 + TDE_SALT_LEN; // 13
pub const TDE_STORED_CHUNK: usize = TDE_CHUNK_SIZE + 4 + TDE_TAG_LEN; // 1_048_596
pub const TDE_FINAL_BIT: u32 = 0x8000_0000;

pub const CAPTION_PREFIX_SHARED: &str = "tde1:";
pub const CAPTION_PREFIX_DRIVE: &str = "tdk1:";
pub const TDFS_MAGIC: &[u8; 4] = b"TDFS";

pub const TDKB_MAGIC: &[u8; 4] = b"TDKB";
pub const TDKB_ITERATIONS: u32 = 310_000;
pub const TDKB_SALT_LEN: usize = 16;
pub const TDKB_MAX_HINT_CHARS: usize = 128;

pub const KEYBACKUP_FILE: &str = "teledrive.keybackup";
pub const KEYBACKUP_TAG: &str = "#teledrive-keybackup";
pub const KEYBACKUP_FILE_CUSTOM: &str = "teldra.keybackup";
pub const KEYBACKUP_TAG_CUSTOM: &str = "#teldra-keybackup";
pub const DRIVE_KEY_TAG: &str = "#drivekey";

pub const RECOVERY_TAG: &str = "#teldra-recovery";
pub const TRANSFER_TAG: &str = "#teldra-keytransfer";
pub const RECOVERY_CODE_LEN: usize = 24;
pub const TRANSFER_CODE_LEN: usize = 8;
pub const TRANSFER_TTL_MS: i64 = 10 * 60 * 1000;

pub const KEYREQ_TAG: &str = "#teldra-keyrequest";
pub const KEYREPLY_TAG: &str = "#teldra-keyreply";
pub const KEYREQ_TTL_MS: i64 = 10 * 60 * 1000;
const KEYREPLY_LABEL: &[u8] = b"teldra-keyreply-v1";

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

pub fn is_drive_key_backup_caption(caption: &str) -> bool {
    caption.starts_with(KEYBACKUP_TAG) && caption.contains(DRIVE_KEY_TAG)
}

pub fn encrypted_caption_prefix(caption: &str) -> Option<&'static str> {
    if caption.starts_with(CAPTION_PREFIX_SHARED) {
        Some(CAPTION_PREFIX_SHARED)
    } else if caption.starts_with(CAPTION_PREFIX_DRIVE) {
        Some(CAPTION_PREFIX_DRIVE)
    } else {
        None
    }
}

/// Short non-secret key fingerprint: first 12 hex chars of SHA-256(key).
pub fn key_id(key: &[u8; 32]) -> String {
    let digest = Sha256::digest(key);
    hex::encode(&digest[..6])
}

pub fn generate_key() -> Zeroizing<[u8; 32]> {
    let mut k = Zeroizing::new([0u8; 32]);
    rand::thread_rng().fill_bytes(&mut *k);
    k
}

// ---------------- Small AES-256-GCM blobs (captions, backups, sealed folders) ----------------

pub fn encrypt_bytes(key: &[u8; 32], plaintext: &[u8]) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| TeleFilesError::Crypto(format!("invalid key: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .map_err(|_| TeleFilesError::Crypto("AES-GCM encryption failed".into()))?;
    let mut out = Vec::with_capacity(12 + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

pub fn decrypt_bytes(key: &[u8; 32], blob: &[u8]) -> Result<Vec<u8>> {
    if blob.len() < 12 + TDE_TAG_LEN {
        return Err(TeleFilesError::Crypto("Encrypted blob too short".into()));
    }
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| TeleFilesError::Crypto(format!("invalid key: {e}")))?;
    cipher
        .decrypt(Nonce::from_slice(&blob[..12]), &blob[12..])
        .map_err(|_| TeleFilesError::Crypto("AES-GCM authentication failed".into()))
}

pub fn encrypt_caption(key: &[u8; 32], json: &str, prefix: &str) -> Result<String> {
    let pfx = if prefix == CAPTION_PREFIX_DRIVE {
        CAPTION_PREFIX_DRIVE
    } else {
        CAPTION_PREFIX_SHARED
    };
    let blob = encrypt_bytes(key, json.as_bytes())?;
    Ok(format!("{pfx}{}", B64.encode(blob)))
}

pub fn decrypt_caption(key: &[u8; 32], caption: &str) -> Result<String> {
    let pfx = encrypted_caption_prefix(caption)
        .ok_or_else(|| TeleFilesError::Crypto("Not an encrypted caption".into()))?;
    let blob = B64
        .decode(&caption[pfx.len()..])
        .map_err(|_| TeleFilesError::Crypto("Invalid base64 in encrypted caption".into()))?;
    let plain = decrypt_bytes(key, &blob)?;
    String::from_utf8(plain)
        .map_err(|_| TeleFilesError::Crypto("Decrypted caption is not valid UTF-8".into()))
}

pub fn decrypt_caption_with_keys(keys: &[[u8; 32]], caption: &str) -> Option<(String, [u8; 32])> {
    for k in keys {
        if let Ok(json) = decrypt_caption(k, caption) {
            return Some((json, *k));
        }
    }
    None
}

/// Seals `teledrive.folders.json` in TeleDrive/Teldra Android format: `TDFS` + nonce(12) + GCM.
pub fn seal_folders_json(key: &[u8; 32], json: &[u8]) -> Result<Vec<u8>> {
    let enc = encrypt_bytes(key, json)?;
    let mut out = Vec::with_capacity(4 + enc.len());
    out.extend_from_slice(TDFS_MAGIC);
    out.extend_from_slice(&enc);
    Ok(out)
}

pub fn open_folders_json(keys: &[[u8; 32]], data: &[u8]) -> Result<Vec<u8>> {
    if data.starts_with(TDFS_MAGIC) {
        for k in keys {
            if let Ok(plain) = decrypt_bytes(k, &data[4..]) {
                return Ok(plain);
            }
        }
        Err(TeleFilesError::MissingKey(
            "Sealed teledrive.folders.json cannot be opened with available keys".into(),
        ))
    } else {
        Ok(data.to_vec())
    }
}

// ---------------- TDE1 chunked file encryption (1 MiB AES-256-GCM chunks) ----------------

fn chunk_nonce(salt: &[u8; TDE_SALT_LEN], idx: u32) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[..TDE_SALT_LEN].copy_from_slice(salt);
    n[TDE_SALT_LEN..].copy_from_slice(&idx.to_be_bytes());
    n
}

fn chunk_aad(idx: u32, is_last: bool) -> [u8; 9] {
    let mut aad = [0u8; 9];
    aad[..4].copy_from_slice(&1u32.to_be_bytes());
    aad[4..8].copy_from_slice(&idx.to_be_bytes());
    aad[8] = u8::from(is_last);
    aad
}

pub fn chunk_count(plain_size: u64) -> u64 {
    if plain_size == 0 {
        1
    } else {
        plain_size.div_ceil(TDE_CHUNK_SIZE as u64)
    }
}

/// Encrypted byte length of a part containing `plain_size` bytes.
pub fn encrypted_size(plain_size: u64) -> u64 {
    TDE_HEADER_LEN as u64 + chunk_count(plain_size) * (4 + TDE_TAG_LEN as u64) + plain_size
}

/// Original plain byte length of an encrypted part of `stored_size` bytes.
pub fn plain_size(stored_size: u64) -> u64 {
    if stored_size <= TDE_HEADER_LEN as u64 {
        return 0;
    }
    let body = stored_size - TDE_HEADER_LEN as u64;
    let chunks = body.div_ceil(TDE_STORED_CHUNK as u64);
    body.saturating_sub(chunks * (4 + TDE_TAG_LEN as u64))
}

pub fn parse_tde_header(header: &[u8]) -> Result<[u8; TDE_SALT_LEN]> {
    if header.len() < TDE_HEADER_LEN || &header[..4] != TDE_MAGIC {
        return Err(TeleFilesError::Format(
            "Not a TeleDrive TDE1 encrypted file".into(),
        ));
    }
    if header[4] != TDE_VERSION {
        return Err(TeleFilesError::Format(format!(
            "Unsupported TDE1 version: {}",
            header[4]
        )));
    }
    let mut salt = [0u8; TDE_SALT_LEN];
    salt.copy_from_slice(&header[5..TDE_HEADER_LEN]);
    Ok(salt)
}

pub fn encrypt_chunk(
    key: &[u8; 32],
    salt: &[u8; TDE_SALT_LEN],
    idx: u32,
    is_last: bool,
    plain: &[u8],
) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| TeleFilesError::Crypto(format!("invalid key: {e}")))?;
    let nonce = chunk_nonce(salt, idx);
    let aad = chunk_aad(idx, is_last);
    let ct = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plain,
                aad: &aad,
            },
        )
        .map_err(|_| TeleFilesError::Crypto("Chunk encryption failed".into()))?;
    let header = (ct.len() as u32) | if is_last { TDE_FINAL_BIT } else { 0 };
    let mut out = Vec::with_capacity(4 + ct.len());
    out.extend_from_slice(&header.to_be_bytes());
    out.extend_from_slice(&ct);
    Ok(out)
}

pub struct DecryptedChunk {
    pub plain: Vec<u8>,
    pub is_last: bool,
    pub consumed: usize,
}

pub fn decrypt_chunk(
    key: &[u8; 32],
    salt: &[u8; TDE_SALT_LEN],
    idx: u32,
    stored: &[u8],
) -> Result<DecryptedChunk> {
    if stored.len() < 4 + TDE_TAG_LEN {
        return Err(TeleFilesError::Crypto("Encrypted chunk truncated".into()));
    }
    let raw = u32::from_be_bytes([stored[0], stored[1], stored[2], stored[3]]);
    let is_last = (raw & TDE_FINAL_BIT) != 0;
    let len = (raw & 0x7fff_ffff) as usize;
    if !(TDE_TAG_LEN..=TDE_CHUNK_SIZE + TDE_TAG_LEN).contains(&len) {
        return Err(TeleFilesError::Crypto(
            "Invalid encrypted chunk size".into(),
        ));
    }
    if stored.len() < 4 + len {
        return Err(TeleFilesError::Crypto("Encrypted chunk truncated".into()));
    }
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| TeleFilesError::Crypto(format!("invalid key: {e}")))?;
    let nonce = chunk_nonce(salt, idx);
    let aad = chunk_aad(idx, is_last);
    let plain = cipher
        .decrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &stored[4..4 + len],
                aad: &aad,
            },
        )
        .map_err(|_| TeleFilesError::Crypto("Chunk authentication failed".into()))?;
    Ok(DecryptedChunk {
        plain,
        is_last,
        consumed: 4 + len,
    })
}

pub fn encrypt_all(key: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
    let mut salt = [0u8; TDE_SALT_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    let mut out = Vec::with_capacity(encrypted_size(plain.len() as u64) as usize);
    out.extend_from_slice(TDE_MAGIC);
    out.push(TDE_VERSION);
    out.extend_from_slice(&salt);
    let total_chunks = chunk_count(plain.len() as u64) as usize;
    for i in 0..total_chunks {
        let start = i * TDE_CHUNK_SIZE;
        let end = (start + TDE_CHUNK_SIZE).min(plain.len());
        let slice = if plain.is_empty() {
            &[]
        } else {
            &plain[start..end]
        };
        let chunk = encrypt_chunk(key, &salt, i as u32, i + 1 == total_chunks, slice)?;
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub fn decrypt_all(keys: &[[u8; 32]], stored: &[u8]) -> Result<(Vec<u8>, [u8; 32])> {
    if keys.is_empty() {
        return Err(TeleFilesError::MissingKey(
            "No decryption key loaded".into(),
        ));
    }
    let salt = parse_tde_header(stored)?;
    let mut pos = TDE_HEADER_LEN;
    let mut idx = 0u32;
    let mut active_key: Option<[u8; 32]> = None;
    let mut out = Vec::with_capacity(plain_size(stored.len() as u64) as usize);
    loop {
        if pos >= stored.len() {
            return Err(TeleFilesError::Crypto("Encrypted stream truncated".into()));
        }
        let chunk = if let Some(k) = active_key {
            decrypt_chunk(&k, &salt, idx, &stored[pos..])?
        } else {
            let mut found = None;
            for k in keys {
                if let Ok(c) = decrypt_chunk(k, &salt, idx, &stored[pos..]) {
                    active_key = Some(*k);
                    found = Some(c);
                    break;
                }
            }
            found.ok_or_else(|| {
                TeleFilesError::MissingKey(
                    "None of the available keys could decrypt this file".into(),
                )
            })?
        };
        out.extend_from_slice(&chunk.plain);
        pos += chunk.consumed;
        idx += 1;
        if chunk.is_last {
            break;
        }
    }
    if pos != stored.len() {
        return Err(TeleFilesError::Crypto(
            "Trailing bytes after final encrypted chunk".into(),
        ));
    }
    Ok((out, active_key.unwrap_or(keys[0])))
}

/// Streams encryption of a file slice without buffering the whole file in RAM.
pub fn encrypt_reader_to_writer<R: Read, W: Write>(
    key: &[u8; 32],
    reader: &mut R,
    writer: &mut W,
    total_plain: u64,
) -> Result<u64> {
    let mut salt = [0u8; TDE_SALT_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    writer
        .write_all(TDE_MAGIC)
        .map_err(|e| TeleFilesError::io("writing TDE1 magic", e))?;
    writer
        .write_all(&[TDE_VERSION])
        .map_err(|e| TeleFilesError::io("writing TDE1 version", e))?;
    writer
        .write_all(&salt)
        .map_err(|e| TeleFilesError::io("writing TDE1 salt", e))?;
    let mut written = TDE_HEADER_LEN as u64;
    let total_chunks = chunk_count(total_plain);
    let mut buf = vec![0u8; TDE_CHUNK_SIZE.min((total_plain as usize).max(1))];
    for i in 0..total_chunks {
        let want = (TDE_CHUNK_SIZE as u64)
            .min(total_plain.saturating_sub(i * TDE_CHUNK_SIZE as u64)) as usize;
        let mut read = 0usize;
        while read < want {
            let n = reader
                .read(&mut buf[read..want])
                .map_err(|e| TeleFilesError::io("reading source for encryption", e))?;
            if n == 0 {
                return Err(TeleFilesError::Crypto(
                    "Source file shrank during encryption".into(),
                ));
            }
            read += n;
        }
        let block = encrypt_chunk(key, &salt, i as u32, i + 1 == total_chunks, &buf[..want])?;
        writer
            .write_all(&block)
            .map_err(|e| TeleFilesError::io("writing encrypted chunk", e))?;
        written += block.len() as u64;
    }
    Ok(written)
}

/// Computes the exact stored byte range needed to decrypt plain range `[start, end_inclusive]`.
pub fn stored_range_for_plain(
    stored_total: u64,
    start: u64,
    end_inclusive: u64,
) -> Option<(u64, u64, u64, u64)> {
    let ptotal = plain_size(stored_total);
    if ptotal == 0 || start >= ptotal {
        return None;
    }
    let end = end_inclusive.min(ptotal - 1);
    if end < start {
        return None;
    }
    let b0 = start / TDE_CHUNK_SIZE as u64;
    let b1 = end / TDE_CHUNK_SIZE as u64;
    let g_start = TDE_HEADER_LEN as u64 + b0 * TDE_STORED_CHUNK as u64;
    let g_end = (TDE_HEADER_LEN as u64 + (b1 + 1) * TDE_STORED_CHUNK as u64).min(stored_total) - 1;
    Some((b0, b1, g_start, g_end))
}

/// Decrypts plain range `[start, end_inclusive]` from stored chunk slice starting at chunk `b0`.
pub fn decrypt_range_from_chunks(
    keys: &[[u8; 32]],
    salt: &[u8; TDE_SALT_LEN],
    stored_total: u64,
    start: u64,
    end_inclusive: u64,
    chunk_bytes: &[u8],
) -> Result<(Vec<u8>, [u8; 32])> {
    let ptotal = plain_size(stored_total);
    let end = end_inclusive.min(ptotal.saturating_sub(1));
    let n_total = chunk_count(ptotal);
    let b0 = start / TDE_CHUNK_SIZE as u64;
    let b1 = end / TDE_CHUNK_SIZE as u64;
    let mut pos = 0usize;
    let mut out = Vec::with_capacity((end - start + 1) as usize);
    let mut active_key: Option<[u8; 32]> = None;

    for i in b0..=b1 {
        let expected_len = if i + 1 == n_total {
            (stored_total - TDE_HEADER_LEN as u64 - i * TDE_STORED_CHUNK as u64) as usize
        } else {
            TDE_STORED_CHUNK
        };
        if pos + expected_len > chunk_bytes.len() {
            return Err(TeleFilesError::Crypto("Range chunk bytes truncated".into()));
        }
        let slice = &chunk_bytes[pos..pos + expected_len];
        let chunk = if let Some(k) = active_key {
            decrypt_chunk(&k, salt, i as u32, slice)?
        } else {
            let mut found = None;
            for k in keys {
                if let Ok(c) = decrypt_chunk(k, salt, i as u32, slice) {
                    active_key = Some(*k);
                    found = Some(c);
                    break;
                }
            }
            found.ok_or_else(|| {
                TeleFilesError::MissingKey(
                    "Unable to decrypt requested range with available keys".into(),
                )
            })?
        };
        if chunk.is_last != (i + 1 == n_total) {
            return Err(TeleFilesError::Crypto(
                "Unexpected final-chunk marker".into(),
            ));
        }
        let base = i * TDE_CHUNK_SIZE as u64;
        let s = start.saturating_sub(base) as usize;
        let e = ((end - base) + 1).min(chunk.plain.len() as u64) as usize;
        if s < e {
            out.extend_from_slice(&chunk.plain[s..e]);
        }
        pos += expected_len;
    }
    Ok((out, active_key.unwrap_or(keys[0])))
}

// ---------------- TDKB v1 & v2 Key Backup Codec ----------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyScope {
    TeleDrive,
    Drive,
}

#[derive(Debug, Clone)]
pub struct KeyBackupInfo {
    pub version: u8,
    pub scope: KeyScope,
    pub iterations: u32,
    pub salt: [u8; TDKB_SALT_LEN],
    pub hint: Option<String>,
    pub envelope: Vec<u8>,
}

fn derive_kek(passphrase: &str, salt: &[u8], iterations: u32) -> Zeroizing<[u8; 32]> {
    let mut kek = Zeroizing::new([0u8; 32]);
    pbkdf2::<Hmac<Sha256>>(passphrase.as_bytes(), salt, iterations, &mut *kek)
        .expect("HMAC-SHA256 PBKDF2 never fails for 32-byte key");
    kek
}

pub fn encode_key_backup(
    key: &[u8; 32],
    passphrase: &str,
    hint: &str,
    v2_scope: Option<KeyScope>,
) -> Result<Vec<u8>> {
    let mut salt = [0u8; TDKB_SALT_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    let kek = derive_kek(passphrase, &salt, TDKB_ITERATIONS);
    let env = encrypt_bytes(&kek, key)?;
    let hint_truncated: String = hint.chars().take(TDKB_MAX_HINT_CHARS).collect();
    let hint_bytes = hint_truncated.as_bytes();
    let mut out = Vec::with_capacity(32 + hint_bytes.len() + env.len());
    out.extend_from_slice(TDKB_MAGIC);
    match v2_scope {
        Some(scope) => {
            out.push(2);
            out.push(if scope == KeyScope::Drive { 1 } else { 0 });
        }
        None => out.push(1),
    }
    out.extend_from_slice(&TDKB_ITERATIONS.to_be_bytes());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&(hint_bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(hint_bytes);
    out.extend_from_slice(&env);
    Ok(out)
}

pub fn parse_key_backup(blob: &[u8]) -> Result<KeyBackupInfo> {
    if blob.len() < 27 || &blob[..4] != TDKB_MAGIC {
        return Err(TeleFilesError::Format(
            "Not a TeleDrive/TeleFiles TDKB key backup".into(),
        ));
    }
    let version = blob[4];
    if version != 1 && version != 2 {
        return Err(TeleFilesError::Format(format!(
            "Unsupported key backup version: {version}"
        )));
    }
    let offset = if version == 2 { 1 } else { 0 };
    if blob.len() < 27 + offset {
        return Err(TeleFilesError::Format("Truncated key backup header".into()));
    }
    let scope = if version == 2 {
        match blob[5] {
            0 => KeyScope::TeleDrive,
            1 => KeyScope::Drive,
            _ => {
                return Err(TeleFilesError::Format(
                    "Invalid key backup scope byte".into(),
                ));
            }
        }
    } else {
        KeyScope::TeleDrive
    };
    let iter_off = 5 + offset;
    let iterations = u32::from_be_bytes([
        blob[iter_off],
        blob[iter_off + 1],
        blob[iter_off + 2],
        blob[iter_off + 3],
    ]);
    if !(10_000..=10_000_000).contains(&iterations) {
        return Err(TeleFilesError::Format(
            "Key backup iteration count out of bounds".into(),
        ));
    }
    let salt_off = 9 + offset;
    let mut salt = [0u8; TDKB_SALT_LEN];
    salt.copy_from_slice(&blob[salt_off..salt_off + TDKB_SALT_LEN]);
    let hint_len_off = salt_off + TDKB_SALT_LEN;
    let hint_len = u16::from_be_bytes([blob[hint_len_off], blob[hint_len_off + 1]]) as usize;
    if hint_len > 512 || blob.len() < hint_len_off + 2 + hint_len {
        return Err(TeleFilesError::Format(
            "Invalid key backup hint length".into(),
        ));
    }
    let hint_start = hint_len_off + 2;
    let hint_raw = String::from_utf8_lossy(&blob[hint_start..hint_start + hint_len]).to_string();
    let hint = if hint_raw.is_empty() {
        None
    } else {
        Some(hint_raw)
    };
    Ok(KeyBackupInfo {
        version,
        scope,
        iterations,
        salt,
        hint,
        envelope: blob[hint_start + hint_len..].to_vec(),
    })
}

pub fn decode_key_backup(blob: &[u8], passphrase: &str) -> Result<Zeroizing<[u8; 32]>> {
    let info = parse_key_backup(blob)?;
    let kek = derive_kek(passphrase, &info.salt, info.iterations);
    let raw = decrypt_bytes(&kek, &info.envelope).map_err(|_| TeleFilesError::InvalidPassphrase)?;
    if raw.len() != 32 {
        return Err(TeleFilesError::Format("Decoded key is not 32 bytes".into()));
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&raw);
    Ok(key)
}

/// Generates mobile/desktop keyboard passphrase variants (exact first, then trim/spaces/case).
pub fn passphrase_variants(phrase: &str) -> Vec<String> {
    let mut out = Vec::new();
    let push_unique = |vec: &mut Vec<String>, s: String| {
        if !s.is_empty() && !vec.contains(&s) {
            vec.push(s);
        }
    };
    let toggle_first = |s: &str| -> String {
        let mut chars = s.chars();
        let Some(first) = chars.next() else {
            return String::new();
        };
        let rest: String = chars.collect();
        let flipped: String = if first.is_uppercase() {
            first.to_lowercase().collect()
        } else {
            first.to_uppercase().collect()
        };
        format!("{flipped}{rest}")
    };
    let collapsed = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
    push_unique(&mut out, phrase.to_string());
    push_unique(&mut out, phrase.trim().to_string());
    push_unique(&mut out, collapsed.clone());
    let base_snapshot = out.clone();
    for b in base_snapshot {
        push_unique(&mut out, toggle_first(&b));
    }
    push_unique(&mut out, format!("{collapsed} "));
    push_unique(&mut out, format!("{} ", toggle_first(&collapsed)));
    out.truncate(12);
    out
}

pub fn open_key_backup_with_variants(
    blob: &[u8],
    phrase: &str,
) -> Result<(Zeroizing<[u8; 32]>, usize)> {
    let info = parse_key_backup(blob)?;
    for (idx, candidate) in passphrase_variants(phrase).into_iter().enumerate() {
        let kek = derive_kek(&candidate, &info.salt, info.iterations);
        if let Ok(raw) = decrypt_bytes(&kek, &info.envelope)
            && raw.len() == 32
        {
            let mut key = Zeroizing::new([0u8; 32]);
            key.copy_from_slice(&raw);
            return Ok((key, idx));
        }
    }
    Err(TeleFilesError::InvalidPassphrase)
}

// ---------------- Crockford Base32 Recovery & Transfer Codes ----------------

pub fn generate_code(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes
        .into_iter()
        .map(|b| CROCKFORD[(b & 31) as usize] as char)
        .collect()
}

pub fn normalize_code(raw: &str) -> String {
    raw.chars()
        .filter_map(|c| {
            let u = c.to_ascii_uppercase();
            match u {
                'O' => Some('0'),
                'I' | 'L' => Some('1'),
                '0'..='9' | 'A'..='Z' => Some(u),
                _ => None,
            }
        })
        .collect()
}

pub fn format_code(code: &str) -> String {
    normalize_code(code)
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).to_string())
        .collect::<Vec<_>>()
        .join("-")
}

pub fn format_special_backup_msg(
    tag: &str,
    scope_teldra: bool,
    blob: &[u8],
    expiry_ms: Option<i64>,
) -> String {
    let scope = if scope_teldra { "teldra" } else { "teledrive" };
    match expiry_ms {
        Some(ms) => format!("{tag} {scope} {ms}\n{}", B64.encode(blob)),
        None => format!("{tag} {scope}\n{}", B64.encode(blob)),
    }
}

pub struct SpecialBackupMsg {
    pub tag: String,
    pub scope_teldra: bool,
    pub expiry_ms: Option<i64>,
    pub blob: Vec<u8>,
}

pub fn parse_special_backup_msg(text: &str) -> Option<SpecialBackupMsg> {
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next()?.split_whitespace().collect();
    let tag = *header.first()?;
    if tag != RECOVERY_TAG && tag != TRANSFER_TAG {
        return None;
    }
    let scope_teldra = header.get(1).copied() == Some("teldra");
    let expiry_ms = header.get(2).and_then(|s| s.parse::<i64>().ok());
    let b64: String = lines
        .collect::<Vec<_>>()
        .join("")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let blob = B64.decode(b64).ok()?;
    if blob.is_empty() {
        return None;
    }
    Some(SpecialBackupMsg {
        tag: tag.to_string(),
        scope_teldra,
        expiry_ms,
        blob,
    })
}

// ---------------- P-256 ECDH Device-to-Device Key Request / Reply ----------------

pub struct PendingKeyRequest {
    secret: EphemeralSecret,
    pub public_uncompressed: [u8; 65],
    pub verification_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferredKey {
    #[serde(rename = "a")]
    pub scope: String,
    #[serde(rename = "k")]
    pub key_b64: String,
}

pub fn verification_code_for_pubkey(pub_bytes: &[u8]) -> String {
    let h = Sha256::digest(pub_bytes);
    let n = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) % 10_000;
    format!("{n:04}")
}

impl PendingKeyRequest {
    pub fn generate() -> Self {
        let secret = EphemeralSecret::random(&mut rand::thread_rng());
        let pubkey = PublicKey::from(&secret);
        let encoded = pubkey.to_encoded_point(false);
        let mut pub_bytes = [0u8; 65];
        pub_bytes.copy_from_slice(encoded.as_bytes());
        let verification_code = verification_code_for_pubkey(&pub_bytes);
        Self {
            secret,
            public_uncompressed: pub_bytes,
            verification_code,
        }
    }

    pub fn format_request_msg(&self, expiry_ms: i64) -> String {
        format!(
            "{KEYREQ_TAG} pc {expiry_ms}\n{}",
            B64.encode(self.public_uncompressed)
        )
    }

    pub fn open_reply(self, blob: &[u8]) -> Result<Vec<(String, Zeroizing<[u8; 32]>)>> {
        if blob.len() < 65 + 12 + TDE_TAG_LEN + 2 {
            return Err(TeleFilesError::Crypto("Key reply too short".into()));
        }
        let responder_pub = PublicKey::from_sec1_bytes(&blob[..65])
            .map_err(|_| TeleFilesError::Crypto("Invalid responder P-256 public key".into()))?;
        let shared = self.secret.diffie_hellman(&responder_pub);
        let mut hasher = Sha256::new();
        hasher.update(KEYREPLY_LABEL);
        hasher.update(shared.raw_secret_bytes());
        let sym_key: [u8; 32] = hasher.finalize().into();

        let cipher = Aes256Gcm::new_from_slice(&sym_key)
            .map_err(|e| TeleFilesError::Crypto(format!("cipher init: {e}")))?;
        let plain = cipher
            .decrypt(
                Nonce::from_slice(&blob[65..77]),
                Payload {
                    msg: &blob[77..],
                    aad: KEYREPLY_LABEL,
                },
            )
            .map_err(|_| TeleFilesError::Crypto("Failed to decrypt key reply".into()))?;
        let parsed: serde_json::Value = serde_json::from_slice(&plain)
            .map_err(|e| TeleFilesError::json("parsing key reply JSON", e))?;
        let mut out = Vec::new();
        if let Some(arr) = parsed.get("k").and_then(|v| v.as_array()) {
            for item in arr {
                let scope = item
                    .get("a")
                    .and_then(|v| v.as_str())
                    .unwrap_or("teledrive");
                let Some(b64) = item.get("k").and_then(|v| v.as_str()) else {
                    continue;
                };
                if let Ok(raw) = B64.decode(b64)
                    && raw.len() == 32
                {
                    let mut k = Zeroizing::new([0u8; 32]);
                    k.copy_from_slice(&raw);
                    let norm_scope = if scope == "teldra" {
                        "teldra"
                    } else {
                        "teledrive"
                    };
                    out.push((norm_scope.to_string(), k));
                }
            }
        }
        Ok(out)
    }
}

pub fn seal_key_reply(req_pub_bytes: &[u8], keys: &[(&str, [u8; 32])]) -> Result<Vec<u8>> {
    let req_pub = PublicKey::from_sec1_bytes(req_pub_bytes)
        .map_err(|_| TeleFilesError::Crypto("Invalid requester public key".into()))?;
    let responder_secret = EphemeralSecret::random(&mut rand::thread_rng());
    let responder_pub = PublicKey::from(&responder_secret);
    let encoded = responder_pub.to_encoded_point(false);
    let shared = responder_secret.diffie_hellman(&req_pub);
    let mut hasher = Sha256::new();
    hasher.update(KEYREPLY_LABEL);
    hasher.update(shared.raw_secret_bytes());
    let sym_key: [u8; 32] = hasher.finalize().into();

    let payload_json = serde_json::json!({
        "v": 1,
        "k": keys.iter().map(|(scope, k)| {
            TransferredKey {
                scope: if *scope == "teldra" { "teldra".into() } else { "teledrive".into() },
                key_b64: B64.encode(k),
            }
        }).collect::<Vec<_>>(),
    });
    let plain = serde_json::to_vec(&payload_json)
        .map_err(|e| TeleFilesError::json("encoding key reply", e))?;
    let mut iv = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut iv);
    let cipher = Aes256Gcm::new_from_slice(&sym_key)
        .map_err(|e| TeleFilesError::Crypto(format!("cipher init: {e}")))?;
    let ct = cipher
        .encrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: &plain,
                aad: KEYREPLY_LABEL,
            },
        )
        .map_err(|_| TeleFilesError::Crypto("Key reply encryption failed".into()))?;
    let mut out = Vec::with_capacity(65 + 12 + ct.len());
    out.extend_from_slice(encoded.as_bytes());
    out.extend_from_slice(&iv);
    out.extend_from_slice(&ct);
    Ok(out)
}

pub fn format_key_reply_msg(request_msg_id: i64, sealed: Option<&[u8]>) -> String {
    match sealed {
        Some(blob) => format!("{KEYREPLY_TAG} {request_msg_id} ok\n{}", B64.encode(blob)),
        None => format!("{KEYREPLY_TAG} {request_msg_id} no"),
    }
}

// ---------------- Local Keyring (cifra.json compatible with Teldra) ----------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveKeyEntry {
    #[serde(rename = "chave")]
    pub key_b64: String,
    #[serde(default, rename = "desde")]
    pub since_ms: Option<i64>,
    /// True if imported from TeleDrive 1.8+ `#drivekey` (uses `tdk1:` caption prefix).
    #[serde(default)]
    pub tdk: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetiredKeyEntry {
    #[serde(rename = "chave")]
    pub key_b64: String,
    #[serde(default, rename = "desde")]
    pub since_ms: Option<i64>,
    #[serde(default, rename = "ate")]
    pub retired_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyringData {
    #[serde(default = "default_v1")]
    pub v: u32,
    #[serde(default, rename = "chave")]
    pub shared_key_b64: Option<String>,
    #[serde(default, rename = "chaveDesde")]
    pub shared_since_ms: Option<i64>,
    #[serde(default, rename = "discos")]
    pub drives: BTreeMap<String, DriveKeyEntry>,
    #[serde(default, rename = "chavesAntigas")]
    pub retired_keys: Vec<RetiredKeyEntry>,
    #[serde(default, rename = "cifrarCanais")]
    pub encrypt_channels: BTreeMap<String, bool>,
    #[serde(default, rename = "cifrarDecidido")]
    pub encrypt_decided: BTreeMap<String, bool>,
}

fn default_v1() -> u32 {
    1
}

impl Default for KeyringData {
    fn default() -> Self {
        Self {
            v: 1,
            shared_key_b64: None,
            shared_since_ms: None,
            drives: BTreeMap::new(),
            retired_keys: Vec::new(),
            encrypt_channels: BTreeMap::new(),
            encrypt_decided: BTreeMap::new(),
        }
    }
}

pub struct EncryptionKeyring {
    data_file: std::path::PathBuf,
    pub data: KeyringData,
}

impl EncryptionKeyring {
    pub fn load(data_dir: &Path) -> Self {
        let data_file = data_dir.join("cifra.json");
        let data = match fs::read_to_string(&data_file) {
            Ok(raw) => match serde_json::from_str::<KeyringData>(&raw) {
                Ok(d) => d,
                Err(_) => {
                    let backup = data_dir.join(format!(
                        "cifra.json.corrupted-{}",
                        chrono::Utc::now().timestamp()
                    ));
                    let _ = fs::copy(&data_file, backup);
                    KeyringData::default()
                }
            },
            Err(_) => KeyringData::default(),
        };
        Self { data_file, data }
    }

    pub fn save(&self) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.data)
            .map_err(|e| TeleFilesError::json("serializing cifra.json", e))?;
        atomic_write(&self.data_file, &bytes, true)
    }

    fn decode_key(b64: &str) -> Option<[u8; 32]> {
        let raw = B64.decode(b64).ok()?;
        raw.try_into().ok()
    }

    pub fn shared_key(&self) -> Option<[u8; 32]> {
        self.data
            .shared_key_b64
            .as_deref()
            .and_then(Self::decode_key)
    }

    pub fn drive_key(&self, drive_id: &str) -> Option<[u8; 32]> {
        self.data
            .drives
            .get(drive_id)
            .and_then(|e| Self::decode_key(&e.key_b64))
    }

    pub fn uses_tdk1(&self, drive_id: &str) -> bool {
        self.data
            .drives
            .get(drive_id)
            .map(|e| e.tdk)
            .unwrap_or(false)
    }

    pub fn effective_key(&self, drive_id: &str) -> Option<[u8; 32]> {
        self.drive_key(drive_id).or_else(|| self.shared_key())
    }

    pub fn all_keys(&self) -> Vec<[u8; 32]> {
        let mut out = Vec::new();
        let mut push = |k: [u8; 32]| {
            if !out.contains(&k) {
                out.push(k);
            }
        };
        if let Some(k) = self.shared_key() {
            push(k);
        }
        for d in self.data.drives.values() {
            if let Some(k) = Self::decode_key(&d.key_b64) {
                push(k);
            }
        }
        for r in &self.data.retired_keys {
            if let Some(k) = Self::decode_key(&r.key_b64) {
                push(k);
            }
        }
        out
    }

    pub fn keys_for_kid(&self, kid: Option<&str>) -> Vec<[u8; 32]> {
        let all = self.all_keys();
        let Some(target) = kid else {
            return all;
        };
        let mut ordered = Vec::with_capacity(all.len());
        if let Some(matching) = all.iter().copied().find(|k| key_id(k) == target) {
            ordered.push(matching);
        }
        for k in all {
            if !ordered.contains(&k) {
                ordered.push(k);
            }
        }
        ordered
    }

    pub fn set_shared_key(&mut self, key: [u8; 32]) -> Result<()> {
        let b64 = B64.encode(key);
        if let Some(prev) = self.data.shared_key_b64.clone()
            && prev != b64
            && !self.data.retired_keys.iter().any(|r| r.key_b64 == prev)
        {
            self.data.retired_keys.push(RetiredKeyEntry {
                key_b64: prev,
                since_ms: self.data.shared_since_ms,
                retired_at_ms: Some(chrono::Utc::now().timestamp_millis()),
            });
        }
        if self.data.shared_key_b64.as_deref() != Some(&b64) {
            self.data.shared_since_ms = Some(chrono::Utc::now().timestamp_millis());
        }
        self.data.shared_key_b64 = Some(b64);
        self.save()
    }

    pub fn set_drive_key(
        &mut self,
        drive_id: &str,
        key: [u8; 32],
        tdk_format: Option<bool>,
    ) -> Result<()> {
        let b64 = B64.encode(key);
        let prev_tdk = self.uses_tdk1(drive_id);
        if let Some(prev) = self.data.drives.get(drive_id)
            && prev.key_b64 != b64
            && !self
                .data
                .retired_keys
                .iter()
                .any(|r| r.key_b64 == prev.key_b64)
        {
            self.data.retired_keys.push(RetiredKeyEntry {
                key_b64: prev.key_b64.clone(),
                since_ms: prev.since_ms,
                retired_at_ms: Some(chrono::Utc::now().timestamp_millis()),
            });
        }
        self.data.drives.insert(
            drive_id.to_string(),
            DriveKeyEntry {
                key_b64: b64,
                since_ms: Some(chrono::Utc::now().timestamp_millis()),
                tdk: tdk_format.unwrap_or(prev_tdk),
            },
        );
        self.save()
    }

    pub fn remove_drive_key(&mut self, drive_id: &str, keep_as_retired: bool) -> Result<bool> {
        let Some(prev) = self.data.drives.remove(drive_id) else {
            return Ok(false);
        };
        if keep_as_retired
            && !self
                .data
                .retired_keys
                .iter()
                .any(|r| r.key_b64 == prev.key_b64)
        {
            self.data.retired_keys.push(RetiredKeyEntry {
                key_b64: prev.key_b64,
                since_ms: prev.since_ms,
                retired_at_ms: Some(chrono::Utc::now().timestamp_millis()),
            });
        }
        self.save()?;
        Ok(true)
    }

    pub fn encrypt_uploads_enabled(&self, drive_id: &str) -> bool {
        self.effective_key(drive_id).is_some()
            && self
                .data
                .encrypt_channels
                .get(drive_id)
                .copied()
                .unwrap_or(false)
    }

    pub fn set_encrypt_uploads(&mut self, drive_id: &str, enabled: bool) -> Result<()> {
        if enabled {
            self.data
                .encrypt_channels
                .insert(drive_id.to_string(), true);
        } else {
            self.data.encrypt_channels.remove(drive_id);
        }
        self.data.encrypt_decided.insert(drive_id.to_string(), true);
        self.save()
    }

    pub fn forget_shared_key_locally(&mut self) -> Result<()> {
        self.data.shared_key_b64 = None;
        self.data.retired_keys.clear();
        let own: Vec<String> = self.data.drives.keys().cloned().collect();
        self.data.encrypt_channels.retain(|k, _| own.contains(k));
        self.save()
    }

    pub fn forget_retired_key(&mut self, kid: &str) -> Result<bool> {
        let in_use: Vec<String> = self
            .shared_key()
            .into_iter()
            .chain(
                self.data
                    .drives
                    .values()
                    .filter_map(|d| Self::decode_key(&d.key_b64)),
            )
            .map(|k| key_id(&k))
            .collect();
        if in_use.iter().any(|x| x == kid) {
            return Ok(false);
        }
        let before = self.data.retired_keys.len();
        self.data.retired_keys.retain(|r| {
            Self::decode_key(&r.key_b64)
                .map(|k| key_id(&k) != kid)
                .unwrap_or(true)
        });
        if self.data.retired_keys.len() != before {
            self.save()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn caption_prefix_for(&self, drive_id: &str) -> &'static str {
        if self.uses_tdk1(drive_id) {
            CAPTION_PREFIX_DRIVE
        } else {
            CAPTION_PREFIX_SHARED
        }
    }
}

/// Computes lowercase hex SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact official TeleDrive / Teldra test vectors from `tests/fixtures/teledrive-cifra-vetores.json`.
    #[test]
    fn matches_official_teledrive_teldra_vectors() {
        let key_hex = "ab2a4d0ef1c9794ab8023a5d8b39ffbcd9bbe9a7faf8ff4ed2f744282a319d93";
        let key: [u8; 32] = hex::decode(key_hex).unwrap().try_into().unwrap();
        let phrase = "cavalo bateria agrafo ção 🔑";
        let hint = "dica é";
        let backup_b64 = "VERLQgEABLrwdJ6Ik37JQYkz9A/WBvtTuAAHZGljYSDDqVbiCnt90aGUx2x2pwauURxnULu+vb9w8nnLRhMUH092M/HC2IdppooPfHuY2KqlOz12GgHu1YEY+835TA==";
        let caption = "tde1:YhtDfMvuE1FQl3PNtVai3+gAB6zPeJDQgdr/+0pyersoL5rwLCS8ectT7VEmPfcyREvxjiIuPdvLtr8MFW4ummdzhzhvX4gnz/E=";
        let expected_json = r#"{"v":1,"id":"x","n":"Olá ção.txt","e":true}"#;
        let plain_b64 = "kwX+LZu6wWQbVqDQ+V/XxxduV9FB4RHHtH2/fE+okCQ3PCEl1dS23VURrOvn3TEVZCp9r8NWsCNPocd4/0efFmBTfn/134HnbWKjVu6qOHUXZm5dblJXc4O10xN8y8T8Xfu/HA==";
        let enc_b64 = "VERFMQH45OFLu9MNgYAAAHRQKe+hEZkmL20zzEJ63RC9K4YG2sQAC/1RIqcLGAdGU7REZ1xjkmv5vqCntqBJvgkXQxDbH7ZYVMAetfdYDAVam6LoTP2t1WkJ9ez9GQAfsWedux/uDAA00n8+EYQC3iCcf2RKEL7DnM1h80blLV2UL02lhQ==";

        let backup = B64.decode(backup_b64).unwrap();
        let parsed = parse_key_backup(&backup).unwrap();
        assert_eq!(parsed.version, 1);
        assert_eq!(parsed.iterations, 310_000);
        assert_eq!(parsed.hint.as_deref(), Some(hint));
        let recovered = decode_key_backup(&backup, phrase).unwrap();
        assert_eq!(*recovered, key);

        let dec_caption = decrypt_caption(&key, caption).unwrap();
        assert_eq!(dec_caption, expected_json);

        let enc_part = B64.decode(enc_b64).unwrap();
        let (dec_part, used) = decrypt_all(&[key], &enc_part).unwrap();
        assert_eq!(used, key);
        assert_eq!(dec_part, B64.decode(plain_b64).unwrap());
    }

    #[test]
    fn tde1_stream_range_and_empty_file_roundtrip() {
        let key = *generate_key();
        // Empty file
        let enc_empty = encrypt_all(&key, b"").unwrap();
        assert_eq!(enc_empty.len() as u64, encrypted_size(0));
        assert_eq!(plain_size(enc_empty.len() as u64), 0);
        let (dec_empty, _) = decrypt_all(&[key], &enc_empty).unwrap();
        assert!(dec_empty.is_empty());

        // Multi-chunk file > 2 MiB
        let mut data = vec![0u8; 2 * 1024 * 1024 + 13_337];
        for (i, b) in data.iter_mut().enumerate() {
            *b = (i.wrapping_mul(31) ^ (i >> 8)) as u8;
        }
        let enc = encrypt_all(&key, &data).unwrap();
        assert_eq!(enc.len() as u64, encrypted_size(data.len() as u64));
        assert_eq!(plain_size(enc.len() as u64), data.len() as u64);

        let salt = parse_tde_header(&enc).unwrap();
        let (start, end) = (1024 * 1024 - 17, 2 * 1024 * 1024 + 50);
        let (_, _, gs, ge) = stored_range_for_plain(enc.len() as u64, start, end).unwrap();
        let (slice, _) = decrypt_range_from_chunks(
            &[key],
            &salt,
            enc.len() as u64,
            start,
            end,
            &enc[gs as usize..=ge as usize],
        )
        .unwrap();
        assert_eq!(slice, data[start as usize..=end as usize]);
    }

    #[test]
    fn tdkb_v2_and_p256_key_transfer_roundtrip() {
        let key = *generate_key();
        let v2 =
            encode_key_backup(&key, "my secret phrase", "hint!", Some(KeyScope::Drive)).unwrap();
        assert_eq!(v2[4], 2);
        assert_eq!(v2[5], 1);
        let info = parse_key_backup(&v2).unwrap();
        assert_eq!(info.scope, KeyScope::Drive);
        let (dec, variant) = open_key_backup_with_variants(&v2, "My secret phrase ").unwrap();
        assert_eq!(*dec, key);
        assert!(variant > 0);

        let req = PendingKeyRequest::generate();
        let sealed = seal_key_reply(&req.public_uncompressed, &[("teldra", key)]).unwrap();
        let opened = req.open_reply(&sealed).unwrap();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].0, "teldra");
        assert_eq!(*opened[0].1, key);
    }

    #[test]
    fn keyring_retires_old_keys_on_rotation() {
        let tmp = tempfile::tempdir().unwrap();
        let mut kr = EncryptionKeyring::load(tmp.path());
        let k1 = *generate_key();
        let k2 = *generate_key();
        kr.set_shared_key(k1).unwrap();
        kr.set_shared_key(k2).unwrap();
        assert_eq!(kr.shared_key(), Some(k2));
        assert_eq!(kr.all_keys().len(), 2);
        assert!(kr.keys_for_kid(Some(&key_id(&k1)))[0] == k1);
    }
}
