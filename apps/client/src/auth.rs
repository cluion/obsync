use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    pub device_id: String,
    pub device_name: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
    pub device_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AuthState {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: i64,
    pub server_url: String,
    pub username: String,
    pub device_id: String,
}

impl AuthState {
    pub fn keyring_service() -> &'static str {
        "obsync"
    }

    pub fn keyring_username(&self) -> String {
        format!("{}@{}", self.username, url_host(&self.server_url))
    }

    pub fn is_expired(&self) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        now >= self.expires_at
    }

    pub fn expires_within(&self, seconds: i64) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        self.expires_at - now < seconds
    }

    fn auth_file_path(server_url: &str, username: &str) -> PathBuf {
        let safe_name = format!("{}-{}.json", username, url_host(server_url).replace(':', "_"));
        crate::config::AppConfig::config_dir().join("auth").join(safe_name)
    }

    pub fn save(&self) -> Result<()> {
        let data = serde_json::to_string(self)?;

        // Try keyring first
        let keyring_ok = (|| -> Result<()> {
            let entry = keyring::Entry::new(Self::keyring_service(), &self.keyring_username())?;
            entry.set_password(&data)?;
            Ok(())
        })();

        // Always save to file as fallback
        let path = Self::auth_file_path(&self.server_url, &self.username);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, &data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }

        if keyring_ok.is_err() {
            eprintln!("warning: keyring save failed, using file-based auth storage");
        }

        Ok(())
    }

    pub fn load(server_url: &str, username: &str) -> Result<Option<Self>> {
        // Try keyring first
        let keyring_user = format!("{}@{}", username, url_host(server_url));
        let keyring_result = (|| -> Result<Option<Self>> {
            let entry = keyring::Entry::new(Self::keyring_service(), &keyring_user)?;
            match entry.get_password() {
                Ok(data) => {
                    let state: AuthState = serde_json::from_str(&data)?;
                    Ok(Some(state))
                }
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(_) => Ok(None),
            }
        })();

        if let Ok(Some(state)) = keyring_result {
            return Ok(Some(state));
        }

        // Fallback to file
        let path = Self::auth_file_path(server_url, username);
        if path.exists() {
            let data = std::fs::read_to_string(&path)?;
            let state: AuthState = serde_json::from_str(&data)?;
            return Ok(Some(state));
        }

        Ok(None)
    }

    pub fn delete(server_url: &str, username: &str) -> Result<()> {
        let keyring_user = format!("{}@{}", username, url_host(server_url));
        if let Ok(entry) = keyring::Entry::new(Self::keyring_service(), &keyring_user) {
            let _ = entry.delete_credential();
        }

        let path = Self::auth_file_path(server_url, username);
        if path.exists() {
            std::fs::remove_file(&path)?;
        }

        Ok(())
    }
}

pub async fn login(
    client: &reqwest::Client,
    server_url: &str,
    username: &str,
    password: &str,
    device_id: &str,
    device_name: &str,
) -> Result<AuthState> {
    let url = format!("{}/api/auth/login", server_url.trim_end_matches('/'));
    let body = LoginRequest {
        username: username.to_string(),
        password: password.to_string(),
        device_id: device_id.to_string(),
        device_name: device_name.to_string(),
    };

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .context("failed to send login request")?;

    if resp.status() != reqwest::StatusCode::OK {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("login failed ({}): {}", status, text);
    }

    let tokens: TokenResponse = resp.json().await.context("failed to parse login response")?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    Ok(AuthState {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: now + tokens.expires_in,
        server_url: server_url.to_string(),
        username: username.to_string(),
        device_id: device_id.to_string(),
    })
}

pub async fn refresh_token(
    client: &reqwest::Client,
    state: &AuthState,
) -> Result<AuthState> {
    let url = format!("{}/api/auth/refresh", state.server_url.trim_end_matches('/'));
    let body = RefreshRequest {
        refresh_token: state.refresh_token.clone(),
        device_id: state.device_id.clone(),
    };

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .context("failed to send refresh request")?;

    if resp.status() != reqwest::StatusCode::OK {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("token refresh failed ({}): {}", status, text);
    }

    let tokens: TokenResponse = resp.json().await.context("failed to parse refresh response")?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let new_state = AuthState {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: now + tokens.expires_in,
        server_url: state.server_url.clone(),
        username: state.username.clone(),
        device_id: state.device_id.clone(),
    };

    new_state.save()?;

    Ok(new_state)
}

pub async fn ensure_valid_token(
    client: &reqwest::Client,
    state: &mut AuthState,
) -> Result<()> {
    if state.expires_within(300) {
        *state = refresh_token(client, state).await?;
    }
    Ok(())
}

fn url_host(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string()
}
