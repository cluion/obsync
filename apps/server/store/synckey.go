package store

import (
	"crypto/rand"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"time"
)

type SyncKey struct {
	ID         string `json:"id"`
	KeyHash    string `json:"-"`
	UserID     string `json:"user_id"`
	TTLSeconds int64  `json:"ttl_seconds"`
	MaxUses    int    `json:"max_uses"`
	UseCount   int    `json:"use_count"`
	Revoked    bool   `json:"revoked"`
	CreatedAt  int64  `json:"created_at"`
	ExpiresAt  int64  `json:"expires_at"`
}

func (k *SyncKey) IsExpired() bool {
	return time.Now().Unix() > k.ExpiresAt
}

func (k *SyncKey) IsExhausted() bool {
	return k.MaxUses > 0 && k.UseCount >= k.MaxUses
}

func (k *SyncKey) IsValid() bool {
	return !k.Revoked && !k.IsExpired() && !k.IsExhausted()
}

type SyncKeyStore struct {
	db *sql.DB
}

func NewSyncKeyStore(db *sql.DB) (*SyncKeyStore, error) {
	return &SyncKeyStore{db: db}, nil
}

func (s *SyncKeyStore) Generate(userID string, ttlSeconds int64, maxUses int) (keyID, plainKey string, err error) {
	if ttlSeconds <= 0 {
		ttlSeconds = 86400
	}
	if maxUses <= 0 {
		maxUses = 1
	}

	b := make([]byte, 32)
	if _, err := rand.Read(b); err != nil {
		return "", "", fmt.Errorf("failed to generate key: %w", err)
	}
	plainKey = "osk_" + hex.EncodeToString(b)

	hash := sha256.Sum256([]byte(plainKey))
	keyHash := hex.EncodeToString(hash[:])

	id := generateID()
	now := time.Now().Unix()
	expiresAt := now + ttlSeconds

	_, err = s.db.Exec(
		`INSERT INTO sync_keys (id, key_hash, user_id, ttl_seconds, max_uses, use_count, revoked, created_at, expires_at)
		 VALUES (?, ?, ?, ?, ?, 0, 0, ?, ?)`,
		id, keyHash, userID, ttlSeconds, maxUses, now, expiresAt,
	)
	if err != nil {
		return "", "", fmt.Errorf("failed to store sync key: %w", err)
	}

	return id, plainKey, nil
}

func (s *SyncKeyStore) ValidateAndConsume(plainKey string) (*SyncKey, error) {
	hash := sha256.Sum256([]byte(plainKey))
	keyHash := hex.EncodeToString(hash[:])

	row := s.db.QueryRow(
		`SELECT id, key_hash, user_id, ttl_seconds, max_uses, use_count, revoked, created_at, expires_at
		 FROM sync_keys WHERE key_hash = ?`,
		keyHash,
	)

	var k SyncKey
	var revoked int
	if err := row.Scan(&k.ID, &k.KeyHash, &k.UserID, &k.TTLSeconds, &k.MaxUses, &k.UseCount, &revoked, &k.CreatedAt, &k.ExpiresAt); err != nil {
		if err == sql.ErrNoRows {
			return nil, fmt.Errorf("invalid sync key")
		}
		return nil, err
	}
	k.Revoked = revoked != 0

	if k.Revoked {
		return &k, fmt.Errorf("sync key has been revoked")
	}
	if k.IsExpired() {
		return &k, fmt.Errorf("sync key has expired")
	}
	if k.IsExhausted() {
		return &k, fmt.Errorf("sync key has already been used")
	}

	_, err := s.db.Exec(
		"UPDATE sync_keys SET use_count = use_count + 1 WHERE id = ?",
		k.ID,
	)
	if err != nil {
		return nil, fmt.Errorf("failed to update key usage: %w", err)
	}

	k.UseCount++
	return &k, nil
}

func (s *SyncKeyStore) ListByUser(userID string) ([]SyncKey, error) {
	rows, err := s.db.Query(
		`SELECT id, key_hash, user_id, ttl_seconds, max_uses, use_count, revoked, created_at, expires_at
		 FROM sync_keys WHERE user_id = ? ORDER BY created_at DESC`,
		userID,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var keys []SyncKey
	for rows.Next() {
		var k SyncKey
		var revoked int
		if err := rows.Scan(&k.ID, &k.KeyHash, &k.UserID, &k.TTLSeconds, &k.MaxUses, &k.UseCount, &revoked, &k.CreatedAt, &k.ExpiresAt); err != nil {
			return nil, err
		}
		k.Revoked = revoked != 0
		keys = append(keys, k)
	}
	return keys, nil
}

func (s *SyncKeyStore) Revoke(keyID, userID string) error {
	result, err := s.db.Exec(
		"UPDATE sync_keys SET revoked = 1 WHERE id = ? AND user_id = ?",
		keyID, userID,
	)
	if err != nil {
		return err
	}
	n, _ := result.RowsAffected()
	if n == 0 {
		return fmt.Errorf("sync key not found")
	}
	return nil
}

func (s *SyncKeyStore) MarshalJSONKeys(keys []SyncKey) ([]byte, error) {
	type publicSyncKey struct {
		ID         string `json:"id"`
		TTLSeconds int64  `json:"ttl_seconds"`
		MaxUses    int    `json:"max_uses"`
		UseCount   int    `json:"use_count"`
		Revoked    bool   `json:"revoked"`
		Expired    bool   `json:"expired"`
		CreatedAt  int64  `json:"created_at"`
		ExpiresAt  int64  `json:"expires_at"`
	}

	var public []publicSyncKey
	for _, k := range keys {
		public = append(public, publicSyncKey{
			ID:         k.ID,
			TTLSeconds: k.TTLSeconds,
			MaxUses:    k.MaxUses,
			UseCount:   k.UseCount,
			Revoked:    k.Revoked,
			Expired:    k.IsExpired(),
			CreatedAt:  k.CreatedAt,
			ExpiresAt:  k.ExpiresAt,
		})
	}
	return json.Marshal(public)
}
