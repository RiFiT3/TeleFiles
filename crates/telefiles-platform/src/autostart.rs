use std::fs;
use std::path::PathBuf;
use telefiles_core::config::atomic_write;
use telefiles_core::error::{Result, TeleFilesError};

pub fn autostart_path() -> Option<PathBuf> {
    let base = directories::BaseDirs::new()?;
    #[cfg(target_os = "linux")]
    {
        Some(
            base.config_dir()
                .join("autostart")
                .join("telefiles.desktop"),
        )
    }
    #[cfg(target_os = "macos")]
    {
        Some(
            base.home_dir()
                .join("Library/LaunchAgents/io.rifit3.telefiles.plist"),
        )
    }
    #[cfg(target_os = "windows")]
    {
        Some(
            base.data_dir()
                .join(r"Microsoft\Windows\Start Menu\Programs\Startup\TeleFiles.cmd"),
        )
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

pub fn is_autostart_enabled() -> bool {
    autostart_path().map(|p| p.exists()).unwrap_or(false)
}

pub fn set_autostart_enabled(enabled: bool) -> Result<bool> {
    let Some(path) = autostart_path() else {
        return Err(TeleFilesError::Unsupported(
            "Autostart is not supported on this operating system".into(),
        ));
    };
    if !enabled {
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|e| TeleFilesError::io("removing autostart entry", e))?;
        }
        return Ok(false);
    }
    let exe = std::env::current_exe()
        .map_err(|e| TeleFilesError::io("resolving TeleFiles executable path", e))?;
    let exe_str = exe.display().to_string();

    #[cfg(target_os = "linux")]
    let content = format!(
        "[Desktop Entry]\nType=Application\nName=TeleFiles\nComment=Fast native desktop client for Telegram and Google Drive\nExec=\"{exe_str}\"\nIcon=telefiles\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    );
    #[cfg(target_os = "macos")]
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>io.rifit3.telefiles</string><key>ProgramArguments</key><array><string>{exe_str}</string></array><key>RunAtLoad</key><true/></dict></plist>\n"
    );
    #[cfg(target_os = "windows")]
    let content = format!("@echo off\r\nstart \"\" \"{exe_str}\"\r\n");
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let content = String::new();

    atomic_write(&path, content.as_bytes(), false)?;
    Ok(true)
}
