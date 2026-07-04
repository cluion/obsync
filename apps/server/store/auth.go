package store

import (
	"crypto/rand"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"fmt"
	"strings"
	"time"

	"golang.org/x/crypto/bcrypt"
)

type User struct {
	ID           string
	Username     string
	PasswordHash string
	CreatedAt    int64
	UpdatedAt    int64
}

type Device struct {
	ID         string
	UserID     string
	DeviceName string
	LastSeenAt int64
	Revoked    bool
}

type RefreshToken struct {
	ID        string
	DeviceID  string
	TokenHash string
	CreatedAt int64
	ExpiresAt int64
	RotatedAt int64 // 0 = active (not yet rotated); unix time once rotated
}

type AuthStore struct {
	db *sql.DB
}

func NewAuthStore(db *sql.DB) (*AuthStore, error) {
	if err := initAuthSchema(db); err != nil {
		return nil, fmt.Errorf("failed to initialize auth schema: %w", err)
	}
	return &AuthStore{db: db}, nil
}

func initAuthSchema(db *sql.DB) error {
	_, err := db.Exec(`
		CREATE TABLE IF NOT EXISTS users (
			id            TEXT    PRIMARY KEY,
			username      TEXT    NOT NULL UNIQUE,
			password_hash TEXT    NOT NULL,
			created_at    INTEGER NOT NULL,
			updated_at    INTEGER NOT NULL
		);

		CREATE TABLE IF NOT EXISTS devices (
			id           TEXT    PRIMARY KEY,
			user_id      TEXT    NOT NULL REFERENCES users(id),
			device_name  TEXT    NOT NULL DEFAULT '',
			last_seen_at INTEGER NOT NULL DEFAULT 0,
			revoked      INTEGER NOT NULL DEFAULT 0
		);
		CREATE INDEX IF NOT EXISTS idx_devices_user ON devices(user_id);

		CREATE TABLE IF NOT EXISTS refresh_tokens (
			id          TEXT    PRIMARY KEY,
			device_id   TEXT    NOT NULL REFERENCES devices(id),
			token_hash  TEXT    NOT NULL,
			created_at  INTEGER NOT NULL,
			expires_at  INTEGER NOT NULL,
			rotated_at  INTEGER
		);
		CREATE INDEX IF NOT EXISTS idx_refresh_tokens_device ON refresh_tokens(device_id);
		CREATE INDEX IF NOT EXISTS idx_refresh_tokens_expires ON refresh_tokens(expires_at);
	`)
	if err != nil {
		return err
	}

	// Backfill rotated_at onto refresh_tokens tables created before the
	// column existed. CREATE TABLE IF NOT EXISTS won't alter an existing
	// table, so add the column idempotently.
	if _, err := db.Exec("ALTER TABLE refresh_tokens ADD COLUMN rotated_at INTEGER"); err != nil {
		if !strings.Contains(err.Error(), "duplicate column") {
			return fmt.Errorf("failed to add rotated_at column: %w", err)
		}
	}
	return nil
}

func (s *AuthStore) HasUsers() (bool, error) {
	var count int
	err := s.db.QueryRow("SELECT COUNT(*) FROM users").Scan(&count)
	return count > 0, err
}

func (s *AuthStore) CreateUser(username, password string) (*User, error) {
	hash, err := bcrypt.GenerateFromPassword([]byte(password), 12)
	if err != nil {
		return nil, fmt.Errorf("failed to hash password: %w", err)
	}

	id := generateID()
	now := time.Now().Unix()

	_, err = s.db.Exec(
		"INSERT INTO users (id, username, password_hash, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
		id, username, string(hash), now, now,
	)
	if err != nil {
		return nil, fmt.Errorf("failed to create user: %w", err)
	}

	return &User{
		ID:           id,
		Username:     username,
		PasswordHash: string(hash),
		CreatedAt:    now,
		UpdatedAt:    now,
	}, nil
}

func (s *AuthStore) VerifyPassword(username, password string) (*User, error) {
	row := s.db.QueryRow(
		"SELECT id, username, password_hash, created_at, updated_at FROM users WHERE username = ?",
		username,
	)

	var u User
	if err := row.Scan(&u.ID, &u.Username, &u.PasswordHash, &u.CreatedAt, &u.UpdatedAt); err != nil {
		if err == sql.ErrNoRows {
			return nil, nil
		}
		return nil, fmt.Errorf("failed to query user: %w", err)
	}

	if err := bcrypt.CompareHashAndPassword([]byte(u.PasswordHash), []byte(password)); err != nil {
		return nil, nil
	}

	return &u, nil
}

func (s *AuthStore) GetUserByID(id string) (*User, error) {
	row := s.db.QueryRow(
		"SELECT id, username, password_hash, created_at, updated_at FROM users WHERE id = ?",
		id,
	)
	var u User
	if err := row.Scan(&u.ID, &u.Username, &u.PasswordHash, &u.CreatedAt, &u.UpdatedAt); err != nil {
		if err == sql.ErrNoRows {
			return nil, nil
		}
		return nil, err
	}
	return &u, nil
}

func (s *AuthStore) UpsertDevice(id, userID, deviceName string) error {
	now := time.Now().Unix()

	var existingID string
	err := s.db.QueryRow("SELECT id FROM devices WHERE id = ?", id).Scan(&existingID)
	if err != nil && err != sql.ErrNoRows {
		return fmt.Errorf("failed to check device: %w", err)
	}

	if existingID != "" {
		_, err = s.db.Exec(
			"UPDATE devices SET last_seen_at = ? WHERE id = ?",
			now, id,
		)
	} else {
		_, err = s.db.Exec(
			"INSERT INTO devices (id, user_id, device_name, last_seen_at, revoked) VALUES (?, ?, ?, ?, 0)",
			id, userID, deviceName, now,
		)
	}
	return err
}

func (s *AuthStore) ListDevices(userID string) ([]Device, error) {
	rows, err := s.db.Query(
		"SELECT id, user_id, device_name, last_seen_at, revoked FROM devices WHERE user_id = ? ORDER BY last_seen_at DESC",
		userID,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var devices []Device
	for rows.Next() {
		var d Device
		var revoked int
		if err := rows.Scan(&d.ID, &d.UserID, &d.DeviceName, &d.LastSeenAt, &revoked); err != nil {
			return nil, err
		}
		d.Revoked = revoked != 0
		devices = append(devices, d)
	}
	return devices, nil
}

func (s *AuthStore) RevokeDevice(deviceID, userID string) error {
	var ownerID string
	err := s.db.QueryRow("SELECT user_id FROM devices WHERE id = ?", deviceID).Scan(&ownerID)
	if err == sql.ErrNoRows {
		return fmt.Errorf("device not found")
	}
	if err != nil {
		return err
	}
	if ownerID != userID {
		return fmt.Errorf("not authorized")
	}

	tx, err := s.db.Begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()

	_, err = tx.Exec("UPDATE devices SET revoked = 1 WHERE id = ?", deviceID)
	if err != nil {
		return err
	}

	_, err = tx.Exec("DELETE FROM refresh_tokens WHERE device_id = ?", deviceID)
	if err != nil {
		return err
	}

	return tx.Commit()
}

func (s *AuthStore) StoreRefreshToken(token string, deviceID string, ttlSeconds int64) error {
	id := generateID()
	hash := sha256.Sum256([]byte(token))
	tokenHash := hex.EncodeToString(hash[:])
	now := time.Now().Unix()

	_, err := s.db.Exec(
		"INSERT INTO refresh_tokens (id, device_id, token_hash, created_at, expires_at) VALUES (?, ?, ?, ?, ?)",
		id, deviceID, tokenHash, now, now+ttlSeconds,
	)
	return err
}

func (s *AuthStore) RotateRefreshToken(oldToken, newToken string, deviceID string, ttlSeconds int64) error {
	oldHash := sha256.Sum256([]byte(oldToken))
	oldTokenHash := hex.EncodeToString(oldHash[:])

	tx, err := s.db.Begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()

	var tokenID string
	var expiresAt int64
	err = tx.QueryRow(
		"SELECT id, expires_at FROM refresh_tokens WHERE token_hash = ? AND device_id = ? AND rotated_at IS NULL",
		oldTokenHash, deviceID,
	).Scan(&tokenID, &expiresAt)

	if err == sql.ErrNoRows {
		return fmt.Errorf("invalid refresh token")
	}
	if err != nil {
		return err
	}

	if time.Now().Unix() > expiresAt {
		return fmt.Errorf("refresh token expired")
	}

	// Soft-delete the old token: keep its hash so a later replay is
	// detected as reuse (and invalidates the device). Hard-deleting it
	// made any unknown token indistinguishable from a rotated one — a DoS
	// vector, since a bogus token + a victim's device_id would trigger
	// InvalidateDeviceTokens and log the victim out.
	_, err = tx.Exec("UPDATE refresh_tokens SET rotated_at = ? WHERE id = ?", time.Now().Unix(), tokenID)
	if err != nil {
		return err
	}

	newHash := sha256.Sum256([]byte(newToken))
	newTokenHash := hex.EncodeToString(newHash[:])
	now := time.Now().Unix()
	newID := generateID()

	_, err = tx.Exec(
		"INSERT INTO refresh_tokens (id, device_id, token_hash, created_at, expires_at) VALUES (?, ?, ?, ?, ?)",
		newID, deviceID, newTokenHash, now, now+ttlSeconds,
	)
	if err != nil {
		return err
	}

	return tx.Commit()
}

func (s *AuthStore) IsRefreshTokenReused(token string) (bool, error) {
	hash := sha256.Sum256([]byte(token))
	tokenHash := hex.EncodeToString(hash[:])

	// Reuse = a *rotated* token (one we issued and already turned over)
	// being presented again. A token that was never issued does not count
	// — the caller returns 401 without invalidating the device, so a bogus
	// token can't be used to log out a victim.
	var count int
	err := s.db.QueryRow(
		"SELECT COUNT(*) FROM refresh_tokens WHERE token_hash = ? AND rotated_at IS NOT NULL",
		tokenHash,
	).Scan(&count)
	return count > 0, err
}

func (s *AuthStore) InvalidateDeviceTokens(deviceID string) error {
	_, err := s.db.Exec("DELETE FROM refresh_tokens WHERE device_id = ?", deviceID)
	return err
}

func (s *AuthStore) CleanupExpiredTokens() error {
	now := time.Now().Unix()
	_, err := s.db.Exec("DELETE FROM refresh_tokens WHERE expires_at < ?", now)
	return err
}

func (s *AuthStore) GetDeviceByID(id string) (*Device, error) {
	row := s.db.QueryRow(
		"SELECT id, user_id, device_name, last_seen_at, revoked FROM devices WHERE id = ?", id,
	)
	var d Device
	var revoked int
	if err := row.Scan(&d.ID, &d.UserID, &d.DeviceName, &d.LastSeenAt, &revoked); err != nil {
		if err == sql.ErrNoRows {
			return nil, nil
		}
		return nil, err
	}
	d.Revoked = revoked != 0
	return &d, nil
}

func generateID() string {
	b := make([]byte, 16)
	rand.Read(b)
	return hex.EncodeToString(b)
}
