use std::time::Duration;
use tokio::time::sleep;

const MAX_RETRIES: u32 = 3;
const BASE_DELAY: Duration = Duration::from_secs(1);
const MAX_DELAY: Duration = Duration::from_secs(60);

pub struct RetryConfig {
    pub max_retries: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub jitter_pct: f64,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: MAX_RETRIES,
            base_delay: BASE_DELAY,
            max_delay: MAX_DELAY,
            jitter_pct: 0.2,
        }
    }
}

impl RetryConfig {
    pub fn for_ws() -> Self {
        Self {
            max_retries: u32::MAX,
            base_delay: BASE_DELAY,
            max_delay: MAX_DELAY,
            jitter_pct: 0.2,
        }
    }
}

pub fn is_retryable(status: reqwest::StatusCode) -> bool {
    match status.as_u16() {
        408 | 429 => true,
        s if (500..600).contains(&s) => true,
        _ => false,
    }
}

pub fn is_auth_error(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::UNAUTHORIZED
}

pub fn classify_error(err: &reqwest::Error) -> ErrorClass {
    if let Some(status) = err.status() {
        if is_auth_error(status) {
            return ErrorClass::Auth;
        }
        if is_retryable(status) {
            return ErrorClass::Retryable(status.as_u16());
        }
        return ErrorClass::Fatal(status.as_u16());
    }
    if err.is_timeout() || err.is_connect() {
        return ErrorClass::Retryable(0);
    }
    ErrorClass::Fatal(0)
}

#[derive(Debug, Clone, PartialEq)]
pub enum ErrorClass {
    Retryable(u16),
    Auth,
    Fatal(u16),
}

pub fn calculate_backoff(attempt: u32, config: &RetryConfig) -> Duration {
    let delay_secs = config.base_delay.as_secs_f64() * 2u32.pow(attempt).min(config.max_delay.as_secs() as u32) as f64;
    let jitter = delay_secs * config.jitter_pct * (pseudo_random() * 2.0 - 1.0);
    let final_secs = (delay_secs + jitter).max(0.5);
    Duration::from_secs_f64(final_secs.min(config.max_delay.as_secs_f64()))
}

fn pseudo_random() -> f64 {
    use std::time::SystemTime;
    let t = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    ((t % 10000) as f64) / 10000.0
}

pub async fn with_retry<F, Fut, T>(
    config: &RetryConfig,
    f: F,
) -> Result<T, reqwest::Error>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Result<T, reqwest::Error>>,
{
    let mut attempt = 0;
    loop {
        match f().await {
            Ok(result) => return Ok(result),
            Err(err) => {
                let class = classify_error(&err);
                match class {
                    ErrorClass::Fatal(_) => return Err(err),
                    ErrorClass::Auth => return Err(err),
                    ErrorClass::Retryable(_) => {
                        attempt += 1;
                        if attempt >= config.max_retries {
                            tracing::warn!("max retries ({}) exceeded", config.max_retries);
                            return Err(err);
                        }
                        let delay = calculate_backoff(attempt - 1, config);
                        tracing::info!(
                            "retry {}/{} in {:?}",
                            attempt, config.max_retries, delay
                        );
                        sleep(delay).await;
                    }
                }
            }
        }
    }
}
