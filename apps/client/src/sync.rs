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
struct ServerFileMeta {
    path: String,
    rev_counter: i64,
    hash: String,
    size: i64,
    mtime: i64,
}

#[derive(Debug, Default)]
struct SyncResult {
    uploaded: usize,
    downloaded: usize,
    errors: usize,
    skipped: usize,
}

pub fn run_sync(db: &LocalDb, vault_path: &Path, server_url: &str, vault_id: &str) -> Result<()> {
    let version_resp = crate::version::check_version(server_url)?;
    eprintln!(
        "Server version: {} (API {})",
        version_resp.server_version, version_resp.api_version
    );

    let scanner = scanner::Scanner::new(vault_path);
    let scanned = scanner.scan()?;

    eprintln!("Fetching server metadata...");
    let server_files = fetch_server_metadata(server_url, vault_id)?;

    let plan = build_sync_plan(db, &scanned, &server_files);

    eprintln!(
        "Sync plan: {} to upload, {} to download, {} up to date",
        plan.to_upload.len(),
        plan.to_download.len(),
        plan.to_skip.len()
    );

    for file in &plan.to_skip {
        if let Err(e) = db.upsert_file(&FileEntry {
            path: file.0.path.clone(),
            rev_counter: file.1,
            hash: file.0.hash.clone(),
            size: file.0.size as i64,
            mtime: file.0.mtime,
            local_mtime: file.0.mtime,
            updated_at: 0,
        }) {
            eprintln!("WARNING: failed to update index for {}: {}", file.0.path, e);
        }
    }

    let mut result = SyncResult::default();

    for file in &plan.to_upload {
        eprintln!("  Uploading: {}", file.path);
        if let Err(e) = upload_file(db, vault_path, server_url, vault_id, file) {
            eprintln!("  ERROR uploading {}: {}", file.path, e);
            result.errors += 1;
        } else {
            result.uploaded += 1;
        }
    }

    for file in &plan.to_download {
        eprintln!("  Downloading: {}", file.path);
        if let Err(e) = download_file(db, vault_path, server_url, vault_id, file) {
            eprintln!("  ERROR downloading {}: {}", file.path, e);
            result.errors += 1;
        } else {
            result.downloaded += 1;
        }
    }

    result.skipped = plan.to_skip.len();

    eprintln!(
        "Sync complete: {} uploaded, {} downloaded, {} up to date, {} errors",
        result.uploaded, result.downloaded, result.skipped, result.errors
    );

    if result.errors > 0 {
        anyhow::bail!("sync completed with {} errors", result.errors);
    }

    Ok(())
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
                let local = db.get_file(&file.path).ok().flatten();
                to_upload.push(file.clone());
                let _ = local;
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
                        eprintln!(
                            "  WARNING: conflict on {}, server rev {} > local rev {}, downloading server version",
                            file.path, server.rev_counter, expected_rev
                        );
                        to_download.push(ServerFileMeta {
                            path: server.path.clone(),
                            rev_counter: server.rev_counter,
                            hash: server.hash.clone(),
                            size: server.size,
                            mtime: server.mtime,
                        });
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

    SyncPlan {
        to_upload,
        to_download,
        to_skip,
    }
}

fn fetch_server_metadata(server_url: &str, vault_id: &str) -> Result<Vec<ServerFileMeta>> {
    let client = reqwest::blocking::Client::new();
    let mut all_files = Vec::new();
    let mut cursor: i64 = 0;

    loop {
        let url = format!(
            "{}/api/vault/{}/metadata?cursor={}&limit=1000",
            server_url.trim_end_matches('/'),
            vault_id,
            cursor
        );

        let resp = client.get(&url).send().context("failed to fetch metadata")?;
        if !resp.status().is_success() {
            anyhow::bail!("metadata fetch failed: {}", resp.status());
        }

        let result: serde_json::Value = resp.json().context("failed to parse metadata response")?;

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

fn upload_file(
    db: &LocalDb,
    vault_path: &Path,
    server_url: &str,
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
        server_url.trim_end_matches('/'),
        vault_id,
        file.path
    );

    let client = reqwest::blocking::Client::new();
    let resp = client
        .put(&url)
        .header("X-Expected-Rev-Counter", expected_rev.to_string())
        .header("X-File-Hash", &file.hash)
        .header("X-File-Mtime", file.mtime.to_string())
        .body(content)
        .send()
        .context("upload request failed")?;

    if resp.status().is_success() {
        let rev_counter: i64 = resp
            .headers()
            .get("X-Rev-Counter")
            .and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok())
            .and_then(|v: &str| v.parse::<i64>().ok())
            .unwrap_or(0);

        db.upsert_file(&FileEntry {
            path: file.path.clone(),
            rev_counter,
            hash: file.hash.clone(),
            size: file.size as i64,
            mtime: file.mtime,
            local_mtime: file.mtime,
            updated_at: 0,
        })?;
        Ok(())
    } else if resp.status().as_u16() == 409 {
        eprintln!("  CONFLICT on {}, skipping", file.path);
        Ok(())
    } else {
        anyhow::bail!("upload failed: {} - {}", resp.status(), resp.text().unwrap_or_default())
    }
}

fn download_file(
    db: &LocalDb,
    vault_path: &Path,
    server_url: &str,
    vault_id: &str,
    server_file: &ServerFileMeta,
) -> Result<()> {
    let url = format!(
        "{}/api/vault/{}/files/{}",
        server_url.trim_end_matches('/'),
        vault_id,
        server_file.path
    );

    let client = reqwest::blocking::Client::new();
    let resp = client
        .get(&url)
        .send()
        .context("download request failed")?;

    if !resp.status().is_success() {
        anyhow::bail!("download failed: {}", resp.status());
    }

    let content = resp.bytes().context("failed to read download body")?;

    let actual_hash = scanner::compute_hash(&content);
    if actual_hash != server_file.hash {
        anyhow::bail!(
            "downloaded file hash mismatch: expected {}, got {}",
            server_file.hash,
            actual_hash
        );
    }

    let tmp_dir = crate::config::AppConfig::config_dir().join("tmp");
    fs::create_dir_all(&tmp_dir).context("failed to create tmp dir")?;

    let tmp_path = tmp_dir.join(format!("download_{}", server_file.path.replace('/', "_")));
    fs::write(&tmp_path, &content).context("failed to write temp file")?;

    let dest_path = vault_path.join(&server_file.path);
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create dir {}", parent.display()))?;
    }

    fs::rename(&tmp_path, &dest_path)
        .with_context(|| format!("failed to rename to {}", dest_path.display()))?;

    db.upsert_file(&FileEntry {
        path: server_file.path.clone(),
        rev_counter: server_file.rev_counter,
        hash: server_file.hash.clone(),
        size: server_file.size,
        mtime: server_file.mtime,
        local_mtime: server_file.mtime,
        updated_at: 0,
    })?;

    Ok(())
}
