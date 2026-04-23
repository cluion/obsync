use obsync::retry::{self, RetryConfig};
use std::time::Duration;

#[test]
fn test_retry_classifies_500_as_retryable() {
    let status = reqwest::StatusCode::INTERNAL_SERVER_ERROR;
    assert!(retry::is_retryable(status));
}

#[test]
fn test_retry_classifies_429_as_retryable() {
    let status = reqwest::StatusCode::TOO_MANY_REQUESTS;
    assert!(retry::is_retryable(status));
}

#[test]
fn test_retry_classifies_400_as_fatal() {
    let status = reqwest::StatusCode::BAD_REQUEST;
    assert!(!retry::is_retryable(status));
}

#[test]
fn test_retry_classifies_401_as_auth() {
    let status = reqwest::StatusCode::UNAUTHORIZED;
    assert!(retry::is_auth_error(status));
    assert!(!retry::is_retryable(status));
}

#[test]
fn test_backoff_increases_with_attempts() {
    let config = RetryConfig::default();
    let d0 = retry::calculate_backoff(0, &config);
    let d1 = retry::calculate_backoff(1, &config);
    let d2 = retry::calculate_backoff(2, &config);
    // Base delay doubles: ~1s, ~2s, ~4s (with jitter)
    assert!(d1 > d0 * 3 / 4, "d1 ({:?}) should be > d0 ({:?})", d1, d0);
    assert!(d2 > d1 * 3 / 4, "d2 ({:?}) should be > d1 ({:?})", d2, d1);
}

#[test]
fn test_backoff_respects_max_delay() {
    let config = RetryConfig { max_delay: Duration::from_millis(500), ..RetryConfig::default() };
    for attempt in 0..10 {
        let d = retry::calculate_backoff(attempt, &config);
        assert!(d <= Duration::from_millis(600), "attempt {}: {:?} exceeds max", attempt, d);
    }
}

#[tokio::test]
async fn test_with_retry_succeeds_immediately() {
    let config = RetryConfig { max_retries: 3, base_delay: Duration::from_millis(1), max_delay: Duration::from_millis(10), jitter_pct: 0.0 };
    let result: Result<String, reqwest::Error> = retry::with_retry(&config, || async {
        Ok("success".to_string())
    }).await;
    assert_eq!(result.unwrap(), "success");
}

#[test]
fn test_ws_config_has_unlimited_retries() {
    let config = RetryConfig::for_ws();
    assert_eq!(config.max_retries, u32::MAX);
}
