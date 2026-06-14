use crate::auth::AuthState;
use crate::crypto::VaultKey;
use crate::db::LocalDb;
use crate::sync::{self, ServerFileMeta};
use anyhow::Result;
use std::path::Path;

#[derive(Debug, Default)]
pub struct CatchupResult {
    pub downloaded: usize,
    pub uploaded: usize,
    pub deleted: usize,
    pub skipped: usize,
    pub errors: usize,
}

pub async fn run_catchup(
    db: &LocalDb,
    vault_path: &Path,
    auth: &AuthState,
    vault_id: &str,
    ignore_patterns: &[String],
    sync_obsidian_config: bool,
    enc: Option<&VaultKey>,
) -> Result<CatchupResult> {
    let mut result = CatchupResult::default();

    let last_seq = db.get_last_seen_seq(vault_id)?;
    let events = fetch_events_since(auth, vault_id, last_seq).await;

    match events {
        Ok(events) if !events.is_empty() => {
            tracing::info!("catchup: {} events since seq {}", events.len(), last_seq);
            process_events(db, vault_path, auth, vault_id, events, &mut result, enc).await?;
            return Ok(result);
        }
        Ok(_) => {
            tracing::info!("catchup: no new events");
        }
        Err(e) => {
            tracing::warn!("catchup: event log fetch failed ({}), falling back to full metadata comparison", e);
        }
    }

    full_metadata_sync(db, vault_path, auth, vault_id, ignore_patterns, sync_obsidian_config, &mut result, enc).await?;
    Ok(result)
}

#[derive(Debug, serde::Deserialize)]
struct WsEvent {
    seq: i64,
    event_type: String,
    path: String,
    #[serde(default)]
    rev: String,
    #[serde(default)]
    old_path: String,
}

async fn fetch_events_since(
    auth: &AuthState,
    vault_id: &str,
    after_seq: i64,
) -> Result<Vec<WsEvent>> {
    let client = reqwest::Client::new();
    let url = format!(
        "{}/api/vault/{}/events?after_seq={}&limit=1000",
        auth.server_url.trim_end_matches('/'),
        vault_id,
        after_seq
    );

    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", auth.access_token))
        .send()
        .await?;

    if !resp.status().is_success() {
        anyhow::bail!("event fetch failed: {}", resp.status());
    }

    let events: Vec<WsEvent> = resp.json().await?;
    Ok(events)
}

async fn process_events(
    db: &LocalDb,
    vault_path: &Path,
    auth: &AuthState,
    vault_id: &str,
    events: Vec<WsEvent>,
    result: &mut CatchupResult,
    enc: Option<&VaultKey>,
) -> Result<()> {
    let client = reqwest::Client::new();
    let mut last_seq: i64 = 0;

    for event in &events {
        last_seq = event.seq;

        match event.event_type.as_str() {
            "upload" => {
                let meta = ServerFileMeta {
                    path: event.path.clone(),
                    rev_counter: 0,
                    hash: String::new(),
                    size: 0,
                    mtime: 0,
                };
                match sync::download_file(db, vault_path, &client, auth, vault_id, &meta, enc).await {
                    Ok(()) => result.downloaded += 1,
                    Err(e) => {
                        tracing::error!("catchup download error {}: {}", event.path, e);
                        result.errors += 1;
                    }
                }
            }
            "delete" => {
                if let Some(entry) = db.get_file(&event.path).ok().flatten() {
                    if !entry.pending_upload {
                        let full_path = vault_path.join(&event.path);
                        let _ = std::fs::remove_file(&full_path);
                    }
                    let _ = db.mark_deleted(&event.path);
                }
                result.deleted += 1;
            }
            "rename" => {
                let norm_old = normalize_path(&event.old_path);
                let norm_new = normalize_path(&event.path);
                if !norm_old.is_empty() {
                    let old_full = vault_path.join(&norm_old);
                    let new_full = vault_path.join(&norm_new);
                    if let Some(parent) = new_full.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if old_full.exists() {
                        if let Err(e) = std::fs::rename(&old_full, &new_full) {
                            tracing::error!("catchup rename error: {}", e);
                            result.errors += 1;
                        } else {
                            if let Some(entry) = db.get_file(&norm_old).ok().flatten() {
                                let _ = db.upsert_file(&crate::db::FileEntry {
                                    path: norm_new.clone(),
                                    rev_counter: entry.rev_counter + 1,
                                    hash: entry.hash,
                                    size: entry.size,
                                    mtime: entry.mtime,
                                    local_mtime: entry.local_mtime,
                                    pending_upload: false,
                                    deleted: false,
                                    updated_at: 0,
                                });
                                let _ = db.remove_file(&norm_old);
                            }
                        }
                    }
                }
            }
            _ => {
                result.skipped += 1;
            }
        }

        db.set_last_seen_seq(vault_id, event.seq)?;
    }

    tracing::info!(
        "catchup complete: seq {} -> {} ({} dl, {} del, {} err)",
        events.first().map(|e| e.seq).unwrap_or(0),
        last_seq,
        result.downloaded,
        result.deleted,
        result.errors
    );

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn full_metadata_sync(
    db: &LocalDb,
    vault_path: &Path,
    auth: &AuthState,
    vault_id: &str,
    ignore_patterns: &[String],
    sync_obsidian_config: bool,
    result: &mut CatchupResult,
    enc: Option<&VaultKey>,
) -> Result<()> {
    tracing::info!("catchup: running full metadata sync");
    let sync_result = sync::run_sync(db, vault_path, auth, vault_id, ignore_patterns, sync_obsidian_config, enc).await?;
    result.downloaded += sync_result.downloaded;
    result.uploaded += sync_result.uploaded;
    result.skipped += sync_result.skipped;
    result.errors += sync_result.errors;
    Ok(())
}

/// Normalize path for cross-platform compatibility
pub fn normalize_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    #[cfg(target_os = "windows")]
    let normalized = normalized.to_lowercase();
    normalized
}

/// Compare paths with OS-appropriate case sensitivity
pub fn paths_match(a: &str, b: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        a.to_lowercase().replace('\\', "/") == b.to_lowercase().replace('\\', "/")
    }
    #[cfg(not(target_os = "windows"))]
    {
        a.replace('\\', "/") == b.replace('\\', "/")
    }
}
