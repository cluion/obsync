use obsync::catchup;

#[test]
fn test_normalize_path_converts_backslashes() {
    assert_eq!(catchup::normalize_path("folder\\file.md"), "folder/file.md");
}

#[test]
fn test_normalize_path_already_normalized() {
    assert_eq!(catchup::normalize_path("folder/file.md"), "folder/file.md");
}

#[test]
fn test_paths_match_same_path() {
    assert!(catchup::paths_match("notes/test.md", "notes/test.md"));
}

#[test]
fn test_paths_match_different_paths() {
    assert!(!catchup::paths_match("notes/a.md", "notes/b.md"));
}

#[test]
fn test_paths_match_cross_slash_styles() {
    assert!(catchup::paths_match("notes\\test.md", "notes/test.md"));
}
