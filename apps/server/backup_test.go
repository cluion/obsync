package main

import (
	"archive/tar"
	"compress/gzip"
	"encoding/json"
	"io"
	"os"
	"path/filepath"
	"testing"

	"github.com/obsync/server/store"
)

func TestDumpDatabase(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer metaStore.Close()

	metaStore.Upsert("vault1", "test.md", "hash1", 100, 1000, 0)

	dump, err := dumpDatabase(metaStore.DB())
	if err != nil {
		t.Fatal(err)
	}
	if len(dump) == 0 {
		t.Error("dump should not be empty")
	}
	dumpStr := string(dump)
	if dumpStr == "" {
		t.Error("dump string should not be empty")
	}
}

func TestCreateAndRestoreBackup(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	filesDir := filepath.Join(tmpDir, "files", "vault1")
	os.MkdirAll(filesDir, 0755)

	// Create test data
	metaStore, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	metaStore.Upsert("vault1", "doc.md", "hash1", 50, 1000, 0)
	os.WriteFile(filepath.Join(filesDir, "doc.md"), []byte("content"), 0644)

	// Capture DB reference before closing metaStore
	db := metaStore.DB()
	metaStore.Close()

	// Create backup
	backupPath := filepath.Join(tmpDir, "backup.tar.gz")
	dump, _ := dumpDatabase(db)
	manifest := map[string]interface{}{"version": "test", "timestamp": 12345}
	if err := createBackupArchive(backupPath, dump, filepath.Join(tmpDir, "files"), manifest); err != nil {
		t.Fatal(err)
	}

	if _, err := os.Stat(backupPath); os.IsNotExist(err) {
		t.Fatal("backup file not created")
	}

	// Restore to new location
	restoreDir := filepath.Join(tmpDir, "restore")
	restoreDB := filepath.Join(restoreDir, "restored.db")
	os.MkdirAll(restoreDir, 0755)

	if err := restoreBackup(backupPath, restoreDir, restoreDB); err != nil {
		t.Fatal(err)
	}

	if _, err := os.Stat(restoreDB); os.IsNotExist(err) {
		t.Error("restored database not found")
	}
}

func TestBackupManifest(t *testing.T) {
	tmpDir := t.TempDir()
	backupPath := filepath.Join(tmpDir, "backup.tar.gz")

	manifest := map[string]interface{}{
		"version":   "0.1.0",
		"timestamp": 1234567890,
		"db_driver": "sqlite",
	}
	createBackupArchive(backupPath, []byte("SELECT 1;"), "", manifest)

	f, _ := os.Open(backupPath)
	defer f.Close()
	gr, _ := gzip.NewReader(f)
	defer gr.Close()
	tr := tar.NewReader(gr)

	found := false
	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			break
		}
		if hdr.Name == "manifest.json" {
			found = true
			data, _ := io.ReadAll(tr)
			var m map[string]interface{}
			json.Unmarshal(data, &m)
			if m["version"] != "0.1.0" {
				t.Error("manifest version mismatch")
			}
		}
	}
	if !found {
		t.Error("manifest.json not found in backup")
	}
}
