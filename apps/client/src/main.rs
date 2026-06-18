// The binary re-declares the library modules via `mod`, so the CLI does not
// exercise every helper that library consumers (and tests) use. Allow dead_code
// here so those legitimately-unused-in-the-binary items don't fail the build.
#![allow(dead_code)]

mod auth;
mod catchup;
mod config;
mod conflict;
mod crypto;
mod daemon;
mod db;
mod doctor;
mod keystore;
mod retry;
mod scanner;
mod synckey;
mod sync;
mod update;
mod version;
mod watcher;
mod ws;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::Path;

#[derive(Parser)]
#[command(name = "obsync", version = version::CLIENT_VERSION, about = "Obsidian Vault sync client")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize obsync configuration
    Init,
    /// Login to server
    Login {
        /// Server URL (e.g. https://myserver.com)
        #[arg(long)]
        server: String,
        /// Username
        #[arg(long)]
        username: String,
        /// Password (if omitted, will prompt)
        #[arg(long)]
        password: Option<String>,
    },
    /// Logout and remove stored tokens
    Logout,
    /// Start daemon in foreground
    Daemon {
        /// Run in foreground
        #[arg(long, short)]
        foreground: bool,
    },
    /// Start daemon in background
    Start,
    /// Stop running daemon
    Stop,
    /// Restart daemon
    Restart,
    /// Sync vault with server (one-time manual)
    Sync,
    /// Show daemon and sync status
    Status,
    /// View daemon logs
    Log {
        /// Follow log output
        #[arg(long, short)]
        follow: bool,
        /// Filter by log level
        #[arg(long)]
        level: Option<String>,
    },
    /// Install as system service
    Install,
    /// Uninstall system service
    Uninstall,
    /// Run diagnostic checks
    Doctor {
        /// Output results as JSON
        #[arg(long)]
        json: bool,
    },
    /// Rename a file in vault
    Rename {
        /// Old file path (relative to vault root)
        old_path: String,
        /// New file path (relative to vault root)
        new_path: String,
    },
    /// Manage Sync Keys for device pairing
    Key {
        #[command(subcommand)]
        action: KeyAction,
    },
    /// Manage end-to-end encryption (E2EE) for vault contents
    E2ee {
        #[command(subcommand)]
        action: E2eeAction,
    },
    /// Pair with a server using a Sync Key
    Pair {
        /// Sync Key (starts with osk_)
        key: String,
        /// Device name
        #[arg(long)]
        name: Option<String>,
    },
    /// Update obsync to the latest version
    Update {
        /// Rollback to previous version
        #[arg(long)]
        rollback: bool,
        /// Update channel (stable or beta)
        #[arg(long, default_value = "stable")]
        channel: String,
    },
    /// Generate shell completion scripts
    Completion {
        /// Shell type (bash, zsh, fish, powershell)
        shell: String,
    },
}

#[derive(Subcommand)]
enum KeyAction {
    /// Generate a new Sync Key
    Generate {
        /// Time-to-live in seconds (default: 86400 = 24 hours)
        #[arg(long)]
        ttl: Option<i64>,
        /// Maximum number of uses (default: 1)
        #[arg(long)]
        max_uses: Option<i64>,
    },
    /// List all Sync Keys
    List,
    /// Revoke a Sync Key
    Revoke {
        /// Key ID to revoke
        key_id: String,
    },
}

#[derive(Subcommand)]
enum E2eeAction {
    /// Generate a master key, enable E2EE on the active vault, and print the recovery phrase
    Setup,
    /// Enable E2EE on a vault that already has plaintext data, re-encrypting all files
    Migrate,
    /// Show E2EE status for the active vault
    Status,
    /// Print the recovery phrase for the current master key
    Export,
    /// Import a master key from a recovery phrase (on a new device)
    Import,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Init => cmd_init().await,
        Commands::Login { server, username, password } => cmd_login(&server, &username, password).await,
        Commands::Logout => cmd_logout(),
        Commands::Daemon { foreground } => cmd_daemon(foreground).await,
        Commands::Start => cmd_start(),
        Commands::Stop => cmd_stop(),
        Commands::Restart => cmd_restart(),
        Commands::Sync => cmd_sync().await,
        Commands::Status => cmd_status().await,
        Commands::Log { follow, level } => cmd_log(follow, level.as_deref()),
        Commands::Install => cmd_install(),
        Commands::Uninstall => cmd_uninstall(),
        Commands::Doctor { json } => cmd_doctor(json).await,
        Commands::Rename { old_path, new_path } => cmd_rename(&old_path, &new_path).await,
        Commands::Key { action } => cmd_key(action).await,
        Commands::E2ee { action } => cmd_e2ee(action).await,
        Commands::Pair { key, name } => cmd_pair(&key, name.as_deref()).await,
        Commands::Update { rollback, channel } => cmd_update(rollback, &channel).await,
        Commands::Completion { shell } => cmd_completion(&shell),
    }
}

async fn cmd_init() -> Result<()> {
    use std::io::{self, Write};

    print!("Server URL: ");
    io::stdout().flush()?;
    let mut server_url = String::new();
    io::stdin().read_line(&mut server_url)?;
    let server_url = server_url.trim().to_string();

    print!("Username: ");
    io::stdout().flush()?;
    let mut username = String::new();
    io::stdin().read_line(&mut username)?;
    let username = username.trim().to_string();

    print!("Vault path: ");
    io::stdout().flush()?;
    let mut vault_path = String::new();
    io::stdin().read_line(&mut vault_path)?;
    let vault_path = vault_path.trim().to_string();

    if !Path::new(&vault_path).exists() {
        anyhow::bail!("vault path does not exist: {}", vault_path);
    }

    let version_resp = version::check_version_async(&server_url).await?;
    println!("Server version: {} (API {})", version_resp.server_version, version_resp.api_version);

    let hostname = hostname::get().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|_| "unknown".to_string());
    let device_id = format!("{}-{:04}", hostname, &uuid::Uuid::new_v4().to_string()[..4]);

    let cfg = config::AppConfig {
        server_url: server_url.clone(),
        device_id: device_id.clone(),
        username: username.clone(),
        auto_start: true,
        log_level: "info".to_string(),
        vaults: vec![config::VaultConfig {
            name: "default".to_string(),
            vault_path,
            vault_id: "default".to_string(),
            ..Default::default()
        }],
    };

    cfg.save()?;

    let db_path = config::AppConfig::config_dir().join("index.db");
    let db = db::LocalDb::open(&db_path)?;
    db.set_config("server_url", &server_url)?;
    db.set_config("device_id", &device_id)?;
    db.set_config("username", &username)?;

    println!("Initialized obsync config at {}", config::AppConfig::config_path().display());
    println!("Device ID: {}", device_id);
    println!("Run 'obsync login' to authenticate");
    Ok(())
}

async fn cmd_login(server: &str, username: &str, password: Option<String>) -> Result<()> {
    let password = match password {
        Some(p) => p,
        None => {
            use std::io::{self, Write};
            print!("Password: ");
            io::stdout().flush()?;
            rpassword::read_password()?
        }
    };

    let hostname = hostname::get().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|_| "unknown".to_string());
    let device_id = format!("{}-{:04}", hostname, &uuid::Uuid::new_v4().to_string()[..4]);

    let client = reqwest::Client::new();
    let state = auth::login(&client, server, username, &password, &device_id, &hostname).await?;
    state.save()?;

    let cfg_path = config::AppConfig::config_path();
    if cfg_path.exists() {
        let mut cfg = config::AppConfig::load()?;
        cfg.server_url = server.to_string();
        cfg.username = username.to_string();
        cfg.device_id = device_id.clone();
        cfg.save()?;
    }

    let db_path = config::AppConfig::config_dir().join("index.db");
    let db = db::LocalDb::open(&db_path)?;
    db.set_config("server_url", server)?;
    db.set_config("device_id", &device_id)?;
    db.set_config("username", username)?;

    println!("Login successful");
    Ok(())
}

fn cmd_logout() -> Result<()> {
    let lock = daemon::PidLock::new();
    if lock.read_pid().map(daemon::is_process_running).unwrap_or(false) {
        anyhow::bail!("Error: daemon is running. Stop it first with `obsync stop`");
    }

    let cfg = config::AppConfig::load().ok();
    if let Some(cfg) = cfg {
        auth::AuthState::delete(&cfg.server_url, &cfg.username)?;
    }

    println!("Logged out");
    Ok(())
}

async fn cmd_daemon(foreground: bool) -> Result<()> {
    use tokio::signal;
    use tracing_subscriber::EnvFilter;

    let cfg = config::AppConfig::load()?;
    cfg.validate()?;

    let lock = daemon::PidLock::new();
    lock.acquire()?;

    let config_dir = config::AppConfig::config_dir();
    let log_dir = config_dir.join("logs");
    std::fs::create_dir_all(&log_dir)?;

    let file_appender = tracing_appender::rolling::RollingFileAppender::builder()
        .rotation(tracing_appender::rolling::Rotation::NEVER)
        .filename_prefix("obsync")
        .filename_suffix("log")
        .max_log_files(5)
        .build(&log_dir)?;

    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

    if foreground {
        tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(&cfg.log_level)))
            .with_writer(std::io::stderr)
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::new(&cfg.log_level))
            .with_writer(non_blocking)
            .init();
    }

    tracing::info!("obsync daemon starting");

    let db_path = config_dir.join("index.db");
    let db = db::LocalDb::open(&db_path)?;
    db.integrity_check()?;

    daemon::cleanup_tmp_dir()?;

    let mut auth_state = auth::AuthState::load(
        &cfg.server_url,
        &cfg.username,
    )?
    .ok_or_else(|| anyhow::anyhow!("not logged in. Run 'obsync login' first"))?;

    let http_client = reqwest::Client::new();
    auth::ensure_valid_token(&http_client, &mut auth_state).await?;

    let vault = cfg.active_vault().unwrap();
    let vault_path = Path::new(&vault.vault_path);

    tracing::info!("vault: {}", vault.vault_path);

    // Derive the E2EE vault key once (None when E2EE is disabled).
    let enc = sync::vault_encryptor(&auth_state, vault)?;
    if enc.is_some() {
        tracing::info!("end-to-end encryption enabled for this vault");
    }

    // Initial catchup sync before starting watchers
    tracing::info!("running initial sync...");
    match catchup::run_catchup(&db, vault_path, &auth_state, &vault.vault_id, &vault.ignore_patterns, vault.sync_obsidian_config, enc.as_ref()).await {
        Ok(result) => {
            tracing::info!(
                "initial sync: {} downloaded, {} uploaded, {} deleted, {} errors",
                result.downloaded, result.uploaded, result.deleted, result.errors
            );
        }
        Err(e) => {
            tracing::warn!("initial sync failed: {}", e);
        }
    }

    let (file_watcher, mut file_rx) = watcher::FileWatcher::new(
        vault_path.to_path_buf(),
        vault.sync_obsidian_config,
        vault.ignore_patterns.clone(),
        vault.obsidian_exclude.clone(),
        100 * 1024 * 1024,
    );

    let _watcher_guard = file_watcher.start()?;

    let (ws_client, mut ws_rx) = ws::WsClient::new(
        cfg.server_url.clone(),
        vault.vault_id.clone(),
        cfg.device_id.clone(),
        db.get_last_seen_seq(&vault.vault_id)?,
    );

    let auth = std::sync::Arc::new(tokio::sync::RwLock::new(auth_state));
    let auth_clone = auth.clone();
    let vault_id = vault.vault_id.clone();
    let device_id = cfg.device_id.clone();

    let ws_handle = {
        let auth = auth_clone.clone();
        let access_token = auth.read().await.access_token.clone();
        tokio::spawn(async move {
            ws_client.run(access_token).await;
        })
    };

    let debounce_handle = tokio::spawn(async move {
        file_watcher.debounce_loop().await;
    });

    tracing::info!("obsync daemon ready");

    // Main event loop — process file and WS events concurrently
    let http = reqwest::Client::new();
    let mut token_refresh = tokio::time::interval(std::time::Duration::from_secs(300));
    let mut quick_sync = tokio::time::interval(std::time::Duration::from_secs(5));
    let mut full_sync = tokio::time::interval(std::time::Duration::from_secs(300));

    loop {
        tokio::select! {
            _ = signal::ctrl_c() => {
                tracing::info!("received shutdown signal");
                break;
            }
            _ = token_refresh.tick() => {
                let mut auth_write = auth.write().await;
                if auth_write.is_expired() || auth_write.expires_within(600) {
                    match auth::ensure_valid_token(&http, &mut auth_write).await {
                        Ok(()) => tracing::info!("token refreshed"),
                        Err(e) => tracing::error!("token refresh failed: {}", e),
                    }
                }
            }
            _ = quick_sync.tick() => {
                let auth_read = auth.read().await;
                match sync::quick_local_sync(&db, vault_path, &auth_read, &vault_id, &vault.ignore_patterns, vault.sync_obsidian_config, enc.as_ref()).await {
                    Ok(n) if n > 0 => tracing::info!("quick sync: {} files uploaded", n),
                    Ok(_) => {}
                    Err(e) => tracing::error!("quick sync error: {}", e),
                }
            }
            _ = full_sync.tick() => {
                let auth_read = auth.read().await;
                match sync::run_sync(&db, vault_path, &auth_read, &vault_id, &vault.ignore_patterns, vault.sync_obsidian_config, enc.as_ref()).await {
                    Ok(result) => {
                        if result.uploaded > 0 || result.downloaded > 0 {
                            tracing::info!("full sync: {} uploaded, {} downloaded", result.uploaded, result.downloaded);
                        }
                    }
                    Err(e) => tracing::error!("full sync error: {}", e),
                }
            }
            event = ws_rx.recv() => {
                match event {
                    Some(event) => {
                        let auth_read = auth.read().await;
                        match event.event_type.as_str() {
                            "upload" => {
                                let meta = sync::ServerFileMeta {
                                    path: event.path.clone(),
                                    rev_counter: 0,
                                    hash: String::new(),
                                    size: 0,
                                    mtime: 0,
                                };
                                match sync::download_file(&db, vault_path, &http, &auth_read, &vault_id, &meta, enc.as_ref()).await {
                                    Ok(()) => tracing::info!("ws: downloaded {}", event.path),
                                    Err(e) => tracing::error!("ws: download error {}: {}", event.path, e),
                                }
                            }
                            "delete" => {
                                if let Some(entry) = db.get_file(&event.path).ok().flatten() {
                                    if entry.pending_upload {
                                        let full_path = vault_path.join(&event.path);
                                        if let Ok(content) = std::fs::read(&full_path) {
                                            let _ = conflict::write_conflict_backup(vault_path, &event.path, &device_id, &content);
                                        }
                                    } else {
                                        let full_path = vault_path.join(&event.path);
                                        let _ = std::fs::remove_file(&full_path);
                                    }
                                    let _ = db.mark_deleted(&event.path);
                                }
                                tracing::info!("ws: deleted {}", event.path);
                            }
                            "rename" => {
                                if !event.old_path.is_empty() {
                                    let old_full = vault_path.join(&event.old_path);
                                    let new_full = vault_path.join(&event.path);
                                    if let Some(parent) = new_full.parent() {
                                        let _ = std::fs::create_dir_all(parent);
                                    }
                                    if old_full.exists() {
                                        if let Err(e) = std::fs::rename(&old_full, &new_full) {
                                            tracing::error!("ws: rename error: {}", e);
                                        } else if let Some(entry) = db.get_file(&event.old_path).ok().flatten() {
                                            let _ = db.upsert_file(&db::FileEntry {
                                                path: event.path.clone(),
                                                rev_counter: entry.rev_counter + 1,
                                                hash: entry.hash,
                                                size: entry.size,
                                                mtime: entry.mtime,
                                                local_mtime: entry.local_mtime,
                                                pending_upload: false,
                                                deleted: false,
                                                updated_at: 0,
                                            });
                                            let _ = db.remove_file(&event.old_path);
                                        }
                                    }
                                    tracing::info!("ws: renamed {} -> {}", event.old_path, event.path);
                                }
                            }
                            _ => {}
                        }
                        let _ = db.set_last_seen_seq(&vault_id, event.seq);
                    }
                    None => {
                        tracing::warn!("ws event channel closed");
                        break;
                    }
                }
            }
            event = file_rx.recv() => {
                match event {
                    Some(event) => {
                        let auth_read = auth.read().await;
                        match event {
                            watcher::FileEvent::Create(path) | watcher::FileEvent::Modify(path) => {
                                match sync::upload_single(&db, vault_path, &auth_read, &vault_id, &path, enc.as_ref()).await {
                                    Ok(()) => tracing::info!("file: uploaded {}", path),
                                    Err(e) => {
                                        let msg = format!("{}", &e);
                                        if msg.contains("401") {
                                            tracing::warn!("got 401, refreshing token for upload {}", path);
                                            drop(auth_read);
                                            {
                                                let mut auth_write = auth.write().await;
                                                if auth::ensure_valid_token(&http, &mut auth_write).await.is_ok() {
                                                    tracing::info!("token refreshed");
                                                }
                                            }
                                            let auth_read = auth.read().await;
                                                match sync::upload_single(&db, vault_path, &auth_read, &vault_id, &path, enc.as_ref()).await {
                                                    Ok(()) => tracing::info!("file: uploaded {} (retry)", path),
                                                    Err(e) => tracing::error!("file: upload error {}: {}", path, e),
                                                }
                                        } else {
                                            tracing::error!("file: upload error {}: {}", path, e);
                                        }
                                    }
                                }
                            }
                            watcher::FileEvent::Remove(path) => {
                                if let Some(entry) = db.get_file(&path).ok().flatten() {
                                    match sync::delete_file_remote(&http, &auth_read, &vault_id, &path, entry.rev_counter).await {
                                        Ok(()) => tracing::info!("file: deleted remote {}", path),
                                        Err(e) => tracing::error!("file: delete error {}: {}", path, e),
                                    }
                                    let _ = db.mark_deleted(&path);
                                }
                            }
                            watcher::FileEvent::Rename { from, to } => {
                                let old_entry = db.get_file(&from).ok().flatten();
                                let expected_rev = old_entry.as_ref().map(|e| e.rev_counter).unwrap_or(0);
                                match sync::rename_remote(&http, &auth_read, &vault_id, &from, &to, expected_rev).await {
                                    Ok(new_rev) => {
                                        let _ = db.mark_deleted(&from);
                                        if let Some(entry) = old_entry {
                                            let full_path = vault_path.join(&to);
                                            let hash = std::fs::read(&full_path)
                                                .ok()
                                                .map(|data| {
                                                    use sha2::{Digest, Sha256};
                                                    let mut h = Sha256::new();
                                                    h.update(&data);
                                                    hex::encode(h.finalize())
                                                })
                                                .unwrap_or_default();
                                            let _ = db.upsert_file(&db::FileEntry {
                                                path: to.clone(),
                                                rev_counter: new_rev,
                                                hash,
                                                size: entry.size,
                                                mtime: entry.mtime,
                                                local_mtime: entry.local_mtime,
                                                pending_upload: false,
                                                deleted: false,
                                                updated_at: 0,
                                            });
                                        }
                                        tracing::info!("file: renamed {} -> {} (rev={})", from, to, new_rev);
                                    }
                                    Err(e) => {
                                        tracing::warn!("file: server rename failed, falling back to delete+upload: {}", e);
                                        if expected_rev > 0 {
                                            let _ = sync::delete_file_remote(&http, &auth_read, &vault_id, &from, expected_rev).await;
                                            let _ = db.mark_deleted(&from);
                                        }
                                        match sync::upload_single(&db, vault_path, &auth_read, &vault_id, &to, enc.as_ref()).await {
                                            Ok(()) => tracing::info!("file: uploaded {} (rename fallback)", to),
                                            Err(e2) => tracing::error!("file: rename fallback upload error {}: {}", to, e2),
                                        }
                                    }
                                }
                            }
                        }
                    }
                    None => {
                        tracing::warn!("file event channel closed");
                        break;
                    }
                }
            }
        }
    }

    tracing::info!("shutting down...");

    db.checkpoint()?;
    lock.release()?;

    ws_handle.abort();
    debounce_handle.abort();

    tracing::info!("daemon stopped");
    Ok(())
}

fn cmd_start() -> Result<()> {
    let exe = std::env::current_exe()?;
    let config_dir = config::AppConfig::config_dir();
    let log_dir = config_dir.join("logs");
    std::fs::create_dir_all(&log_dir)?;

    #[cfg(unix)]
    {
        let log_path = log_dir.join("obsync.log");
        let child = std::process::Command::new(exe)
            .arg("daemon")
            .stdout(std::process::Stdio::from(std::fs::File::create(&log_path)?))
            .stderr(std::process::Stdio::from(std::fs::File::create(&log_path)?))
            .spawn()?;
        println!("daemon started (PID {})", child.id());
    }

    Ok(())
}

fn cmd_stop() -> Result<()> {
    daemon::stop_daemon()
}

fn cmd_restart() -> Result<()> {
    daemon::stop_daemon().ok();
    cmd_start()
}

async fn cmd_sync() -> Result<()> {
    let cfg = config::AppConfig::load()?;
    cfg.validate()?;

    let auth_state = auth::AuthState::load(
        &cfg.server_url,
        &cfg.username,
    )?
    .ok_or_else(|| anyhow::anyhow!("not logged in. Run 'obsync login' first"))?;

    let db_path = config::AppConfig::config_dir().join("index.db");
    let db = db::LocalDb::open(&db_path)?;

    let vault = cfg.active_vault().unwrap();
    let vault_path = Path::new(&vault.vault_path);

    let enc = sync::vault_encryptor(&auth_state, vault)?;
    let result = sync::run_sync(&db, vault_path, &auth_state, &vault.vault_id, &vault.ignore_patterns, vault.sync_obsidian_config, enc.as_ref()).await?;

    println!(
        "Sync complete: {} uploaded, {} downloaded, {} up to date, {} errors, {} conflicts",
        result.uploaded, result.downloaded, result.skipped, result.errors, result.conflicts
    );

    if result.errors > 0 {
        std::process::exit(1);
    }
    Ok(())
}

async fn cmd_status() -> Result<()> {
    let cfg = config::AppConfig::load().map_err(|_| {
        anyhow::anyhow!("not initialized. Run 'obsync init'")
    })?;

    let lock = daemon::PidLock::new();
    let running = lock.read_pid().map(daemon::is_process_running).unwrap_or(false);

    println!("Obsync Status");
    println!("─────────────────────────────");
    println!("Client Version:  {}", version::CLIENT_VERSION);

    if running {
        let pid = lock.read_pid().unwrap();
        println!("Daemon:          running (PID {})", pid);
    } else {
        println!("Daemon:          not running");
    }

    println!("Server:          {}", cfg.server_url);
    println!("Username:        {}", cfg.username);
    println!("Device ID:       {}", cfg.device_id);

    if let Some(vault) = cfg.active_vault() {
        println!("Vault:           {}", vault.vault_path);
    }

    match version::check_version_async(&cfg.server_url).await {
        Ok(v) => {
            println!("Server Version:  {}", v.server_version);
            println!("API Version:     {}", v.api_version);
        }
        Err(_) => {
            println!("Server:          unreachable");
        }
    }

    if let Ok(auth_state) = auth::AuthState::load(&cfg.server_url, &cfg.username) {
        if let Some(state) = auth_state {
            if state.is_expired() {
                println!("Token:           expired");
            } else {
                println!("Token:           valid");
            }
        } else {
            println!("Auth:            not logged in");
        }
    }

    if let Some(vault) = cfg.active_vault() {
        let count = conflict::count_conflict_files(Path::new(&vault.vault_path))?;
        if count > 0 {
            println!("Conflicts:       {} unresolved conflict files", count);
        }
    }

    // Check for updates
    let http = reqwest::Client::new();
    if let Ok(Some(info)) = update::check_for_update(&http, "stable").await {
        println!();
        println!("{}", update::format_update_status(&Some(info)));
    }

    Ok(())
}

fn cmd_log(follow: bool, level: Option<&str>) -> Result<()> {
    let log_path = config::AppConfig::config_dir().join("logs").join("obsync.log");
    if !log_path.exists() {
        println!("no log file found");
        return Ok(());
    }

    if follow {
        #[cfg(unix)]
        {
            std::process::Command::new("tail")
                .arg("-f")
                .arg(&log_path)
                .status()?;
        }
    } else {
        let content = std::fs::read_to_string(&log_path)?;
        let lines: Vec<&str> = content.lines().collect();
        let start = lines.len().saturating_sub(100);
        for line in &lines[start..] {
            if let Some(lvl) = level {
                if line.contains(lvl) {
                    println!("{}", line);
                }
            } else {
                println!("{}", line);
            }
        }
    }
    Ok(())
}

fn cmd_install() -> Result<()> {
    let exe = std::env::current_exe()?;

    if cfg!(target_os = "macos") {
        let plist_path = dirs::home_dir()
            .unwrap()
            .join("Library")
            .join("LaunchAgents")
            .join("com.obsync.daemon.plist");

        let plist_content = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.obsync.daemon</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>daemon</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{}/logs/launchd-stdout.log</string>
    <key>StandardErrorPath</key>
    <string>{}/logs/launchd-stderr.log</string>
</dict>
</plist>"#,
            exe.display(),
            config::AppConfig::config_dir().display(),
            config::AppConfig::config_dir().display(),
        );

        std::fs::write(&plist_path, plist_content)?;
        std::process::Command::new("launchctl")
            .args(["load", plist_path.to_str().unwrap()])
            .status()?;
        println!("installed launchd service");
    } else if cfg!(target_os = "linux") {
        let unit_dir = dirs::home_dir()
            .unwrap()
            .join(".config")
            .join("systemd")
            .join("user");
        std::fs::create_dir_all(&unit_dir)?;

        let unit_path = unit_dir.join("obsync.service");
        let unit_content = format!(
            r#"[Unit]
Description=Obsync Daemon
After=network.target

[Service]
Type=simple
ExecStart={} daemon
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target"#,
            exe.display(),
        );

        std::fs::write(&unit_path, unit_content)?;
        std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status()?;
        std::process::Command::new("systemctl")
            .args(["--user", "enable", "obsync.service"])
            .status()?;
        std::process::Command::new("systemctl")
            .args(["--user", "start", "obsync.service"])
            .status()?;
        println!("installed systemd user service");
    } else if cfg!(target_os = "windows") {
        // Register a per-user Scheduled Task that launches the daemon at logon.
        // This needs no administrator rights, mirroring the launchd LaunchAgent
        // and systemd --user services on the other platforms.
        let task_run = format!("\"{}\" daemon", exe.display());
        let status = std::process::Command::new("schtasks")
            .args([
                "/Create", "/TN", "obsync", "/TR", &task_run, "/SC", "ONLOGON", "/RL", "LIMITED",
                "/F",
            ])
            .status()?;
        if !status.success() {
            anyhow::bail!("schtasks failed to create the 'obsync' task");
        }
        // Start it immediately as well, so the user need not log out and back in.
        let _ = std::process::Command::new("schtasks")
            .args(["/Run", "/TN", "obsync"])
            .status();
        println!("installed Windows scheduled task 'obsync' (starts at logon)");
    } else {
        anyhow::bail!("system service install not supported on this platform");
    }
    Ok(())
}

fn cmd_uninstall() -> Result<()> {
    if cfg!(target_os = "macos") {
        let plist_path = dirs::home_dir()
            .unwrap()
            .join("Library")
            .join("LaunchAgents")
            .join("com.obsync.daemon.plist");

        if plist_path.exists() {
            std::process::Command::new("launchctl")
                .args(["unload", plist_path.to_str().unwrap()])
                .status()?;
            std::fs::remove_file(&plist_path)?;
        }
        println!("uninstalled launchd service");
    } else if cfg!(target_os = "linux") {
        std::process::Command::new("systemctl")
            .args(["--user", "stop", "obsync.service"])
            .status()?;
        std::process::Command::new("systemctl")
            .args(["--user", "disable", "obsync.service"])
            .status()?;

        let unit_path = dirs::home_dir()
            .unwrap()
            .join(".config")
            .join("systemd")
            .join("user")
            .join("obsync.service");
        if unit_path.exists() {
            std::fs::remove_file(&unit_path)?;
        }
        println!("uninstalled systemd user service");
    } else if cfg!(target_os = "windows") {
        // Stop a running instance, then remove the scheduled task.
        let _ = std::process::Command::new("schtasks")
            .args(["/End", "/TN", "obsync"])
            .status();
        let status = std::process::Command::new("schtasks")
            .args(["/Delete", "/TN", "obsync", "/F"])
            .status()?;
        if !status.success() {
            anyhow::bail!("schtasks failed to delete the 'obsync' task");
        }
        println!("uninstalled Windows scheduled task 'obsync'");
    } else {
        anyhow::bail!("system service uninstall not supported on this platform");
    }
    Ok(())
}

async fn cmd_doctor(json: bool) -> Result<()> {
    let result = doctor::run_doctor(json).await?;
    std::process::exit(result.exit_code);
}

async fn cmd_rename(old_path: &str, new_path: &str) -> Result<()> {
    let cfg = config::AppConfig::load()?;
    cfg.validate()?;

    let mut auth_state = auth::AuthState::load(
        &cfg.server_url,
        &cfg.username,
    )?
    .ok_or_else(|| anyhow::anyhow!("not logged in. Run 'obsync login' first"))?;

    let client = reqwest::Client::new();
    auth::ensure_valid_token(&client, &mut auth_state).await?;

    let vault = cfg.active_vault().unwrap();
    let vault_path = Path::new(&vault.vault_path);

    let db_path = config::AppConfig::config_dir().join("index.db");
    let db = db::LocalDb::open(&db_path)?;

    let expected_rev = db.get_file(old_path)?.map(|e| e.rev_counter).unwrap_or(0);

    let url = format!(
        "{}/api/vault/{}/rename",
        cfg.server_url.trim_end_matches('/'),
        vault.vault_id
    );

    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", auth_state.access_token))
        .header("X-Device-ID", &cfg.device_id)
        .json(&serde_json::json!({
            "old_path": old_path,
            "new_path": new_path,
            "expected_rev": expected_rev,
        }))
        .send()
        .await?;

    if resp.status().is_success() {
        let old_full = vault_path.join(old_path);
        let new_full = vault_path.join(new_path);
        if let Some(parent) = new_full.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if old_full.exists() {
            std::fs::rename(&old_full, &new_full)?;
        }

        if let Some(entry) = db.get_file(old_path)? {
            db.upsert_file(&db::FileEntry {
                path: new_path.to_string(),
                rev_counter: entry.rev_counter + 1,
                hash: entry.hash,
                size: entry.size,
                mtime: entry.mtime,
                local_mtime: entry.local_mtime,
                pending_upload: false,
                deleted: false,
                updated_at: 0,
            })?;
            db.remove_file(old_path)?;
        }

        println!("renamed: {} -> {}", old_path, new_path);
    } else {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("rename failed ({}): {}", status, text);
    }

    Ok(())
}

async fn cmd_key(action: KeyAction) -> Result<()> {
    let cfg = config::AppConfig::load().map_err(|_| {
        anyhow::anyhow!("not initialized. Run 'obsync init'")
    })?;

    let mut auth_state = auth::AuthState::load(
        &cfg.server_url,
        &cfg.username,
    )?
    .ok_or_else(|| anyhow::anyhow!("not logged in. Run 'obsync login' first"))?;

    let client = reqwest::Client::new();
    auth::ensure_valid_token(&client, &mut auth_state).await?;

    match action {
        KeyAction::Generate { ttl, max_uses } => {
            synckey::cmd_key_generate(&cfg.server_url, &auth_state.access_token, ttl, max_uses).await
        }
        KeyAction::List => {
            synckey::cmd_key_list(&cfg.server_url, &auth_state.access_token).await
        }
        KeyAction::Revoke { key_id } => {
            synckey::cmd_key_revoke(&cfg.server_url, &auth_state.access_token, &key_id).await
        }
    }
}

async fn cmd_e2ee(action: E2eeAction) -> Result<()> {
    let mut cfg = config::AppConfig::load()
        .map_err(|_| anyhow::anyhow!("not initialized. Run 'obsync init'"))?;
    if cfg.server_url.is_empty() || cfg.username.is_empty() {
        anyhow::bail!("run 'obsync init' and 'obsync login' first");
    }

    match action {
        E2eeAction::Setup => e2ee_setup(&mut cfg),
        E2eeAction::Migrate => e2ee_migrate(&mut cfg).await,
        E2eeAction::Status => e2ee_status(&cfg),
        E2eeAction::Export => e2ee_export(&cfg),
        E2eeAction::Import => e2ee_import(&mut cfg),
    }
}

fn print_recovery_phrase(phrase: &str) {
    println!("\n=== RECOVERY PHRASE (write this down, store it securely) ===\n");
    println!("    {phrase}\n");
    println!("This 24-word phrase is the ONLY way to decrypt your vault if you lose");
    println!("access to all your devices. obsync cannot recover it for you.");
    println!("Anyone with this phrase can read your notes. Do not store it digitally");
    println!("alongside your vault.\n");
}

fn enable_e2ee_on_active_vault(cfg: &mut config::AppConfig) -> Result<()> {
    let vault = cfg
        .vaults
        .first_mut()
        .ok_or_else(|| anyhow::anyhow!("no vault configured; run 'obsync init' first"))?;
    vault.e2ee = true;
    cfg.save()?;
    Ok(())
}

fn e2ee_setup(cfg: &mut config::AppConfig) -> Result<()> {
    if keystore::load_master_key(&cfg.server_url, &cfg.username)?.is_some() {
        anyhow::bail!(
            "a master key already exists for {}@{}; use 'obsync e2ee export' to view the \
             recovery phrase, or 'obsync e2ee import' to replace it",
            cfg.username,
            cfg.server_url
        );
    }

    println!(
        "Note: 'setup' is for a fresh vault (no plaintext data on the server yet). If this \
         vault has already been synced in plaintext, use 'obsync e2ee migrate' instead to \
         re-encrypt the existing contents."
    );

    let master = crypto::MasterKey::generate();
    keystore::save_master_key(&cfg.server_url, &cfg.username, &master)?;
    enable_e2ee_on_active_vault(cfg)?;

    println!("\nEnd-to-end encryption enabled. File contents will be encrypted before upload.");
    print_recovery_phrase(&master.to_mnemonic()?);
    Ok(())
}

async fn e2ee_migrate(cfg: &mut config::AppConfig) -> Result<()> {
    println!(
        "This will re-encrypt every file in the active vault and re-upload it as ciphertext, \
         replacing the plaintext copies on the server.\n\
         Stop obsync on your OTHER devices first, then enable E2EE there with \
         'obsync e2ee import' using the same recovery phrase.\n"
    );

    // Use the existing master key, or generate one on first migration.
    let master = match keystore::load_master_key(&cfg.server_url, &cfg.username)? {
        Some(k) => k,
        None => {
            let k = crypto::MasterKey::generate();
            keystore::save_master_key(&cfg.server_url, &cfg.username, &k)?;
            println!("Generated a new master key.");
            print_recovery_phrase(&k.to_mnemonic()?);
            k
        }
    };

    let mut auth_state = auth::AuthState::load(&cfg.server_url, &cfg.username)?
        .ok_or_else(|| anyhow::anyhow!("not logged in. Run 'obsync login' first"))?;
    let client = reqwest::Client::new();
    auth::ensure_valid_token(&client, &mut auth_state).await?;

    let db_path = config::AppConfig::config_dir().join("index.db");
    let db = db::LocalDb::open(&db_path)?;

    let vault = cfg
        .active_vault()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("no vault configured; run 'obsync init' first"))?;
    let vault_path = Path::new(&vault.vault_path);

    // Step 1: reconcile local with server in plaintext so every file is present
    // locally before we re-encrypt.
    println!("Reconciling local copy with the server...");
    sync::run_sync(
        &db,
        vault_path,
        &auth_state,
        &vault.vault_id,
        &vault.ignore_patterns,
        vault.sync_obsidian_config,
        None,
    )
    .await?;

    // Step 2: enable E2EE so subsequent normal syncs encrypt too.
    enable_e2ee_on_active_vault(cfg)?;

    // Step 3: force re-encrypt and re-upload every file.
    println!("Encrypting and re-uploading vault contents...");
    let vault_key = master.vault_key(&vault.vault_id);
    let count = sync::migrate_vault_to_e2ee(
        &db,
        vault_path,
        &auth_state,
        &vault.vault_id,
        &vault_key,
        &vault.ignore_patterns,
        vault.sync_obsidian_config,
    )
    .await?;

    println!("\nMigration complete: {count} files re-encrypted and uploaded.");
    println!("The server now stores only ciphertext for this vault.");
    Ok(())
}

fn e2ee_status(cfg: &config::AppConfig) -> Result<()> {
    let enabled = cfg.active_vault().map(|v| v.e2ee).unwrap_or(false);
    let has_key = keystore::load_master_key(&cfg.server_url, &cfg.username)?.is_some();

    println!("E2EE enabled on active vault: {}", if enabled { "yes" } else { "no" });
    println!("Master key present in keyring: {}", if has_key { "yes" } else { "no" });

    if enabled && !has_key {
        println!(
            "\nWarning: E2EE is enabled but no master key is in the keyring. Run \
             'obsync e2ee import' with your recovery phrase before syncing."
        );
    }
    Ok(())
}

fn e2ee_export(cfg: &config::AppConfig) -> Result<()> {
    let master = keystore::load_master_key(&cfg.server_url, &cfg.username)?
        .ok_or_else(|| anyhow::anyhow!("no master key found; run 'obsync e2ee setup' first"))?;
    print_recovery_phrase(&master.to_mnemonic()?);
    Ok(())
}

fn e2ee_import(cfg: &mut config::AppConfig) -> Result<()> {
    use std::io::{self, Write};

    if keystore::load_master_key(&cfg.server_url, &cfg.username)?.is_some() {
        anyhow::bail!(
            "a master key already exists; remove it from the keyring first if you intend to replace it"
        );
    }

    print!("Enter your 24-word recovery phrase: ");
    io::stdout().flush().ok();
    let mut phrase = String::new();
    io::stdin().read_line(&mut phrase)?;

    let master = crypto::MasterKey::from_mnemonic(&phrase)?;
    keystore::save_master_key(&cfg.server_url, &cfg.username, &master)?;
    enable_e2ee_on_active_vault(cfg)?;

    println!("Master key imported and E2EE enabled for the active vault.");
    Ok(())
}

async fn cmd_pair(key: &str, name: Option<&str>) -> Result<()> {
    let cfg = config::AppConfig::load().map_err(|_| {
        anyhow::anyhow!("not initialized. Run 'obsync init' first")
    })?;
    synckey::cmd_pair(&cfg.server_url, key, name).await
}

async fn cmd_update(rollback: bool, channel: &str) -> Result<()> {
    let client = reqwest::Client::new();

    if rollback {
        update::perform_rollback().await?;
        return Ok(());
    }

    let info = update::check_for_update(&client, channel).await?;

    match info {
        Some(info) => {
            update::perform_update(&client, &info, channel).await?;
        }
        None => {
            println!("Already up to date (v{})", update::CLIENT_VERSION);
        }
    }

    Ok(())
}

fn cmd_completion(shell: &str) -> Result<()> {
    use clap::CommandFactory;
    let mut cmd = Cli::command();

    match shell {
        "bash" => {
            clap_complete::generate(clap_complete::Shell::Bash, &mut cmd, "obsync", &mut std::io::stdout());
        }
        "zsh" => {
            clap_complete::generate(clap_complete::Shell::Zsh, &mut cmd, "obsync", &mut std::io::stdout());
        }
        "fish" => {
            clap_complete::generate(clap_complete::Shell::Fish, &mut cmd, "obsync", &mut std::io::stdout());
        }
        "powershell" | "pwsh" => {
            clap_complete::generate(clap_complete::Shell::PowerShell, &mut cmd, "obsync", &mut std::io::stdout());
        }
        _ => {
            anyhow::bail!("unsupported shell: {}. Supported: bash, zsh, fish, powershell", shell);
        }
    }

    Ok(())
}
