use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use telefiles_core::error::{Result, TeleFilesError};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCapabilities {
    pub ffmpeg: Option<String>,
    pub ffprobe: Option<String>,
    pub vlc: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaProbe {
    pub duration_secs: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub subtitle_tracks: Vec<SubtitleTrackInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleTrackInfo {
    pub index: usize,
    pub language: String,
    pub title: String,
    pub codec: String,
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    for name in names {
        let ok = Command::new(name)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return Some(PathBuf::from(name));
        }
    }
    None
}

pub fn find_ffmpeg() -> Option<PathBuf> {
    find_in_path(if cfg!(target_os = "windows") {
        &["ffmpeg.exe", "ffmpeg"]
    } else {
        &["ffmpeg"]
    })
}

pub fn find_ffprobe() -> Option<PathBuf> {
    find_in_path(if cfg!(target_os = "windows") {
        &["ffprobe.exe", "ffprobe"]
    } else {
        &["ffprobe"]
    })
}

pub fn find_vlc(custom: &str) -> Option<PathBuf> {
    if !custom.trim().is_empty() {
        let p = PathBuf::from(custom.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let p = PathBuf::from("/Applications/VLC.app/Contents/MacOS/VLC");
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(target_os = "windows")]
    {
        for p in [
            r"C:\Program Files\VideoLAN\VLC\vlc.exe",
            r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe",
        ] {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }
    let ok = Command::new("vlc")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok { Some(PathBuf::from("vlc")) } else { None }
}

pub fn detect_capabilities(custom_vlc: &str) -> MediaCapabilities {
    MediaCapabilities {
        ffmpeg: find_ffmpeg().map(|p| p.display().to_string()),
        ffprobe: find_ffprobe().map(|p| p.display().to_string()),
        vlc: find_vlc(custom_vlc).map(|p| p.display().to_string()),
    }
}

/// Probes streams and subtitle tracks using `ffprobe` when installed.
pub fn probe_media(path: &Path) -> Result<MediaProbe> {
    let ffprobe = find_ffprobe().ok_or_else(|| TeleFilesError::ToolMissing {
        tool: "ffprobe".into(),
        install_hint: "Install FFmpeg/ffprobe to inspect video codecs and embedded subtitles."
            .into(),
    })?;
    let out = Command::new(ffprobe)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            &path.to_string_lossy(),
        ])
        .output()
        .map_err(|e| TeleFilesError::ProcessFailed {
            tool: "ffprobe".into(),
            message: e.to_string(),
        })?;
    if !out.status.success() {
        return Err(TeleFilesError::ProcessFailed {
            tool: "ffprobe".into(),
            message: "ffprobe returned non-zero exit status".into(),
        });
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| TeleFilesError::json("parsing ffprobe JSON", e))?;

    let duration_secs = json
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|d| d.as_str())
        .and_then(|s| s.parse::<f64>().ok());

    let mut width = None;
    let mut height = None;
    let mut video_codec = None;
    let mut audio_codec = None;
    let mut subtitle_tracks = Vec::new();

    if let Some(streams) = json.get("streams").and_then(|s| s.as_array()) {
        for (i, st) in streams.iter().enumerate() {
            let kind = st.get("codec_type").and_then(|v| v.as_str()).unwrap_or("");
            let codec = st.get("codec_name").and_then(|v| v.as_str()).unwrap_or("");
            match kind {
                "video" if video_codec.is_none() => {
                    video_codec = Some(codec.to_string());
                    width = st.get("width").and_then(|v| v.as_u64()).map(|n| n as u32);
                    height = st.get("height").and_then(|v| v.as_u64()).map(|n| n as u32);
                }
                "audio" if audio_codec.is_none() => {
                    audio_codec = Some(codec.to_string());
                }
                "subtitle" => {
                    let tags = st.get("tags");
                    let language = tags
                        .and_then(|t| t.get("language"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("und")
                        .to_string();
                    let title = tags
                        .and_then(|t| t.get("title"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    subtitle_tracks.push(SubtitleTrackInfo {
                        index: st.get("index").and_then(|v| v.as_u64()).unwrap_or(i as u64)
                            as usize,
                        language,
                        title,
                        codec: codec.to_string(),
                    });
                }
                _ => {}
            }
        }
    }

    Ok(MediaProbe {
        duration_secs,
        width,
        height,
        video_codec,
        audio_codec,
        subtitle_tracks,
    })
}

/// Extracts a bounded video frame JPEG thumbnail via `ffmpeg` if installed.
pub fn extract_video_thumbnail(video_path: &Path, dest_jpg: &Path, seek_secs: u32) -> Result<()> {
    let ffmpeg = find_ffmpeg().ok_or_else(|| TeleFilesError::ToolMissing {
        tool: "ffmpeg".into(),
        install_hint: "Install FFmpeg to generate video frame thumbnails.".into(),
    })?;
    if let Some(parent) = dest_jpg.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let status = Command::new(ffmpeg)
        .args([
            "-y",
            "-ss",
            &seek_secs.to_string(),
            "-i",
            &video_path.to_string_lossy(),
            "-frames:v",
            "1",
            "-vf",
            "scale=320:-1",
            "-q:v",
            "5",
            &dest_jpg.to_string_lossy(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| TeleFilesError::ProcessFailed {
            tool: "ffmpeg".into(),
            message: e.to_string(),
        })?;
    if !status.success() || !dest_jpg.exists() {
        return Err(TeleFilesError::ProcessFailed {
            tool: "ffmpeg".into(),
            message: "Failed to extract video thumbnail".into(),
        });
    }
    Ok(())
}
