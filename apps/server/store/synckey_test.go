package store

import (
	"crypto/sha256"
	"encoding/hex"
	"path/filepath"
	"testing"
	"time"
)

func setupSyncKeyTestDB(t *testing.T) (*SyncKeyStore, *AuthStore) {
	t.Helper()
	tmpDir := t.TempDir()
	dbPath := filepath.Join(tmpDir, "test.db")
	metaStore, err := NewMetadataStore(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { metaStore.Close() })

	authStore, err := NewAuthStore(metaStore.DB())
	if err != nil {
		t.Fatal(err)
	}

	if err := RunMigrations(metaStore.DB()); err != nil {
		t.Fatal(err)
	}

	skStore, err := NewSyncKeyStore(metaStore.DB())
	if err != nil {
		t.Fatal(err)
	}

	for _, u := range []string{"user1", "user2"} {
		_, err := authStore.CreateUser(u, "testpassword123")
		if err != nil {
			t.Fatal(err)
		}
	}

	return skStore, authStore
}

func getUserID(t *testing.T, authStore *AuthStore, username string) string {
	t.Helper()
	user, err := authStore.VerifyPassword(username, "testpassword123")
	if err != nil || user == nil {
		t.Fatalf("failed to get user ID for %s", username)
	}
	return user.ID
}

func TestSyncKeyStore_Generate(t *testing.T) {
	store, auth := setupSyncKeyTestDB(t)
	uid := getUserID(t, auth, "user1")

	keyID, plainKey, err := store.Generate(uid, 3600, 1)
	if err != nil {
		t.Fatal(err)
	}
	if keyID == "" {
		t.Error("expected non-empty key ID")
	}
	if len(plainKey) < 10 {
		t.Errorf("key too short: %s", plainKey)
	}
	if plainKey[:4] != "osk_" {
		t.Errorf("key should start with osk_: %s", plainKey[:10])
	}
}

func TestSyncKeyStore_ValidateAndConsume(t *testing.T) {
	store, auth := setupSyncKeyTestDB(t)
	uid := getUserID(t, auth, "user1")

	_, plainKey, err := store.Generate(uid, 86400, 1)
	if err != nil {
		t.Fatal(err)
	}

	syncKey, err := store.ValidateAndConsume(plainKey)
	if err != nil {
		t.Fatal(err)
	}
	if syncKey.UserID != uid {
		t.Errorf("expected %s, got %s", uid, syncKey.UserID)
	}
	if syncKey.UseCount != 1 {
		t.Errorf("expected use_count 1, got %d", syncKey.UseCount)
	}

	_, err = store.ValidateAndConsume(plainKey)
	if err == nil {
		t.Error("expected error for exhausted key")
	}
}

func TestSyncKeyStore_InvalidKey(t *testing.T) {
	store, _ := setupSyncKeyTestDB(t)

	_, err := store.ValidateAndConsume("osk_invalidkey123")
	if err == nil {
		t.Error("expected error for invalid key")
	}
}

func TestSyncKeyStore_ExpiredKey(t *testing.T) {
	store, auth := setupSyncKeyTestDB(t)
	uid := getUserID(t, auth, "user1")

	// Generate a key, then manually expire it
	_, plainKey, err := store.Generate(uid, 86400, 1)
	if err != nil {
		t.Fatal(err)
	}

	// Set expires_at to past
	_, err = store.db.Exec(
		"UPDATE sync_keys SET expires_at = ? WHERE key_hash = ?",
		time.Now().Unix()-1,
		func() string {
			h := sha256.Sum256([]byte(plainKey))
			return hex.EncodeToString(h[:])
		}(),
	)
	if err != nil {
		t.Fatal(err)
	}

	_, err = store.ValidateAndConsume(plainKey)
	if err == nil {
		t.Error("expected error for expired key")
	}
}

func TestSyncKeyStore_Revoke(t *testing.T) {
	store, auth := setupSyncKeyTestDB(t)
	uid := getUserID(t, auth, "user1")

	keyID, plainKey, err := store.Generate(uid, 86400, 1)
	if err != nil {
		t.Fatal(err)
	}

	if err := store.Revoke(keyID, uid); err != nil {
		t.Fatal(err)
	}

	_, err = store.ValidateAndConsume(plainKey)
	if err == nil {
		t.Error("expected error for revoked key")
	}
}

func TestSyncKeyStore_RevokeWrongUser(t *testing.T) {
	store, auth := setupSyncKeyTestDB(t)
	uid1 := getUserID(t, auth, "user1")
	uid2 := getUserID(t, auth, "user2")

	keyID, _, err := store.Generate(uid1, 86400, 1)
	if err != nil {
		t.Fatal(err)
	}

	err = store.Revoke(keyID, uid2)
	if err == nil {
		t.Error("expected error when revoking another user's key")
	}
}

func TestSyncKeyStore_ListByUser(t *testing.T) {
	store, auth := setupSyncKeyTestDB(t)
	uid1 := getUserID(t, auth, "user1")
	uid2 := getUserID(t, auth, "user2")

	_, _, err := store.Generate(uid1, 86400, 1)
	if err != nil {
		t.Fatal(err)
	}
	_, _, err = store.Generate(uid1, 3600, 5)
	if err != nil {
		t.Fatal(err)
	}
	_, _, err = store.Generate(uid2, 86400, 1)
	if err != nil {
		t.Fatal(err)
	}

	keys, err := store.ListByUser(uid1)
	if err != nil {
		t.Fatal(err)
	}
	if len(keys) != 2 {
		t.Errorf("expected 2 keys for user1, got %d", len(keys))
	}

	keys, err = store.ListByUser(uid2)
	if err != nil {
		t.Fatal(err)
	}
	if len(keys) != 1 {
		t.Errorf("expected 1 key for user2, got %d", len(keys))
	}
}

func TestSyncKeyStore_MultipleUses(t *testing.T) {
	store, auth := setupSyncKeyTestDB(t)
	uid := getUserID(t, auth, "user1")

	_, plainKey, err := store.Generate(uid, 86400, 3)
	if err != nil {
		t.Fatal(err)
	}

	for i := 0; i < 3; i++ {
		syncKey, err := store.ValidateAndConsume(plainKey)
		if err != nil {
			t.Fatalf("use %d failed: %v", i+1, err)
		}
		if syncKey.UseCount != i+1 {
			t.Errorf("expected use_count %d, got %d", i+1, syncKey.UseCount)
		}
	}

	_, err = store.ValidateAndConsume(plainKey)
	if err == nil {
		t.Error("expected error after exhausting max uses")
	}
}

func TestSyncKey_IsExpired(t *testing.T) {
	k := &SyncKey{ExpiresAt: time.Now().Unix() + 3600}
	if k.IsExpired() {
		t.Error("key should not be expired")
	}

	k.ExpiresAt = time.Now().Unix() - 1
	if !k.IsExpired() {
		t.Error("key should be expired")
	}
}

func TestSyncKey_IsValid(t *testing.T) {
	now := time.Now().Unix()
	k := &SyncKey{ExpiresAt: now + 3600, Revoked: false, MaxUses: 1, UseCount: 0}
	if !k.IsValid() {
		t.Error("key should be valid")
	}

	k.Revoked = true
	if k.IsValid() {
		t.Error("revoked key should not be valid")
	}

	k.Revoked = false
	k.UseCount = 1
	if k.IsValid() {
		t.Error("exhausted key should not be valid")
	}
}
