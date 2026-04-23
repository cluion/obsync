use obsync::conflict;

#[test]
fn test_conflict_file_name_format() {
    let name = conflict::conflict_file_name("notes/test.md", "macbook");
    assert!(name.starts_with("test.sync-conflict-"), "got: {}", name);
    assert!(name.ends_with("-macbook.md"), "got: {}", name);
}

#[test]
fn test_is_conflict_file() {
    assert!(conflict::is_conflict_file(
        "test.sync-conflict-20260423-1530-macbook.md"
    ));
    assert!(!conflict::is_conflict_file("test.md"));
    assert!(!conflict::is_conflict_file("notes/readme.md"));
}

#[test]
fn test_count_conflict_files() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path();

    // Create some files
    std::fs::write(path.join("normal.md"), "content").unwrap();
    std::fs::write(
        path.join("conflict.sync-conflict-20260423-1530-dev.md"),
        "content",
    )
    .unwrap();
    std::fs::write(
        path.join("conflict2.sync-conflict-20260423-1600-dev.md"),
        "content",
    )
    .unwrap();

    let count = conflict::count_conflict_files(path).unwrap();
    assert_eq!(count, 2);
}
