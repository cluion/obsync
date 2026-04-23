use obsync::catchup::normalize_path;

#[test]
fn test_catchup_normalize_multiple_slashes() {
    let result = normalize_path("a\\b\\c\\file.md");
    assert_eq!(result, "a/b/c/file.md");
}

#[test]
fn test_catchup_normalize_no_path() {
    assert_eq!(normalize_path("file.md"), "file.md");
}

#[test]
fn test_catchup_normalize_empty() {
    assert_eq!(normalize_path(""), "");
}
