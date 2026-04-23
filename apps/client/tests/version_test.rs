use obsync::version::compare_versions;

#[test]
fn test_compare_equal() {
    assert_eq!(compare_versions("0.1.0", "0.1.0"), std::cmp::Ordering::Equal);
}

#[test]
fn test_compare_greater() {
    assert_eq!(compare_versions("0.2.0", "0.1.0"), std::cmp::Ordering::Greater);
    assert_eq!(compare_versions("1.0.0", "0.9.0"), std::cmp::Ordering::Greater);
}

#[test]
fn test_compare_less() {
    assert_eq!(compare_versions("0.0.9", "0.1.0"), std::cmp::Ordering::Less);
    assert_eq!(compare_versions("0.1.0", "0.1.1"), std::cmp::Ordering::Less);
}

#[test]
fn test_compare_major() {
    assert_eq!(compare_versions("2.0.0", "1.9.9"), std::cmp::Ordering::Greater);
}
