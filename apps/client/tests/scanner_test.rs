use obsync::scanner::Scanner;
use std::fs;
use tempfile::TempDir;

fn setup_vault() -> TempDir {
    let dir = TempDir::new().unwrap();
    let vault = dir.path();

    fs::create_dir_all(vault.join("notes/daily")).unwrap();
    fs::create_dir_all(vault.join("attachments")).unwrap();
    fs::write(vault.join("notes/daily/2026.md"), "daily note").unwrap();
    fs::write(vault.join("notes/projects.md"), "projects").unwrap();
    fs::write(vault.join("attachments/image.png"), "png data").unwrap();
    fs::write(vault.join("root.md"), "root file").unwrap();

    dir
}

#[test]
fn test_scan_finds_all_files() {
    let vault = setup_vault();
    let scanner = Scanner::new(vault.path());
    let files = scanner.scan().unwrap();

    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert!(paths.iter().any(|p| p.contains("daily/2026.md")));
    assert!(paths.iter().any(|p| p.contains("projects.md")));
    assert!(paths.iter().any(|p| p.contains("image.png")));
    assert!(paths.iter().any(|p| *p == "root.md"));
}

#[test]
fn test_scan_skips_obsidian_dir() {
    let vault = setup_vault();
    let obsidian_dir = vault.path().join(".obsidian");
    fs::create_dir_all(&obsidian_dir).unwrap();
    fs::write(obsidian_dir.join("workspace.json"), "{}").unwrap();

    let scanner = Scanner::new(vault.path());
    let files = scanner.scan().unwrap();

    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert!(!paths.iter().any(|p| p.contains(".obsidian")));
}

#[test]
fn test_scan_skips_ds_store() {
    let vault = setup_vault();
    fs::write(vault.path().join(".DS_Store"), "ds store data").unwrap();

    let scanner = Scanner::new(vault.path());
    let files = scanner.scan().unwrap();

    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert!(!paths.iter().any(|p| p.contains(".DS_Store")));
}

#[test]
fn test_scan_skips_tmp_files() {
    let vault = setup_vault();
    fs::write(vault.path().join("notes.tmp"), "temp").unwrap();

    let scanner = Scanner::new(vault.path());
    let files = scanner.scan().unwrap();

    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert!(!paths.iter().any(|p| p.ends_with(".tmp")));
}

#[test]
fn test_scan_computes_hash() {
    let vault = setup_vault();
    let scanner = Scanner::new(vault.path());
    let files = scanner.scan().unwrap();

    let root = files.iter().find(|f| f.path == "root.md").unwrap();
    assert!(!root.hash.is_empty());
    assert_eq!(root.hash.len(), 64); // SHA256 hex
}

#[test]
fn test_scan_file_size() {
    let vault = setup_vault();
    let scanner = Scanner::new(vault.path());
    let files = scanner.scan().unwrap();

    let root = files.iter().find(|f| f.path == "root.md").unwrap();
    assert_eq!(root.size, 9); // "root file" = 9 bytes
}
