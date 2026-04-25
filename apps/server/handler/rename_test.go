package handler

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"

	"github.com/obsync/server/storage"
	"github.com/obsync/server/store"
)

func setupRenameHandler(t *testing.T) (*RenameHandler, string) {
	t.Helper()
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { metaStore.Close() })

	eventLogStore, err := store.NewEventLogStore(metaStore.DB())
	if err != nil {
		t.Fatal(err)
	}

	// Create the vault directory under dataDir/files/
	vaultID := "test-vault"
	vaultDir := filepath.Join(tmpDir, "files", vaultID)
	if err := os.MkdirAll(vaultDir, 0755); err != nil {
		t.Fatal(err)
	}

	// Use a simple no-op broadcast function for testing.
	broadcast := func(vaultID, eventType, path, rev, oldPath, deviceID string) {}

	h := NewRenameHandler(metaStore, eventLogStore, broadcast, storage.NewDiskStorage(tmpDir), tmpDir)
	return h, vaultID
}

func TestRenameHandler_MissingPaths(t *testing.T) {
	h, vaultID := setupRenameHandler(t)

	body, _ := json.Marshal(map[string]interface{}{
		"old_path": "",
		"new_path": "",
	})

	req := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body))
	req.SetPathValue("vault_id", vaultID)
	req.Header.Set("Content-Type", "application/json")

	w := httptest.NewRecorder()
	h.Rename(w, req)

	if w.Code != http.StatusBadRequest {
		t.Errorf("expected 400, got %d", w.Code)
	}
}

func TestRenameHandler_InvalidBody(t *testing.T) {
	h, vaultID := setupRenameHandler(t)

	req := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader([]byte("not json")))
	req.SetPathValue("vault_id", vaultID)
	req.Header.Set("Content-Type", "application/json")

	w := httptest.NewRecorder()
	h.Rename(w, req)

	if w.Code != http.StatusBadRequest {
		t.Errorf("expected 400, got %d", w.Code)
	}
}

func TestRenameHandler_SourceNotFound(t *testing.T) {
	h, vaultID := setupRenameHandler(t)

	body, _ := json.Marshal(map[string]interface{}{
		"old_path":    "nonexistent.md",
		"new_path":    "renamed.md",
		"expected_rev": 0,
	})

	req := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body))
	req.SetPathValue("vault_id", vaultID)
	req.Header.Set("Content-Type", "application/json")

	w := httptest.NewRecorder()
	h.Rename(w, req)

	if w.Code != http.StatusNotFound {
		t.Errorf("expected 404, got %d: %s", w.Code, w.Body.String())
	}
}

func TestRenameHandler_Success(t *testing.T) {
	h, vaultID := setupRenameHandler(t)

	// First create a file via metadata store so rename has a source.
	metaStore := h.store
	meta, err := metaStore.Upsert(vaultID, "old.md", "hash123", 10, 1000, 0)
	if err != nil {
		t.Fatal(err)
	}

	// Create the physical file on disk.
	oldFilePath := filepath.Join(h.dataDir, "files", vaultID, "old.md")
	os.MkdirAll(filepath.Dir(oldFilePath), 0755)
	if err := os.WriteFile(oldFilePath, []byte("content"), 0644); err != nil {
		t.Fatal(err)
	}

	body, _ := json.Marshal(map[string]interface{}{
		"old_path":     "old.md",
		"new_path":     "new.md",
		"expected_rev": meta.RevCounter,
	})

	req := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body))
	req.SetPathValue("vault_id", vaultID)
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("X-Device-ID", "test-device")

	w := httptest.NewRecorder()
	h.Rename(w, req)

	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w.Code, w.Body.String())
	}

	var resp map[string]interface{}
	if err := json.NewDecoder(w.Body).Decode(&resp); err != nil {
		t.Fatal(err)
	}
	if resp["path"] != "new.md" {
		t.Errorf("expected path new.md, got %v", resp["path"])
	}
	if resp["old_path"] != "old.md" {
		t.Errorf("expected old_path old.md, got %v", resp["old_path"])
	}

	// Verify the physical file was renamed.
	newFilePath := filepath.Join(h.dataDir, "files", vaultID, "new.md")
	if _, err := os.Stat(newFilePath); os.IsNotExist(err) {
		t.Error("expected new file to exist on disk")
	}
	if _, err := os.Stat(oldFilePath); err == nil {
		t.Error("expected old file to be removed from disk")
	}
}

func TestRenameHandler_OCCConflict(t *testing.T) {
	h, vaultID := setupRenameHandler(t)

	// Create a file with rev_counter=1.
	metaStore := h.store
	_, err := metaStore.Upsert(vaultID, "conflict.md", "hash1", 10, 1000, 0)
	if err != nil {
		t.Fatal(err)
	}

	// Try to rename with wrong expected_rev (0 instead of 1).
	body, _ := json.Marshal(map[string]interface{}{
		"old_path":     "conflict.md",
		"new_path":     "renamed.md",
		"expected_rev": 0,
	})

	req := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body))
	req.SetPathValue("vault_id", vaultID)
	req.Header.Set("Content-Type", "application/json")

	w := httptest.NewRecorder()
	h.Rename(w, req)

	if w.Code != http.StatusConflict {
		t.Errorf("expected 409, got %d: %s", w.Code, w.Body.String())
	}
}

func TestRenameHandler_PathTraversal(t *testing.T) {
	h, vaultID := setupRenameHandler(t)

	body, _ := json.Marshal(map[string]interface{}{
		"old_path":     "test.md",
		"new_path":     "../../etc/passwd",
		"expected_rev": 0,
	})

	req := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body))
	req.SetPathValue("vault_id", vaultID)
	req.Header.Set("Content-Type", "application/json")

	w := httptest.NewRecorder()
	h.Rename(w, req)

	if w.Code != http.StatusBadRequest {
		t.Errorf("expected 400 for path traversal, got %d", w.Code)
	}
}

func TestRenameHandler_TargetAlreadyExists(t *testing.T) {
	h, vaultID := setupRenameHandler(t)

	metaStore := h.store
	// Create two files.
	_, err := metaStore.Upsert(vaultID, "source.md", "hash1", 10, 1000, 0)
	if err != nil {
		t.Fatal(err)
	}
	_, err = metaStore.Upsert(vaultID, "target.md", "hash2", 20, 2000, 0)
	if err != nil {
		t.Fatal(err)
	}

	body, _ := json.Marshal(map[string]interface{}{
		"old_path":     "source.md",
		"new_path":     "target.md",
		"expected_rev": 1,
	})

	req := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body))
	req.SetPathValue("vault_id", vaultID)
	req.Header.Set("Content-Type", "application/json")

	w := httptest.NewRecorder()
	h.Rename(w, req)

	if w.Code != http.StatusConflict {
		t.Errorf("expected 409 for existing target, got %d: %s", w.Code, w.Body.String())
	}
}
