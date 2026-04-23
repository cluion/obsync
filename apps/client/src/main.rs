mod auth;
mod config;
mod conflict;
mod daemon;
mod db;
mod scanner;
mod sync;
mod version;
mod watcher;
mod ws;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::Path;

#[derive(Parser)]
#[command(name = "obsync", version, about = "Obsidian Vault sync client")]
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
    state.save_to_keyring()?;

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
    if lock.read_pid().map(|p| daemon::is_process_running(p)).unwrap_or(false) {
        anyhow::bail!("Error: daemon is running. Stop it first with `obsync stop`");
    }

    let cfg = config::AppConfig::load().ok();
    if let Some(cfg) = cfg {
        auth::AuthState::delete_from_keyring(&cfg.server_url, &cfg.username)?;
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

    let auth_state = auth::AuthState::load_from_keyring(
        &cfg.server_url,
        &cfg.username,
        &cfg.device_id,
    )?
    .ok_or_else(|| anyhow::anyhow!("not logged in. Run 'obsync login' first"))?;

    let vault = cfg.active_vault().unwrap();
    let vault_path = Path::new(&vault.vault_path);

    tracing::info!("vault: {}", vault.vault_path);

    let (file_watcher, mut file_rx) = watcher::FileWatcher::new(
        vault_path.to_path_buf(),
        vault.sync_obsidian_config,
        vault.ignore_patterns.clone(),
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

    tokio::select! {
        _ = signal::ctrl_c() => {
            tracing::info!("received shutdown signal");
        }
    }

    tracing::info!("shutting down...");

    let http_client = reqwest::Client::new();
    let auth_read = auth.read().await;

    while let Ok(event) = ws_rx.try_recv() {
        if event.event_type == "upload" {
            let server_file = sync::ServerFileMeta {
                path: event.path.clone(),
                rev_counter: 0,
                hash: String::new(),
                size: 0,
                mtime: 0,
            };
            let _ = sync::download_file(&db, vault_path, &http_client, &auth_read, &vault_id, &server_file).await;
        } else if event.event_type == "delete" {
            let local = db.get_file(&event.path).ok().flatten();
            if let Some(entry) = local {
                if entry.pending_upload {
                    let full_path = vault_path.join(&event.path);
                    if let Ok(content) = std::fs::read(&full_path) {
                        let _ = conflict::write_conflict_backup(vault_path, &event.path, &device_id, &content);
                    }
                } else {
                    let full_path = vault_path.join(&event.path);
                    let _ = std::fs::remove_file(&full_path);
                }
                db.mark_deleted(&event.path)?;
            }
        }
        db.set_last_seen_seq(&vault_id, event.seq)?;
    }

    while let Ok(event) = file_rx.try_recv() {
        match event {
            watcher::FileEvent::Create(path) | watcher::FileEvent::Modify(path) => {
                let _ = sync::upload_single(&db, vault_path, &auth_read, &vault_id, &path).await;
            }
            watcher::FileEvent::Remove(path) => {
                if let Some(entry) = db.get_file(&path).ok().flatten() {
                    let _ = sync::delete_file_remote(&http_client, &auth_read, &vault_id, &path, entry.rev_counter).await;
                    let _ = db.mark_deleted(&path);
                }
            }
            watcher::FileEvent::Rename { from, to } => {
                if let Some(entry) = db.get_file(&from).ok().flatten() {
                    let _ = sync::delete_file_remote(&http_client, &auth_read, &vault_id, &from, entry.rev_counter).await;
                    let _ = db.mark_deleted(&from);
                }
                let _ = sync::upload_single(&db, vault_path, &auth_read, &vault_id, &to).await;
            }
        }
    }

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

    let auth_state = auth::AuthState::load_from_keyring(
        &cfg.server_url,
        &cfg.username,
        &cfg.device_id,
    )?
    .ok_or_else(|| anyhow::anyhow!("not logged in. Run 'obsync login' first"))?;

    let db_path = config::AppConfig::config_dir().join("index.db");
    let db = db::LocalDb::open(&db_path)?;

    let vault = cfg.active_vault().unwrap();
    let vault_path = Path::new(&vault.vault_path);

    let result = sync::run_sync(&db, vault_path, &auth_state, &vault.vault_id).await?;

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
    let running = lock.read_pid().map(|p| daemon::is_process_running(p)).unwrap_or(false);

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

    if let Ok(auth_state) = auth::AuthState::load_from_keyring(&cfg.server_url, &cfg.username, &cfg.device_id) {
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
    } else {
        anyhow::bail!("system service uninstall not supported on this platform");
    }
    Ok(())
}
