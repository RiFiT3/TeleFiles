use crate::config::restrict_file_permissions;
use crate::error::{Result, TeleFilesError};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// RAII single-instance lock per TeleFiles data directory.
/// Prevents two instances from opening the same Telegram session or mounting the same drive.
pub struct InstanceLock {
    path: PathBuf,
    pid: u32,
}

impl InstanceLock {
    pub fn acquire(data_dir: &Path) -> Result<Self> {
        fs::create_dir_all(data_dir)
            .map_err(|e| TeleFilesError::io(format!("creating {}", data_dir.display()), e))?;
        let path = data_dir.join("telefiles.lock");
        let pid = std::process::id();

        for _ in 0..3 {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    restrict_file_permissions(&path);
                    let _ = write!(f, "{pid}");
                    let _ = f.sync_all();
                    return Ok(Self { path, pid });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let owner = fs::read_to_string(&path)
                        .ok()
                        .and_then(|s| s.trim().parse::<u32>().ok())
                        .unwrap_or(0);
                    if owner != 0 && owner != pid && is_telefiles_process_alive(owner) {
                        return Err(TeleFilesError::AlreadyRunning { pid: owner });
                    }
                    // Stale lock from a crashed process — remove and retry.
                    let _ = fs::remove_file(&path);
                }
                Err(e) => {
                    return Err(TeleFilesError::io(
                        format!("acquiring lock {}", path.display()),
                        e,
                    ));
                }
            }
        }
        Err(TeleFilesError::Other(
            "Could not acquire single-instance lock after retries".into(),
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if let Ok(raw) = fs::read_to_string(&self.path)
            && raw.trim().parse::<u32>().ok() == Some(self.pid)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(target_os = "linux")]
fn is_telefiles_process_alive(pid: u32) -> bool {
    let proc_dir = PathBuf::from(format!("/proc/{pid}"));
    if !proc_dir.exists() {
        return false;
    }
    match fs::read(proc_dir.join("cmdline")) {
        Ok(bytes) => {
            let cmd = String::from_utf8_lossy(&bytes).to_lowercase();
            cmd.contains("telefiles")
        }
        Err(_) => false,
    }
}

#[cfg(target_os = "macos")]
fn is_telefiles_process_alive(pid: u32) -> bool {
    std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .to_lowercase()
                    .contains("telefiles")
        })
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
fn is_telefiles_process_alive(pid: u32) -> bool {
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .to_lowercase()
                    .contains("telefiles")
        })
        .unwrap_or(false)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn is_telefiles_process_alive(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_lock_is_reclaimed() {
        let tmp = tempfile::tempdir().unwrap();
        let lock_file = tmp.path().join("telefiles.lock");
        fs::write(&lock_file, "999999999").unwrap();
        let guard = InstanceLock::acquire(tmp.path()).unwrap();
        assert!(guard.path().exists());
        drop(guard);
        assert!(!lock_file.exists());
    }
}
