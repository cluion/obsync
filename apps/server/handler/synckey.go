package handler

import (
	"encoding/json"
	"fmt"
	"net/http"
	"strings"
	"time"

	"github.com/obsync/server/middleware"
	"github.com/obsync/server/store"
)

type SyncKeyHandler struct {
	syncKeyStore *store.SyncKeyStore
	authStore    *store.AuthStore
	jwtSecret    string
}

func NewSyncKeyHandler(syncKeyStore *store.SyncKeyStore, authStore *store.AuthStore, jwtSecret string) *SyncKeyHandler {
	return &SyncKeyHandler{
		syncKeyStore: syncKeyStore,
		authStore:    authStore,
		jwtSecret:    jwtSecret,
	}
}

type GenerateKeyRequest struct {
	TTLSeconds int64 `json:"ttl_seconds"`
	MaxUses    int   `json:"max_uses"`
}

func (h *SyncKeyHandler) Generate(w http.ResponseWriter, r *http.Request) {
	userID := middleware.GetUserID(r)
	if userID == "" {
		http.Error(w, "unauthorized", http.StatusUnauthorized)
		return
	}

	var req GenerateKeyRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		req = GenerateKeyRequest{TTLSeconds: 86400, MaxUses: 1}
	}
	if req.TTLSeconds <= 0 {
		req.TTLSeconds = 86400
	}
	if req.MaxUses <= 0 {
		req.MaxUses = 1
	}

	keyID, plainKey, err := h.syncKeyStore.Generate(userID, req.TTLSeconds, req.MaxUses)
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}

	segmented := segmentKey(plainKey)
	expiresAt := time.Now().Unix() + req.TTLSeconds

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(map[string]interface{}{
		"key_id":      keyID,
		"key":         plainKey,
		"display":     segmented,
		"expires_at":  expiresAt,
		"ttl_seconds": req.TTLSeconds,
		"max_uses":    req.MaxUses,
		"hint":        "Copy this key to pair a new device. This key will not be shown again.",
	})
}

func (h *SyncKeyHandler) List(w http.ResponseWriter, r *http.Request) {
	userID := middleware.GetUserID(r)
	if userID == "" {
		http.Error(w, "unauthorized", http.StatusUnauthorized)
		return
	}

	keys, err := h.syncKeyStore.ListByUser(userID)
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}

	data, err := h.syncKeyStore.MarshalJSONKeys(keys)
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}

	w.Header().Set("Content-Type", "application/json")
	w.Write(data)
}

type RevokeKeyRequest struct {
	KeyID string `json:"key_id"`
}

func (h *SyncKeyHandler) Revoke(w http.ResponseWriter, r *http.Request) {
	userID := middleware.GetUserID(r)
	if userID == "" {
		http.Error(w, "unauthorized", http.StatusUnauthorized)
		return
	}

	var req RevokeKeyRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil || req.KeyID == "" {
		http.Error(w, "key_id is required", http.StatusBadRequest)
		return
	}

	if err := h.syncKeyStore.Revoke(req.KeyID, userID); err != nil {
		if strings.Contains(err.Error(), "not found") {
			http.Error(w, err.Error(), http.StatusNotFound)
			return
		}
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(map[string]interface{}{
		"revoked": true,
		"key_id":  req.KeyID,
	})
}

type PairRequest struct {
	SyncKey    string `json:"sync_key"`
	DeviceID   string `json:"device_id"`
	DeviceName string `json:"device_name"`
}

func (h *SyncKeyHandler) Pair(w http.ResponseWriter, r *http.Request) {
	var req PairRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		http.Error(w, "invalid request body", http.StatusBadRequest)
		return
	}

	if req.SyncKey == "" {
		http.Error(w, "sync_key is required", http.StatusBadRequest)
		return
	}
	if !strings.HasPrefix(req.SyncKey, "osk_") {
		http.Error(w, "invalid sync key format: key must start with 'osk_'", http.StatusBadRequest)
		return
	}
	if req.DeviceID == "" {
		http.Error(w, "device_id is required", http.StatusBadRequest)
		return
	}

	syncKey, err := h.syncKeyStore.ValidateAndConsume(req.SyncKey)
	if err != nil {
		switch {
		case strings.Contains(err.Error(), "expired"):
			http.Error(w, fmt.Sprintf("sync key has expired. Generate a new key with 'obsync key generate'"), http.StatusGone)
		case strings.Contains(err.Error(), "revoked"):
			http.Error(w, "sync key has been revoked", http.StatusForbidden)
		case strings.Contains(err.Error(), "already been used"):
			http.Error(w, "sync key has already been used. Generate a new key with 'obsync key generate'", http.StatusGone)
		case strings.Contains(err.Error(), "invalid"):
			http.Error(w, "invalid sync key", http.StatusUnauthorized)
		default:
			http.Error(w, err.Error(), http.StatusInternalServerError)
		}
		return
	}

	if err := h.authStore.UpsertDevice(req.DeviceID, syncKey.UserID, req.DeviceName); err != nil {
		http.Error(w, "failed to register device", http.StatusInternalServerError)
		return
	}

	accessToken, err := generateJWTToken(syncKey.UserID, req.DeviceID, h.jwtSecret, 1*time.Hour)
	if err != nil {
		http.Error(w, "failed to generate token", http.StatusInternalServerError)
		return
	}

	refreshToken, err := generateRandomToken()
	if err != nil {
		http.Error(w, "failed to generate refresh token", http.StatusInternalServerError)
		return
	}

	if err := h.authStore.StoreRefreshToken(refreshToken, req.DeviceID, 30*24*3600); err != nil {
		http.Error(w, "failed to store refresh token", http.StatusInternalServerError)
		return
	}

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(map[string]interface{}{
		"access_token":  accessToken,
		"refresh_token": refreshToken,
		"expires_in":    3600,
		"device_id":     req.DeviceID,
		"user_id":       syncKey.UserID,
	})
}

func segmentKey(key string) string {
	if !strings.HasPrefix(key, "osk_") {
		return key
	}
	body := strings.TrimPrefix(key, "osk_")
	segments := []string{}
	for i := 0; i < len(body); i += 8 {
		end := i + 8
		if end > len(body) {
			end = len(body)
		}
		segments = append(segments, body[i:end])
	}
	return "osk_" + strings.Join(segments, "-")
}

func generateJWTToken(userID, deviceID, secret string, ttl time.Duration) (string, error) {
	return (&AuthHandler{jwtSecret: secret, accessTokenTTL: ttl}).generateAccessToken(userID, deviceID)
}
