use obsync::db::{FileEntry, LocalDb};
use std::path::Path;
use tempfile::TempDir;

fn setup_db() -> (TempDir, LocalDb) {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("test.db");
    let db = LocalDb::open(&db_path).unwrap();
    (dir, db)
}

#[test]
fn test_upsert_and_get() {
    let (_dir, db) = setup_db();

    let entry = FileEntry {
        path: "notes/test.md".to_string(),
        rev_counter: 1,
        hash: "abc123".to_string(),
        size: 100,
        mtime: 1713769200,
        local_mtime: 1713769200,
        pending_upload: false,
        deleted: false,
        updated_at: 0,
    };
    db.upsert_file(&entry).unwrap();

    let got = db.get_file("notes/test.md").unwrap().unwrap();
    assert_eq!(got.path, "notes/test.md");
    assert_eq!(got.rev_counter, 1);
    assert_eq!(got.hash, "abc123");
    assert_eq!(got.size, 100);
}

#[test]
fn test_upsert_updates_existing() {
    let (_dir, db) = setup_db();

    let entry = FileEntry {
        path: "test.md".to_string(),
        rev_counter: 1,
        hash: "hash1".to_string(),
        size: 50,
        mtime: 1000,
        local_mtime: 1000,
        pending_upload: false,
        deleted: false,
        updated_at: 0,
    };
    db.upsert_file(&entry).unwrap();

    let updated = FileEntry {
        path: "test.md".to_string(),
        rev_counter: 2,
        hash: "hash2".to_string(),
        size: 75,
        mtime: 2000,
        local_mtime: 2000,
        pending_upload: false,
        deleted: false,
        updated_at: 0,
    };
    db.upsert_file(&updated).unwrap();

    let got = db.get_file("test.md").unwrap().unwrap();
    assert_eq!(got.rev_counter, 2);
    assert_eq!(got.hash, "hash2");
    assert_eq!(got.size, 75);
}

#[test]
fn test_get_nonexistent() {
    let (_dir, db) = setup_db();
    let got = db.get_file("nonexistent.md").unwrap();
    assert!(got.is_none());
}

#[test]
fn test_config_get_set() {
    let (_dir, db) = setup_db();

    db.set_config("server_url", "http://localhost:8080").unwrap();
    db.set_config("vault_id", "vault1").unwrap();

    assert_eq!(
        db.get_config("server_url").unwrap(),
        Some("http://localhost:8080".to_string())
    );
    assert_eq!(
        db.get_config("vault_id").unwrap(),
        Some("vault1".to_string())
    );
    assert!(db.get_config("missing").unwrap().is_none());
}

#[test]
fn test_get_all_files() {
    let (_dir, db) = setup_db();

    for i in 0..3 {
        let entry = FileEntry {
            path: format!("file{}.md", i),
            rev_counter: i + 1,
            hash: format!("hash{}", i),
            size: i * 10,
            mtime: i * 1000,
            local_mtime: i * 1000,
            pending_upload: false,
            deleted: false,
            updated_at: 0,
        };
        db.upsert_file(&entry).unwrap();
    }

    let all = db.get_all_files().unwrap();
    assert_eq!(all.len(), 3);
}
