package handler

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"

	"github.com/obsync/server/middleware"
	"github.com/obsync/server/store"
)

const testUserPassword = "testpassword123"

type skTestEnv struct {
	h        *SyncKeyHandler
	skStore  *store.SyncKeyStore
	userID   string // a real row in users (FK target)
	attacker string // a second real user, for the spoof regression
}

// setupSyncKeyHandler wires a SyncKeyHandler against a temp SQLite DB with
// migrations applied, mirroring main.go. It also creates real user rows so the
// sync_keys.user_id FK is satisfied.
func setupSyncKeyHandler(t *testing.T) skTestEnv {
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
	syncKeyStore, err := store.NewSyncKeyStore(metaStore.DB())
	if err != nil {
		t.Fatal(err)
	}

	return skTestEnv{
		h:        NewSyncKeyHandler(syncKeyStore, authStore, "test-secret"),
		skStore:  syncKeyStore,
		userID:   createTestUser(t, authStore, "primary"),
		attacker: createTestUser(t, authStore, "attacker"),
	}
}

func createTestUser(t *testing.T, authStore *store.AuthStore, username string) string {
	t.Helper()
	if _, err := authStore.CreateUser(username, testUserPassword); err != nil {
		t.Fatal(err)
	}
	u, err := authStore.VerifyPassword(username, testUserPassword)
	if err != nil || u == nil {
		t.Fatalf("verify %s: %v", username, err)
	}
	return u.ID
}

// withUserID mimics JWTMiddleware writing the userID into the request context.
func withUserID(r *http.Request, userID string) *http.Request {
	ctx := context.WithValue(r.Context(), middleware.UserIDKey, userID)
	return r.WithContext(ctx)
}

// --- Generate ---

func TestSyncKeyHandler_Generate_Unauthorized(t *testing.T) {
	env := setupSyncKeyHandler(t)

	// No userID in context (as if JWT middleware rejected / skipped it).
	req := httptest.NewRequest(http.MethodPost, "/api/sync-keys/generate", nil)
	w := httptest.NewRecorder()
	env.h.Generate(w, req)

	if w.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 without userID, got %d: %s", w.Code, w.Body.String())
	}
}

func TestSyncKeyHandler_Generate_Success(t *testing.T) {
	env := setupSyncKeyHandler(t)

	req := httptest.NewRequest(http.MethodPost, "/api/sync-keys/generate", nil)
	req = withUserID(req, env.userID)
	w := httptest.NewRecorder()
	env.h.Generate(w, req)

	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w.Code, w.Body.String())
	}

	var resp map[string]any
	if err := json.NewDecoder(w.Body).Decode(&resp); err != nil {
		t.Fatalf("failed to decode response: %v", err)
	}
	key, _ := resp["key"].(string)
	if !strings.HasPrefix(key, "osk_") {
		t.Errorf("expected key to start with osk_, got %q", key)
	}
	if _, ok := resp["key_id"].(string); !ok {
		t.Errorf("expected key_id string, got %v", resp["key_id"])
	}
}

// Regression: the handler must trust the userID from the JWT context, never the
// client-controllable X-User-ID header. A spoofed header must not move the
// generated key into the attacker's account.
func TestSyncKeyHandler_Generate_IgnoresSpoofedUserIDHeader(t *testing.T) {
	env := setupSyncKeyHandler(t)

	req := httptest.NewRequest(http.MethodPost, "/api/sync-keys/generate", nil)
	req.Header.Set("X-User-ID", env.attacker) // spoofed, must be ignored
	req = withUserID(req, env.userID)         // authoritative, from JWT
	w := httptest.NewRecorder()
	env.h.Generate(w, req)

	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w.Code, w.Body.String())
	}

	realKeys, err := env.skStore.ListByUser(env.userID)
	if err != nil {
		t.Fatal(err)
	}
	if len(realKeys) != 1 {
		t.Errorf("expected key to belong to the JWT user, got %d keys", len(realKeys))
	}
	attackerKeys, err := env.skStore.ListByUser(env.attacker)
	if err != nil {
		t.Fatal(err)
	}
	if len(attackerKeys) != 0 {
		t.Errorf("spoofed X-User-ID header leaked: attacker has %d keys", len(attackerKeys))
	}
}

// --- List ---

func TestSyncKeyHandler_List_Unauthorized(t *testing.T) {
	env := setupSyncKeyHandler(t)

	req := httptest.NewRequest(http.MethodGet, "/api/sync-keys", nil)
	w := httptest.NewRecorder()
	env.h.List(w, req)

	if w.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 without userID, got %d", w.Code)
	}
}

func TestSyncKeyHandler_List_ReturnsGeneratedKey(t *testing.T) {
	env := setupSyncKeyHandler(t)

	// Generate a key first.
	genReq := httptest.NewRequest(http.MethodPost, "/api/sync-keys/generate", nil)
	genReq = withUserID(genReq, env.userID)
	env.h.Generate(httptest.NewRecorder(), genReq)

	// Then list as the same user.
	listReq := httptest.NewRequest(http.MethodGet, "/api/sync-keys", nil)
	listReq = withUserID(listReq, env.userID)
	w := httptest.NewRecorder()
	env.h.List(w, listReq)

	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w.Code, w.Body.String())
	}

	var keys []map[string]any
	if err := json.Unmarshal(w.Body.Bytes(), &keys); err != nil {
		t.Fatalf("failed to decode list as array: %v (body: %s)", err, w.Body.String())
	}
	if len(keys) != 1 {
		t.Errorf("expected 1 key, got %d", len(keys))
	}
}

// --- Revoke ---

func TestSyncKeyHandler_Revoke_Unauthorized(t *testing.T) {
	env := setupSyncKeyHandler(t)

	req := httptest.NewRequest(http.MethodPost, "/api/sync-keys/revoke", strings.NewReader(`{"key_id":"anything"}`))
	w := httptest.NewRecorder()
	env.h.Revoke(w, req)

	if w.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 without userID, got %d", w.Code)
	}
}

func TestSyncKeyHandler_Revoke_MissingKeyID(t *testing.T) {
	env := setupSyncKeyHandler(t)

	req := httptest.NewRequest(http.MethodPost, "/api/sync-keys/revoke", strings.NewReader(`{}`))
	req = withUserID(req, env.userID)
	w := httptest.NewRecorder()
	env.h.Revoke(w, req)

	if w.Code != http.StatusBadRequest {
		t.Fatalf("expected 400 for missing key_id, got %d: %s", w.Code, w.Body.String())
	}
}

func TestSyncKeyHandler_Revoke_Success(t *testing.T) {
	env := setupSyncKeyHandler(t)

	// Generate to obtain a key_id.
	genReq := httptest.NewRequest(http.MethodPost, "/api/sync-keys/generate", nil)
	genReq = withUserID(genReq, env.userID)
	genW := httptest.NewRecorder()
	env.h.Generate(genW, genReq)
	var gen map[string]any
	if err := json.NewDecoder(genW.Body).Decode(&gen); err != nil {
		t.Fatal(err)
	}
	keyID, _ := gen["key_id"].(string)

	// Revoke it.
	revReq := httptest.NewRequest(http.MethodPost, "/api/sync-keys/revoke",
		strings.NewReader(`{"key_id":"`+keyID+`"}`))
	revReq = withUserID(revReq, env.userID)
	w := httptest.NewRecorder()
	env.h.Revoke(w, revReq)

	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", w.Code, w.Body.String())
	}
	var resp map[string]any
	if err := json.NewDecoder(w.Body).Decode(&resp); err != nil {
		t.Fatal(err)
	}
	if resp["revoked"] != true {
		t.Errorf("expected revoked true, got %v", resp["revoked"])
	}
}
