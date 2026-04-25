package handler

import (
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"testing"

	"github.com/obsync/server/storage"
	"github.com/obsync/server/store"
)

func TestUploadRejected_WhenDiskLow(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer metaStore.Close()

	// Use very high threshold to force low disk state (999999999 MB)
	dm := store.NewDiskMonitor(tmpDir, 999999999)
	dm.Start()
	defer dm.Stop()

	fh := NewFileHandler(metaStore, storage.NewDiskStorage(tmpDir), tmpDir, dm)

	req := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/test.md", nil)
	req.SetPathValue("vault_id", "v1")
	req.SetPathValue("path", "test.md")
	w := httptest.NewRecorder()
	fh.Upload(w, req)

	if w.Code != http.StatusInsufficientStorage {
		t.Errorf("expected 507, got %d", w.Code)
	}
}

func TestDiskStatusEndpoint(t *testing.T) {
	tmpDir := t.TempDir()
	dm := store.NewDiskMonitor(tmpDir, 100)
	dm.Start()
	defer dm.Stop()

	handler := NewDiskHandler(dm)

	req := httptest.NewRequest(http.MethodGet, "/api/status/disk", nil)
	w := httptest.NewRecorder()
	handler.Status(w, req)

	if w.Code != http.StatusOK {
		t.Errorf("expected 200, got %d", w.Code)
	}
}
