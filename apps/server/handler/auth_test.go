package handler

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"

	"github.com/obsync/server/store"
)

const testPassword = "testpassword123"

func setupAuthHandler(t *testing.T) (*AuthHandler, *store.AuthStore) {
	t.Helper()
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := store.NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { metaStore.Close() })
	if err := store.RunMigrations(metaStore.DB()); err != nil {
		t.Fatal(err)
	}
	authStore, err := store.NewAuthStore(metaStore.DB())
	if err != nil {
		t.Fatal(err)
	}
	return NewAuthHandler(authStore, "test-secret"), authStore
}

// createUser creates a real user row and returns its ID.
func createUser(t *testing.T, authStore *store.AuthStore, username string) string {
	t.Helper()
	u, err := authStore.CreateUser(username, testPassword)
	if err != nil {
		t.Fatal(err)
	}
	return u.ID
}

// login issues a POST /api/auth/login and returns the recorder.
func login(h *AuthHandler, username, password, deviceID string) *httptest.ResponseRecorder {
	body := `{"username":"` + username + `","password":"` + password + `","device_id":"` + deviceID + `"}`
	req := httptest.NewRequest(http.MethodPost, "/api/auth/login", strings.NewReader(body))
	w := httptest.NewRecorder()
	h.Login(w, req)
	return w
}

// refresh issues a POST /api/auth/refresh and returns the recorder.
func refresh(h *AuthHandler, refreshToken, deviceID string) *httptest.ResponseRecorder {
	body := `{"refresh_token":"` + refreshToken + `","device_id":"` + deviceID + `"}`
	req := httptest.NewRequest(http.MethodPost, "/api/auth/refresh", strings.NewReader(body))
	w := httptest.NewRecorder()
	h.Refresh(w, req)
	return w
}

func decodeTokens(t *testing.T, w *httptest.ResponseRecorder) TokenResponse {
	t.Helper()
	var resp TokenResponse
	if err := json.NewDecoder(w.Body).Decode(&resp); err != nil {
		t.Fatalf("failed to decode token response (status %d): %v (body: %s)", w.Code, err, w.Body.String())
	}
	return resp
}

// --- Login ---

func TestAuthHandler_Login_Success(t *testing.T) {
	h, authStore := setupAuthHandler(t)
	createUser(t, authStore, "alice")

	w := login(h, "alice", testPassword, "dev1")
	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w.Code, w.Body.String())
	}
	tok := decodeTokens(t, w)
	if tok.AccessToken == "" {
		t.Error("expected non-empty access_token")
	}
	if tok.RefreshToken == "" {
		t.Error("expected non-empty refresh_token")
	}
	if tok.ExpiresIn != 3600 {
		t.Errorf("expected expires_in 3600, got %d", tok.ExpiresIn)
	}
}

func TestAuthHandler_Login_WrongPassword(t *testing.T) {
	h, authStore := setupAuthHandler(t)
	createUser(t, authStore, "alice")

	w := login(h, "alice", "wrong-password", "dev1")
	if w.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 for wrong password, got %d", w.Code)
	}
}

func TestAuthHandler_Login_MissingDeviceID(t *testing.T) {
	h, _ := setupAuthHandler(t)

	body := `{"username":"alice","password":"` + testPassword + `"}`
	req := httptest.NewRequest(http.MethodPost, "/api/auth/login", strings.NewReader(body))
	w := httptest.NewRecorder()
	h.Login(w, req)

	if w.Code != http.StatusBadRequest {
		t.Fatalf("expected 400 for missing device_id, got %d", w.Code)
	}
}

func TestAuthHandler_Login_RejectedForRevokedDevice(t *testing.T) {
	h, authStore := setupAuthHandler(t)
	uid := createUser(t, authStore, "alice")

	// First login creates the device.
	if w := login(h, "alice", testPassword, "dev1"); w.Code != http.StatusOK {
		t.Fatalf("setup login failed: %d", w.Code)
	}
	if err := authStore.RevokeDevice("dev1", uid); err != nil {
		t.Fatal(err)
	}

	// Re-login on the revoked device must be refused before the device is
	// silently re-activated.
	w := login(h, "alice", testPassword, "dev1")
	if w.Code != http.StatusForbidden {
		t.Fatalf("expected 403 for revoked device, got %d: %s", w.Code, w.Body.String())
	}
}

// --- Refresh ---

func TestAuthHandler_Refresh_Success(t *testing.T) {
	h, authStore := setupAuthHandler(t)
	createUser(t, authStore, "alice")

	tok := decodeTokens(t, login(h, "alice", testPassword, "dev1"))

	w := refresh(h, tok.RefreshToken, "dev1")
	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w.Code, w.Body.String())
	}
	newTok := decodeTokens(t, w)
	if newTok.AccessToken == "" || newTok.RefreshToken == "" {
		t.Error("expected non-empty rotated tokens")
	}
	if newTok.RefreshToken == tok.RefreshToken {
		t.Error("refresh token must rotate on each refresh")
	}

	// The old refresh token is gone — reusing it counts as reuse.
	reused, err := authStore.IsRefreshTokenReused(tok.RefreshToken)
	if err != nil {
		t.Fatal(err)
	}
	if !reused {
		t.Error("old refresh token should be invalid after rotation")
	}
}

// Regression for the reuse-detection path: replaying a rotated refresh token
// must be rejected AND must invalidate every refresh token on that device,
// forcing a full re-login (OWASP refresh-token-rotation contract).
func TestAuthHandler_Refresh_ReuseDetected_InvalidatesDevice(t *testing.T) {
	h, authStore := setupAuthHandler(t)
	createUser(t, authStore, "alice")

	orig := decodeTokens(t, login(h, "alice", testPassword, "dev1"))
	r1 := orig.RefreshToken

	// Legitimate rotation: r1 -> r2.
	w1 := refresh(h, r1, "dev1")
	if w1.Code != http.StatusOK {
		t.Fatalf("first refresh should succeed, got %d: %s", w1.Code, w1.Body.String())
	}
	r2 := decodeTokens(t, w1).RefreshToken

	// Replay r1: must trigger reuse detection and 401.
	w2 := refresh(h, r1, "dev1")
	if w2.Code != http.StatusUnauthorized {
		t.Fatalf("replayed token must be rejected (reuse), got %d: %s", w2.Code, w2.Body.String())
	}

	// Fallout: the device's tokens are invalidated, so even the fresh r2 no
	// longer works. The attacker (and the legitimate user) must re-login.
	w3 := refresh(h, r2, "dev1")
	if w3.Code != http.StatusUnauthorized {
		t.Errorf("after reuse, the rotated token r2 should also be invalid, got %d", w3.Code)
	}
}

func TestAuthHandler_Refresh_MissingFields(t *testing.T) {
	h, _ := setupAuthHandler(t)

	req := httptest.NewRequest(http.MethodPost, "/api/auth/refresh", strings.NewReader(`{}`))
	w := httptest.NewRecorder()
	h.Refresh(w, req)

	if w.Code != http.StatusBadRequest {
		t.Fatalf("expected 400 for missing fields, got %d", w.Code)
	}
}

func TestAuthHandler_Refresh_NonexistentDevice(t *testing.T) {
	h, authStore := setupAuthHandler(t)
	createUser(t, authStore, "alice")

	// A valid token bound to dev1, but we claim a device that doesn't exist.
	tok := decodeTokens(t, login(h, "alice", testPassword, "dev1"))

	w := refresh(h, tok.RefreshToken, "no-such-device")
	if w.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 for unknown device, got %d", w.Code)
	}
}

// A revoked device cannot refresh. (Refresh's device.Revoked branch was
// previously dead code: IsRefreshTokenReused treated any token missing
// from the table as reuse, so RevokeDevice — which clears the device's
// refresh_tokens — sent the request down the reuse path to 401 instead.
// After the reuse-detection fix, an unknown/cleared token is no longer
// "reuse", so this now correctly reaches the device.Revoked branch → 403.)
func TestAuthHandler_Refresh_RejectedForRevokedDevice(t *testing.T) {
	h, authStore := setupAuthHandler(t)
	uid := createUser(t, authStore, "alice")

	tok := decodeTokens(t, login(h, "alice", testPassword, "dev1"))
	if err := authStore.RevokeDevice("dev1", uid); err != nil {
		t.Fatal(err)
	}

	w := refresh(h, tok.RefreshToken, "dev1")
	if w.Code != http.StatusForbidden {
		t.Fatalf("expected 403 for revoked device, got %d: %s", w.Code, w.Body.String())
	}
}

// DoS regression: presenting a bogus refresh token with a victim's
// device_id must NOT invalidate the victim's tokens. Before the
// IsRefreshTokenReused fix, any token missing from the table counted as
// reuse, so an attacker who only knew a device_id could force-log-out
// the victim via InvalidateDeviceTokens. A never-issued token is now
// just invalid (401) and leaves the victim's real refresh token working.
func TestAuthHandler_Refresh_BogusToken_DoesNotInvalidateDevice(t *testing.T) {
	h, authStore := setupAuthHandler(t)
	createUser(t, authStore, "alice")

	victim := decodeTokens(t, login(h, "alice", testPassword, "dev1"))

	// Attacker submits a never-issued token but the victim's device_id.
	w := refresh(h, "totally-bogus-never-issued-token", "dev1")
	if w.Code != http.StatusUnauthorized {
		t.Fatalf("bogus token must be rejected 401, got %d", w.Code)
	}

	// The victim's legitimate refresh token must still work.
	w2 := refresh(h, victim.RefreshToken, "dev1")
	if w2.Code != http.StatusOK {
		t.Fatalf("victim's token must still work after the bogus attempt, got %d: %s", w2.Code, w2.Body.String())
	}
}
