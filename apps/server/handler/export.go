package handler

import (
	"encoding/json"
	"fmt"
	"net/http"

	"github.com/obsync/server/store"
)

type ExportHandler struct {
	store *store.MetadataStore
}

func NewExportHandler(s *store.MetadataStore) *ExportHandler {
	return &ExportHandler{store: s}
}

func (h *ExportHandler) ExportMetadata(w http.ResponseWriter, r *http.Request) {
	vaultID := r.PathValue("vault_id")
	if vaultID == "" {
		vaultID = r.URL.Query().Get("vault_id")
	}

	var allEntries []map[string]interface{}
	cursor := int64(0)

	for {
		result, err := h.store.List(vaultID, cursor, 1000)
		if err != nil {
			http.Error(w, "export failed", http.StatusInternalServerError)
			return
		}

		for _, e := range result.Entries {
			allEntries = append(allEntries, map[string]interface{}{
				"path":        e.Path,
				"rev_counter": e.RevCounter,
				"hash":        e.Hash,
				"size":        e.Size,
				"mtime":       e.Mtime,
				"deleted":     e.Deleted,
				"updated_at":  e.UpdatedAt,
			})
		}

		if !result.HasMore {
			break
		}
		cursor = result.NextCursor
	}

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(map[string]interface{}{
		"vault_id": vaultID,
		"entries":  allEntries,
		"count":    len(allEntries),
	})
}

type importEntry struct {
	Path       string `json:"path"`
	RevCounter int    `json:"rev_counter"`
	Hash       string `json:"hash"`
	Size       int64  `json:"size"`
	Mtime      int64  `json:"mtime"`
}

func (h *ExportHandler) ImportMetadata(w http.ResponseWriter, r *http.Request) {
	vaultID := r.PathValue("vault_id")
	if vaultID == "" {
		vaultID = r.URL.Query().Get("vault_id")
	}

	var req struct {
		Entries []importEntry `json:"entries"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		http.Error(w, "invalid request body", http.StatusBadRequest)
		return
	}

	imported := 0
	skipped := 0
	var errors []string

	for _, entry := range req.Entries {
		existing, err := h.store.Get(vaultID, entry.Path)
		if err != nil {
			errors = append(errors, fmt.Sprintf("%s: get error: %v", entry.Path, err))
			continue
		}
		if existing != nil && existing.RevCounter >= entry.RevCounter {
			skipped++
			continue
		}

		_, err = h.store.Upsert(vaultID, entry.Path, entry.Hash, entry.Size, entry.Mtime, 0)
		if err != nil {
			skipped++
			errors = append(errors, fmt.Sprintf("%s: %v", entry.Path, err))
			continue
		}
		imported++
	}

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(map[string]interface{}{
		"imported": imported,
		"skipped":  skipped,
		"errors":   errors,
	})
}
