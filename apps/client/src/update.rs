use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

// Mirror version::CLIENT_VERSION so the git tag stays the single source of
// truth — both resolve to the value baked in by build.rs.
pub const CLIENT_VERSION: &str = env!("OBSYNC_PKG_VERSION");

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    prerelease: bool,
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct UpdateCheckResult {
    current_version: String,
    latest_version: String,
    update_available: bool,
    last_checked: i64,
}

pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub download_url: String,
    pub checksum_url: String,
    pub is_prerelease: bool,
}

fn target_triple() -> &'static str {
    if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "aarch64-apple-darwin"
        } else {
            "x86_64-apple-darwin"
        }
    } else if cfg!(target_os = "linux") {
        if cfg!(target_arch = "aarch64") {
            "aarch64-unknown-linux-gnu"
        } else {
            "x86_64-unknown-linux-gnu"
        }
    } else {
        "unknown"
    }
}

pub async fn check_for_update(
    client: &reqwest::Client,
    channel: &str,
) -> Result<Option<UpdateInfo>> {
    let cache_path = update_cache_path();
    let now = chrono::Utc::now().timestamp();

    // Check cache (24-hour interval)
    if let Ok(cache_data) = fs::read_to_string(&cache_path) {
        if let Ok(cached) = serde_json::from_str::<UpdateCheckResult>(&cache_data) {
            if now - cached.last_checked < 86400 {
                if cached.update_available {
                    return Ok(Some(UpdateInfo {
                        current_version: cached.current_version,
                        latest_version: cached.latest_version,
                        download_url: String::new(),
                        checksum_url: String::new(),
                        is_prerelease: false,
                    }));
                }
                return Ok(None);
            }
        }
    }

    let url = "https://api.github.com/repos/obsync/obsync/releases";
    let resp = client
        .get(url)
        .header("User-Agent", "obsync-update-checker")
        .send()
        .await
        .context("failed to check for updates")?;

    if !resp.status().is_success() {
        // Silently fail - don't disrupt user
        return Ok(None);
    }

    let releases: Vec<GitHubRelease> = resp.json().await?;

    let target = target_triple();
    let _asset_name = format!("obsync-{}-{}.tar.gz", "{}", target);

    for release in &releases {
        if release.prerelease && channel != "beta" {
            continue;
        }

        let version = release.tag_name.trim_start_matches('v');
        if version == CLIENT_VERSION {
            break;
        }

        if is_newer_version(version, CLIENT_VERSION) {
            let download_url = release
                .assets
                .iter()
                .find(|a| a.name.contains(target))
                .map(|a| a.browser_download_url.clone());

            let checksum_url = release
                .assets
                .iter()
                .find(|a| a.name == "checksums.txt")
                .map(|a| a.browser_download_url.clone());

            if let (Some(dl), Some(chk)) = (download_url, checksum_url) {
                // Cache the result
                let cache = UpdateCheckResult {
                    current_version: CLIENT_VERSION.to_string(),
                    latest_version: version.to_string(),
                    update_available: true,
                    last_checked: now,
                };
                let _ = fs::create_dir_all(cache_path.parent().unwrap());
                let _ = fs::write(&cache_path, serde_json::to_string(&cache).unwrap());

                return Ok(Some(UpdateInfo {
                    current_version: CLIENT_VERSION.to_string(),
                    latest_version: version.to_string(),
                    download_url: dl,
                    checksum_url: chk,
                    is_prerelease: release.prerelease,
                }));
            }
        }
    }

    // Cache "up to date"
    let cache = UpdateCheckResult {
        current_version: CLIENT_VERSION.to_string(),
        latest_version: CLIENT_VERSION.to_string(),
        update_available: false,
        last_checked: now,
    };
    let _ = fs::create_dir_all(cache_path.parent().unwrap());
    let _ = fs::write(&cache_path, serde_json::to_string(&cache).unwrap());

    Ok(None)
}

pub async fn perform_update(
    client: &reqwest::Client,
    info: &UpdateInfo,
    channel: &str,
) -> Result<()> {
    println!("Updating obsync {} -> {}...", info.current_version, info.latest_version);

    // Download checksums
    let checksums = client
        .get(&info.checksum_url)
        .send()
        .await?
        .text()
        .await?;

    let target = target_triple();
    let expected_hash = checksums
        .lines()
        .find(|l| l.contains(target))
        .and_then(|l| l.split_whitespace().next())
        .context("checksum not found for current platform")?;

    // Download binary
    let resp = client
        .get(&info.download_url)
        .send()
        .await?;

    if !resp.status().is_success() {
        anyhow::bail!("failed to download update: {}", resp.status());
    }

    let bytes = resp.bytes().await?;

    // Verify checksum
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let actual_hash = hex::encode(hasher.finalize());

    if actual_hash != expected_hash {
        anyhow::bail!(
            "checksum verification failed!\n  expected: {}\n  got:      {}\n\nThe downloaded file has been discarded.",
            expected_hash,
            actual_hash
        );
    }

    // Extract binary from tar.gz
    let tmp_dir = tempfile::tempdir()?;
    let archive_path = tmp_dir.path().join("update.tar.gz");
    fs::write(&archive_path, &bytes)?;

    let output = std::process::Command::new("tar")
        .args(["xzf", archive_path.to_str().unwrap(), "-C", tmp_dir.path().to_str().unwrap()])
        .output()?;

    if !output.status.success() {
        anyhow::bail!("failed to extract update archive");
    }

    let new_binary = find_binary_in_dir(tmp_dir.path())
        .context("binary not found in update archive")?;

    // Backup current binary
    let current_exe = std::env::current_exe()?;
    let backup_path = current_exe.with_extension("obsync-backup");
    fs::copy(&current_exe, &backup_path)?;

    // Replace binary
    fs::copy(new_binary, &current_exe)?;

    println!("Update complete! {} -> {}", info.current_version, info.latest_version);
    println!("Previous version backed up at: {}", backup_path.display());
    println!("Run 'obsync restart' to apply the update.");

    // Clear update cache
    let _ = fs::remove_file(update_cache_path());

    let _ = channel; // used for future beta channel support
    Ok(())
}

pub async fn perform_rollback() -> Result<()> {
    let current_exe = std::env::current_exe()?;
    let backup_path = current_exe.with_extension("obsync-backup");

    if !backup_path.exists() {
        anyhow::bail!("no backup found at {}", backup_path.display());
    }

    let backup_meta = fs::metadata(&backup_path)?;
    let current_meta = fs::metadata(&current_exe)?;

    if backup_meta.len() == current_meta.len() {
        // Check if they're the same file (already rolled back)
        let backup_modified = backup_meta.modified()?;
        let current_modified = current_meta.modified()?;
        if backup_modified == current_modified {
            anyhow::bail!("backup and current binary are identical, nothing to rollback");
        }
    }

    fs::copy(&backup_path, &current_exe)?;

    println!("Rollback complete. Restored previous version.");
    println!("Run 'obsync restart' to apply.");
    Ok(())
}

fn update_cache_path() -> PathBuf {
    crate::config::AppConfig::config_dir().join("update_cache.json")
}

fn find_binary_in_dir(dir: &Path) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        if path.is_file() {
            let name = path.file_name()?.to_string_lossy().to_string();
            if name == "obsync" || name == "obsync.exe" {
                return Some(path);
            }
        }
        if path.is_dir() {
            if let Some(found) = find_binary_in_dir(&path) {
                return Some(found);
            }
        }
    }
    None
}

fn is_newer_version(latest: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u32> {
        v.trim_start_matches('v')
            .split('.')
            .filter_map(|s| s.parse().ok())
            .collect()
    };

    let l = parse(latest);
    let c = parse(current);

    for i in 0..l.len().max(c.len()) {
        let lv = l.get(i).copied().unwrap_or(0);
        let cv = c.get(i).copied().unwrap_or(0);
        if lv > cv {
            return true;
        }
        if lv < cv {
            return false;
        }
    }
    false
}

pub fn format_update_status(info: &Option<UpdateInfo>) -> String {
    match info {
        Some(info) => format!(
            "Update available: {} -> {} (run `obsync update` to update)",
            info.current_version, info.latest_version
        ),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_newer_version_major() {
        assert!(is_newer_version("2.0.0", "1.0.0"));
    }

    #[test]
    fn test_is_newer_version_minor() {
        assert!(is_newer_version("1.1.0", "1.0.0"));
    }

    #[test]
    fn test_is_newer_version_patch() {
        assert!(is_newer_version("1.0.1", "1.0.0"));
    }

    #[test]
    fn test_is_not_newer_same() {
        assert!(!is_newer_version("1.0.0", "1.0.0"));
    }

    #[test]
    fn test_is_not_newer_older() {
        assert!(!is_newer_version("1.0.0", "1.1.0"));
    }

    #[test]
    fn test_is_newer_version_with_v() {
        assert!(is_newer_version("v1.1.0", "v1.0.0"));
    }

    #[test]
    fn test_target_triple() {
        let triple = target_triple();
        assert!(triple.contains("darwin") || triple.contains("linux"));
    }

    #[test]
    fn test_format_update_status_available() {
        let info = Some(UpdateInfo {
            current_version: "0.1.0".to_string(),
            latest_version: "0.2.0".to_string(),
            download_url: String::new(),
            checksum_url: String::new(),
            is_prerelease: false,
        });
        let status = format_update_status(&info);
        assert!(status.contains("0.1.0"));
        assert!(status.contains("0.2.0"));
        assert!(status.contains("obsync update"));
    }

    #[test]
    fn test_format_update_status_none() {
        let status = format_update_status(&None);
        assert!(status.is_empty());
    }
}
