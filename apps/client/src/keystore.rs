//! Keyring-backed storage for the E2EE master key.
//!
//! Unlike auth tokens (see [`crate::auth`]), the master key is stored **only**
//! in the OS keyring, never in a plaintext file fallback — writing it to disk in
//! the clear would defeat end-to-end encryption (see docs/e2ee.md). If the
//! keyring is unavailable, the user must re-import their recovery phrase.

use crate::crypto::MasterKey;
use anyhow::{anyhow, Context, Result};

const KEYRING_SERVICE: &str = "obsync-e2ee";

fn keyring_username(server_url: &str, username: &str) -> String {
    format!("{}@{}", username, url_host(server_url))
}

/// Persist the master key in the system keyring. Returns an error if the
/// keyring is unavailable — E2EE cannot proceed without secure key storage.
pub fn save_master_key(server_url: &str, username: &str, key: &MasterKey) -> Result<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, &keyring_username(server_url, username))
        .context("failed to open keyring entry for E2EE master key")?;
    entry.set_password(&key.to_hex()).context(
        "failed to store master key in system keyring (E2EE requires a working keyring)",
    )?;
    Ok(())
}

/// Load the master key from the system keyring, if present.
pub fn load_master_key(server_url: &str, username: &str) -> Result<Option<MasterKey>> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, &keyring_username(server_url, username))
        .context("failed to open keyring entry for E2EE master key")?;
    match entry.get_password() {
        Ok(hex) => Ok(Some(MasterKey::from_hex(&hex)?)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(anyhow!("failed to read E2EE master key from keyring: {e}")),
    }
}

/// Remove the master key from the keyring (e.g. on logout). Missing entries are
/// not an error.
pub fn delete_master_key(server_url: &str, username: &str) -> Result<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, &keyring_username(server_url, username))
        .context("failed to open keyring entry for E2EE master key")?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(anyhow!(
            "failed to delete E2EE master key from keyring: {e}"
        )),
    }
}

fn url_host(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string()
}
