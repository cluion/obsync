package handler

import (
	"database/sql"
	"encoding/json"
	"net/http"
	"syscall"
)

type HealthHandler struct {
	db      *sql.DB
	dataDir string
}

func NewHealthHandler(db *sql.DB, dataDir string) *HealthHandler {
	return &HealthHandler{db: db, dataDir: dataDir}
}

func (h *HealthHandler) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	status := "ok"
	details := make(map[string]string)

	// Check database
	if err := h.db.Ping(); err != nil {
		status = "unhealthy"
		details["database"] = "error: " + err.Error()
	} else {
		details["database"] = "ok"
	}

	// Check disk space
	var stat syscall.Statfs_t
	if err := syscall.Statfs(h.dataDir, &stat); err == nil {
		freeBytes := stat.Bavail * uint64(stat.Bsize)
		if freeBytes < 1<<30 { // < 1GB
			status = "degraded"
			details["disk"] = "low"
		} else {
			details["disk"] = "ok"
		}
	}

	code := 200
	if status == "unhealthy" {
		code = 503
	}

	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	json.NewEncoder(w).Encode(map[string]interface{}{
		"status":  status,
		"details": details,
	})
}
