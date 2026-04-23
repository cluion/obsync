package store

import (
	"database/sql"
	"fmt"
	"time"

	_ "github.com/mattn/go-sqlite3"
)

type FileMetadata struct {
	VaultID    string
	Path       string
	RevCounter int
	Hash       string
	Size       int64
	Mtime      int64
	Deleted    bool
	UpdatedAt  int64
}

type MetadataStore struct {
	db *sql.DB
}

func NewMetadataStore(dbPath string) (*MetadataStore, error) {
	db, err := sql.Open("sqlite3", dbPath+"?_journal_mode=WAL&_synchronous=NORMAL&_busy_timeout=5000&_foreign_keys=ON")
	if err != nil {
		return nil, fmt.Errorf("failed to open database: %w", err)
	}

	if err := db.Ping(); err != nil {
		return nil, fmt.Errorf("failed to ping database: %w", err)
	}

	if err := initSchema(db); err != nil {
		return nil, fmt.Errorf("failed to initialize schema: %w", err)
	}

	return &MetadataStore{db: db}, nil
}

func initSchema(db *sql.DB) error {
	_, err := db.Exec(`
		CREATE TABLE IF NOT EXISTS file_metadata (
			vault_id    TEXT    NOT NULL,
			path        TEXT    NOT NULL,
			rev_counter INTEGER NOT NULL DEFAULT 1,
			hash        TEXT    NOT NULL DEFAULT '',
			size        INTEGER NOT NULL DEFAULT 0,
			mtime       INTEGER NOT NULL DEFAULT 0,
			deleted     INTEGER NOT NULL DEFAULT 0,
			updated_at  INTEGER NOT NULL DEFAULT 0,
			PRIMARY KEY (vault_id, path)
		);
		CREATE INDEX IF NOT EXISTS idx_file_metadata_vault ON file_metadata(vault_id, updated_at);
	`)
	return err
}

func (s *MetadataStore) Close() error {
	return s.db.Close()
}

func (s *MetadataStore) DB() *sql.DB {
	return s.db
}

func (s *MetadataStore) Get(vaultID, path string) (*FileMetadata, error) {
	row := s.db.QueryRow(
		`SELECT vault_id, path, rev_counter, hash, size, mtime, deleted, updated_at
		 FROM file_metadata WHERE vault_id = ? AND path = ?`,
		vaultID, path,
	)

	var m FileMetadata
	var deleted int
	if err := row.Scan(&m.VaultID, &m.Path, &m.RevCounter, &m.Hash, &m.Size, &m.Mtime, &deleted, &m.UpdatedAt); err != nil {
		if err == sql.ErrNoRows {
			return nil, nil
		}
		return nil, fmt.Errorf("failed to get metadata for %s/%s: %w", vaultID, path, err)
	}
	m.Deleted = deleted != 0
	return &m, nil
}

func (s *MetadataStore) getInTx(tx *sql.Tx, vaultID, path string) (*FileMetadata, error) {
	row := tx.QueryRow(
		`SELECT vault_id, path, rev_counter, hash, size, mtime, deleted, updated_at
		 FROM file_metadata WHERE vault_id = ? AND path = ?`,
		vaultID, path,
	)
	var m FileMetadata
	var deleted int
	if err := row.Scan(&m.VaultID, &m.Path, &m.RevCounter, &m.Hash, &m.Size, &m.Mtime, &deleted, &m.UpdatedAt); err != nil {
		if err == sql.ErrNoRows {
			return nil, nil
		}
		return nil, fmt.Errorf("failed to get metadata: %w", err)
	}
	m.Deleted = deleted != 0
	return &m, nil
}

func (s *MetadataStore) SoftDelete(vaultID, path string, expectedRevCounter int) (*FileMetadata, error) {
	tx, err := s.db.Begin()
	if err != nil {
		return nil, fmt.Errorf("failed to begin transaction: %w", err)
	}
	defer tx.Rollback()

	existing, err := s.getInTx(tx, vaultID, path)
	if err != nil {
		return nil, err
	}
	if existing == nil {
		return nil, nil
	}
	if existing.RevCounter != expectedRevCounter {
		return existing, fmt.Errorf("OCC conflict: expected rev_counter %d, got %d", expectedRevCounter, existing.RevCounter)
	}

	now := time.Now().Unix()
	newRev := existing.RevCounter + 1
	_, err = tx.Exec(
		`UPDATE file_metadata SET rev_counter = ?, deleted = 1, updated_at = ? WHERE vault_id = ? AND path = ?`,
		newRev, now, vaultID, path,
	)
	if err != nil {
		return nil, fmt.Errorf("failed to soft delete: %w", err)
	}

	existing.RevCounter = newRev
	existing.Deleted = true
	existing.UpdatedAt = now

	if err := tx.Commit(); err != nil {
		return nil, fmt.Errorf("failed to commit: %w", err)
	}
	return existing, nil
}

func (s *MetadataStore) Rename(vaultID, oldPath, newPath string, expectedRevCounter int) (*FileMetadata, error) {
	tx, err := s.db.Begin()
	if err != nil {
		return nil, fmt.Errorf("failed to begin transaction: %w", err)
	}
	defer tx.Rollback()

	existing, err := s.getInTx(tx, vaultID, oldPath)
	if err != nil {
		return nil, err
	}
	if existing == nil {
		return nil, fmt.Errorf("source file not found")
	}
	if existing.Deleted {
		return nil, fmt.Errorf("source file is deleted")
	}
	if existing.RevCounter != expectedRevCounter {
		return existing, fmt.Errorf("OCC conflict: expected rev_counter %d, got %d", expectedRevCounter, existing.RevCounter)
	}

	// Check if new path already exists
	target, err := s.getInTx(tx, vaultID, newPath)
	if err != nil {
		return nil, err
	}
	if target != nil && !target.Deleted {
		return nil, fmt.Errorf("target path already exists")
	}

	now := time.Now().Unix()
	newRev := existing.RevCounter + 1

	// Delete target if it was soft-deleted
	if target != nil {
		_, err = tx.Exec(`DELETE FROM file_metadata WHERE vault_id = ? AND path = ?`, vaultID, newPath)
		if err != nil {
			return nil, fmt.Errorf("failed to clear target: %w", err)
		}
	}

	_, err = tx.Exec(
		`UPDATE file_metadata SET path = ?, rev_counter = ?, updated_at = ? WHERE vault_id = ? AND path = ?`,
		newPath, newRev, now, vaultID, oldPath,
	)
	if err != nil {
		return nil, fmt.Errorf("failed to rename: %w", err)
	}

	existing.Path = newPath
	existing.RevCounter = newRev
	existing.UpdatedAt = now

	if err := tx.Commit(); err != nil {
		return nil, fmt.Errorf("failed to commit: %w", err)
	}
	return existing, nil
}

func (s *MetadataStore) RenameDir(vaultID, oldDir, newDir string) (int, error) {
	tx, err := s.db.Begin()
	if err != nil {
		return 0, fmt.Errorf("failed to begin transaction: %w", err)
	}
	defer tx.Rollback()

	// Count children first
	var count int
	err = tx.QueryRow(
		`SELECT COUNT(*) FROM file_metadata WHERE vault_id = ? AND path LIKE ? AND deleted = 0`,
		vaultID, oldDir+"/%",
	).Scan(&count)
	if err != nil {
		return 0, fmt.Errorf("failed to count children: %w", err)
	}
	if count > 5000 {
		return count, fmt.Errorf("directory has %d children, exceeds 5000 limit. Use batch rename", count)
	}

	now := time.Now().Unix()
	result, err := tx.Exec(
		`UPDATE file_metadata SET path = ? || SUBSTR(path, ?), updated_at = ? WHERE vault_id = ? AND path LIKE ? AND deleted = 0`,
		newDir, len(oldDir)+1, now, vaultID, oldDir+"/%",
	)
	if err != nil {
		return 0, fmt.Errorf("failed to rename directory: %w", err)
	}

	rowsAffected, _ := result.RowsAffected()

	if err := tx.Commit(); err != nil {
		return 0, fmt.Errorf("failed to commit: %w", err)
	}
	return int(rowsAffected), nil
}

func (s *MetadataStore) Upsert(vaultID, path, hash string, size, mtime int64, expectedRevCounter int) (*FileMetadata, error) {
	tx, err := s.db.Begin()
	if err != nil {
		return nil, fmt.Errorf("failed to begin transaction: %w", err)
	}
	defer tx.Rollback()

	now := time.Now().Unix()

	var existing *FileMetadata
	row := tx.QueryRow(
		`SELECT vault_id, path, rev_counter, hash, size, mtime, deleted, updated_at
		 FROM file_metadata WHERE vault_id = ? AND path = ?`,
		vaultID, path,
	)
	var m FileMetadata
	var deleted int
	if err := row.Scan(&m.VaultID, &m.Path, &m.RevCounter, &m.Hash, &m.Size, &m.Mtime, &deleted, &m.UpdatedAt); err == nil {
		m.Deleted = deleted != 0
		existing = &m
	}

	if existing != nil {
		if existing.RevCounter != expectedRevCounter {
			return existing, fmt.Errorf("OCC conflict: expected rev_counter %d, got %d", expectedRevCounter, existing.RevCounter)
		}

		newRev := existing.RevCounter + 1
		_, err = tx.Exec(
			`UPDATE file_metadata
			 SET rev_counter = ?, hash = ?, size = ?, mtime = ?, deleted = 0, updated_at = ?
			 WHERE vault_id = ? AND path = ?`,
			newRev, hash, size, mtime, now, vaultID, path,
		)
		if err != nil {
			return nil, fmt.Errorf("failed to update metadata: %w", err)
		}
		m.RevCounter = newRev
		m.Hash = hash
		m.Size = size
		m.Mtime = mtime
		m.UpdatedAt = now
		m.Deleted = false
	} else {
		if expectedRevCounter != 0 {
			return nil, fmt.Errorf("OCC conflict: file does not exist but expected_rev_counter is %d", expectedRevCounter)
		}

		_, err = tx.Exec(
			`INSERT INTO file_metadata (vault_id, path, rev_counter, hash, size, mtime, deleted, updated_at)
			 VALUES (?, ?, 1, ?, ?, ?, 0, ?)`,
			vaultID, path, hash, size, mtime, now,
		)
		if err != nil {
			return nil, fmt.Errorf("failed to insert metadata: %w", err)
		}
		m = FileMetadata{
			VaultID:    vaultID,
			Path:       path,
			RevCounter: 1,
			Hash:       hash,
			Size:       size,
			Mtime:      mtime,
			Deleted:    false,
			UpdatedAt:  now,
		}
	}

	if err := tx.Commit(); err != nil {
		return nil, fmt.Errorf("failed to commit transaction: %w", err)
	}

	return &m, nil
}

type MetadataListResult struct {
	Entries    []FileMetadata `json:"entries"`
	NextCursor int64          `json:"next_cursor,omitempty"`
	HasMore    bool           `json:"has_more"`
}

func (s *MetadataStore) List(vaultID string, cursor int64, limit int) (*MetadataListResult, error) {
	if limit <= 0 || limit > 1000 {
		limit = 1000
	}

	rows, err := s.db.Query(
		`SELECT vault_id, path, rev_counter, hash, size, mtime, deleted, updated_at
		 FROM file_metadata
		 WHERE vault_id = ? AND updated_at > ? AND deleted = 0
		 ORDER BY updated_at ASC
		 LIMIT ?`,
		vaultID, cursor, limit+1,
	)
	if err != nil {
		return nil, fmt.Errorf("failed to list metadata: %w", err)
	}
	defer rows.Close()

	var entries []FileMetadata
	for rows.Next() {
		var m FileMetadata
		var deleted int
		if err := rows.Scan(&m.VaultID, &m.Path, &m.RevCounter, &m.Hash, &m.Size, &m.Mtime, &deleted, &m.UpdatedAt); err != nil {
			return nil, fmt.Errorf("failed to scan metadata row: %w", err)
		}
		m.Deleted = deleted != 0
		entries = append(entries, m)
	}

	hasMore := len(entries) > limit
	if hasMore {
		entries = entries[:limit]
	}

	var nextCursor int64
	if len(entries) > 0 {
		nextCursor = entries[len(entries)-1].UpdatedAt
	}

	return &MetadataListResult{
		Entries:    entries,
		NextCursor: nextCursor,
		HasMore:    hasMore,
	}, nil
}
