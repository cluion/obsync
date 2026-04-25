use anyhow::{Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
struct GenerateKeyRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_uses: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct GenerateKeyResponse {
    key_id: String,
    key: String,
    display: String,
    expires_at: i64,
    ttl_seconds: i64,
    max_uses: i64,
    hint: String,
}

#[derive(Debug, Deserialize)]
struct SyncKeyInfo {
    id: String,
    ttl_seconds: i64,
    max_uses: i64,
    use_count: i64,
    revoked: bool,
    expired: bool,
    created_at: i64,
    expires_at: i64,
}

#[derive(Debug, Deserialize)]
struct PairResponse {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
    device_id: String,
}

pub async fn cmd_key_generate(
    server_url: &str,
    access_token: &str,
    ttl: Option<i64>,
    max_uses: Option<i64>,
) -> Result<()> {
    let client = Client::new();
    let url = format!("{}/api/sync-keys/generate", server_url.trim_end_matches('/'));

    let req = GenerateKeyRequest {
        ttl_seconds: ttl,
        max_uses: max_uses,
    };

    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", access_token))
        .json(&req)
        .send()
        .await
        .context("failed to connect to server")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("failed to generate sync key ({}): {}", status, text);
    }

    let data: GenerateKeyResponse = resp.json().await?;

    let expires = chrono::DateTime::from_timestamp(data.expires_at, 0)
        .map(|t| t.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| "unknown".to_string());

    println!("Sync Key generated successfully!");
    println!();
    println!("  Key:        {}", data.display);
    println!("  Key ID:     {}", data.key_id);
    println!("  Expires:    {}", expires);
    println!("  Max uses:   {}", data.max_uses);
    println!();
    println!("  {}", data.hint);

    Ok(())
}

pub async fn cmd_key_list(server_url: &str, access_token: &str) -> Result<()> {
    let client = Client::new();
    let url = format!("{}/api/sync-keys", server_url.trim_end_matches('/'));

    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", access_token))
        .send()
        .await
        .context("failed to connect to server")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("failed to list sync keys ({}): {}", status, text);
    }

    let keys: Vec<SyncKeyInfo> = resp.json().await?;

    if keys.is_empty() {
        println!("No sync keys found.");
        return Ok(());
    }

    println!("Sync Keys:");
    println!("─────────────────────────────────────────────────");
    for k in &keys {
        let status = if k.revoked {
            "REVOKED"
        } else if k.expired {
            "EXPIRED"
        } else if k.max_uses > 0 && k.use_count >= k.max_uses {
            "USED"
        } else {
            "ACTIVE"
        };

        let created = chrono::DateTime::from_timestamp(k.created_at, 0)
            .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "unknown".to_string());

        let expires = chrono::DateTime::from_timestamp(k.expires_at, 0)
            .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "unknown".to_string());

        println!("  ID:       {}", k.id);
        println!("  Status:   {}", status);
        println!("  Created:  {}", created);
        println!("  Expires:  {}", expires);
        println!("  Uses:     {}/{}", k.use_count, k.max_uses);
        println!("─────────────────────────────────────────────────");
    }

    Ok(())
}

pub async fn cmd_key_revoke(server_url: &str, access_token: &str, key_id: &str) -> Result<()> {
    let client = Client::new();
    let url = format!("{}/api/sync-keys/revoke", server_url.trim_end_matches('/'));

    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", access_token))
        .json(&serde_json::json!({ "key_id": key_id }))
        .send()
        .await
        .context("failed to connect to server")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("failed to revoke sync key ({}): {}", status, text);
    }

    println!("Sync key {} has been revoked.", key_id);
    Ok(())
}

pub async fn cmd_pair(server_url: &str, sync_key: &str, device_name: Option<&str>) -> Result<()> {
    if !sync_key.starts_with("osk_") {
        anyhow::bail!("Invalid sync key format. Key must start with 'osk_'.");
    }

    let hostname = hostname::get()
        .map(|h| h.to_string_lossy().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let device_id = format!(
        "{}-{:04}",
        hostname,
        &uuid::Uuid::new_v4().to_string()[..4]
    );
    let device_name = device_name
        .map(|s| s.to_string())
        .unwrap_or(hostname.clone());

    println!("Pairing device...");
    println!("  Server:  {}", server_url);
    println!("  Device:  {} ({})", device_name, device_id);
    println!();

    let client = Client::new();
    let url = format!("{}/api/sync-keys/pair", server_url.trim_end_matches('/'));

    let resp = client
        .post(&url)
        .json(&serde_json::json!({
            "sync_key": sync_key,
            "device_id": device_id,
            "device_name": device_name,
        }))
        .send()
        .await
        .context("failed to connect to server")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();

        match status.as_u16() {
            400 => anyhow::bail!("Invalid sync key format: {}", text),
            401 => anyhow::bail!("Invalid sync key. Please check and try again."),
            403 => anyhow::bail!("This sync key has been revoked."),
            410 => {
                anyhow::bail!("This sync key has expired or already been used.\nGenerate a new key with 'obsync key generate' on another device.")
            }
            _ => anyhow::bail!("Pairing failed ({}): {}", status, text),
        }
    }

    let data: PairResponse = resp.json().await?;

    let auth_state = crate::auth::AuthState {
        access_token: data.access_token,
        refresh_token: data.refresh_token,
        expires_at: chrono::Utc::now().timestamp() + data.expires_in,
        device_id: data.device_id.clone(),
        server_url: server_url.to_string(),
        username: String::new(),
    };

    auth_state.save_to_keyring()?;

    let cfg_path = crate::config::AppConfig::config_path();
    if cfg_path.exists() {
        let mut cfg = crate::config::AppConfig::load()?;
        cfg.device_id = data.device_id.clone();
        cfg.save()?;
    }

    let db_path = crate::config::AppConfig::config_dir().join("index.db");
    let db = crate::db::LocalDb::open(&db_path)?;
    db.set_config("device_id", &data.device_id)?;

    println!("Pairing successful!");
    println!("  Device ID: {}", data.device_id);
    println!();
    println!("You can now start syncing with 'obsync daemon' or 'obsync sync'.");

    Ok(())
}
