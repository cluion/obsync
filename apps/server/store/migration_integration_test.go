package store

import (
	"database/sql"
	"path/filepath"
	"testing"
)

func TestMigration_VersionTracking(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer metaStore.Close()

	if err := RunMigrations(metaStore.DB()); err != nil {
		t.Fatal(err)
	}

	version, err := GetSchemaVersion(metaStore.DB())
	if err != nil {
		t.Fatal(err)
	}
	if version != CurrentSchemaVersion() {
		t.Errorf("expected version %d, got %d", CurrentSchemaVersion(), version)
	}
}

func TestMigration_IdempotentTwice(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer metaStore.Close()

	if err := RunMigrations(metaStore.DB()); err != nil {
		t.Fatal(err)
	}
	if err := RunMigrations(metaStore.DB()); err != nil {
		t.Fatal(err)
	}

	version, _ := GetSchemaVersion(metaStore.DB())
	if version != CurrentSchemaVersion() {
		t.Errorf("expected %d after double migration, got %d", CurrentSchemaVersion(), version)
	}

	// Verify no duplicate version entries
	var count int
	metaStore.DB().QueryRow("SELECT COUNT(*) FROM schema_version").Scan(&count)
	if count != CurrentSchemaVersion() {
		t.Errorf("expected %d version rows, got %d", CurrentSchemaVersion(), count)
	}
}

func TestMigration_NewDatabaseIsAtLatest(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "fresh.db")
	db, err := sql.Open("sqlite3", dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()

	if err := RunMigrations(db); err != nil {
		t.Fatal(err)
	}

	version, _ := GetSchemaVersion(db)
	if version < CurrentSchemaVersion() {
		t.Errorf("fresh DB should be at latest version %d, got %d", CurrentSchemaVersion(), version)
	}

	// Verify backup_history table exists (from migration 2)
	var name string
	err = db.QueryRow("SELECT name FROM sqlite_master WHERE type='table' AND name='backup_history'").Scan(&name)
	if err != nil {
		t.Error("backup_history table should exist after migrations")
	}
}

func TestExportImportMetadata_RoundTrip(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer metaStore.Close()

	vaultID := "vault-rt"
	metaStore.Upsert(vaultID, "a.md", "hash_a", 100, 1000, 0)
	metaStore.Upsert(vaultID, "b.md", "hash_b", 200, 2000, 0)

	// Export
	result, err := metaStore.List(vaultID, 0, 1000)
	if err != nil {
		t.Fatal(err)
	}
	if len(result.Entries) != 2 {
		t.Fatalf("expected 2 entries, got %d", len(result.Entries))
	}

	// Import into fresh store
	dbPath2 := filepath.Join(tmpDir, "test2.db")
	metaStore2, err := NewMetadataStore(dbPath2)
	if err != nil {
		t.Fatal(err)
	}
	defer metaStore2.Close()

	for _, e := range result.Entries {
		metaStore2.Upsert(vaultID, e.Path, e.Hash, e.Size, e.Mtime, 0)
	}

	result2, err := metaStore2.List(vaultID, 0, 1000)
	if err != nil {
		t.Fatal(err)
	}
	if len(result2.Entries) != 2 {
		t.Errorf("expected 2 entries after import, got %d", len(result2.Entries))
	}
}
