use crate::config::AppConfig;
use crate::db::LocalDb;
use anyhow::Result;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, serde::Serialize)]
pub struct CheckResult {
    pub name: String,
    pub status: String,
    pub message: String,
}

#[derive(Debug, Default, serde::Serialize)]
pub struct DoctorResult {
    pub checks: Vec<CheckResult>,
    pub exit_code: i32,
}

impl DoctorResult {
    pub fn pass(name: &str, message: &str) -> Self {
        Self {
            checks: vec![CheckResult {
                name: name.to_string(),
                status: "pass".to_string(),
                message: message.to_string(),
            }],
            exit_code: 0,
        }
    }
}

fn check_result(name: &str, status: &str, message: impl Into<String>) -> CheckResult {
    CheckResult {
        name: name.to_string(),
        status: status.to_string(),
        message: message.into(),
    }
}

pub async fn run_doctor(json_output: bool) -> Result<DoctorResult> {
    let mut results = DoctorResult::default();
    let mut has_fail = false;
    let mut has_warn = false;

    // 1. Configuration check
    match AppConfig::load() {
        Ok(cfg) => {
            results.checks.push(check_result("config", "pass", format!("loaded from {}", AppConfig::config_path().display())));
            results.checks.push(check_result("server_url", "pass", cfg.server_url.clone()));
            results.checks.push(check_result("username", "pass", cfg.username.clone()));
            results.checks.push(check_result("device_id", "pass", cfg.device_id.clone()));

            // 2. Connectivity check
            match check_connectivity(&cfg.server_url).await {
                Ok(latency) => {
                    results.checks.push(check_result("connectivity", "pass", format!("server reachable ({}ms)", latency)));
                }
                Err(e) => {
                    results.checks.push(check_result("connectivity", "fail", format!("server unreachable: {}", e)));
                    has_fail = true;
                }
            }

            // 3. Authentication check
            match check_auth(&cfg).await {
                Ok(()) => {
                    results.checks.push(check_result("auth", "pass", "token valid".to_string()));
                }
                Err(e) => {
                    results.checks.push(check_result("auth", "fail", format!("auth error: {}", e)));
                    has_fail = true;
                }
            }

            // 4. Version compatibility check
            match crate::version::check_version_async(&cfg.server_url).await {
                Ok(v) => {
                    let client_ver = crate::version::CLIENT_VERSION;
                    results.checks.push(check_result("version", "pass", format!("client={} server={} api={}", client_ver, v.server_version, v.api_version)));
                }
                Err(e) => {
                    results.checks.push(check_result("version", "warn", format!("version check failed: {}", e)));
                    has_warn = true;
                }
            }

            // 5. Vault path check
            if let Some(vault) = cfg.active_vault() {
                let vault_path = Path::new(&vault.vault_path);
                if vault_path.exists() {
                    results.checks.push(check_result("vault_path", "pass", vault.vault_path.clone()));
                } else {
                    results.checks.push(check_result("vault_path", "fail", format!("vault path does not exist: {}", vault.vault_path)));
                    has_fail = true;
                }

                // 6. Disk space check
                match check_disk_space(vault_path) {
                    Ok((free_gb, total_gb)) => {
                        if free_gb < 1.0 {
                            results.checks.push(check_result("disk_space", "fail", format!("{:.1}GB free of {:.1}GB", free_gb, total_gb)));
                            has_fail = true;
                        } else if free_gb < 5.0 {
                            results.checks.push(check_result("disk_space", "warn", format!("{:.1}GB free of {:.1}GB", free_gb, total_gb)));
                            has_warn = true;
                        } else {
                            results.checks.push(check_result("disk_space", "pass", format!("{:.1}GB free of {:.1}GB", free_gb, total_gb)));
                        }
                    }
                    Err(e) => {
                        results.checks.push(check_result("disk_space", "warn", format!("could not check: {}", e)));
                        has_warn = true;
                    }
                }
            }

            // 7. Database integrity check
            let db_path = AppConfig::config_dir().join("index.db");
            match LocalDb::open(&db_path) {
                Ok(db) => {
                    match db.integrity_check() {
                        Ok(()) => results.checks.push(check_result("database", "pass", "integrity ok".to_string())),
                        Err(e) => {
                            results.checks.push(check_result("database", "fail", format!("integrity check failed: {}", e)));
                            has_fail = true;
                        }
                    }
                }
                Err(e) => {
                    results.checks.push(check_result("database", "fail", format!("cannot open: {}", e)));
                    has_fail = true;
                }
            }

            // 8. Daemon status
            let lock = crate::daemon::PidLock::new();
            match lock.read_pid() {
                Some(pid) if crate::daemon::is_process_running(pid) => {
                    results.checks.push(check_result("daemon", "pass", format!("running (PID {})", pid)));
                }
                Some(_) => {
                    results.checks.push(check_result("daemon", "warn", "stale PID file".to_string()));
                    has_warn = true;
                }
                None => {
                    results.checks.push(check_result("daemon", "warn", "not running".to_string()));
                    has_warn = true;
                }
            }
        }
        Err(e) => {
            results.checks.push(check_result("config", "fail", format!("not initialized: {}", e)));
            has_fail = true;
        }
    }

    if has_fail {
        results.exit_code = 1;
    } else if has_warn {
        results.exit_code = 2;
    }

    if !json_output {
        print_doctor_results(&results);
    }

    Ok(results)
}

fn print_doctor_results(results: &DoctorResult) {
    println!("Obsync Doctor");
    println!("─────────────────────────────────────");
    for check in &results.checks {
        let icon = match check.status.as_str() {
            "pass" => "✓",
            "warn" => "⚠",
            "fail" => "✗",
            _ => "?",
        };
        println!("  {} {}: {}", icon, check.name, check.message);
    }
    println!("─────────────────────────────────────");
    match results.exit_code {
        0 => println!("All checks passed"),
        2 => println!("Warnings found (no failures)"),
        _ => println!("Some checks failed"),
    }
}

async fn check_connectivity(server_url: &str) -> Result<u64> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let start = std::time::Instant::now();
    let resp = client
        .get(format!("{}/api/version", server_url.trim_end_matches('/')))
        .send()
        .await?;
    let latency = start.elapsed().as_millis() as u64;
    if !resp.status().is_success() {
        anyhow::bail!("server returned {}", resp.status());
    }
    Ok(latency)
}

async fn check_auth(cfg: &AppConfig) -> Result<()> {
    let auth_state = crate::auth::AuthState::load_from_keyring(
        &cfg.server_url,
        &cfg.username,
        &cfg.device_id,
    )?
    .ok_or_else(|| anyhow::anyhow!("not logged in"))?;

    if auth_state.is_expired() {
        let client = reqwest::Client::new();
        let mut state = auth_state;
        crate::auth::ensure_valid_token(&client, &mut state).await?;
    }
    Ok(())
}

fn check_disk_space(path: &Path) -> Result<(f64, f64)> {
    #[cfg(unix)]
    {
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let c_path = std::ffi::CString::new(path.to_str().unwrap_or(""))?;
        let result = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
        if result != 0 {
            anyhow::bail!("statvfs failed");
        }
        let block_size = stat.f_bsize as u64;
        let total = stat.f_blocks as u64 * block_size;
        let free = stat.f_bavail as u64 * block_size;
        Ok((free as f64 / 1e9, total as f64 / 1e9))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok((0.0, 0.0))
    }
}
