use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AppConfig {
    pub server_url: String,
    pub device_id: String,
    pub username: String,
    pub auto_start: bool,
    pub log_level: String,
    pub vaults: Vec<VaultConfig>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct VaultConfig {
    pub name: String,
    pub vault_path: String,
    pub vault_id: String,
    pub ignore_patterns: Vec<String>,
    pub sync_obsidian_config: bool,
    pub obsidian_policy: ObsidianPolicy,
    pub obsidian_exclude: Vec<String>,
    pub max_file_size: String,
    /// When true, file contents are end-to-end encrypted before upload. The
    /// master key lives in the OS keyring (see [`crate::keystore`]); the server
    /// only ever stores ciphertext. Defaults to false for existing configs.
    #[serde(default)]
    pub e2ee: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ObsidianPolicy {
    Sync,
    Ignore,
    Manual,
}

impl Default for ObsidianPolicy {
    fn default() -> Self {
        ObsidianPolicy::Ignore
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            device_id: String::new(),
            username: String::new(),
            auto_start: true,
            log_level: "info".to_string(),
            vaults: Vec::new(),
        }
    }
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            vault_path: String::new(),
            vault_id: String::new(),
            ignore_patterns: vec![
                ".DS_Store".to_string(),
                ".git/**".to_string(),
                ".git".to_string(),
                "*.tmp".to_string(),
                "*.sync-conflict-*".to_string(),
                "*.sync-deleted-*".to_string(),
            ],
            sync_obsidian_config: true,
            obsidian_policy: ObsidianPolicy::Sync,
            obsidian_exclude: vec![
                "workspace.json".to_string(),
                "workspace-mobile.json".to_string(),
            ],
            max_file_size: "100MB".to_string(),
            e2ee: false,
        }
    }
}

impl AppConfig {
    pub fn config_dir() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("obsync")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn load() -> Result<Self> {
        let path = Self::config_path();
        let content = fs::read_to_string(&path)
            .with_context(|| format!("failed to read config from {}", path.display()))?;
        let cfg: Self = toml::from_str(&content)
            .with_context(|| "failed to parse config.toml")?;
        Ok(cfg)
    }

    pub fn save(&self) -> Result<()> {
        let dir = Self::config_dir();
        fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create config dir {}", dir.display()))?;

        let content = toml::to_string_pretty(self)
            .with_context(|| "failed to serialize config")?;
        let path = Self::config_path();
        fs::write(&path, content)
            .with_context(|| format!("failed to write config to {}", path.display()))?;
        Ok(())
    }

    pub fn active_vault(&self) -> Option<&VaultConfig> {
        self.vaults.first()
    }

    pub fn validate(&self) -> Result<()> {
        if self.server_url.is_empty() {
            anyhow::bail!("server_url is required");
        }
        if let Some(vault) = self.active_vault() {
            if vault.vault_path.is_empty() {
                anyhow::bail!("vault_path is required");
            }
            let path = PathBuf::from(&vault.vault_path);
            if !path.exists() {
                anyhow::bail!("vault_path does not exist: {}", vault.vault_path);
            }
        } else {
            anyhow::bail!("at least one vault is required");
        }
        Ok(())
    }
}
