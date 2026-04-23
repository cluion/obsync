package store

import (
	"database/sql"
	"testing"
	"time"

	_ "github.com/mattn/go-sqlite3"
)

func setupEventLogTestDB(t *testing.T) (*sql.DB, *EventLogStore) {
	t.Helper()
	db, err := sql.Open("sqlite3", ":memory:?_journal_mode=WAL&_foreign_keys=ON")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })

	es, err := NewEventLogStore(db)
	if err != nil {
		t.Fatal(err)
	}
	return db, es
}

func TestEventLogInsert(t *testing.T) {
	_, es := setupEventLogTestDB(t)

	seq, err := es.Insert(nil, "vault1", "upload", "test.md", "v1_abc", "", "dev1", time.Now().Unix())
	if err != nil {
		t.Fatal(err)
	}
	if seq != 1 {
		t.Errorf("expected seq 1, got %d", seq)
	}

	seq2, _ := es.Insert(nil, "vault1", "upload", "test2.md", "v2_def", "", "dev1", time.Now().Unix())
	if seq2 != 2 {
		t.Errorf("expected seq 2, got %d", seq2)
	}
}

func TestEventLogListSince(t *testing.T) {
	_, es := setupEventLogTestDB(t)

	es.Insert(nil, "vault1", "upload", "f1.md", "v1", "", "dev1", 1)
	es.Insert(nil, "vault1", "upload", "f2.md", "v2", "", "dev1", 2)
	es.Insert(nil, "vault1", "delete", "f3.md", "", "", "dev1", 3)

	events, err := es.ListSince("vault1", 0, 100)
	if err != nil {
		t.Fatal(err)
	}
	if len(events) != 3 {
		t.Errorf("expected 3 events, got %d", len(events))
	}

	events, err = es.ListSince("vault1", 1, 100)
	if err != nil {
		t.Fatal(err)
	}
	if len(events) != 2 {
		t.Errorf("expected 2 events after seq 1, got %d", len(events))
	}

	events, _ = es.ListSince("vault1", 3, 100)
	if len(events) != 0 {
		t.Errorf("expected 0 events after seq 3, got %d", len(events))
	}
}

func TestEventLogGetOldestSeq(t *testing.T) {
	_, es := setupEventLogTestDB(t)

	seq, err := es.GetOldestSeq("vault1")
	if err != nil {
		t.Fatal(err)
	}
	if seq != 0 {
		t.Errorf("expected 0 for empty vault, got %d", seq)
	}

	es.Insert(nil, "vault1", "upload", "f1.md", "v1", "", "dev1", 1)
	seq, _ = es.GetOldestSeq("vault1")
	if seq != 1 {
		t.Errorf("expected oldest seq 1, got %d", seq)
	}
}

func TestEventLogGetLatestSeq(t *testing.T) {
	_, es := setupEventLogTestDB(t)

	seq, _ := es.GetLatestSeq("vault1")
	if seq != 0 {
		t.Errorf("expected 0 for empty vault, got %d", seq)
	}

	es.Insert(nil, "vault1", "upload", "f1.md", "v1", "", "dev1", 1)
	es.Insert(nil, "vault1", "upload", "f2.md", "v2", "", "dev1", 2)

	seq, _ = es.GetLatestSeq("vault1")
	if seq != 2 {
		t.Errorf("expected latest seq 2, got %d", seq)
	}
}

func TestEventLogListDifferentVaults(t *testing.T) {
	_, es := setupEventLogTestDB(t)

	es.Insert(nil, "vault1", "upload", "f1.md", "v1", "", "dev1", 1)
	es.Insert(nil, "vault2", "upload", "f2.md", "v1", "", "dev1", 2)

	events, _ := es.ListSince("vault1", 0, 100)
	if len(events) != 1 {
		t.Errorf("expected 1 event for vault1, got %d", len(events))
	}

	events, _ = es.ListSince("vault2", 0, 100)
	if len(events) != 1 {
		t.Errorf("expected 1 event for vault2, got %d", len(events))
	}
}
