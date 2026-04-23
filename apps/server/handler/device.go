package handler

import (
	"encoding/json"
	"net/http"

	"github.com/obsync/server/middleware"
	"github.com/obsync/server/store"
)

type DeviceHandler struct {
	authStore *store.AuthStore
}

func NewDeviceHandler(authStore *store.AuthStore) *DeviceHandler {
	return &DeviceHandler{authStore: authStore}
}

type RegisterDeviceRequest struct {
	DeviceID   string `json:"device_id"`
	DeviceName string `json:"device_name"`
}

func (h *DeviceHandler) Register(w http.ResponseWriter, r *http.Request) {
	userID := middleware.GetUserID(r)
	if userID == "" {
		http.Error(w, "unauthorized", http.StatusUnauthorized)
		return
	}

	var req RegisterDeviceRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		http.Error(w, "invalid request body", http.StatusBadRequest)
		return
	}

	if req.DeviceID == "" {
		http.Error(w, "device_id required", http.StatusBadRequest)
		return
	}

	if err := h.authStore.UpsertDevice(req.DeviceID, userID, req.DeviceName); err != nil {
		http.Error(w, "failed to register device", http.StatusInternalServerError)
		return
	}

	w.WriteHeader(http.StatusNoContent)
}

func (h *DeviceHandler) List(w http.ResponseWriter, r *http.Request) {
	userID := middleware.GetUserID(r)
	if userID == "" {
		http.Error(w, "unauthorized", http.StatusUnauthorized)
		return
	}

	devices, err := h.authStore.ListDevices(userID)
	if err != nil {
		http.Error(w, "failed to list devices", http.StatusInternalServerError)
		return
	}

	if devices == nil {
		devices = []store.Device{}
	}

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(devices)
}

func (h *DeviceHandler) Revoke(w http.ResponseWriter, r *http.Request) {
	userID := middleware.GetUserID(r)
	deviceID := r.PathValue("id")

	currentDeviceID := middleware.GetDeviceID(r)
	if deviceID == currentDeviceID {
		http.Error(w, "Cannot revoke current device. Use logout instead.", http.StatusBadRequest)
		return
	}

	if err := h.authStore.RevokeDevice(deviceID, userID); err != nil {
		if err.Error() == "device not found" {
			http.Error(w, err.Error(), http.StatusNotFound)
			return
		}
		if err.Error() == "not authorized" {
			http.Error(w, err.Error(), http.StatusForbidden)
			return
		}
		http.Error(w, "failed to revoke device", http.StatusInternalServerError)
		return
	}

	w.WriteHeader(http.StatusOK)
	json.NewEncoder(w).Encode(map[string]string{"status": "revoked"})
}
