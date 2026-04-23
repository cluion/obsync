use obsync::doctor;

#[tokio::test]
async fn test_doctor_without_config() {
    // This should handle missing config gracefully
    let result = doctor::run_doctor(false).await;
    // It should return a result, even if some checks fail
    assert!(result.is_ok());
    let r = result.unwrap();
    // Should have at least the config check
    assert!(!r.checks.is_empty());
    // Config check should fail since we're in a test environment
    assert_eq!(r.exit_code, 1); // has failures
}

#[tokio::test]
async fn test_doctor_json_output() {
    let result = doctor::run_doctor(true).await;
    assert!(result.is_ok());
}
