use crate::conflict;
use crate::crypto::VaultKey;
use crate::db::{FileEntry, LocalDb};
use crate::scanner::{self, ScannedFile};
use anyhow::{anyhow, Context, Result};
use std::fs;
use std::path::Path;

/// Derive the per-vault encryption key for a vault, or `None` if E2EE is
/// disabled. Returns an error if E2EE is enabled but no master key is present
/// in the keyring (the user must run `obsync e2ee import`).
pub fn vault_encryptor(
    auth: &crate::auth::AuthState,
    vault: &crate::config::VaultConfig,
) -> Result<Option<VaultKey>> {
    if !vault.e2ee {
        return Ok(None);
    }
    let master = crate::keystore::load_master_key(&auth.server_url, &auth.username)?
        .ok_or_else(|| {
            anyhow!(
                "vault '{}' has E2EE enabled but no master key was found in the keyring; \
                 run `obsync e2ee import` with your recovery phrase",
                vault.name
            )
        })?;
    Ok(Some(master.vault_key(&vault.vault_id)))
}

/// Prepare the request body and the hash to declare to the server. With E2EE,
/// the body is the encrypted blob and the declared hash is the ciphertext hash
/// (which the server verifies and stores); without it, plaintext passes through.
fn prepare_upload_body(enc: Option<&VaultKey>, path: &str, plaintext: Vec<u8>, plaintext_hash: &str) -> Result<(Vec<u8>, String)> {
    match enc {
        Some(vk) => {
            let blob = vk.encrypt(path, &plaintext)?;
            let blob_hash = scanner::compute_hash(&blob);
            Ok((blob, blob_hash))
        }
        None => Ok((plaintext, plaintext_hash.to_string())),
    }
}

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
    enc: Option<&VaultKey>,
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

    let plan = build_sync_plan(db, &scanned, &filtered_server, enc.is_some());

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
        match upload_file_with_conflict(db, vault_path, &client, auth, vault_id, file, enc).await {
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
        match download_file(db, vault_path, &client, auth, vault_id, file, enc).await {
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

/// Re-encrypt and re-upload every local file in the vault, creating new
/// encrypted revisions on the server. Used to migrate a vault that was
/// previously synced in plaintext.
///
/// The caller must (1) have reconciled the local copy with the server first
/// (e.g. a normal plaintext sync) so every file is present locally, and (2)
/// ensure other devices are not syncing concurrently. Each file is force-
/// uploaded at its current revision; the local baseline keeps the plaintext
/// hash so later syncs see the vault as up to date.
pub async fn migrate_vault_to_e2ee(
    db: &LocalDb,
    vault_path: &Path,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    vault_key: &VaultKey,
    ignore_patterns: &[String],
    sync_obsidian_config: bool,
) -> Result<usize> {
    let mut scanner = scanner::Scanner::new(vault_path);
    scanner.ignore_patterns = ignore_patterns.to_vec();
    scanner.skip_obsidian = !sync_obsidian_config;
    let scanned = scanner.scan()?;

    let client = reqwest::Client::new();
    let mut count = 0;
    for file in &scanned {
        tracing::info!("re-encrypting: {}", file.path);
        force_upload(db, vault_path, &client, auth, vault_id, file, Some(vault_key))
            .await
            .with_context(|| format!("failed to re-encrypt {}", file.path))?;
        count += 1;
    }
    Ok(count)
}

fn build_sync_plan(
    db: &LocalDb,
    scanned: &[ScannedFile],
    server_files: &[ServerFileMeta],
    e2ee: bool,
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
            Some(server) if e2ee => {
                // Under E2EE the server stores the ciphertext hash, which is not
                // comparable to the local plaintext hash. Decide using the local
                // baseline: scanned plaintext hash vs last-synced hash (local
                // change) and server rev vs baseline rev (remote change).
                match db.get_file(&file.path).ok().flatten() {
                    None => {
                        // No baseline to compare against; treat the server as the
                        // source of truth and download.
                        to_download.push((*server).clone());
                    }
                    Some(local) => {
                        let local_changed = file.hash != local.hash;
                        let remote_changed = server.rev_counter != local.rev_counter;
                        match (local_changed, remote_changed) {
                            (false, false) => to_skip.push((file.clone(), server.rev_counter)),
                            (true, false) => to_upload.push(file.clone()),
                            (false, true) => to_download.push((*server).clone()),
                            // Both diverged: upload with the baseline rev; the
                            // server returns 409 and conflict handling kicks in.
                            (true, true) => to_upload.push(file.clone()),
                        }
                    }
                }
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
    enc: Option<&VaultKey>,
) -> Result<()> {
    let full_path = vault_path.join(&file.path);
    let plaintext = fs::read(&full_path)
        .with_context(|| format!("failed to read {}", file.path))?;
    let (body, declared_hash) = prepare_upload_body(enc, &file.path, plaintext, &file.hash)?;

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
        .header("X-File-Hash", &declared_hash)
        .header("X-File-Mtime", file.mtime.to_string())
        .body(body)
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

        // Baseline always records the plaintext hash so future scans can detect
        // local changes regardless of whether E2EE is enabled.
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
        handle_upload_conflict(db, vault_path, client, auth, vault_id, file, enc).await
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
    enc: Option<&VaultKey>,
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

        // Download server version to a conflict backup (don't replace local).
        // Decrypt it first so the backup is readable plaintext.
        let server_content = download_content_only(client, auth, vault_id, &server_meta.path, enc).await;
        if let Ok(content) = server_content {
            let _ = conflict::write_conflict_backup(vault_path, &file.path, &auth.device_id, &content);
        }

        // Force upload local version (retry without expected_rev)
        force_upload(db, vault_path, client, auth, vault_id, file, enc).await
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
        match download_file(db, vault_path, client, auth, vault_id, &server_meta, enc).await {
            Ok(()) => Ok(()),
            Err(_) => {
                tracing::warn!("conflict: server version not found, force uploading local");
                force_upload(db, vault_path, client, auth, vault_id, file, enc).await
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
    enc: Option<&VaultKey>,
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

    let mtime = resp
        .headers()
        .get("X-File-Mtime")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(server_file.mtime);

    let content = resp.bytes().await?;

    // Verify integrity against the server-declared hash (the hash of the stored
    // bytes — ciphertext under E2EE, plaintext otherwise).
    let wire_hash = scanner::compute_hash(&content);
    if !hash.is_empty() && wire_hash != hash {
        anyhow::bail!("hash mismatch: expected {}, got {}", hash, wire_hash);
    }

    // Decrypt to plaintext when E2EE is enabled; the GCM tag authenticates it.
    let plaintext = match enc {
        Some(vk) => vk
            .decrypt(&server_file.path, &content)
            .with_context(|| format!("failed to decrypt {}", server_file.path))?,
        None => content.to_vec(),
    };
    let plaintext_hash = scanner::compute_hash(&plaintext);
    let plaintext_size = plaintext.len() as i64;

    let tmp_dir = crate::config::AppConfig::config_dir().join("tmp");
    fs::create_dir_all(&tmp_dir)?;

    let tmp_path = tmp_dir.join(format!("download_{}", server_file.path.replace('/', "_")));
    fs::write(&tmp_path, &plaintext)?;

    let dest_path = vault_path.join(&server_file.path);
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)?;
    }

    // Guard against clobbering an unsynced local file: if a file already exists
    // on disk but we have no baseline for it (e.g. first sync on a new device),
    // its contents may be local edits the user never synced. Preserve them as a
    // conflict backup before overwriting.
    let has_baseline = db.get_file(&server_file.path).ok().flatten().is_some();
    if !has_baseline && dest_path.exists() {
        if let Ok(existing) = fs::read(&dest_path) {
            if existing != plaintext {
                let _ = conflict::write_conflict_backup(
                    vault_path,
                    &server_file.path,
                    &auth.device_id,
                    &existing,
                );
            }
        }
    }

    fs::rename(&tmp_path, &dest_path)
        .with_context(|| format!("failed to rename to {}", dest_path.display()))?;

    // Baseline records the plaintext hash/size so scans compare like-for-like.
    db.upsert_file(&FileEntry {
        path: server_file.path.clone(),
        rev_counter,
        hash: plaintext_hash,
        size: plaintext_size,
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
    enc: Option<&VaultKey>,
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
    let result = upload_file_with_conflict(db, vault_path, &reqwest::Client::new(), auth, vault_id, &scanned, enc).await;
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

    fn set_baseline(db: &LocalDb, path: &str, hash: &str, rev: i64) {
        db.upsert_file(&FileEntry {
            path: path.to_string(),
            rev_counter: rev,
            hash: hash.to_string(),
            size: 100,
            mtime: 1000,
            local_mtime: 1000,
            pending_upload: false,
            deleted: false,
            updated_at: 0,
        })
        .unwrap();
    }

    // Under E2EE the server hash is the ciphertext hash (here a stand-in string
    // that never equals a plaintext hash). The plan must rely on the local
    // baseline, not on comparing plaintext to server hash.

    #[test]
    fn test_e2ee_plan_skips_unchanged() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        set_baseline(&db, "a.md", "plain1", 3);
        let scanned = vec![make_scanned("a.md", "plain1")]; // unchanged locally
        let server = vec![make_server("a.md", "cipherhash", 3)]; // same rev
        let plan = build_sync_plan(&db, &scanned, &server, true);
        assert_eq!(plan.to_skip.len(), 1);
        assert_eq!(plan.to_upload.len(), 0);
        assert_eq!(plan.to_download.len(), 0);
    }

    #[test]
    fn test_e2ee_plan_local_change_uploads() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        set_baseline(&db, "a.md", "plain1", 3);
        let scanned = vec![make_scanned("a.md", "plain2")]; // edited locally
        let server = vec![make_server("a.md", "cipherhash", 3)]; // same rev
        let plan = build_sync_plan(&db, &scanned, &server, true);
        assert_eq!(plan.to_upload.len(), 1);
        assert_eq!(plan.to_download.len(), 0);
    }

    #[test]
    fn test_e2ee_plan_remote_change_downloads() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        set_baseline(&db, "a.md", "plain1", 3);
        let scanned = vec![make_scanned("a.md", "plain1")]; // unchanged locally
        let server = vec![make_server("a.md", "cipherhash", 4)]; // rev advanced
        let plan = build_sync_plan(&db, &scanned, &server, true);
        assert_eq!(plan.to_download.len(), 1);
        assert_eq!(plan.to_upload.len(), 0);
    }

    #[test]
    fn test_e2ee_plan_both_changed_uploads_for_conflict() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        set_baseline(&db, "a.md", "plain1", 3);
        let scanned = vec![make_scanned("a.md", "plain2")]; // edited locally
        let server = vec![make_server("a.md", "cipherhash", 4)]; // and remotely
        let plan = build_sync_plan(&db, &scanned, &server, true);
        // Uploads with baseline rev; server 409 then triggers conflict handling.
        assert_eq!(plan.to_upload.len(), 1);
    }

    #[test]
    fn test_e2ee_plan_no_baseline_downloads() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        // No local baseline; cannot compare plaintext to ciphertext hash.
        let scanned = vec![make_scanned("a.md", "plain1")];
        let server = vec![make_server("a.md", "cipherhash", 1)];
        let plan = build_sync_plan(&db, &scanned, &server, true);
        assert_eq!(plan.to_download.len(), 1);
        assert_eq!(plan.to_upload.len(), 0);
    }

    #[test]
    fn test_e2ee_plan_local_only_uploads() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        let scanned = vec![make_scanned("new.md", "plain1")];
        let server = vec![]; // not on server yet
        let plan = build_sync_plan(&db, &scanned, &server, true);
        assert_eq!(plan.to_upload.len(), 1);
    }

    #[test]
    fn test_sync_plan_local_only() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        let scanned = vec![make_scanned("new.md", "hash1")];
        let server = vec![];
        let plan = build_sync_plan(&db, &scanned, &server, false);
        assert_eq!(plan.to_upload.len(), 1);
        assert_eq!(plan.to_download.len(), 0);
    }

    #[test]
    fn test_sync_plan_server_only() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        let scanned = vec![];
        let server = vec![make_server("remote.md", "hash1", 1)];
        let plan = build_sync_plan(&db, &scanned, &server, false);
        assert_eq!(plan.to_upload.len(), 0);
        assert_eq!(plan.to_download.len(), 1);
    }

    #[test]
    fn test_sync_plan_same_hash() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = LocalDb::open(&dir.path().join("test.db")).unwrap();
        let scanned = vec![make_scanned("file.md", "hash1")];
        let server = vec![make_server("file.md", "hash1", 1)];
        let plan = build_sync_plan(&db, &scanned, &server, false);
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
        let plan = build_sync_plan(&db, &scanned, &server, false);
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
        let plan = build_sync_plan(&db, &scanned, &server, false);
        assert_eq!(plan.to_download.len(), 1);
    }
}

async fn download_content_only(
    client: &reqwest::Client,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    path: &str,
    enc: Option<&VaultKey>,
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
    // Defense-in-depth: verify the transport hash before use, mirroring
    // download_file. (GCM also authenticates the payload when E2EE is on.)
    let declared_hash = resp
        .headers()
        .get("X-File-Hash")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let content = resp.bytes().await?.to_vec();
    if !declared_hash.is_empty() {
        let wire_hash = scanner::compute_hash(&content);
        if wire_hash != declared_hash {
            anyhow::bail!("hash mismatch: expected {}, got {}", declared_hash, wire_hash);
        }
    }
    match enc {
        Some(vk) => vk
            .decrypt(path, &content)
            .with_context(|| format!("failed to decrypt {}", path)),
        None => Ok(content),
    }
}

async fn force_upload(
    db: &LocalDb,
    vault_path: &Path,
    client: &reqwest::Client,
    auth: &crate::auth::AuthState,
    vault_id: &str,
    file: &ScannedFile,
    enc: Option<&VaultKey>,
) -> Result<()> {
    let full_path = vault_path.join(&file.path);
    let plaintext = fs::read(&full_path)?;
    let (body, declared_hash) = prepare_upload_body(enc, &file.path, plaintext, &file.hash)?;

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
        .header("X-File-Hash", &declared_hash)
        .header("X-File-Mtime", file.mtime.to_string())
        .body(body)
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
    enc: Option<&VaultKey>,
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

        match upload_file_with_conflict(db, vault_path, &client, auth, vault_id, &file, enc).await {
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
