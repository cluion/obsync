package store

import (
	"database/sql"
	"fmt"
)

type EventLog struct {
	Seq       int64  `json:"seq"`
	VaultID   string `json:"vault_id"`
	EventType string `json:"event_type"`
	Path      string `json:"path"`
	Rev       string `json:"rev,omitempty"`
	OldPath   string `json:"old_path,omitempty"`
	DeviceID  string `json:"device_id"`
	CreatedAt int64  `json:"created_at"`
}

type EventLogStore struct {
	db *sql.DB
}

func NewEventLogStore(db *sql.DB) (*EventLogStore, error) {
	if err := initEventLogSchema(db); err != nil {
		return nil, fmt.Errorf("failed to initialize event_log schema: %w", err)
	}
	return &EventLogStore{db: db}, nil
}

func initEventLogSchema(db *sql.DB) error {
	_, err := db.Exec(`
		CREATE TABLE IF NOT EXISTS event_log (
			seq         INTEGER PRIMARY KEY AUTOINCREMENT,
			vault_id    TEXT    NOT NULL,
			event_type  TEXT    NOT NULL,
			path        TEXT    NOT NULL,
			rev         TEXT    NOT NULL DEFAULT '',
			old_path    TEXT    NOT NULL DEFAULT '',
			device_id   TEXT    NOT NULL DEFAULT '',
			created_at  INTEGER NOT NULL DEFAULT 0
		);
		CREATE INDEX IF NOT EXISTS idx_event_log_vault_seq ON event_log(vault_id, seq);
	`)
	return err
}

func (s *EventLogStore) Insert(tx *sql.Tx, vaultID, eventType, path, rev, oldPath, deviceID string, createdAt int64) (int64, error) {
	var runner func(string, ...interface{}) (sql.Result, error)
	if tx != nil {
		runner = tx.Exec
	} else {
		runner = s.db.Exec
	}

	result, err := runner(
		`INSERT INTO event_log (vault_id, event_type, path, rev, old_path, device_id, created_at)
		 VALUES (?, ?, ?, ?, ?, ?, ?)`,
		vaultID, eventType, path, rev, oldPath, deviceID, createdAt,
	)
	if err != nil {
		return 0, fmt.Errorf("failed to insert event log: %w", err)
	}

	seq, err := result.LastInsertId()
	if err != nil {
		return 0, fmt.Errorf("failed to get last insert id: %w", err)
	}

	return seq, nil
}

func (s *EventLogStore) ListSince(vaultID string, afterSeq int64, limit int) ([]EventLog, error) {
	if limit <= 0 || limit > 1000 {
		limit = 1000
	}

	rows, err := s.db.Query(
		`SELECT seq, vault_id, event_type, path, rev, old_path, device_id, created_at
		 FROM event_log
		 WHERE vault_id = ? AND seq > ?
		 ORDER BY seq ASC
		 LIMIT ?`,
		vaultID, afterSeq, limit,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var events []EventLog
	for rows.Next() {
		var e EventLog
		if err := rows.Scan(&e.Seq, &e.VaultID, &e.EventType, &e.Path, &e.Rev, &e.OldPath, &e.DeviceID, &e.CreatedAt); err != nil {
			return nil, err
		}
		events = append(events, e)
	}
	return events, nil
}

func (s *EventLogStore) GetOldestSeq(vaultID string) (int64, error) {
	var seq sql.NullInt64
	err := s.db.QueryRow(
		"SELECT MIN(seq) FROM event_log WHERE vault_id = ?", vaultID,
	).Scan(&seq)
	if err != nil {
		return 0, err
	}
	if !seq.Valid {
		return 0, nil
	}
	return seq.Int64, nil
}

func (s *EventLogStore) GetLatestSeq(vaultID string) (int64, error) {
	var seq sql.NullInt64
	err := s.db.QueryRow(
		"SELECT MAX(seq) FROM event_log WHERE vault_id = ?", vaultID,
	).Scan(&seq)
	if err != nil {
		return 0, err
	}
	if !seq.Valid {
		return 0, nil
	}
	return seq.Int64, nil
}
