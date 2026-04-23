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
) -> Result<SyncResult> {
    let client = reqwest::Client::new();

    let scanner = scanner::Scanner::new(vault_path);
    let scanned = scanner.scan()?;

    let server_files = fetch_server_metadata(&client, &auth.server_url, vault_id, &auth.access_token).await?;

    let plan = build_sync_plan(db, &scanned, &server_files);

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
    let expected_rev = local.as_ref().map(|l| l.rev_counter).unwrap_or(0);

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
    let local_content = fs::read(vault_path.join(&file.path))?;

    conflict::write_conflict_backup(vault_path, &file.path, &auth.device_id, &local_content)?;

    let server_meta = ServerFileMeta {
        path: file.path.clone(),
        rev_counter: 0,
        hash: String::new(),
        size: 0,
        mtime: 0,
    };
    download_file(db, vault_path, client, auth, vault_id, &server_meta).await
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
