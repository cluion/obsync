package handler

import (
	"encoding/json"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/obsync/server/broadcaster"
	"github.com/obsync/server/store"
	"github.com/obsync/server/util"
)

type RenameHandler struct {
	store     *store.MetadataStore
	eventLog  *store.EventLogStore
	broadcast func(vaultID, eventType, path, rev, oldPath, deviceID string)
	dataDir   string
}

func NewRenameHandler(s *store.MetadataStore, el *store.EventLogStore, broadcast func(vaultID, eventType, path, rev, oldPath, deviceID string), dataDir string) *RenameHandler {
	return &RenameHandler{store: s, eventLog: el, broadcast: broadcast, dataDir: dataDir}
}

type RenameRequest struct {
	OldPath     string `json:"old_path"`
	NewPath     string `json:"new_path"`
	ExpectedRev int    `json:"expected_rev"`
}

func (h *RenameHandler) Rename(w http.ResponseWriter, r *http.Request) {
	vaultID := r.PathValue("vault_id")
	deviceID := r.Header.Get("X-Device-ID")
	if deviceID == "" {
		deviceID = "unknown"
	}

	var req RenameRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		http.Error(w, "invalid request body", http.StatusBadRequest)
		return
	}

	if req.OldPath == "" || req.NewPath == "" {
		http.Error(w, "old_path and new_path are required", http.StatusBadRequest)
		return
	}

	vaultDir := filepath.Join(h.dataDir, "files", vaultID)

	oldClean, err := util.SanitizePath(req.OldPath, vaultDir)
	if err != nil {
		http.Error(w, "invalid old_path: "+err.Error(), http.StatusBadRequest)
		return
	}
	newClean, err := util.SanitizePath(req.NewPath, vaultDir)
	if err != nil {
		http.Error(w, "invalid new_path: "+err.Error(), http.StatusBadRequest)
		return
	}

	// Check if it's a directory rename
	oldFullPath := filepath.Join(vaultDir, oldClean)
	isDir := false
	if info, err := os.Stat(oldFullPath); err == nil && info.IsDir() {
		isDir = true
	}

	if isDir {
		h.renameDir(w, r, vaultID, vaultDir, oldFullPath, oldClean, newClean, deviceID)
		return
	}

	h.renameFile(w, r, vaultID, vaultDir, oldFullPath, oldClean, newClean, req.ExpectedRev, deviceID)
}

func (h *RenameHandler) renameDir(w http.ResponseWriter, _ *http.Request, vaultID, vaultDir, oldFullPath, oldClean, newClean, deviceID string) {
	count, err := h.store.RenameDir(vaultID, oldClean, newClean)
	if err != nil {
		if strings.Contains(err.Error(), "exceeds 5000") {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}

	// Rename physical directory
	newFullPath := filepath.Join(vaultDir, newClean)
	os.MkdirAll(filepath.Dir(newFullPath), 0755)
	os.Rename(oldFullPath, newFullPath)

	// Log and broadcast rename event
	now := time.Now().Unix()
	seq, err := h.eventLog.Insert(nil, vaultID, "rename", newClean, "", oldClean, deviceID, now)
	if err != nil {
		slog.Error("failed to log rename event", "error", err)
	}
	h.broadcast(vaultID, "rename", newClean, "", oldClean, deviceID)

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(map[string]interface{}{
		"renamed":  count,
		"old_path": oldClean,
		"new_path": newClean,
		"seq":      seq,
	})
}

func (h *RenameHandler) renameFile(w http.ResponseWriter, _ *http.Request, vaultID, vaultDir, oldFullPath, oldClean, newClean string, expectedRev int, deviceID string) {
	meta, err := h.store.Rename(vaultID, oldClean, newClean, expectedRev)
	if err != nil {
		if strings.Contains(err.Error(), "OCC conflict") {
			if meta != nil {
				w.Header().Set("X-Current-Rev-Counter", strconv.Itoa(meta.RevCounter))
			}
			http.Error(w, err.Error(), http.StatusConflict)
			return
		}
		if strings.Contains(err.Error(), "not found") {
			http.Error(w, err.Error(), http.StatusNotFound)
			return
		}
		if strings.Contains(err.Error(), "already exists") {
			http.Error(w, err.Error(), http.StatusConflict)
			return
		}
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}

	// Rename physical file
	newFilePath := filepath.Join(vaultDir, newClean)
	os.MkdirAll(filepath.Dir(newFilePath), 0755)
	os.Rename(oldFullPath, newFilePath)

	shortHash := meta.Hash
	if len(shortHash) > 6 {
		shortHash = shortHash[:6]
	}
	rev := fmt.Sprintf("v%d_%s", meta.RevCounter, shortHash)

	// Log and broadcast rename event
	now := time.Now().Unix()
	seq, err := h.eventLog.Insert(nil, vaultID, "rename", newClean, rev, oldClean, deviceID, now)
	if err != nil {
		slog.Error("failed to log rename event", "error", err)
	}
	h.broadcast(vaultID, "rename", newClean, rev, oldClean, deviceID)

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(map[string]interface{}{
		"path":        newClean,
		"old_path":    oldClean,
		"rev_counter": meta.RevCounter,
		"rev":         rev,
		"seq":         seq,
	})
}

// NewRenameHandlerWithBroadcast creates a RenameHandler wired to the broadcast Manager.
func NewRenameHandlerWithBroadcast(s *store.MetadataStore, el *store.EventLogStore, mgr *broadcaster.Manager, dataDir string) *RenameHandler {
	broadcastFn := func(vaultID, eventType, path, rev, oldPath, deviceID string) {
		mgr.GetOrCreate(vaultID).Publish(eventType, path, rev, oldPath, deviceID)
	}
	return NewRenameHandler(s, el, broadcastFn, dataDir)
}
