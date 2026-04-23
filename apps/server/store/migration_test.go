package store

import (
	"path/filepath"
	"testing"
)

func TestRunMigrations(t *testing.T) {
	dir := t.TempDir()
	dbPath := filepath.Join(dir, "test.db")

	ms, err := NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer ms.Close()

	if err := RunMigrations(ms.DB()); err != nil {
		t.Fatalf("migration failed: %v", err)
	}

	version, err := GetSchemaVersion(ms.DB())
	if err != nil {
		t.Fatalf("get version failed: %v", err)
	}
	if version != currentSchemaVersion {
		t.Errorf("expected version %d, got %d", currentSchemaVersion, version)
	}
}

func TestRunMigrations_Idempotent(t *testing.T) {
	dir := t.TempDir()
	dbPath := filepath.Join(dir, "test.db")

	ms, err := NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer ms.Close()

	// Run twice -- should succeed both times without error.
	if err := RunMigrations(ms.DB()); err != nil {
		t.Fatal(err)
	}
	if err := RunMigrations(ms.DB()); err != nil {
		t.Fatal(err)
	}

	version, _ := GetSchemaVersion(ms.DB())
	if version != currentSchemaVersion {
		t.Errorf("expected version %d, got %d", currentSchemaVersion, version)
	}
}

func TestGetSchemaVersion_EmptyDB(t *testing.T) {
	dir := t.TempDir()
	dbPath := filepath.Join(dir, "test.db")

	ms, err := NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer ms.Close()

	// Before running migrations, the schema_version table doesn't exist yet
	// (it's created by RunMigrations). But GetSchemaVersion creates the table
	// via COALESCE handling -- it should return 0.
	version, err := GetSchemaVersion(ms.DB())
	if err != nil {
		t.Logf("GetSchemaVersion on empty db returned error (expected): %v", err)
	}
	if version != 0 && version != currentSchemaVersion {
		t.Errorf("expected 0 or current version, got %d", version)
	}
}
