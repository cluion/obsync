package store

import (
	"database/sql"
	"fmt"
	"log/slog"
)

const currentSchemaVersion = 3

var migrations = map[int]string{
	1: `CREATE TABLE IF NOT EXISTS schema_version (
		version INTEGER PRIMARY KEY,
		applied_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
	);
	INSERT OR IGNORE INTO schema_version VALUES (1, strftime('%s','now'));`,
	2: `CREATE TABLE IF NOT EXISTS backup_history (
		id INTEGER PRIMARY KEY AUTOINCREMENT,
		path TEXT NOT NULL,
		size INTEGER NOT NULL DEFAULT 0,
		manifest TEXT,
		created_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
	);`,
	3: `CREATE TABLE IF NOT EXISTS sync_keys (
		id          TEXT PRIMARY KEY,
		key_hash    TEXT NOT NULL UNIQUE,
		user_id     TEXT NOT NULL REFERENCES users(id),
		ttl_seconds INTEGER NOT NULL DEFAULT 86400,
		max_uses    INTEGER NOT NULL DEFAULT 1,
		use_count   INTEGER NOT NULL DEFAULT 0,
		revoked     INTEGER NOT NULL DEFAULT 0,
		created_at  INTEGER NOT NULL DEFAULT (strftime('%s','now')),
		expires_at  INTEGER NOT NULL
	);
	CREATE INDEX IF NOT EXISTS idx_sync_keys_user ON sync_keys(user_id);
	CREATE INDEX IF NOT EXISTS idx_sync_keys_hash ON sync_keys(key_hash);`,
}

func RunMigrations(db *sql.DB) error {
	// Create schema_version table if not exists
	_, err := db.Exec(`CREATE TABLE IF NOT EXISTS schema_version (
		version INTEGER PRIMARY KEY,
		applied_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
	)`)
	if err != nil {
		return fmt.Errorf("failed to create schema_version table: %w", err)
	}

	var currentVersion int
	row := db.QueryRow(`SELECT COALESCE(MAX(version), 0) FROM schema_version`)
	if err := row.Scan(&currentVersion); err != nil {
		return fmt.Errorf("failed to get schema version: %w", err)
	}

	if currentVersion >= currentSchemaVersion {
		slog.Info("schema up to date", "version", currentVersion)
		return nil
	}

	for v := currentVersion + 1; v <= currentSchemaVersion; v++ {
		migration, ok := migrations[v]
		if !ok {
			return fmt.Errorf("missing migration for version %d", v)
		}

		tx, err := db.Begin()
		if err != nil {
			return fmt.Errorf("failed to begin migration %d: %w", v, err)
		}

		if _, err := tx.Exec(migration); err != nil {
			tx.Rollback()
			return fmt.Errorf("migration %d failed: %w", v, err)
		}

		if _, err := tx.Exec(`INSERT OR IGNORE INTO schema_version (version) VALUES (?)`, v); err != nil {
			tx.Rollback()
			return fmt.Errorf("failed to record migration %d: %w", v, err)
		}

		if err := tx.Commit(); err != nil {
			return fmt.Errorf("failed to commit migration %d: %w", v, err)
		}

		slog.Info("migration applied", "version", v)
	}

	return nil
}

func GetSchemaVersion(db *sql.DB) (int, error) {
	var version int
	err := db.QueryRow(`SELECT COALESCE(MAX(version), 0) FROM schema_version`).Scan(&version)
	return version, err
}

func CurrentSchemaVersion() int {
	return currentSchemaVersion
}
