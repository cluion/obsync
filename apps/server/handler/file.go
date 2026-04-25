package handler

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"path/filepath"
	"strconv"
	"strings"

	"github.com/obsync/server/storage"
	"github.com/obsync/server/store"
	"github.com/obsync/server/util"
)

type FileHandler struct {
	store   *store.MetadataStore
	storage storage.FileStorage
	disk    *store.DiskMonitor
	dataDir string
}

func NewFileHandler(s *store.MetadataStore, fs storage.FileStorage, dataDir string, disk *store.DiskMonitor) *FileHandler {
	return &FileHandler{store: s, storage: fs, dataDir: dataDir, disk: disk}
}

func (h *FileHandler) Upload(w http.ResponseWriter, r *http.Request) {
	if h.disk != nil && h.disk.IsLow() {
		http.Error(w, "insufficient storage", http.StatusInsufficientStorage)
		return
	}

	vaultID := r.PathValue("vault_id")
	relPath := r.PathValue("path")

	cleanPath, err := util.SanitizePath(relPath, filepath.Join(h.dataDir, "files", vaultID))
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}

	expectedRevStr := r.Header.Get("X-Expected-Rev-Counter")
	expectedRev, _ := strconv.Atoi(expectedRevStr)

	body, err := io.ReadAll(r.Body)
	if err != nil {
		http.Error(w, "failed to read body", http.StatusInternalServerError)
		return
	}

	declaredHash := r.Header.Get("X-File-Hash")
	hash := sha256.Sum256(body)
	actualHash := hex.EncodeToString(hash[:])

	if declaredHash != "" && actualHash != declaredHash {
		http.Error(w, "hash mismatch", http.StatusUnprocessableEntity)
		return
	}

	fileSize := int64(len(body))
	mtimeStr := r.Header.Get("X-File-Mtime")
	var mtime int64
	if mtimeStr != "" {
		mtime, _ = strconv.ParseInt(mtimeStr, 10, 64)
	}

	meta, err := h.store.Upsert(vaultID, cleanPath, actualHash, fileSize, mtime, expectedRev)
	if err != nil {
		if meta != nil {
			w.Header().Set("X-Current-Rev-Counter", strconv.Itoa(meta.RevCounter))
			http.Error(w, err.Error(), http.StatusConflict)
			return
		}
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}

	if err := h.storage.Write(vaultID, cleanPath, body); err != nil {
		slog.Error("failed to write file", "path", cleanPath, "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	status := http.StatusOK
	if meta.RevCounter == 1 {
		status = http.StatusCreated
	}

	w.Header().Set("X-Rev-Counter", strconv.Itoa(meta.RevCounter))
	shortHash := actualHash
	if len(shortHash) > 6 {
		shortHash = shortHash[:6]
	}
	w.Header().Set("X-Rev", fmt.Sprintf("v%d_%s", meta.RevCounter, shortHash))
	w.Header().Set("X-File-Hash", actualHash)
	w.WriteHeader(status)
}

func (h *FileHandler) Download(w http.ResponseWriter, r *http.Request) {
	vaultID := r.PathValue("vault_id")
	relPath := r.PathValue("path")

	cleanPath, err := util.SanitizePath(relPath, filepath.Join(h.dataDir, "files", vaultID))
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}

	meta, err := h.store.Get(vaultID, cleanPath)
	if err != nil {
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}
	if meta == nil || meta.Deleted {
		http.Error(w, "file not found", http.StatusNotFound)
		return
	}

	data, err := h.storage.Read(vaultID, cleanPath)
	if err != nil {
		slog.Error("failed to read file", "path", cleanPath, "error", err)
		http.Error(w, "file not found", http.StatusNotFound)
		return
	}

	w.Header().Set("X-Rev-Counter", strconv.Itoa(meta.RevCounter))
	shortHash := meta.Hash
	if len(shortHash) > 6 {
		shortHash = shortHash[:6]
	}
	w.Header().Set("X-Rev", fmt.Sprintf("v%d_%s", meta.RevCounter, shortHash))
	w.Header().Set("X-File-Hash", meta.Hash)
	w.Header().Set("X-File-Size", strconv.FormatInt(meta.Size, 10))
	w.Header().Set("X-File-Mtime", strconv.FormatInt(meta.Mtime, 10))
	w.Header().Set("Content-Type", "application/octet-stream")
	w.Write(data)
}

func (h *FileHandler) ListMetadata(w http.ResponseWriter, r *http.Request) {
	vaultID := r.PathValue("vault_id")

	cursorStr := r.URL.Query().Get("cursor")
	var cursor int64
	if cursorStr != "" {
		cursor, _ = strconv.ParseInt(cursorStr, 10, 64)
	}

	limitStr := r.URL.Query().Get("limit")
	var limit int
	if limitStr != "" {
		limit, _ = strconv.Atoi(limitStr)
	}

	result, err := h.store.List(vaultID, cursor, limit)
	if err != nil {
		slog.Error("failed to list metadata", "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	w.Header().Set("Content-Type", "application/json")

	type metaEntry struct {
		Path       string `json:"path"`
		RevCounter int    `json:"rev_counter"`
		Hash       string `json:"hash"`
		Size       int64  `json:"size"`
		Mtime      int64  `json:"mtime"`
	}

	entries := make([]metaEntry, 0, len(result.Entries))
	for _, e := range result.Entries {
		entries = append(entries, metaEntry{
			Path:       e.Path,
			RevCounter: e.RevCounter,
			Hash:       e.Hash,
			Size:       e.Size,
			Mtime:      e.Mtime,
		})
	}

	resp := struct {
		Entries    []metaEntry `json:"entries"`
		NextCursor int64       `json:"next_cursor,omitempty"`
		HasMore    bool        `json:"has_more"`
	}{
		Entries:    entries,
		NextCursor: result.NextCursor,
		HasMore:    result.HasMore,
	}

	json.NewEncoder(w).Encode(resp)
}

func (h *FileHandler) Delete(w http.ResponseWriter, r *http.Request) {
	vaultID := r.PathValue("vault_id")
	relPath := r.PathValue("path")

	cleanPath, err := util.SanitizePath(relPath, filepath.Join(h.dataDir, "files", vaultID))
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}

	expectedRevStr := r.Header.Get("X-Expected-Rev-Counter")
	expectedRev, _ := strconv.Atoi(expectedRevStr)

	meta, err := h.store.SoftDelete(vaultID, cleanPath, expectedRev)
	if err != nil {
		if strings.Contains(err.Error(), "OCC conflict") {
			w.Header().Set("X-Current-Rev-Counter", strconv.Itoa(meta.RevCounter))
			http.Error(w, err.Error(), http.StatusConflict)
			return
		}
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	if meta == nil {
		http.Error(w, "file not found", http.StatusNotFound)
		return
	}

	_ = h.storage.Delete(vaultID, cleanPath)

	w.WriteHeader(http.StatusNoContent)
}
