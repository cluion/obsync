package store

import (
	"database/sql"
	"testing"
	"time"

	_ "github.com/mattn/go-sqlite3"
)

func setupAuthTestDB(t *testing.T) *sql.DB {
	t.Helper()
	db, err := sql.Open("sqlite3", ":memory:?_journal_mode=WAL&_foreign_keys=ON")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })

	if err := initAuthSchema(db); err != nil {
		t.Fatal(err)
	}
	return db
}

func newAuthTestStore(t *testing.T) *AuthStore {
	t.Helper()
	db := setupAuthTestDB(t)
	s, err := NewAuthStore(db)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func TestCreateUser(t *testing.T) {
	s := newAuthTestStore(t)

	user, err := s.CreateUser("admin", "password123")
	if err != nil {
		t.Fatal(err)
	}
	if user.ID == "" {
		t.Error("expected non-empty user ID")
	}
	if user.Username != "admin" {
		t.Errorf("expected username 'admin', got %s", user.Username)
	}
	if user.PasswordHash == "password123" {
		t.Error("password should be hashed, not stored as plaintext")
	}
}

func TestCreateUserDuplicateUsername(t *testing.T) {
	s := newAuthTestStore(t)
	_, _ = s.CreateUser("admin", "password123")
	_, err := s.CreateUser("admin", "different")
	if err == nil {
		t.Error("expected error for duplicate username")
	}
}

func TestVerifyPassword(t *testing.T) {
	s := newAuthTestStore(t)
	_, _ = s.CreateUser("admin", "password123")

	user, err := s.VerifyPassword("admin", "password123")
	if err != nil {
		t.Fatal(err)
	}
	if user == nil {
		t.Fatal("expected user, got nil")
	}
	if user.Username != "admin" {
		t.Errorf("expected username 'admin', got %s", user.Username)
	}
}

func TestVerifyPasswordWrong(t *testing.T) {
	s := newAuthTestStore(t)
	_, _ = s.CreateUser("admin", "password123")

	user, err := s.VerifyPassword("admin", "wrongpassword")
	if err != nil {
		t.Fatal(err)
	}
	if user != nil {
		t.Error("expected nil for wrong password")
	}
}

func TestVerifyPasswordNonexistent(t *testing.T) {
	s := newAuthTestStore(t)
	user, err := s.VerifyPassword("nobody", "password123")
	if err != nil {
		t.Fatal(err)
	}
	if user != nil {
		t.Error("expected nil for nonexistent user")
	}
}

func TestHasUsers(t *testing.T) {
	s := newAuthTestStore(t)

	has, err := s.HasUsers()
	if err != nil {
		t.Fatal(err)
	}
	if has {
		t.Error("expected no users initially")
	}

	_, _ = s.CreateUser("admin", "password123")
	has, err = s.HasUsers()
	if err != nil {
		t.Fatal(err)
	}
	if !has {
		t.Error("expected users after creation")
	}
}

func TestUpsertDeviceNew(t *testing.T) {
	s := newAuthTestStore(t)
	user, _ := s.CreateUser("admin", "password123")

	err := s.UpsertDevice("dev1", user.ID, "laptop")
	if err != nil {
		t.Fatal(err)
	}

	device, err := s.GetDeviceByID("dev1")
	if err != nil {
		t.Fatal(err)
	}
	if device == nil {
		t.Fatal("expected device")
	}
	if device.UserID != user.ID {
		t.Errorf("expected user_id %s, got %s", user.ID, device.UserID)
	}
	if device.DeviceName != "laptop" {
		t.Errorf("expected device_name 'laptop', got %s", device.DeviceName)
	}
}

func TestUpsertDeviceExisting(t *testing.T) {
	s := newAuthTestStore(t)
	user, _ := s.CreateUser("admin", "password123")
	_ = s.UpsertDevice("dev1", user.ID, "laptop")
	time.Sleep(10 * time.Millisecond)

	_ = s.UpsertDevice("dev1", user.ID, "laptop-updated")

	device, _ := s.GetDeviceByID("dev1")
	if device.DeviceName != "laptop" {
		t.Errorf("device_name should not change on upsert, got %s", device.DeviceName)
	}
}

func TestListDevices(t *testing.T) {
	s := newAuthTestStore(t)
	user, _ := s.CreateUser("admin", "password123")
	_ = s.UpsertDevice("dev1", user.ID, "laptop")
	_ = s.UpsertDevice("dev2", user.ID, "phone")

	devices, err := s.ListDevices(user.ID)
	if err != nil {
		t.Fatal(err)
	}
	if len(devices) != 2 {
		t.Errorf("expected 2 devices, got %d", len(devices))
	}
}

func TestRevokeDevice(t *testing.T) {
	s := newAuthTestStore(t)
	user, _ := s.CreateUser("admin", "password123")
	_ = s.UpsertDevice("dev1", user.ID, "laptop")
	_ = s.UpsertDevice("dev2", user.ID, "phone")

	_ = s.StoreRefreshToken("token1", "dev1", 3600)
	_ = s.StoreRefreshToken("token2", "dev2", 3600)

	err := s.RevokeDevice("dev1", user.ID)
	if err != nil {
		t.Fatal(err)
	}

	device, _ := s.GetDeviceByID("dev1")
	if !device.Revoked {
		t.Error("expected device to be revoked")
	}
}

func TestRefreshTokenRotation(t *testing.T) {
	s := newAuthTestStore(t)
	user, _ := s.CreateUser("admin", "password123")
	_ = s.UpsertDevice("dev1", user.ID, "laptop")

	_ = s.StoreRefreshToken("old-token", "dev1", 3600)

	err := s.RotateRefreshToken("old-token", "new-token", "dev1", 3600)
	if err != nil {
		t.Fatal(err)
	}

	reused, err := s.IsRefreshTokenReused("old-token")
	if err != nil {
		t.Fatal(err)
	}
	if !reused {
		t.Error("old token should be invalid after rotation")
	}

	reused, err = s.IsRefreshTokenReused("new-token")
	if err != nil {
		t.Fatal(err)
	}
	if reused {
		t.Error("new token should be valid")
	}
}

func TestRefreshTokenExpired(t *testing.T) {
	s := newAuthTestStore(t)
	user, _ := s.CreateUser("admin", "password123")
	_ = s.UpsertDevice("dev1", user.ID, "laptop")

	_ = s.StoreRefreshToken("expired-token", "dev1", -1)

	err := s.RotateRefreshToken("expired-token", "new-token", "dev1", 3600)
	if err == nil {
		t.Error("expected error for expired token")
	}
}

func TestCleanupExpiredTokens(t *testing.T) {
	s := newAuthTestStore(t)
	user, _ := s.CreateUser("admin", "password123")
	_ = s.UpsertDevice("dev1", user.ID, "laptop")

	_ = s.StoreRefreshToken("expired", "dev1", -1)
	_ = s.StoreRefreshToken("valid", "dev1", 3600)

	err := s.CleanupExpiredTokens()
	if err != nil {
		t.Fatal(err)
	}

	reused, _ := s.IsRefreshTokenReused("expired")
	if !reused {
		t.Error("expired token should be cleaned up")
	}

	reused, _ = s.IsRefreshTokenReused("valid")
	if reused {
		t.Error("valid token should still exist")
	}
}
