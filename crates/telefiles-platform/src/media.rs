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

use crate::tools::find_tool;

fn find_in_path(names: &[&str], data_dir: Option<&Path>) -> Option<PathBuf> {
    find_tool(names, "-version", data_dir)
}

pub fn find_ffmpeg() -> Option<PathBuf> {
    find_ffmpeg_in(None)
}

pub fn find_ffmpeg_in(data_dir: Option<&Path>) -> Option<PathBuf> {
    find_in_path(
        if cfg!(target_os = "windows") {
            &["ffmpeg.exe", "ffmpeg"]
        } else {
            &["ffmpeg"]
        },
        data_dir,
    )
}

pub fn find_ffprobe() -> Option<PathBuf> {
    find_ffprobe_in(None)
}

pub fn find_ffprobe_in(data_dir: Option<&Path>) -> Option<PathBuf> {
    find_in_path(
        if cfg!(target_os = "windows") {
            &["ffprobe.exe", "ffprobe"]
        } else {
            &["ffprobe"]
        },
        data_dir,
    )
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
    find_tool(
        if cfg!(target_os = "windows") {
            &["vlc.exe", "vlc"]
        } else {
            &["vlc"]
        },
        "--version",
        None,
    )
}

pub fn detect_capabilities(custom_vlc: &str) -> MediaCapabilities {
    detect_capabilities_in(custom_vlc, None)
}

pub fn detect_capabilities_in(custom_vlc: &str, data_dir: Option<&Path>) -> MediaCapabilities {
    MediaCapabilities {
        ffmpeg: find_ffmpeg_in(data_dir).map(|p| p.display().to_string()),
        ffprobe: find_ffprobe_in(data_dir).map(|p| p.display().to_string()),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CastCompatReport {
    pub needs_conversion: bool,
    pub video_codec: String,
    pub audio_codec: String,
    pub container: String,
    pub reason: String,
    pub copy_audio: bool,
    pub estimated_bytes: Option<u64>,
}

/// Evaluates whether a video plays universally on Chromecast, smart TVs, and browsers
/// (H.264/VP8 + AAC/MP3/Opus/Vorbis/FLAC inside MP4/M4V/WebM/MKV/MOV).
pub fn evaluate_cast_compat(
    probe: &MediaProbe,
    file_name: &str,
    file_size_bytes: u64,
) -> CastCompatReport {
    let container = file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let vcodec = probe
        .video_codec
        .as_deref()
        .unwrap_or("unknown")
        .to_ascii_lowercase();
    let acodec = probe
        .audio_codec
        .as_deref()
        .unwrap_or("none")
        .to_ascii_lowercase();

    let v_ok = matches!(vcodec.as_str(), "h264" | "vp8");
    let a_ok = matches!(
        acodec.as_str(),
        "none" | "aac" | "mp3" | "opus" | "vorbis" | "flac"
    );
    let c_ok = matches!(container.as_str(), "mp4" | "m4v" | "webm" | "mkv" | "mov");

    let mut reasons = Vec::new();
    if !v_ok {
        reasons.push(format!("video codec '{vcodec}'"));
    }
    if !a_ok {
        reasons.push(format!("audio codec '{acodec}'"));
    }
    if !c_ok {
        reasons.push(format!("container '.{container}'"));
    }

    let estimated_bytes = probe.duration_secs.filter(|d| *d > 0.0).map(|dur| {
        if file_size_bytes > 0 {
            let factor = match vcodec.as_str() {
                "hevc" => 1.25,
                "av1" => 1.4,
                "vp9" => 1.2,
                "mpeg2video" => 0.65,
                _ => 1.0,
            };
            ((file_size_bytes as f64) * factor).round() as u64
        } else {
            ((dur * 3_500_000.0) / 8.0) as u64
        }
    });

    let copy_audio = a_ok && acodec != "none";
    CastCompatReport {
        needs_conversion: !reasons.is_empty(),
        video_codec: vcodec,
        audio_codec: acodec,
        container,
        reason: if reasons.is_empty() {
            "Compatible with TVs & Chromecast".into()
        } else {
            format!("Recommended MP4 conversion ({})", reasons.join(", "))
        },
        copy_audio,
        estimated_bytes,
    }
}

/// Detects the fastest working H.264 encoder available in FFmpeg (hardware first, then libx264).
pub fn detect_h264_encoder(ffmpeg: &Path) -> &'static str {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    for enc in [
        "h264_nvenc",
        "h264_qsv",
        "h264_amf",
        "h264_videotoolbox",
        "h264_vaapi",
    ] {
        if out.contains(&format!(" {enc} ")) {
            return enc;
        }
    }
    "libx264"
}

fn h264_encoder_args(encoder: &str) -> Vec<&'static str> {
    match encoder {
        "h264_nvenc" => vec![
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p5",
            "-cq",
            "23",
            "-profile:v",
            "high",
            "-pix_fmt",
            "yuv420p",
        ],
        "h264_qsv" => vec![
            "-c:v",
            "h264_qsv",
            "-global_quality",
            "23",
            "-profile:v",
            "high",
            "-pix_fmt",
            "nv12",
        ],
        "h264_amf" => vec![
            "-c:v",
            "h264_amf",
            "-quality",
            "balanced",
            "-rc",
            "cqp",
            "-qp_i",
            "22",
            "-qp_p",
            "24",
            "-profile:v",
            "high",
            "-pix_fmt",
            "yuv420p",
        ],
        "h264_videotoolbox" => vec![
            "-c:v",
            "h264_videotoolbox",
            "-q:v",
            "60",
            "-profile:v",
            "high",
            "-pix_fmt",
            "yuv420p",
        ],
        _ => vec![
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "21",
            "-profile:v",
            "high",
            "-level",
            "4.1",
            "-pix_fmt",
            "yuv420p",
        ],
    }
}

pub fn default_converted_dir() -> PathBuf {
    let base = directories::UserDirs::new()
        .and_then(|u| u.video_dir().map(|p| p.to_path_buf()))
        .or_else(|| directories::UserDirs::new().map(|u| u.home_dir().join("Videos")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("TeleFiles converted")
}

/// Converts a video file or URL into a universally playable fast-start MP4 (H.264 + AAC).
pub fn convert_to_mp4<F>(
    input: &Path,
    output: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(f32),
{
    use std::io::{BufRead, BufReader};
    use std::sync::atomic::Ordering;

    let ffmpeg = find_ffmpeg().ok_or_else(|| TeleFilesError::ToolMissing {
        tool: "ffmpeg".into(),
        install_hint: "Install FFmpeg to convert videos to MP4.".into(),
    })?;
    if let Some(parent) = output.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let probe = probe_media(input).ok();
    let total_us = probe
        .as_ref()
        .and_then(|p| p.duration_secs)
        .filter(|d| *d > 0.0)
        .map(|d| (d * 1_000_000.0) as u64);
    let copy_audio = probe
        .as_ref()
        .and_then(|p| p.audio_codec.as_deref())
        .is_some_and(|a| matches!(a.to_ascii_lowercase().as_str(), "aac" | "mp3"));

    // Try libx264 cleanly if hardware encoder isn't actually usable in headless/driverless environments.
    let detected = detect_h264_encoder(&ffmpeg);
    let candidates: Vec<&str> = if detected == "libx264" || detected == "h264_vaapi" {
        vec!["libx264"]
    } else {
        vec![detected, "libx264"]
    };

    let mut last_err = String::new();
    for encoder in candidates {
        let mut cmd = Command::new(&ffmpeg);
        cmd.args(["-y", "-v", "error", "-progress", "pipe:1", "-i"]);
        cmd.arg(input);
        cmd.args(h264_encoder_args(encoder));
        if copy_audio {
            cmd.args(["-c:a", "copy"]);
        } else {
            cmd.args(["-c:a", "aac", "-b:a", "192k", "-ac", "2"]);
        }
        cmd.args(["-movflags", "+faststart"]);
        cmd.arg(output);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(|l| l.ok()) {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(output);
                    return Err(TeleFilesError::Cancelled);
                }
                if let Some(val) = line.strip_prefix("out_time_us=")
                    && let (Ok(us), Some(tot)) = (val.trim().parse::<u64>(), total_us)
                {
                    on_progress((us as f32 / tot as f32).clamp(0.0, 0.99));
                }
            }
        }
        let status = child.wait().map_err(|e| TeleFilesError::ProcessFailed {
            tool: "ffmpeg".into(),
            message: e.to_string(),
        })?;
        if status.success() && output.exists() {
            on_progress(1.0);
            return Ok(());
        }
        last_err = format!("ffmpeg ({encoder}) exited with status {status}");
        let _ = std::fs::remove_file(output);
    }

    Err(TeleFilesError::ProcessFailed {
        tool: "ffmpeg".into(),
        message: if last_err.is_empty() {
            "Video conversion failed".into()
        } else {
            last_err
        },
    })
}

/// Extracts an embedded subtitle stream as WebVTT via `ffmpeg` (for built-in player & Cast).
pub fn extract_embedded_subtitle_vtt(input: &str, stream_index: usize) -> Result<String> {
    let ffmpeg = find_ffmpeg().ok_or_else(|| TeleFilesError::ToolMissing {
        tool: "ffmpeg".into(),
        install_hint: "Install FFmpeg to extract embedded subtitle tracks.".into(),
    })?;
    let out = Command::new(ffmpeg)
        .args([
            "-v",
            "error",
            "-i",
            input,
            "-map",
            &format!("0:{stream_index}"),
            "-f",
            "webvtt",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| TeleFilesError::ProcessFailed {
            tool: "ffmpeg".into(),
            message: e.to_string(),
        })?;
    if !out.status.success() {
        return Err(TeleFilesError::ProcessFailed {
            tool: "ffmpeg".into(),
            message: "Could not extract embedded subtitle track".into(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_cast_compatibility() {
        let ok_probe = MediaProbe {
            duration_secs: Some(60.0),
            width: Some(1280),
            height: Some(720),
            video_codec: Some("h264".into()),
            audio_codec: Some("aac".into()),
            subtitle_tracks: vec![],
        };
        assert!(!evaluate_cast_compat(&ok_probe, "clip.mp4", 10_000_000).needs_conversion);

        let avi_probe = MediaProbe {
            duration_secs: Some(60.0),
            width: Some(720),
            height: Some(480),
            video_codec: Some("mpeg4".into()),
            audio_codec: Some("ac3".into()),
            subtitle_tracks: vec![],
        };
        let rep = evaluate_cast_compat(&avi_probe, "movie.avi", 10_000_000);
        assert!(rep.needs_conversion);
        assert!(!rep.copy_audio);
        assert!(rep.reason.contains("mpeg4"));
    }

    #[test]
    fn converts_real_video_to_faststart_mp4() {
        let Some(ffmpeg) = find_ffmpeg() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("in.mkv");
        let dst = tmp.path().join("out.mp4");
        let st = Command::new(ffmpeg)
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=0.6:size=160x120:rate=15",
                "-c:v",
                "mpeg4",
                &src.to_string_lossy(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success());
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut last = 0.0f32;
        convert_to_mp4(&src, &dst, &cancel, |p| last = p).unwrap();
        assert!(dst.exists());
        assert!(last >= 0.99);
        let probed = probe_media(&dst).unwrap();
        assert_eq!(probed.video_codec.as_deref(), Some("h264"));
    }
}
