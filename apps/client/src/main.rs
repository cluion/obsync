mod config;
mod db;
mod scanner;
mod sync;
mod version;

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
    Init {
        /// Server URL (e.g. http://localhost:8080)
        #[arg(long)]
        server_url: String,
        /// Path to Obsidian vault
        #[arg(long)]
        vault_path: String,
        /// Vault ID on server
        #[arg(long)]
        vault_id: String,
    },
    /// Sync vault with server
    Sync,
    /// Check server status and version compatibility
    Status,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Init {
            server_url,
            vault_path,
            vault_id,
        } => cmd_init(&server_url, &vault_path, &vault_id),
        Commands::Sync => cmd_sync(),
        Commands::Status => cmd_status(),
    }
}

fn cmd_init(server_url: &str, vault_path: &str, vault_id: &str) -> Result<()> {
    let cfg = config::AppConfig {
        server_url: server_url.to_string(),
        vault_path: vault_path.to_string(),
        vault_id: vault_id.to_string(),
    };
    cfg.save()?;

    let db_path = config::AppConfig::config_dir().join("index.db");
    let db = db::LocalDb::open(&db_path)?;
    db.set_config("server_url", server_url)?;
    db.set_config("vault_path", vault_path)?;
    db.set_config("vault_id", vault_id)?;

    println!("Initialized obsync config at {}", config::AppConfig::config_path().display());
    println!("Vault: {} (id: {})", vault_path, vault_id);
    Ok(())
}

fn cmd_sync() -> Result<()> {
    let cfg = config::AppConfig::load()?;
    let db_path = config::AppConfig::config_dir().join("index.db");
    let db = db::LocalDb::open(&db_path)?;

    let vault_path = Path::new(&cfg.vault_path);
    if !vault_path.exists() {
        anyhow::bail!("vault path does not exist: {}", cfg.vault_path);
    }

    sync::run_sync(&db, vault_path, &cfg.server_url, &cfg.vault_id)
}

fn cmd_status() -> Result<()> {
    let cfg = config::AppConfig::load().map_err(|_| {
        anyhow::anyhow!("not initialized. Run: obsync init --server_url <url> --vault_path <path> --vault_id <id>")
    })?;

    println!("Obsync Status");
    println!("─────────────────────────────");
    println!("Client Version:   {}", version::CLIENT_VERSION);
    println!("Vault:            {} ({})", cfg.vault_path, cfg.vault_id);
    println!("Server:           {}", cfg.server_url);

    match version::check_version(&cfg.server_url) {
        Ok(v) => {
            println!("Server Version:   {}", v.server_version);
            println!("API Version:      {}", v.api_version);
            println!("Compatibility:    Compatible");
        }
        Err(e) => {
            println!("Server Version:   (unreachable)");
            println!("Compatibility:    ? {}", e);
        }
    }

    Ok(())
}
