use obsync::doctor::{self, DoctorResult, CheckResult};

#[test]
fn test_doctor_result_exit_code_pass() {
    let result = DoctorResult::pass("test", "all good");
    assert_eq!(result.exit_code, 0);
    assert_eq!(result.checks.len(), 1);
    assert_eq!(result.checks[0].status, "pass");
}

#[test]
fn test_doctor_result_serialization() {
    let result = DoctorResult::pass("config", "loaded");
    let json = serde_json::to_string(&result).unwrap();
    assert!(json.contains("\"exit_code\":0"));
    assert!(json.contains("\"status\":\"pass\""));
}

#[test]
fn test_check_result_fields() {
    let cr = CheckResult {
        name: "database".to_string(),
        status: "fail".to_string(),
        message: "corrupted".to_string(),
    };
    assert_eq!(cr.name, "database");
    assert_eq!(cr.status, "fail");
    assert_eq!(cr.message, "corrupted");
}

#[test]
fn test_doctor_result_multiple_checks() {
    let mut result = DoctorResult::default();
    result.checks.push(CheckResult { name: "a".into(), status: "pass".into(), message: "ok".into() });
    result.checks.push(CheckResult { name: "b".into(), status: "fail".into(), message: "err".into() });
    result.exit_code = 1;
    assert_eq!(result.checks.len(), 2);
    assert_eq!(result.exit_code, 1);
}
