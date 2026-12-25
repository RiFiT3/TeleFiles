use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use telefiles_core::cache::hold_pending_rclone_uploads;
use telefiles_core::config::atomic_write;
use telefiles_core::error::{Result, TeleFilesError};

const ORPHAN_PIDS_FILE: &str = "montagens-rclone.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrphanMountRecord {
    pub pid: u32,
    pub mount_point: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveMountInfo {
    pub drive_id: String,
    pub label: String,
    pub mount_point: String,
    pub rc_port: u16,
    pub pid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RcloneQueueEntry {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub uploading: bool,
}

pub struct ManagedMount {
    pub info: ActiveMountInfo,
    rc_user: String,
    rc_pass: String,
    child: Child,
    created_dir: bool,
    data_dir: PathBuf,
}

impl ManagedMount {
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub async fn query_upload_queue(&self) -> Vec<RcloneQueueEntry> {
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_millis(1500))
            .build()
        {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let url = format!("http://127.0.0.1:{}/vfs/queue", self.info.rc_port);
        let resp = match client
            .post(&url)
            .basic_auth(&self.rc_user, Some(&self.rc_pass))
            .json(&serde_json::json!({}))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => return Vec::new(),
        };
        let Ok(json) = resp.json::<serde_json::Value>().await else {
            return Vec::new();
        };
        json.get("queue")
            .and_then(|q| q.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|q| {
                        let full = q
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let name = full.rsplit('/').next().unwrap_or(&full).to_string();
                        RcloneQueueEntry {
                            name,
                            path: full,
                            size: q.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
                            uploading: q
                                .get("uploading")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn unmount(mut self) {
        unmount_target(&self.info.mount_point);
        let _ = self.child.kill();
        let _ = self.child.wait();
        remove_pid_record(&self.data_dir, self.info.pid);
        #[cfg(not(target_os = "windows"))]
        if self.created_dir {
            let p = Path::new(&self.info.mount_point);
            if !is_mounted(p)
                && let Ok(mut entries) = fs::read_dir(p)
                && entries.next().is_none()
            {
                let _ = fs::remove_dir(p);
            }
        }
    }
}

impl Drop for ManagedMount {
    fn drop(&mut self) {
        unmount_target(&self.info.mount_point);
        let _ = self.child.kill();
        let _ = self.child.wait();
        remove_pid_record(&self.data_dir, self.info.pid);
    }
}

use crate::tools::find_tool;

/// Discovers `rclone` in `<data_dir>/tools`, `<exe_dir>/vendor`, common OS dirs, or `PATH`.
pub fn find_rclone() -> Option<PathBuf> {
    find_rclone_in(None)
}

pub fn find_rclone_in(data_dir: Option<&Path>) -> Option<PathBuf> {
    find_tool(
        if cfg!(target_os = "windows") {
            &["rclone.exe", "rclone"]
        } else {
            &["rclone"]
        },
        "version",
        data_dir,
    )
}

/// Returns the first free Windows drive letter from `Z:` down to `D:`.
pub fn free_windows_drive_letter() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        for letter in (b'D'..=b'Z').rev() {
            let root = format!("{}:\\", letter as char);
            if !Path::new(&root).exists() {
                return Some(format!("{}:", letter as char));
            }
        }
        None
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Checks platform mount driver prerequisites (WinFsp on Windows, fuse3/macFUSE on Unix).
pub fn mount_driver_status() -> std::result::Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let pf86 =
            std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
        let exists = Path::new(&pf86).join(r"WinFsp\bin\winfsp-x64.dll").exists()
            || Path::new(&pf).join(r"WinFsp\bin\winfsp-x64.dll").exists();
        if !exists {
            return Err("WinFsp is not installed. Install WinFsp from https://winfsp.dev/rel/ to mount drives on Windows.".into());
        }
    }
    #[cfg(target_os = "linux")]
    {
        let has_fuse = Path::new("/dev/fuse").exists();
        let has_fusermount = which_exists("fusermount3") || which_exists("fusermount");
        if !has_fuse || !has_fusermount {
            return Err("FUSE3 is unavailable (/dev/fuse or fusermount3 missing). Install fuse3 to mount system drives.".into());
        }
    }
    #[cfg(target_os = "macos")]
    {
        if !Path::new("/Library/Filesystems/macfuse.fs").exists()
            && !Path::new("/Library/Filesystems/osxfuse.fs").exists()
        {
            return Err(
                "macFUSE is not installed. Install macFUSE to mount system drives on macOS.".into(),
            );
        }
    }
    Ok(())
}

fn which_exists(cmd: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {cmd} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Sanitizes volume name for Explorer / Finder / Nemo (max 32 chars, no illegal chars).
pub fn sanitize_volume_label(name: &str, fallback: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'..='\x1f' => ' ',
            other => other,
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let clipped: String = collapsed.chars().take(32).collect();
    let trimmed = clipped.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Chooses a safe non-colliding folder under `$HOME` on Linux/macOS.
pub fn free_unix_mount_dir(label: &str, home: &Path) -> PathBuf {
    let base = sanitize_volume_label(label, "TeleFiles")
        .trim_start_matches('.')
        .to_string();
    let base = if base.is_empty() {
        "TeleFiles".to_string()
    } else {
        base
    };
    let candidates = [
        base.clone(),
        format!("{base} (TeleFiles)"),
        format!("{base} (TeleFiles 2)"),
        format!("{base} (TeleFiles 3)"),
    ];
    for name in candidates {
        let p = home.join(&name);
        if !p.exists() || is_mounted(&p) {
            return p;
        }
        if p.is_dir()
            && let Ok(mut it) = fs::read_dir(&p)
            && it.next().is_none()
        {
            return p;
        }
    }
    home.join(format!(
        "{base} (TeleFiles {})",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    ))
}

#[cfg(target_os = "linux")]
pub fn is_mounted(path: &Path) -> bool {
    let Ok(target) =
        fs::canonicalize(path).or_else(|_| Ok::<_, std::io::Error>(path.to_path_buf()))
    else {
        return false;
    };
    let target_s = target.to_string_lossy();
    fs::read_to_string("/proc/mounts")
        .map(|mounts| {
            mounts.lines().any(|line| {
                let mut cols = line.split_whitespace();
                let _dev = cols.next();
                if let Some(mp) = cols.next() {
                    mp.replace("\\040", " ") == target_s
                } else {
                    false
                }
            })
        })
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
pub fn is_mounted(path: &Path) -> bool {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let target_s = target.to_string_lossy();
    let raw_s = path.to_string_lossy();
    Command::new("mount")
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout).lines().any(|line| {
                line.contains(&format!(" on {target_s} "))
                    || line.contains(&format!(" on {raw_s} "))
            })
        })
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
pub fn is_mounted(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    let s = path.to_string_lossy();
    let b = s.as_bytes();
    let is_drive_root = b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b.len() == 2 || (b.len() == 3 && (b[2] == b'\\' || b[2] == b'/')));
    if is_drive_root {
        let root = format!("{}:\\", b[0] as char);
        return Path::new(&root).exists();
    }
    fs::symlink_metadata(path)
        .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
        .unwrap_or(false)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn is_mounted(_path: &Path) -> bool {
    false
}

/// Detects dead FUSE mount points (`ENOTCONN`, `EIO`, `ESTALE`) left behind after a crash.
#[cfg(unix)]
pub fn is_dead_fuse_mount(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(_) => false,
        Err(e) => matches!(
            e.raw_os_error(),
            Some(107) | Some(5) | Some(116) | Some(103)
        ),
    }
}

#[cfg(not(unix))]
pub fn is_dead_fuse_mount(_path: &Path) -> bool {
    false
}

pub fn unmount_target(mount_point: &str) {
    #[cfg(target_os = "linux")]
    {
        for (cmd, args) in [
            ("fusermount3", ["-u", mount_point]),
            ("fusermount", ["-u", mount_point]),
            ("fusermount3", ["-uz", mount_point]),
            ("fusermount", ["-uz", mount_point]),
            ("umount", ["-l", mount_point]),
        ] {
            let _ = Command::new(cmd)
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if !is_mounted(Path::new(mount_point)) {
                return;
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("diskutil")
            .args(["unmount", "force", mount_point])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = mount_point;
    }
}

/// Cleans up orphan rclone processes recorded in a previous crashed session.
pub fn cleanup_orphan_mounts(data_dir: &Path) -> Vec<String> {
    let records = load_pid_records(data_dir);
    let mut cleaned = Vec::new();
    for rec in records {
        if is_rclone_pid_alive(rec.pid) {
            unmount_target(&rec.mount_point);
            terminate_pid(rec.pid);
            cleaned.push(rec.mount_point);
        }
    }
    let _ = save_pid_records(data_dir, &[]);
    cleaned
}

fn load_pid_records(data_dir: &Path) -> Vec<OrphanMountRecord> {
    fs::read_to_string(data_dir.join(ORPHAN_PIDS_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_pid_records(data_dir: &Path, list: &[OrphanMountRecord]) -> Result<()> {
    let p = data_dir.join(ORPHAN_PIDS_FILE);
    if list.is_empty() {
        let _ = fs::remove_file(&p);
        return Ok(());
    }
    let bytes =
        serde_json::to_vec(list).map_err(|e| TeleFilesError::json("serializing mount pids", e))?;
    atomic_write(&p, &bytes, false)
}

fn record_pid(data_dir: &Path, pid: u32, mount_point: &str) {
    let mut list = load_pid_records(data_dir);
    list.retain(|r| r.pid != pid);
    list.push(OrphanMountRecord {
        pid,
        mount_point: mount_point.to_string(),
    });
    let _ = save_pid_records(data_dir, &list);
}

fn remove_pid_record(data_dir: &Path, pid: u32) {
    let mut list = load_pid_records(data_dir);
    let before = list.len();
    list.retain(|r| r.pid != pid);
    if list.len() != before {
        let _ = save_pid_records(data_dir, &list);
    }
}

#[cfg(target_os = "linux")]
fn is_rclone_pid_alive(pid: u32) -> bool {
    fs::read(format!("/proc/{pid}/cmdline"))
        .map(|b| {
            String::from_utf8_lossy(&b)
                .to_ascii_lowercase()
                .contains("rclone")
        })
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn is_rclone_pid_alive(pid: u32) -> bool {
    Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .to_ascii_lowercase()
                .contains("rclone")
        })
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
fn is_rclone_pid_alive(pid: u32) -> bool {
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .to_ascii_lowercase()
                .contains("rclone")
        })
        .unwrap_or(false)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn is_rclone_pid_alive(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
fn terminate_pid(pid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(target_os = "windows")]
fn terminate_pid(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Spawns `rclone mount` pointing at a local loopback WebDAV endpoint with conservative cache settings.
#[allow(clippy::too_many_arguments)]
pub fn spawn_rclone_mount(
    data_dir: &Path,
    drive_id: &str,
    label: &str,
    webdav_url: &str,
    bearer_token: &str,
    mount_point: &str,
    vfs_max_size: &str,
    vfs_max_age: &str,
    is_gdrive: bool,
) -> Result<ManagedMount> {
    let rclone = find_rclone_in(Some(data_dir)).ok_or_else(|| TeleFilesError::ToolMissing {
        tool: "rclone".into(),
        install_hint: "Click 'Download rclone' in Settings -> Mounts, or install rclone manually."
            .into(),
    })?;
    if let Err(msg) = mount_driver_status() {
        return Err(TeleFilesError::Mount(msg));
    }

    let remote_name = format!(
        "telefiles_{}",
        drive_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
    );
    let conf_path = data_dir.join(format!("rclone-{remote_name}.conf"));
    let log_path = data_dir.join(format!("rclone-{remote_name}.log"));
    let cache_dir = data_dir.join("cache").join(&remote_name);
    fs::create_dir_all(&cache_dir)
        .map_err(|e| TeleFilesError::io("creating rclone cache dir", e))?;

    // Move unfinished dirty uploads aside before mounting so they never re-upload unexpectedly.
    let _ = hold_pending_rclone_uploads(&cache_dir);

    let mut created_dir = false;
    #[cfg(not(target_os = "windows"))]
    {
        let target = Path::new(mount_point);
        if is_dead_fuse_mount(target) {
            unmount_target(mount_point);
        }
        if !target.exists() {
            fs::create_dir_all(target)
                .map_err(|e| TeleFilesError::io("creating mount directory", e))?;
            created_dir = true;
        }
        if is_mounted(target) {
            return Err(TeleFilesError::Mount(format!(
                "{mount_point} is already mounted"
            )));
        }
    }

    let rc_listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| TeleFilesError::io("allocating rclone rc port", e))?;
    let rc_port = rc_listener
        .local_addr()
        .map_err(|e| TeleFilesError::io("reading rc port", e))?
        .port();
    drop(rc_listener);

    let rc_user = "telefiles".to_string();
    let rc_pass = uuid::Uuid::new_v4().simple().to_string();

    let status = Command::new(&rclone)
        .args([
            "--config",
            &conf_path.to_string_lossy(),
            "config",
            "create",
            "--non-interactive",
            "--no-obscure",
            &remote_name,
            "webdav",
            &format!("url={webdav_url}"),
            "vendor=other",
            &format!("bearer_token={bearer_token}"),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .map_err(|e| TeleFilesError::ProcessFailed {
            tool: "rclone".into(),
            message: e.to_string(),
        })?;
    if !status.success() {
        return Err(TeleFilesError::Mount("rclone config create failed".into()));
    }

    let volname = sanitize_volume_label(label, "TeleFiles");
    let mut cmd = Command::new(&rclone);
    cmd.args([
        "--config",
        &conf_path.to_string_lossy(),
        "mount",
        &format!("{remote_name}:"),
        mount_point,
        "--vfs-cache-mode",
        "writes",
        "--vfs-fast-fingerprint",
        "--vfs-cache-max-size",
        vfs_max_size,
        "--vfs-cache-max-age",
        vfs_max_age,
        "--vfs-cache-poll-interval",
        "1m",
        "--vfs-write-back",
        "2s",
        "--dir-cache-time",
        "5m",
        "--attr-timeout",
        "1s",
        "--vfs-read-chunk-size",
        if is_gdrive { "1M" } else { "16M" },
        "--vfs-read-chunk-size-limit",
        "128M",
        "--poll-interval",
        "0",
        "--no-checksum",
        "--cache-dir",
        &cache_dir.to_string_lossy(),
        "--volname",
        &volname,
        "--timeout",
        "24h",
        "--rc",
        "--rc-addr",
        &format!("127.0.0.1:{rc_port}"),
        "--rc-user",
        &rc_user,
        "--rc-pass",
        &rc_pass,
        "--log-level",
        "NOTICE",
        "--log-file",
        &log_path.to_string_lossy(),
    ]);
    if is_gdrive {
        cmd.args(["--buffer-size", "0"]);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let _ = fs::remove_file(&log_path);
    let mut child = cmd.spawn().map_err(|e| TeleFilesError::ProcessFailed {
        tool: "rclone".into(),
        message: e.to_string(),
    })?;
    std::thread::sleep(Duration::from_millis(450));
    if let Ok(Some(exit_status)) = child.try_wait() {
        let tail = fs::read_to_string(&log_path)
            .ok()
            .and_then(|s| {
                s.lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("rclone exited with {exit_status}"));
        return Err(TeleFilesError::Mount(tail));
    }
    let pid = child.id();
    record_pid(data_dir, pid, mount_point);

    Ok(ManagedMount {
        info: ActiveMountInfo {
            drive_id: drive_id.to_string(),
            label: volname,
            mount_point: mount_point.to_string(),
            rc_port,
            pid,
        },
        rc_user,
        rc_pass,
        child,
        created_dir,
        data_dir: data_dir.to_path_buf(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_label_and_unix_dir_are_safe() {
        assert_eq!(
            sanitize_volume_label("My:Drive/2026*?", "TeleFiles"),
            "My Drive 2026"
        );
        let tmp = tempfile::tempdir().unwrap();
        let existing = tmp.path().join("Photos");
        fs::create_dir_all(&existing).unwrap();
        fs::write(existing.join("keep.jpg"), b"data").unwrap();
        let chosen = free_unix_mount_dir("Photos", tmp.path());
        assert!(chosen.to_string_lossy().contains("(TeleFiles)"));
    }
}
