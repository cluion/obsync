package handler

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"log/slog"
	"net/http"
	"time"

	"github.com/golang-jwt/jwt/v5"
	"github.com/obsync/server/middleware"
	"github.com/obsync/server/store"
)

type AuthHandler struct {
	authStore       *store.AuthStore
	jwtSecret       string
	accessTokenTTL  time.Duration
	refreshTokenTTL time.Duration
}

func NewAuthHandler(authStore *store.AuthStore, jwtSecret string) *AuthHandler {
	return &AuthHandler{
		authStore:       authStore,
		jwtSecret:       jwtSecret,
		accessTokenTTL:  1 * time.Hour,
		refreshTokenTTL: 30 * 24 * time.Hour,
	}
}

type LoginRequest struct {
	Username  string `json:"username"`
	Password  string `json:"password"`
	DeviceID  string `json:"device_id"`
	DeviceName string `json:"device_name"`
}

type TokenResponse struct {
	AccessToken  string `json:"access_token"`
	RefreshToken string `json:"refresh_token"`
	ExpiresIn    int64  `json:"expires_in"`
}

func (h *AuthHandler) Login(w http.ResponseWriter, r *http.Request) {
	var req LoginRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		http.Error(w, "invalid request body", http.StatusBadRequest)
		return
	}

	if req.Username == "" || req.Password == "" {
		http.Error(w, "username and password required", http.StatusBadRequest)
		return
	}

	if req.DeviceID == "" {
		http.Error(w, "device_id required", http.StatusBadRequest)
		return
	}

	user, err := h.authStore.VerifyPassword(req.Username, req.Password)
	if err != nil || user == nil {
		http.Error(w, "invalid credentials", http.StatusUnauthorized)
		return
	}

	device, err := h.authStore.GetDeviceByID(req.DeviceID)
	if err != nil {
		slog.Error("failed to check device", "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	if device != nil && device.Revoked {
		http.Error(w, "device has been revoked", http.StatusForbidden)
		return
	}

	if err := h.authStore.UpsertDevice(req.DeviceID, user.ID, req.DeviceName); err != nil {
		slog.Error("failed to upsert device", "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	accessToken, err := h.generateAccessToken(user.ID, req.DeviceID)
	if err != nil {
		slog.Error("failed to generate access token", "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	refreshToken, err := generateRandomToken()
	if err != nil {
		slog.Error("failed to generate refresh token", "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	if err := h.authStore.StoreRefreshToken(refreshToken, req.DeviceID, int64(h.refreshTokenTTL.Seconds())); err != nil {
		slog.Error("failed to store refresh token", "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	resp := TokenResponse{
		AccessToken:  accessToken,
		RefreshToken: refreshToken,
		ExpiresIn:    int64(h.accessTokenTTL.Seconds()),
	}

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(resp)
}

type RefreshRequest struct {
	RefreshToken string `json:"refresh_token"`
	DeviceID     string `json:"device_id"`
}

func (h *AuthHandler) Refresh(w http.ResponseWriter, r *http.Request) {
	var req RefreshRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		http.Error(w, "invalid request body", http.StatusBadRequest)
		return
	}

	if req.RefreshToken == "" || req.DeviceID == "" {
		http.Error(w, "refresh_token and device_id required", http.StatusBadRequest)
		return
	}

	reused, err := h.authStore.IsRefreshTokenReused(req.RefreshToken)
	if err != nil {
		slog.Error("failed to check refresh token", "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	if reused {
		slog.Warn("refresh token reuse detected, invalidating device tokens", "device_id", req.DeviceID)
		h.authStore.InvalidateDeviceTokens(req.DeviceID)
		http.Error(w, "refresh token reuse detected, please re-login", http.StatusUnauthorized)
		return
	}

	device, err := h.authStore.GetDeviceByID(req.DeviceID)
	if err != nil || device == nil {
		http.Error(w, "device not found", http.StatusUnauthorized)
		return
	}
	if device.Revoked {
		http.Error(w, "device has been revoked", http.StatusForbidden)
		return
	}

	newRefreshToken, err := generateRandomToken()
	if err != nil {
		slog.Error("failed to generate new refresh token", "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	if err := h.authStore.RotateRefreshToken(req.RefreshToken, newRefreshToken, req.DeviceID, int64(h.refreshTokenTTL.Seconds())); err != nil {
		http.Error(w, err.Error(), http.StatusUnauthorized)
		return
	}

	accessToken, err := h.generateAccessToken(device.UserID, req.DeviceID)
	if err != nil {
		slog.Error("failed to generate access token", "error", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}

	resp := TokenResponse{
		AccessToken:  accessToken,
		RefreshToken: newRefreshToken,
		ExpiresIn:    int64(h.accessTokenTTL.Seconds()),
	}

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(resp)
}

func (h *AuthHandler) generateAccessToken(userID, deviceID string) (string, error) {
	now := time.Now()
	claims := &middleware.Claims{
		RegisteredClaims: jwt.RegisteredClaims{
			Subject:   userID,
			IssuedAt:  jwt.NewNumericDate(now),
			ExpiresAt: jwt.NewNumericDate(now.Add(h.accessTokenTTL)),
		},
		DeviceID: deviceID,
	}

	token := jwt.NewWithClaims(jwt.SigningMethodHS256, claims)
	return token.SignedString([]byte(h.jwtSecret))
}

func generateRandomToken() (string, error) {
	b := make([]byte, 32)
	if _, err := rand.Read(b); err != nil {
		return "", fmt.Errorf("failed to generate random token: %w", err)
	}
	return hex.EncodeToString(b), nil
}
