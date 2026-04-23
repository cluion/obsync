use obsync::retry::{self, ErrorClass, RetryConfig, calculate_backoff};

#[test]
fn test_is_retryable() {
    assert!(retry::is_retryable(reqwest::StatusCode::INTERNAL_SERVER_ERROR));
    assert!(retry::is_retryable(reqwest::StatusCode::BAD_GATEWAY));
    assert!(retry::is_retryable(reqwest::StatusCode::SERVICE_UNAVAILABLE));
    assert!(retry::is_retryable(reqwest::StatusCode::GATEWAY_TIMEOUT));
    assert!(retry::is_retryable(reqwest::StatusCode::REQUEST_TIMEOUT));
    assert!(retry::is_retryable(reqwest::StatusCode::TOO_MANY_REQUESTS));

    assert!(!retry::is_retryable(reqwest::StatusCode::BAD_REQUEST));
    assert!(!retry::is_retryable(reqwest::StatusCode::UNAUTHORIZED));
    assert!(!retry::is_retryable(reqwest::StatusCode::FORBIDDEN));
    assert!(!retry::is_retryable(reqwest::StatusCode::NOT_FOUND));
    assert!(!retry::is_retryable(reqwest::StatusCode::CONFLICT));
}

#[test]
fn test_is_auth_error() {
    assert!(retry::is_auth_error(reqwest::StatusCode::UNAUTHORIZED));
    assert!(!retry::is_auth_error(reqwest::StatusCode::FORBIDDEN));
}

#[test]
fn test_calculate_backoff_first_attempt() {
    let config = RetryConfig::default();
    let delay = calculate_backoff(0, &config);
    // Base is 1s with +/-20% jitter, so between 0.8s and 1.2s (clamped to min 0.5s)
    assert!(delay.as_secs_f64() >= 0.5);
    assert!(delay.as_secs_f64() < 2.0);
}

#[test]
fn test_calculate_backoff_increases() {
    let config = RetryConfig::default();
    let d1 = calculate_backoff(0, &config);
    let d2 = calculate_backoff(1, &config);
    let d3 = calculate_backoff(2, &config);
    // Each should be roughly 2x the previous
    assert!(d2.as_secs_f64() > d1.as_secs_f64() * 1.5);
    assert!(d3.as_secs_f64() > d2.as_secs_f64() * 1.5);
}

#[test]
fn test_calculate_backoff_max_cap() {
    let config = RetryConfig::default();
    let delay = calculate_backoff(10, &config);
    assert!(delay.as_secs() <= config.max_delay.as_secs());
}

#[test]
fn test_ws_config_unlimited_retries() {
    let config = RetryConfig::for_ws();
    assert_eq!(config.max_retries, u32::MAX);
    assert_eq!(config.max_delay.as_secs(), 60);
}
