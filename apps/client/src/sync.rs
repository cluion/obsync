use crate::conflict;
use crate::db::{FileEntry, LocalDb};
use crate::scanner::{self, ScannedFile};
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;

#[derive(Debug)]
struct SyncPlan {
    to_upload: Vec<ScannedFile>,
    to_download: Vec<ServerFileMeta>,
    to_skip: Vec<(ScannedFile, i64)>,
}

#[derive(Debug, Clone)]
pub struct ServerFileMeta {
    pub path: String,
    pub rev_counter: i64,
    pub hash: String,
    pub size: i64,
    pub mtime: i64,
}

#[derive(Debug, Default)]
pub struct SyncResult {
    pub uploaded: usize,
    pub downloaded: usize,
    pub errors: usize,
    pub skipped: usize,
    pub conflicts: usize,
}

pub async fn run_sync(
    db: &LocalDb,
    vault_path: &Path,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    ignore_patterns: &[String],
    sync_obsidian_config: bool,
) -> Result<SyncResult> {
    let client = reqwest::Client::new();

    let mut scanner = scanner::Scanner::new(vault_path);
    scanner.ignore_patterns = ignore_patterns.to_vec();
    scanner.skip_obsidian = !sync_obsidian_config;
    let scanned = scanner.scan()?;

    let server_files = fetch_server_metadata(&client, &auth.server_url, vault_id, &auth.access_token).await?;

    let filtered_server: Vec<ServerFileMeta> = server_files
        .into_iter()
        .filter(|f| !should_ignore_path(&f.path, ignore_patterns, sync_obsidian_config))
        .collect();

    let plan = build_sync_plan(db, &scanned, &filtered_server);

    for file in &plan.to_skip {
        let _ = db.upsert_file(&FileEntry {
            path: file.0.path.clone(),
            rev_counter: file.1,
            hash: file.0.hash.clone(),
            size: file.0.size as i64,
            mtime: file.0.mtime,
            local_mtime: file.0.mtime,
            pending_upload: false,
            deleted: false,
            updated_at: 0,
        });
    }

    let mut result = SyncResult::default();

    for file in &plan.to_upload {
        tracing::info!("uploading: {}", file.path);
        db.set_pending_upload(&file.path, true).ok();
        match upload_file_with_conflict(db, vault_path, &client, &auth, vault_id, file).await {
            Ok(()) => result.uploaded += 1,
            Err(e) => {
                tracing::error!("upload error {}: {}", file.path, e);
                result.errors += 1;
                db.set_pending_upload(&file.path, false).ok();
            }
        }
    }

    for file in &plan.to_download {
        tracing::info!("downloading: {}", file.path);
        match download_file(db, vault_path, &client, &auth, vault_id, file).await {
            Ok(()) => result.downloaded += 1,
            Err(e) => {
                tracing::error!("download error {}: {}", file.path, e);
                result.errors += 1;
            }
        }
    }

    result.skipped = plan.to_skip.len();
    Ok(result)
}

fn build_sync_plan(
    db: &LocalDb,
    scanned: &[ScannedFile],
    server_files: &[ServerFileMeta],
) -> SyncPlan {
    let mut to_upload: Vec<ScannedFile> = Vec::new();
    let mut to_download: Vec<ServerFileMeta> = Vec::new();
    let mut to_skip: Vec<(ScannedFile, i64)> = Vec::new();

    let server_map: std::collections::HashMap<&str, &ServerFileMeta> = server_files
        .iter()
        .map(|f| (f.path.as_str(), f))
        .collect();

    for file in scanned {
        match server_map.get(file.path.as_str()) {
            None => {
                to_upload.push(file.clone());
            }
            Some(server) => {
                if file.hash == server.hash {
                    to_skip.push((file.clone(), server.rev_counter));
                } else {
                    let local = db.get_file(&file.path).ok().flatten();
                    let expected_rev = local.as_ref().map(|l| l.rev_counter).unwrap_or(server.rev_counter);
                    if expected_rev == server.rev_counter {
                        to_upload.push(file.clone());
                    } else {
                        to_download.push((*server).clone());
                    }
                }
            }
        }
    }

    let local_paths: std::collections::HashSet<&str> = scanned.iter().map(|f| f.path.as_str()).collect();
    for server_file in server_files {
        if !local_paths.contains(server_file.path.as_str()) {
            to_download.push(server_file.clone());
        }
    }

    SyncPlan { to_upload, to_download, to_skip }
}

async fn fetch_server_metadata(
    client: &reqwest::Client,
    server_url: &str,
    vault_id: &str,
    token: &str,
) -> Result<Vec<ServerFileMeta>> {
    let mut all_files = Vec::new();
    let mut cursor: i64 = 0;

    loop {
        let url = format!(
            "{}/api/vault/{}/metadata?cursor={}&limit=1000",
            server_url.trim_end_matches('/'), vault_id, cursor
        );

        let resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", token))
            .send()
            .await
            .context("failed to fetch metadata")?;

        if !resp.status().is_success() {
            anyhow::bail!("metadata fetch failed: {}", resp.status());
        }

        let result: serde_json::Value = resp.json().await?;
        let empty = Vec::new();
        let entries = result["entries"].as_array().unwrap_or(&empty);
        for entry in entries {
            all_files.push(ServerFileMeta {
                path: entry["path"].as_str().unwrap_or("").to_string(),
                rev_counter: entry["rev_counter"].as_i64().unwrap_or(0),
                hash: entry["hash"].as_str().unwrap_or("").to_string(),
                size: entry["size"].as_i64().unwrap_or(0),
                mtime: entry["mtime"].as_i64().unwrap_or(0),
            });
        }

        if !result["has_more"].as_bool().unwrap_or(false) {
            break;
        }
        cursor = result["next_cursor"].as_i64().unwrap_or(0);
    }

    Ok(all_files)
}

pub async fn upload_file_with_conflict(
    db: &LocalDb,
    vault_path: &Path,
    client: &reqwest::Client,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    file: &ScannedFile,
) -> Result<()> {
    let full_path = vault_path.join(&file.path);
    let content = fs::read(&full_path)
        .with_context(|| format!("failed to read {}", file.path))?;

    let local = db.get_file(&file.path).ok().flatten();
    let expected_rev = match &local {
        Some(entry) if !entry.deleted => entry.rev_counter,
        Some(entry) => entry.rev_counter + 1, // soft-deleted: server rev is +1
        _ => 0,
    };

    let url = format!(
        "{}/api/vault/{}/files/{}",
        auth.server_url.trim_end_matches('/'), vault_id, file.path
    );

    let resp = client
        .put(&url)
        .header("Authorization", format!("Bearer {}", auth.access_token))
        .header("X-Expected-Rev-Counter", expected_rev.to_string())
        .header("X-File-Hash", &file.hash)
        .header("X-File-Mtime", file.mtime.to_string())
        .body(content.clone())
        .send()
        .await
        .context("upload request failed")?;

    if resp.status().is_success() {
        let rev_counter = resp
            .headers()
            .get("X-Rev-Counter")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);

        db.upsert_file(&FileEntry {
            path: file.path.clone(),
            rev_counter,
            hash: file.hash.clone(),
            size: file.size as i64,
            mtime: file.mtime,
            local_mtime: file.mtime,
            pending_upload: false,
            deleted: false,
            updated_at: 0,
        })?;
        Ok(())
    } else if resp.status().as_u16() == 409 {
        handle_upload_conflict(db, vault_path, client, auth, vault_id, file).await
    } else {
        anyhow::bail!("upload failed: {} - {}", resp.status(), resp.text().await.unwrap_or_default())
    }
}

async fn handle_upload_conflict(
    db: &LocalDb,
    vault_path: &Path,
    client: &reqwest::Client,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    file: &ScannedFile,
) -> Result<()> {
    if file.path.starts_with(".obsidian/") {
        // Local-wins strategy for .obsidian files: keep local, backup server version
        let server_meta = ServerFileMeta {
            path: file.path.clone(),
            rev_counter: 0,
            hash: String::new(),
            size: 0,
            mtime: 0,
        };

        // Download server version to a conflict backup (don't replace local)
        let server_content = download_content_only(client, auth, vault_id, &server_meta.path).await;
        if let Ok(content) = server_content {
            let _ = conflict::write_conflict_backup(vault_path, &file.path, &auth.device_id, &content);
        }

        // Force upload local version (retry without expected_rev)
        force_upload(db, vault_path, client, auth, vault_id, file).await
    } else {
        // Standard conflict: server wins, backup local
        let local_content = fs::read(vault_path.join(&file.path))?;
        conflict::write_conflict_backup(vault_path, &file.path, &auth.device_id, &local_content)?;

        let server_meta = ServerFileMeta {
            path: file.path.clone(),
            rev_counter: 0,
            hash: String::new(),
            size: 0,
            mtime: 0,
        };
        match download_file(db, vault_path, client, auth, vault_id, &server_meta).await {
            Ok(()) => Ok(()),
            Err(_) => {
                tracing::warn!("conflict: server version not found, force uploading local");
                force_upload(db, vault_path, client, auth, vault_id, file).await
            }
        }
    }
}

pub async fn download_file(
    db: &LocalDb,
    vault_path: &Path,
    client: &reqwest::Client,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    server_file: &ServerFileMeta,
) -> Result<()> {
    let url = format!(
        "{}/api/vault/{}/files/{}",
        auth.server_url.trim_end_matches('/'), vault_id, server_file.path
    );

    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", auth.access_token))
        .send()
        .await
        .context("download request failed")?;

    if !resp.status().is_success() {
        anyhow::bail!("download failed: {}", resp.status());
    }

    let rev_counter = resp
        .headers()
        .get("X-Rev-Counter")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(server_file.rev_counter);

    let hash = resp
        .headers()
        .get("X-File-Hash")
        .and_then(|v| v.to_str().ok())
        .unwrap_or(&server_file.hash)
        .to_string();

    let size = resp
        .headers()
        .get("X-File-Size")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(server_file.size);

    let mtime = resp
        .headers()
        .get("X-File-Mtime")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(server_file.mtime);

    let content = resp.bytes().await?;

    let actual_hash = scanner::compute_hash(&content);
    if !hash.is_empty() && actual_hash != hash {
        anyhow::bail!("hash mismatch: expected {}, got {}", hash, actual_hash);
    }

    let tmp_dir = crate::config::AppConfig::config_dir().join("tmp");
    fs::create_dir_all(&tmp_dir)?;

    let tmp_path = tmp_dir.join(format!("download_{}", server_file.path.replace('/', "_")));
    fs::write(&tmp_path, &content)?;

    let dest_path = vault_path.join(&server_file.path);
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)?;
    }

    fs::rename(&tmp_path, &dest_path)
        .with_context(|| format!("failed to rename to {}", dest_path.display()))?;

    db.upsert_file(&FileEntry {
        path: server_file.path.clone(),
        rev_counter,
        hash: actual_hash,
        size,
        mtime,
        local_mtime: mtime,
        pending_upload: false,
        deleted: false,
        updated_at: 0,
    })?;

    Ok(())
}

pub async fn upload_single(
    db: &LocalDb,
    vault_path: &Path,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    path: &str,
) -> Result<()> {
    let full_path = vault_path.join(path);
    let content = fs::read(&full_path)?;
    let hash = scanner::compute_hash(&content);
    let meta = fs::metadata(&full_path)?;
    let mtime = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;

    let scanned = ScannedFile {
        path: path.to_string(),
        hash,
        size: meta.len(),
        mtime,
    };

    db.set_pending_upload(path, true).ok();
    let result = upload_file_with_conflict(db, vault_path, &reqwest::Client::new(), auth, vault_id, &scanned).await;
    if result.is_err() {
        db.set_pending_upload(path, false).ok();
    }
    result
}

pub async fn rename_remote(
    client: &reqwest::Client,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    old_path: &str,
    new_path: &str,
    expected_rev: i64,
) -> Result<i64> {
    let url = format!(
        "{}/api/vault/{}/rename",
        auth.server_url.trim_end_matches('/'), vault_id
    );

    let body = serde_json::json!({
        "old_path": old_path,
        "new_path": new_path,
        "expected_rev": expected_rev,
    });

    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", auth.access_token))
        .header("X-Device-ID", &auth.device_id)
        .json(&body)
        .send()
        .await?;

    if !resp.status().is_success() {
        anyhow::bail!("rename failed: {}", resp.status());
    }

    let result: serde_json::Value = resp.json().await?;
    let new_rev = result["rev_counter"].as_i64().unwrap_or(expected_rev + 1);
    Ok(new_rev)
}

pub async fn delete_file_remote(
    client: &reqwest::Client,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    path: &str,
    expected_rev: i64,
) -> Result<()> {
    let url = format!(
        "{}/api/vault/{}/files/{}",
        auth.server_url.trim_end_matches('/'), vault_id, path
    );

    let resp = client
        .delete(&url)
        .header("Authorization", format!("Bearer {}", auth.access_token))
        .header("X-Expected-Rev-Counter", expected_rev.to_string())
        .send()
        .await?;

    if !resp.status().is_success() && resp.status().as_u16() != 404 {
        anyhow::bail!("delete failed: {}", resp.status());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::LocalDb;
    use crate::scanner::ScannedFile;
    use std::path::Path;

    fn make_scanned(path: &str, hash: &str) -> ScannedFile {
        ScannedFile { path: path.to_string(), hash: hash.to_string(), size: 100, mtime: 1000 }
    }

    fn make_server(path: &str, hash: &str, rev: i64) -> ServerFileMeta {
        ServerFileMeta { path: path.to_string(), rev_counter: rev, hash: hash.to_string(), size: 100, mtime: 1000 }
    }

    #[test]
    fn test_sync_plan_local_only() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        let scanned = vec![make_scanned("new.md", "hash1")];
        let server = vec![];
        let plan = build_sync_plan(&db, &scanned, &server);
        assert_eq!(plan.to_upload.len(), 1);
        assert_eq!(plan.to_download.len(), 0);
    }

    #[test]
    fn test_sync_plan_server_only() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        let scanned = vec![];
        let server = vec![make_server("remote.md", "hash1", 1)];
        let plan = build_sync_plan(&db, &scanned, &server);
        assert_eq!(plan.to_upload.len(), 0);
        assert_eq!(plan.to_download.len(), 1);
    }

    #[test]
    fn test_sync_plan_same_hash() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        let scanned = vec![make_scanned("file.md", "hash1")];
        let server = vec![make_server("file.md", "hash1", 1)];
        let plan = build_sync_plan(&db, &scanned, &server);
        assert_eq!(plan.to_skip.len(), 1);
        assert_eq!(plan.to_upload.len(), 0);
        assert_eq!(plan.to_download.len(), 0);
    }

    #[test]
    fn test_sync_plan_different_hash_client_ahead() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        // No local entry in db, so expected_rev defaults to server's rev (1)
        // which equals server rev -> client should upload
        let scanned = vec![make_scanned("file.md", "hash_local")];
        let server = vec![make_server("file.md", "hash_server", 1)];
        let plan = build_sync_plan(&db, &scanned, &server);
        assert_eq!(plan.to_upload.len(), 1);
    }

    #[test]
    fn test_sync_plan_different_hash_server_ahead() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        // Local has rev 1, server has rev 2 -> server is ahead, download
        db.upsert_file(&crate::db::FileEntry {
            path: "file.md".to_string(),
            rev_counter: 1,
            hash: "hash_local".to_string(),
            size: 100, mtime: 1000, local_mtime: 1000,
            pending_upload: false, deleted: false, updated_at: 0,
        }).unwrap();
        let scanned = vec![make_scanned("file.md", "hash_local")];
        let server = vec![make_server("file.md", "hash_server", 2)];
        let plan = build_sync_plan(&db, &scanned, &server);
        assert_eq!(plan.to_download.len(), 1);
    }
}

async fn download_content_only(
    client: &reqwest::Client,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    path: &str,
) -> Result<Vec<u8>> {
    let url = format!(
        "{}/api/vault/{}/files/{}",
        auth.server_url.trim_end_matches('/'), vault_id, path
    );
    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", auth.access_token))
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("download failed: {}", resp.status());
    }
    Ok(resp.bytes().await?.to_vec())
}

async fn force_upload(
    db: &LocalDb,
    vault_path: &Path,
    client: &reqwest::Client,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    file: &ScannedFile,
) -> Result<()> {
    let full_path = vault_path.join(&file.path);
    let content = fs::read(&full_path)?;

    let local = db.get_file(&file.path).ok().flatten();
    let expected_rev = match &local {
        Some(entry) if !entry.deleted => entry.rev_counter,
        Some(entry) => entry.rev_counter + 1,
        _ => 0,
    };

    let url = format!(
        "{}/api/vault/{}/files/{}",
        auth.server_url.trim_end_matches('/'), vault_id, file.path
    );

    let resp = client
        .put(&url)
        .header("Authorization", format!("Bearer {}", auth.access_token))
        .header("X-Expected-Rev-Counter", expected_rev.to_string())
        .header("X-File-Hash", &file.hash)
        .header("X-File-Mtime", file.mtime.to_string())
        .body(content)
        .send()
        .await?;

    if resp.status().is_success() {
        let rev_counter = resp
            .headers()
            .get("X-Rev-Counter")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);

        db.upsert_file(&FileEntry {
            path: file.path.clone(),
            rev_counter,
            hash: file.hash.clone(),
            size: file.size as i64,
            mtime: file.mtime,
            local_mtime: file.mtime,
            pending_upload: false,
            deleted: false,
            updated_at: 0,
        })?;
        Ok(())
    } else {
        anyhow::bail!("force upload failed: {}", resp.status())
    }
}

pub async fn quick_local_sync(
    db: &LocalDb,
    vault_path: &Path,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    ignore_patterns: &[String],
    sync_obsidian_config: bool,
) -> Result<usize> {
    let mut scanner = scanner::Scanner::new(vault_path);
    scanner.ignore_patterns = ignore_patterns.to_vec();
    scanner.skip_obsidian = !sync_obsidian_config;

    let mtimes = scanner.scan_mtimes()?;
    let mut to_check: Vec<String> = Vec::new();

    for (path, mtime) in &mtimes {
        let local = db.get_file(path).ok().flatten();
        let needs_check = match &local {
            None => true,
            Some(entry) if entry.deleted => true,
            Some(entry) => entry.local_mtime != *mtime,
        };
        if needs_check {
            to_check.push(path.clone());
        }
    }

    if to_check.is_empty() {
        return Ok(0);
    }

    let mut uploaded = 0;
    let client = reqwest::Client::new();

    for path in &to_check {
        let full_path = vault_path.join(path);
        let content = match std::fs::read(&full_path) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let hash = scanner::compute_hash(&content);
        let meta = match std::fs::metadata(&full_path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let file = scanner::ScannedFile {
            path: path.clone(),
            hash,
            size: meta.len(),
            mtime,
        };

        match upload_file_with_conflict(db, vault_path, &client, auth, vault_id, &file).await {
            Ok(()) => uploaded += 1,
            Err(e) => tracing::error!("quick sync error {}: {}", file.path, e),
        }
    }

    Ok(uploaded)
}

fn should_ignore_path(path: &str, patterns: &[String], sync_obsidian_config: bool) -> bool {
    if path.starts_with(".obsidian/") && !sync_obsidian_config {
        return true;
    }
    let file_name = std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    for pattern in patterns {
        if pattern.contains('/') {
            continue;
        }
        if pattern.starts_with('*') {
            let suffix = &pattern[1..];
            if file_name.ends_with(suffix) {
                return true;
            }
        } else if file_name == *pattern {
            return true;
        }
        let base = pattern.trim_end_matches("/**");
        if path.starts_with(&format!("{}/", base)) || path == base {
            return true;
        }
    }
    false
}
