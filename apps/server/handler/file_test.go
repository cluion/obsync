package handler

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"

	"github.com/obsync/server/storage"
	"github.com/obsync/server/store"
)

func setupFileHandler(t *testing.T) (*FileHandler, string) {
	t.Helper()
	dir := t.TempDir()
	dbPath := filepath.Join(dir, "test.db")
	s, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatalf("failed to create store: %v", err)
	}
	t.Cleanup(func() { s.Close() })

	dataDir := filepath.Join(dir, "data")
	os.MkdirAll(dataDir, 0755)

	return NewFileHandler(s, storage.NewDiskStorage(dataDir), dataDir, nil), dataDir
}

func fileHash(content []byte) string {
	h := sha256.Sum256(content)
	return hex.EncodeToString(h[:])
}

func TestFileHandler_UploadNewFile(t *testing.T) {
	h, _ := setupFileHandler(t)

	content := []byte("hello world")
	hash := fileHash(content)

	req := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/notes/test.md", bytes.NewReader(content))
	req.SetPathValue("vault_id", "v1")
	req.SetPathValue("path", "notes/test.md")
	req.Header.Set("X-Expected-Rev-Counter", "0")
	req.Header.Set("X-File-Hash", hash)

	w := httptest.NewRecorder()
	h.Upload(w, req)

	if w.Code != http.StatusCreated {
		t.Fatalf("expected 201, got %d: %s", w.Code, w.Body.String())
	}
	if w.Header().Get("X-Rev-Counter") != "1" {
		t.Errorf("expected X-Rev-Counter 1, got %s", w.Header().Get("X-Rev-Counter"))
	}
}

func TestFileHandler_UploadModifiedFile(t *testing.T) {
	h, _ := setupFileHandler(t)

	content1 := []byte("version 1")
	hash1 := fileHash(content1)

	req := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/notes/test.md", bytes.NewReader(content1))
	req.SetPathValue("vault_id", "v1")
	req.SetPathValue("path", "notes/test.md")
	req.Header.Set("X-Expected-Rev-Counter", "0")
	req.Header.Set("X-File-Hash", hash1)
	w := httptest.NewRecorder()
	h.Upload(w, req)

	content2 := []byte("version 2")
	hash2 := fileHash(content2)

	req2 := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/notes/test.md", bytes.NewReader(content2))
	req2.SetPathValue("vault_id", "v1")
	req2.SetPathValue("path", "notes/test.md")
	req2.Header.Set("X-Expected-Rev-Counter", "1")
	req2.Header.Set("X-File-Hash", hash2)
	w2 := httptest.NewRecorder()
	h.Upload(w2, req2)

	if w2.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w2.Code, w2.Body.String())
	}
	if w2.Header().Get("X-Rev-Counter") != "2" {
		t.Errorf("expected X-Rev-Counter 2, got %s", w2.Header().Get("X-Rev-Counter"))
	}
}

func TestFileHandler_UploadOCCConflict(t *testing.T) {
	h, _ := setupFileHandler(t)

	content := []byte("hello")
	hash := fileHash(content)

	req := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/test.md", bytes.NewReader(content))
	req.SetPathValue("vault_id", "v1")
	req.SetPathValue("path", "test.md")
	req.Header.Set("X-Expected-Rev-Counter", "0")
	req.Header.Set("X-File-Hash", hash)
	w := httptest.NewRecorder()
	h.Upload(w, req)

	content2 := []byte("world")
	hash2 := fileHash(content2)
	req2 := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/test.md", bytes.NewReader(content2))
	req2.SetPathValue("vault_id", "v1")
	req2.SetPathValue("path", "test.md")
	req2.Header.Set("X-Expected-Rev-Counter", "0")
	req2.Header.Set("X-File-Hash", hash2)
	w2 := httptest.NewRecorder()
	h.Upload(w2, req2)

	if w2.Code != http.StatusConflict {
		t.Fatalf("expected 409, got %d", w2.Code)
	}
}

func TestFileHandler_UploadHashMismatch(t *testing.T) {
	h, _ := setupFileHandler(t)

	content := []byte("hello")
	req := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/test.md", bytes.NewReader(content))
	req.SetPathValue("vault_id", "v1")
	req.SetPathValue("path", "test.md")
	req.Header.Set("X-Expected-Rev-Counter", "0")
	req.Header.Set("X-File-Hash", "wrong_hash")
	w := httptest.NewRecorder()
	h.Upload(w, req)

	if w.Code != http.StatusUnprocessableEntity {
		t.Fatalf("expected 422, got %d", w.Code)
	}
}

func TestFileHandler_UploadPathTraversal(t *testing.T) {
	h, _ := setupFileHandler(t)

	content := []byte("hack")
	req := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/../../etc/passwd", bytes.NewReader(content))
	req.SetPathValue("vault_id", "v1")
	req.SetPathValue("path", "../../etc/passwd")
	req.Header.Set("X-Expected-Rev-Counter", "0")
	w := httptest.NewRecorder()
	h.Upload(w, req)

	if w.Code != http.StatusBadRequest {
		t.Fatalf("expected 400, got %d", w.Code)
	}
}

func TestFileHandler_Download(t *testing.T) {
	h, _ := setupFileHandler(t)

	content := []byte("download me")
	hash := fileHash(content)

	req := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/docs/readme.md", bytes.NewReader(content))
	req.SetPathValue("vault_id", "v1")
	req.SetPathValue("path", "docs/readme.md")
	req.Header.Set("X-Expected-Rev-Counter", "0")
	req.Header.Set("X-File-Hash", hash)
	w := httptest.NewRecorder()
	h.Upload(w, req)

	req2 := httptest.NewRequest(http.MethodGet, "/api/vault/v1/files/docs/readme.md", nil)
	req2.SetPathValue("vault_id", "v1")
	req2.SetPathValue("path", "docs/readme.md")
	w2 := httptest.NewRecorder()
	h.Download(w2, req2)

	if w2.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d", w2.Code)
	}
	if w2.Body.String() != "download me" {
		t.Errorf("expected 'download me', got %q", w2.Body.String())
	}
	if w2.Header().Get("X-Rev-Counter") != "1" {
		t.Errorf("expected X-Rev-Counter 1, got %s", w2.Header().Get("X-Rev-Counter"))
	}
	if w2.Header().Get("X-File-Hash") != hash {
		t.Errorf("expected hash %s, got %s", hash, w2.Header().Get("X-File-Hash"))
	}
}

func TestFileHandler_DownloadNotFound(t *testing.T) {
	h, _ := setupFileHandler(t)

	req := httptest.NewRequest(http.MethodGet, "/api/vault/v1/files/missing.md", nil)
	req.SetPathValue("vault_id", "v1")
	req.SetPathValue("path", "missing.md")
	w := httptest.NewRecorder()
	h.Download(w, req)

	if w.Code != http.StatusNotFound {
		t.Fatalf("expected 404, got %d", w.Code)
	}
}

func TestFileHandler_ListMetadata(t *testing.T) {
	h, _ := setupFileHandler(t)

	for i := 0; i < 3; i++ {
		content := []byte(fmt.Sprintf("file %d", i))
		hash := fileHash(content)
		req := httptest.NewRequest(http.MethodPut, fmt.Sprintf("/api/vault/v1/files/f%d.md", i), bytes.NewReader(content))
		req.SetPathValue("vault_id", "v1")
		req.SetPathValue("path", fmt.Sprintf("f%d.md", i))
		req.Header.Set("X-Expected-Rev-Counter", "0")
		req.Header.Set("X-File-Hash", hash)
		w := httptest.NewRecorder()
		h.Upload(w, req)
	}

	req := httptest.NewRequest(http.MethodGet, "/api/vault/v1/metadata", nil)
	req.SetPathValue("vault_id", "v1")
	w := httptest.NewRecorder()
	h.ListMetadata(w, req)

	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d", w.Code)
	}

	var result struct {
		Entries []struct {
			Path       string `json:"path"`
			RevCounter int    `json:"rev_counter"`
		} `json:"entries"`
		HasMore bool `json:"has_more"`
	}
	json.NewDecoder(w.Body).Decode(&result)

	if len(result.Entries) != 3 {
		t.Errorf("expected 3 entries, got %d", len(result.Entries))
	}
	if result.HasMore {
		t.Error("expected has_more=false")
	}
}

func TestFileHandler_UploadNoHash(t *testing.T) {
	h, _ := setupFileHandler(t)

	content := []byte("no hash header")
	req := httptest.NewRequest(http.MethodPut, "/api/vault/v1/files/test.md", bytes.NewReader(content))
	req.SetPathValue("vault_id", "v1")
	req.SetPathValue("path", "test.md")
	req.Header.Set("X-Expected-Rev-Counter", "0")
	w := httptest.NewRecorder()
	h.Upload(w, req)

	if w.Code != http.StatusCreated {
		t.Fatalf("expected 201 (no hash check when header empty), got %d: %s", w.Code, w.Body.String())
	}
}

var _ = io.ReadAll
var _ = filepath.Join
