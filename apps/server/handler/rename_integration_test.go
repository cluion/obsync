package handler

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"testing"

	"github.com/obsync/server/broadcaster"
	"github.com/obsync/server/storage"
	"github.com/obsync/server/store"
)

func setupRenameIntegration(t *testing.T) (*RenameHandler, *store.MetadataStore, string) {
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
	bm := broadcaster.NewManager(eventLogStore)
	handler := NewRenameHandlerWithBroadcast(metaStore, eventLogStore, bm, storage.NewDiskStorage(tmpDir), tmpDir)
	return handler, metaStore, "vault1"
}

func TestRenameIntegration_CreatesEventLog(t *testing.T) {
	handler, metaStore, vaultID := setupRenameIntegration(t)

	// Create a file entry
	meta, err := metaStore.Upsert(vaultID, "notes/test.md", "hash1", 100, 1000, 0)
	if err != nil {
		t.Fatal(err)
	}

	body, _ := json.Marshal(map[string]interface{}{
		"old_path":     "notes/test.md",
		"new_path":     "notes/renamed.md",
		"expected_rev": meta.RevCounter,
	})
	req := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body))
	req.SetPathValue("vault_id", vaultID)
	w := httptest.NewRecorder()
	handler.Rename(w, req)

	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w.Code, w.Body.String())
	}

	// Verify event log was created
	events, err := metaStore.DB().Query("SELECT event_type, path FROM event_log WHERE vault_id = ?", vaultID)
	if err != nil {
		t.Fatal(err)
	}
	defer events.Close()
	count := 0
	for events.Next() {
		count++
		var eventType, path string
		if err := events.Scan(&eventType, &path); err != nil {
			t.Fatal(err)
		}
		if eventType != "rename" {
			t.Errorf("expected event_type rename, got %s", eventType)
		}
		if path != "notes/renamed.md" {
			t.Errorf("expected path notes/renamed.md, got %s", path)
		}
	}
	if count != 1 {
		t.Errorf("expected 1 event, got %d", count)
	}
}

func TestRenameIntegration_ConcurrentRenames(t *testing.T) {
	handler, metaStore, vaultID := setupRenameIntegration(t)

	// Create two files
	metaA, _ := metaStore.Upsert(vaultID, "a.md", "hash_a", 10, 1000, 0)
	metaB, _ := metaStore.Upsert(vaultID, "b.md", "hash_b", 10, 1000, 0)

	// Rename file a
	body1, _ := json.Marshal(map[string]interface{}{"old_path": "a.md", "new_path": "a_renamed.md", "expected_rev": metaA.RevCounter})
	req1 := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body1))
	req1.SetPathValue("vault_id", vaultID)
	w1 := httptest.NewRecorder()
	handler.Rename(w1, req1)

	// Rename file b
	body2, _ := json.Marshal(map[string]interface{}{"old_path": "b.md", "new_path": "b_renamed.md", "expected_rev": metaB.RevCounter})
	req2 := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body2))
	req2.SetPathValue("vault_id", vaultID)
	w2 := httptest.NewRecorder()
	handler.Rename(w2, req2)

	if w1.Code != http.StatusOK {
		t.Errorf("rename a: expected 200, got %d", w1.Code)
	}
	if w2.Code != http.StatusOK {
		t.Errorf("rename b: expected 200, got %d", w2.Code)
	}

	// Both new paths should exist
	if _, err := metaStore.Get(vaultID, "a_renamed.md"); err != nil {
		t.Error("a_renamed.md not found")
	}
	if _, err := metaStore.Get(vaultID, "b_renamed.md"); err != nil {
		t.Error("b_renamed.md not found")
	}
}

func TestRenameIntegration_ConflictDetection(t *testing.T) {
	handler, metaStore, vaultID := setupRenameIntegration(t)

	meta, _ := metaStore.Upsert(vaultID, "doc.md", "hash1", 10, 1000, 0)

	// First rename succeeds
	body1, _ := json.Marshal(map[string]interface{}{"old_path": "doc.md", "new_path": "doc_v2.md", "expected_rev": meta.RevCounter})
	req1 := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body1))
	req1.SetPathValue("vault_id", vaultID)
	w1 := httptest.NewRecorder()
	handler.Rename(w1, req1)

	// Second rename of same file should fail (old path no longer exists)
	body2, _ := json.Marshal(map[string]interface{}{"old_path": "doc.md", "new_path": "doc_v3.md", "expected_rev": meta.RevCounter})
	req2 := httptest.NewRequest(http.MethodPost, "/api/vault/"+vaultID+"/rename", bytes.NewReader(body2))
	req2.SetPathValue("vault_id", vaultID)
	w2 := httptest.NewRecorder()
	handler.Rename(w2, req2)

	if w2.Code != http.StatusNotFound {
		t.Errorf("expected 404 for stale rename, got %d", w2.Code)
	}
}
