package handler

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"testing"

	"github.com/obsync/server/store"
)

func TestHealthHandler_Healthy(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer metaStore.Close()

	h := NewHealthHandler(metaStore.DB(), tmpDir)

	req := httptest.NewRequest(http.MethodGet, "/api/health", nil)
	w := httptest.NewRecorder()
	h.ServeHTTP(w, req)

	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w.Code, w.Body.String())
	}

	var resp map[string]interface{}
	if err := json.NewDecoder(w.Body).Decode(&resp); err != nil {
		t.Fatalf("failed to decode response: %v", err)
	}
	if resp["status"] != "ok" {
		t.Errorf("expected status ok, got %v", resp["status"])
	}

	details, ok := resp["details"].(map[string]interface{})
	if !ok {
		t.Fatal("expected details to be a map")
	}
	if details["database"] != "ok" {
		t.Errorf("expected database ok, got %v", details["database"])
	}
	if details["disk"] != "ok" {
		t.Errorf("expected disk ok, got %v", details["disk"])
	}
}

func TestHealthHandler_UnhealthyDB(t *testing.T) {
	tmpDir := t.TempDir()

	// Use a closed DB to trigger an unhealthy state.
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	db := metaStore.DB()
	metaStore.Close() // close it so Ping fails

	h := NewHealthHandler(db, tmpDir)

	req := httptest.NewRequest(http.MethodGet, "/api/health", nil)
	w := httptest.NewRecorder()
	h.ServeHTTP(w, req)

	if w.Code != http.StatusServiceUnavailable {
		t.Errorf("expected 503, got %d", w.Code)
	}

	var resp map[string]interface{}
	if err := json.NewDecoder(w.Body).Decode(&resp); err != nil {
		t.Fatalf("failed to decode response: %v", err)
	}
	if resp["status"] != "unhealthy" {
		t.Errorf("expected status unhealthy, got %v", resp["status"])
	}
}

func TestHealthHandler_InvalidDataDir(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer metaStore.Close()

	// Use a non-existent data dir -- disk check should still not crash.
	h := NewHealthHandler(metaStore.DB(), filepath.Join(tmpDir, "nonexistent"))

	req := httptest.NewRequest(http.MethodGet, "/api/health", nil)
	w := httptest.NewRecorder()
	h.ServeHTTP(w, req)

	// DB is healthy, so overall status is ok even if disk stat fails.
	if w.Code != http.StatusOK {
		t.Logf("Response: %s", w.Body.String())
	}

	var resp map[string]interface{}
	if err := json.NewDecoder(w.Body).Decode(&resp); err != nil {
		t.Fatalf("failed to decode response: %v", err)
	}
	if resp["status"] != "ok" {
		t.Errorf("expected status ok, got %v", resp["status"])
	}
}

func TestHealthHandler_ContentType(t *testing.T) {
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer metaStore.Close()

	h := NewHealthHandler(metaStore.DB(), tmpDir)

	req := httptest.NewRequest(http.MethodGet, "/api/health", nil)
	w := httptest.NewRecorder()
	h.ServeHTTP(w, req)

	ct := w.Header().Get("Content-Type")
	if ct != "application/json" {
		t.Errorf("expected application/json, got %s", ct)
	}
}
