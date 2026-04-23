use anyhow::{Context, Result};
use serde::Deserialize;

pub const CLIENT_VERSION: &str = env!("OBSYNC_PKG_VERSION");
pub const CLIENT_API_VERSION: i32 = 1;

#[derive(Debug, Deserialize)]
pub struct VersionResponse {
    pub server_version: String,
    pub min_client_version: String,
    pub api_version: i32,
    pub min_supported_api_version: i32,
}

pub async fn check_version_async(server_url: &str) -> Result<VersionResponse> {
    let url = format!("{}/api/version", server_url.trim_end_matches('/'));
    let client = reqwest::Client::new();
    let resp = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("Cannot connect to server at {}", server_url))?;

    if !resp.status().is_success() {
        anyhow::bail!("Server returned unexpected response: {}", resp.status());
    }

    let version: VersionResponse = resp.json().await.context("failed to parse version response")?;

    if compare_versions(CLIENT_VERSION, &version.min_client_version) == std::cmp::Ordering::Less {
        anyhow::bail!(
            "Client version too old. Server requires >= {}.",
            version.min_client_version
        );
    }

    Ok(version)
}

pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |v: &str| -> Vec<i32> {
        v.split('.').filter_map(|s| s.parse().ok()).collect()
    };
    let va = parse(a);
    let vb = parse(b);
    for i in 0..std::cmp::max(va.len(), vb.len()) {
        let na = va.get(i).unwrap_or(&0);
        let nb = vb.get(i).unwrap_or(&0);
        match na.cmp(nb) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}
