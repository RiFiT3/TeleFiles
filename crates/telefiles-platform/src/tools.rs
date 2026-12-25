use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use telefiles_core::error::{Result, TeleFilesError};

/// Searches common install locations across Linux, macOS, and Windows plus `<exe_dir>/vendor`,
/// `<data_dir>/tools`, and `PATH`.
pub fn find_tool(names: &[&str], check_arg: &str, data_dir: Option<&Path>) -> Option<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(dd) = data_dir {
        search_dirs.push(dd.join("tools"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        search_dirs.push(dir.join("vendor"));
        search_dirs.push(dir.join("bin"));
        search_dirs.push(dir.to_path_buf());
    }
    #[cfg(unix)]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            search_dirs.push(home.join(".local").join("bin"));
            search_dirs.push(home.join("bin"));
        }
        search_dirs.push(PathBuf::from("/opt/homebrew/bin"));
        search_dirs.push(PathBuf::from("/usr/local/bin"));
        search_dirs.push(PathBuf::from("/usr/bin"));
        search_dirs.push(PathBuf::from("/bin"));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(la) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            search_dirs.push(la.join("Microsoft").join("WinGet").join("Links"));
            search_dirs.push(la.join("Programs").join("rclone"));
            search_dirs.push(la.join("Programs").join("ffmpeg").join("bin"));
        }
        if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            search_dirs.push(home.join("scoop").join("shims"));
        }
        if let Some(pd) = std::env::var_os("ProgramData").map(PathBuf::from) {
            search_dirs.push(pd.join("chocolatey").join("bin"));
        }
        search_dirs.push(PathBuf::from(r"C:\Program Files\rclone"));
        search_dirs.push(PathBuf::from(r"C:\ffmpeg\bin"));
        search_dirs.push(PathBuf::from(r"C:\Program Files\ffmpeg\bin"));
    }

    for dir in search_dirs {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() && verify_executable(&candidate, check_arg) {
                return Some(candidate);
            }
        }
    }

    // Finally fall back to PATH lookup directly.
    for name in names {
        let p = PathBuf::from(name);
        if verify_executable(&p, check_arg) {
            return Some(p);
        }
    }
    None
}

fn verify_executable(path: &Path, check_arg: &str) -> bool {
    Command::new(path)
        .arg(check_arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Returns the official rclone release zip filename for the current OS and CPU architecture.
pub fn rclone_archive_name() -> Option<&'static str> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    return Some("rclone-current-linux-amd64.zip");
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    return Some("rclone-current-linux-arm64.zip");
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    return Some("rclone-current-osx-amd64.zip");
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    return Some("rclone-current-osx-arm64.zip");
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    return Some("rclone-current-windows-amd64.zip");
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    return Some("rclone-current-windows-arm64.zip");
    #[allow(unreachable_code)]
    None
}

/// Downloads the official rclone binary into `<data_dir>/tools/`, verifying its SHA-256
/// digest against `downloads.rclone.org/SHA256SUMS` before installing it.
pub async fn download_official_rclone(data_dir: &Path) -> Result<PathBuf> {
    let archive_name = rclone_archive_name().ok_or_else(|| {
        TeleFilesError::Unsupported("No prebuilt rclone binary for this OS/architecture.".into())
    })?;
    let base_url = "https://downloads.rclone.org";
    let zip_url = format!("{base_url}/{archive_name}");
    let sums_url = format!("{base_url}/SHA256SUMS");

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| TeleFilesError::Network(format!("HTTP client error: {e}")))?;

    let sums_text = client
        .get(&sums_url)
        .send()
        .await
        .map_err(|e| TeleFilesError::Network(format!("Failed to fetch rclone SHA256SUMS: {e}")))?
        .error_for_status()
        .map_err(|e| TeleFilesError::Network(format!("rclone SHA256SUMS HTTP error: {e}")))?
        .text()
        .await
        .map_err(|e| TeleFilesError::Network(format!("Invalid SHA256SUMS text: {e}")))?;

    let expected_sha = parse_sha256sum_for(&sums_text, archive_name).ok_or_else(|| {
        TeleFilesError::Format(format!("SHA-256 entry missing for {archive_name}"))
    })?;

    let zip_bytes = client
        .get(&zip_url)
        .send()
        .await
        .map_err(|e| TeleFilesError::Network(format!("Failed to download rclone: {e}")))?
        .error_for_status()
        .map_err(|e| TeleFilesError::Network(format!("rclone download HTTP error: {e}")))?
        .bytes()
        .await
        .map_err(|e| TeleFilesError::Network(format!("Failed reading rclone archive: {e}")))?;

    // Note: use zip verification with sha2 digest via ring/sha2? Compute via sha1? Wait: telefiles-platform has ring indirectly;
    // keep SHA-256 verification pure Rust by checking with telefiles-core helper or sha2? Wait: telefiles-core exposes crypto helpers;
    // let's check via Command or add sha2 to platform — actually `sha256_hex` helper can be added in one line in telefiles-core or here!
    let actual_sha = telefiles_core::crypto::sha256_hex(&zip_bytes);
    if !actual_sha.eq_ignore_ascii_case(&expected_sha) {
        return Err(TeleFilesError::Format(
            "Downloaded rclone archive failed SHA-256 verification.".into(),
        ));
    }

    let tools_dir = data_dir.join("tools");
    fs::create_dir_all(&tools_dir)
        .map_err(|e| TeleFilesError::io("creating tools directory", e))?;
    let target_name = if cfg!(target_os = "windows") {
        "rclone.exe"
    } else {
        "rclone"
    };
    let dest = tools_dir.join(target_name);
    let cursor = std::io::Cursor::new(zip_bytes);
    let mut archive = zip::ZipArchive::new(cursor)
        .map_err(|e| TeleFilesError::Format(format!("Invalid rclone zip archive: {e}")))?;

    let mut extracted = false;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| TeleFilesError::Format(format!("Zip entry error: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let file_name = entry
            .name()
            .rsplit('/')
            .next()
            .unwrap_or(entry.name())
            .to_string();
        if file_name.eq_ignore_ascii_case(target_name) {
            let tmp = tools_dir.join(format!("{target_name}.tmp"));
            let mut out = fs::File::create(&tmp)
                .map_err(|e| TeleFilesError::io("creating rclone binary", e))?;
            let mut buf = [0u8; 64 * 1024];
            loop {
                let n = entry
                    .read(&mut buf)
                    .map_err(|e| TeleFilesError::io("extracting rclone binary", e))?;
                if n == 0 {
                    break;
                }
                std::io::Write::write_all(&mut out, &buf[..n])
                    .map_err(|e| TeleFilesError::io("writing rclone binary", e))?;
            }
            drop(out);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
            }
            fs::rename(&tmp, &dest)
                .map_err(|e| TeleFilesError::io("finalizing rclone binary", e))?;
            extracted = true;
            break;
        }
    }

    if !extracted {
        return Err(TeleFilesError::NotFound(format!(
            "{target_name} was not found inside {archive_name}"
        )));
    }
    Ok(dest)
}

pub fn parse_sha256sum_for(sums_text: &str, filename: &str) -> Option<String> {
    for line in sums_text.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == filename && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Platform-specific install hint URL for the kernel mount driver (fuse3 / macFUSE / WinFsp).
pub fn mount_driver_help_url() -> &'static str {
    #[cfg(target_os = "windows")]
    return "https://winfsp.dev/rel/";
    #[cfg(target_os = "macos")]
    return "https://osxfuse.github.io/";
    #[cfg(target_os = "linux")]
    return "https://github.com/libfuse/libfuse";
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    return "https://rclone.org/install/";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rclone_sha256sums() {
        let sample = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  other.zip\n\
                      0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef *rclone-current-linux-amd64.zip\n";
        assert_eq!(
            parse_sha256sum_for(sample, "rclone-current-linux-amd64.zip").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert!(parse_sha256sum_for(sample, "missing.zip").is_none());
    }
}
