use crate::media::find_vlc;
use std::path::Path;
use std::process::{Command, Stdio};
use telefiles_core::error::{Result, TeleFilesError};

/// Safely opens an http/https URL in the user's default browser without invoking a shell.
pub fn open_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err(TeleFilesError::InvalidPath(
            "Only http:// and https:// URLs can be opened".into(),
        ));
    }
    open_with_os(trimmed)
}

/// Safely opens a local file or directory with the OS default handler.
pub fn open_path(path: &Path) -> Result<()> {
    if !path.exists() {
        return Err(TeleFilesError::NotFound(format!(
            "Path does not exist: {}",
            path.display()
        )));
    }
    open_with_os(&path.to_string_lossy())
}

/// Launches VLC directly with a file path (no shell interpolation).
pub fn open_in_vlc(path: &Path, custom_vlc: &str) -> Result<()> {
    let vlc = find_vlc(custom_vlc).ok_or_else(|| TeleFilesError::ToolMissing {
        tool: "VLC".into(),
        install_hint: "Install VLC Media Player or set its executable path in Settings -> General."
            .into(),
    })?;
    Command::new(vlc)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| TeleFilesError::ProcessFailed {
            tool: "VLC".into(),
            message: e.to_string(),
        })?;
    Ok(())
}

/// Launches VLC directly with a scoped `http://127.0.0.1:...` stream URL (for cloud playback).
pub fn open_in_vlc_url(url: &str, custom_vlc: &str) -> Result<()> {
    if !(url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")) {
        return Err(TeleFilesError::InvalidPath(
            "VLC stream URL must be a local loopback stream.".into(),
        ));
    }
    let vlc = find_vlc(custom_vlc).ok_or_else(|| TeleFilesError::ToolMissing {
        tool: "VLC".into(),
        install_hint: "Install VLC Media Player or set its executable path in Settings -> General."
            .into(),
    })?;
    Command::new(vlc)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| TeleFilesError::ProcessFailed {
            tool: "VLC".into(),
            message: e.to_string(),
        })?;
    Ok(())
}

fn open_with_os(target: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(target);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(target);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("explorer");
        c.arg(target);
        c
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    return Err(TeleFilesError::Unsupported(
        "Open handler unavailable".into(),
    ));

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| TeleFilesError::ProcessFailed {
                tool: "os-open".into(),
                message: e.to_string(),
            })?;
        Ok(())
    }
}
