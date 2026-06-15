use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;
use tracing::{info, warn};

pub struct PidLock {
    pid_path: PathBuf,
}

impl Default for PidLock {
    fn default() -> Self {
        Self::new()
    }
}

impl PidLock {
    pub fn new() -> Self {
        let pid_path = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("obsync")
            .join("obsync.pid");
        Self { pid_path }
    }

    pub fn acquire(&self) -> Result<()> {
        if self.pid_path.exists() {
            let content = fs::read_to_string(&self.pid_path)?;
            let pid: i32 = content.trim().parse().unwrap_or(0);

            if pid > 0 {
                if is_process_running(pid) {
                    anyhow::bail!(
                        "obsync daemon is already running (PID {})",
                        pid
                    );
                }
                warn!("stale lockfile found, cleaning up");
                fs::remove_file(&self.pid_path)?;
            }
        }

        if let Some(parent) = self.pid_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let pid = std::process::id();
        fs::write(&self.pid_path, pid.to_string())?;
        info!("acquired PID lockfile: {}", self.pid_path.display());
        Ok(())
    }

    pub fn release(&self) -> Result<()> {
        if self.pid_path.exists() {
            fs::remove_file(&self.pid_path)?;
            info!("released PID lockfile");
        }
        Ok(())
    }

    pub fn read_pid(&self) -> Option<i32> {
        let content = fs::read_to_string(&self.pid_path).ok()?;
        content.trim().parse().ok()
    }
}

#[cfg(unix)]
pub fn is_process_running(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

#[cfg(not(unix))]
pub fn is_process_running(_pid: i32) -> bool {
    false
}

pub fn cleanup_tmp_dir() -> Result<()> {
    let tmp_dir = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("obsync")
        .join("tmp");

    if tmp_dir.exists() {
        fs::remove_dir_all(&tmp_dir)
            .with_context(|| format!("failed to clean tmp dir {}", tmp_dir.display()))?;
        fs::create_dir_all(&tmp_dir)?;
        info!("cleaned tmp directory");
    }
    Ok(())
}

pub fn stop_daemon() -> Result<()> {
    let lock = PidLock::new();
    match lock.read_pid() {
        Some(pid) => {
            if !is_process_running(pid) {
                println!("daemon not running (stale PID file)");
                let _ = fs::remove_file(&lock.pid_path);
                return Ok(());
            }

            #[cfg(unix)]
            {
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
            }

            println!("sent SIGTERM to daemon (PID {}), waiting...", pid);

            for _ in 0..30 {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if !is_process_running(pid) {
                    println!("daemon stopped");
                    return Ok(());
                }
            }

            anyhow::bail!("daemon did not stop within 30 seconds");
        }
        None => {
            println!("daemon not running");
            Ok(())
        }
    }
}
