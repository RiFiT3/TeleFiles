use crate::media::find_ffmpeg;
use crate::preview::{
    FULL_IMAGE_PREVIEW_MAX_BYTES, THUMB_MAX_DIM, build_image_thumbnail, ext_of,
    extract_audio_cover, extract_exif_thumbnail, extract_text_head,
    extract_zip_thumbnail_from_file, is_audio_file, is_image_file, is_image_magic, is_office_zip,
    is_text_previewable, is_video_file, render_text_preview_svg,
};
use sha1::{Digest, Sha1};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;
use telefiles_core::cache::enforce_dir_budget;

pub const MAX_CACHED_THUMB_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbnailFormat {
    Raster,
    Svg,
}

#[derive(Debug, Clone)]
pub struct ThumbnailPayload {
    pub key: String,
    pub format: ThumbnailFormat,
    pub bytes: Vec<u8>,
}

/// Computes a Teldra-compatible disk cache key (`m<sha1[:31]>.img`).
pub fn thumb_cache_key(drive_id: &str, path: &str, etag: &str) -> String {
    format!("{drive_id}:{path}:{etag}")
}

pub fn thumb_cache_path(thumbs_dir: &Path, key: &str) -> PathBuf {
    let mut hasher = Sha1::new();
    hasher.update(key.as_bytes());
    let hex = hex::encode(hasher.finalize());
    thumbs_dir.join(format!("m{}.img", &hex[..31]))
}

pub fn detect_thumb_format(data: &[u8]) -> Option<ThumbnailFormat> {
    if is_image_magic(data) {
        Some(ThumbnailFormat::Raster)
    } else if data.starts_with(b"<svg") || data.starts_with(b"<?xml") {
        Some(ThumbnailFormat::Svg)
    } else {
        None
    }
}

/// Reads a previously cached thumbnail from `thumbs_dir` if valid.
pub fn load_cached_thumbnail(thumbs_dir: &Path, key: &str) -> Option<ThumbnailPayload> {
    let path = thumb_cache_path(thumbs_dir, key);
    let data = fs::read(path).ok()?;
    let format = detect_thumb_format(&data)?;
    Some(ThumbnailPayload {
        key: key.to_string(),
        format,
        bytes: data,
    })
}

/// Stores a raster thumbnail on disk (atomic rename, capped at 2 MiB; obeys `max_mb` budget if >0).
pub fn store_cached_thumbnail(thumbs_dir: &Path, key: &str, data: &[u8], max_mb: u64) {
    if data.is_empty() || data.len() > MAX_CACHED_THUMB_BYTES || !is_image_magic(data) {
        return;
    }
    if fs::create_dir_all(thumbs_dir).is_err() {
        return;
    }
    let dest = thumb_cache_path(thumbs_dir, key);
    let tmp = dest.with_extension("tmp");
    if fs::write(&tmp, data).is_ok() {
        let _ = fs::rename(&tmp, &dest);
    } else {
        let _ = fs::remove_file(&tmp);
    }
    if max_mb > 0 {
        let _ = enforce_dir_budget(thumbs_dir, max_mb * 1024 * 1024);
    }
}

/// Extracts the best non-black JPEG video frame (30s -> 8s -> 0s) via `ffmpeg`, matching Teldra.
pub fn extract_video_thumbnail_best(video_path: &Path) -> Option<Vec<u8>> {
    let ffmpeg = find_ffmpeg()?;
    let mut best: Option<Vec<u8>> = None;
    for seek in [30u32, 8u32, 0u32] {
        let out = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-ss",
                &seek.to_string(),
                "-i",
                &video_path.to_string_lossy(),
                "-frames:v",
                "1",
                "-an",
                "-sn",
                "-vf",
                "scale=320:-2",
                "-q:v",
                "5",
                "-c:v",
                "mjpeg",
                "-f",
                "image2",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let data = out.stdout;
        if out.status.success() && data.len() > 200 && data[0] == 0xff && data[1] == 0xd8 {
            let better = best.as_ref().map(|b| data.len() > b.len()).unwrap_or(true);
            if better {
                best = Some(data);
            }
            if best.as_ref().is_some_and(|b| b.len() >= 1500) {
                break;
            }
        }
    }
    best
}

/// Extracts a video frame from a local HTTP URL (e.g. LoopbackWebDav) with `X-TeleFiles-Internal: 1`.
pub fn extract_video_thumbnail_from_url(url: &str, bearer_token: &str) -> Option<Vec<u8>> {
    let ffmpeg = find_ffmpeg()?;
    let headers = if bearer_token.is_empty() {
        "X-TeleFiles-Internal: 1\r\n".to_string()
    } else {
        format!("Authorization: Bearer {bearer_token}\r\nX-TeleFiles-Internal: 1\r\n")
    };
    let mut best: Option<Vec<u8>> = None;
    for seek in [30u32, 8u32, 0u32] {
        let out = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-headers",
                &headers,
                "-ss",
                &seek.to_string(),
                "-i",
                url,
                "-frames:v",
                "1",
                "-an",
                "-sn",
                "-vf",
                "scale=320:-2",
                "-q:v",
                "5",
                "-c:v",
                "mjpeg",
                "-f",
                "image2",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let data = out.stdout;
        if out.status.success() && data.len() > 200 && data[0] == 0xff && data[1] == 0xd8 {
            let better = best.as_ref().map(|b| data.len() > b.len()).unwrap_or(true);
            if better {
                best = Some(data);
            }
            if best.as_ref().is_some_and(|b| b.len() >= 1500) {
                break;
            }
        }
    }
    best
}

/// Generates a real thumbnail from a local/offline file path (photos, video frames, album art, Office, text).
pub fn generate_thumbnail_from_local(
    local_path: &Path,
    file_name: &str,
    thumbs_dir: &Path,
    key: &str,
    max_mb: u64,
) -> Option<ThumbnailPayload> {
    if let Some(hit) = load_cached_thumbnail(thumbs_dir, key) {
        return Some(hit);
    }
    let meta = fs::metadata(local_path).ok()?;
    let ext = ext_of(file_name);

    if is_image_file(file_name) {
        if matches!(ext.as_str(), "jpg" | "jpeg") && meta.len() > 256 * 1024 {
            let mut head = vec![0u8; (meta.len() as usize).min(128 * 1024)];
            if let Ok(mut f) = File::open(local_path)
                && f.read_exact(&mut head).is_ok()
                && let Some(exif) = extract_exif_thumbnail(&head)
                && exif.len() > 1024
            {
                store_cached_thumbnail(thumbs_dir, key, &exif, max_mb);
                return Some(ThumbnailPayload {
                    key: key.to_string(),
                    format: ThumbnailFormat::Raster,
                    bytes: exif,
                });
            }
        }
        if meta.len() <= FULL_IMAGE_PREVIEW_MAX_BYTES
            && let Ok(raw) = fs::read(local_path)
            && let Ok(thumb) = build_image_thumbnail(&raw, THUMB_MAX_DIM)
        {
            store_cached_thumbnail(thumbs_dir, key, &thumb, max_mb);
            return Some(ThumbnailPayload {
                key: key.to_string(),
                format: ThumbnailFormat::Raster,
                bytes: thumb,
            });
        }
    } else if is_video_file(file_name) {
        if let Some(jpg) = extract_video_thumbnail_best(local_path) {
            store_cached_thumbnail(thumbs_dir, key, &jpg, max_mb);
            return Some(ThumbnailPayload {
                key: key.to_string(),
                format: ThumbnailFormat::Raster,
                bytes: jpg,
            });
        }
    } else if is_audio_file(file_name) {
        let cap = (meta.len() as usize).min(512 * 1024);
        let mut head = vec![0u8; cap];
        if let Ok(mut f) = File::open(local_path)
            && let Ok(n) = f.read(&mut head)
            && let Some(cover) = extract_audio_cover(&head[..n])
            && let Ok(thumb) = build_image_thumbnail(&cover, THUMB_MAX_DIM)
        {
            store_cached_thumbnail(thumbs_dir, key, &thumb, max_mb);
            return Some(ThumbnailPayload {
                key: key.to_string(),
                format: ThumbnailFormat::Raster,
                bytes: thumb,
            });
        }
    } else if is_office_zip(file_name) {
        if let Some(raw_thumb) = extract_zip_thumbnail_from_file(local_path) {
            let final_bytes = build_image_thumbnail(&raw_thumb, THUMB_MAX_DIM).unwrap_or(raw_thumb);
            store_cached_thumbnail(thumbs_dir, key, &final_bytes, max_mb);
            return Some(ThumbnailPayload {
                key: key.to_string(),
                format: ThumbnailFormat::Raster,
                bytes: final_bytes,
            });
        }
    } else if is_text_previewable(file_name) {
        let cap = (meta.len() as usize).min(4096);
        let mut head = vec![0u8; cap];
        if let Ok(mut f) = File::open(local_path)
            && let Ok(n) = f.read(&mut head)
            && let Some(txt) = extract_text_head(&head[..n])
        {
            let svg = render_text_preview_svg(&txt, &ext);
            return Some(ThumbnailPayload {
                key: key.to_string(),
                format: ThumbnailFormat::Svg,
                bytes: svg,
            });
        }
    }

    None
}

/// Fetches a remote thumbnail URL (e.g. Google Drive `thumbnailLink`), caches on disk, and returns bytes.
pub async fn fetch_remote_thumbnail(
    url: &str,
    bearer_token: Option<&str>,
    thumbs_dir: &Path,
    key: &str,
    max_mb: u64,
) -> Option<ThumbnailPayload> {
    if let Some(hit) = load_cached_thumbnail(thumbs_dir, key) {
        return Some(hit);
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .ok()?;
    let mut req = client.get(url);
    if let Some(tok) = bearer_token
        && !tok.is_empty()
    {
        req = req.bearer_auth(tok);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.len() > MAX_CACHED_THUMB_BYTES || !is_image_magic(&bytes) {
        return None;
    }
    let data = bytes.to_vec();
    store_cached_thumbnail(thumbs_dir, key, &data, max_mb);
    Some(ThumbnailPayload {
        key: key.to_string(),
        format: ThumbnailFormat::Raster,
        bytes: data,
    })
}

/// Touches a cached thumbnail mtime when reused so LRU eviction prefers older items.
pub fn touch_cached_thumbnail(thumbs_dir: &Path, key: &str) {
    let p = thumb_cache_path(thumbs_dir, key);
    if let Ok(f) = fs::OpenOptions::new().write(true).open(&p) {
        let _ = f.set_modified(SystemTime::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn cache_roundtrip_uses_teldra_naming_and_generates_local_thumb() {
        let tmp = tempfile::tempdir().unwrap();
        let thumbs = tmp.path().join("thumbnails");
        let photo = tmp.path().join("sample.png");
        let img = image::RgbaImage::from_pixel(400, 300, image::Rgba([27, 110, 243, 255]));
        img.save(&photo).unwrap();

        let key = thumb_cache_key("tg-1001", "/sample.png", "p1-1000");
        let path = thumb_cache_path(&thumbs, &key);
        let fname = path.file_name().unwrap().to_str().unwrap();
        assert!(fname.starts_with('m') && fname.ends_with(".img") && fname.len() == 36);

        let payload = generate_thumbnail_from_local(&photo, "sample.png", &thumbs, &key, 0)
            .expect("should build png thumb");
        assert_eq!(payload.format, ThumbnailFormat::Raster);
        assert!(is_image_magic(&payload.bytes));

        let cached = load_cached_thumbnail(&thumbs, &key).expect("should read from disk cache");
        assert_eq!(cached.bytes, payload.bytes);

        // Text file generates SVG preview
        let md = tmp.path().join("notes.md");
        fs::write(&md, "# Hello\nLine two\n").unwrap();
        let tkey = thumb_cache_key("tg-1001", "/notes.md", "p2-18");
        let tpay = generate_thumbnail_from_local(&md, "notes.md", &thumbs, &tkey, 0)
            .expect("should build svg text preview");
        assert_eq!(tpay.format, ThumbnailFormat::Svg);
        assert!(String::from_utf8(tpay.bytes).unwrap().contains("# Hello"));

        // Dummy cover check
        let mut raw = Vec::new();
        img.write_to(&mut Cursor::new(&mut raw), image::ImageFormat::Png)
            .unwrap();
        assert!(detect_thumb_format(&raw) == Some(ThumbnailFormat::Raster));
    }
}
