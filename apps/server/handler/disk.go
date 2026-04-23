package handler

import (
	"encoding/json"
	"net/http"

	"github.com/obsync/server/store"
)

type DiskHandler struct {
	monitor *store.DiskMonitor
}

func NewDiskHandler(m *store.DiskMonitor) *DiskHandler {
	return &DiskHandler{monitor: m}
}

func (h *DiskHandler) Status(w http.ResponseWriter, r *http.Request) {
	status := h.monitor.Status()
	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(status)
}
