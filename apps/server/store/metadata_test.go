package store

import (
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

func setupTestStore(t *testing.T) *MetadataStore {
	t.Helper()
	dir := t.TempDir()
	dbPath := filepath.Join(dir, "test.db")
	s, err := NewMetadataStore(dbPath)
	if err != nil {
		t.Fatalf("failed to create store: %v", err)
	}
	t.Cleanup(func() { s.Close() })
	return s
}

func TestMetadataStore_CreateAndGet(t *testing.T) {
	s := setupTestStore(t)

	meta, err := s.Upsert("vault1", "notes/test.md", "abc123", 100, 1713769200, 0)
	if err != nil {
		t.Fatalf("upsert failed: %v", err)
	}

	if meta.RevCounter != 1 {
		t.Errorf("expected rev_counter 1, got %d", meta.RevCounter)
	}
	if meta.Hash != "abc123" {
		t.Errorf("expected hash abc123, got %s", meta.Hash)
	}

	got, err := s.Get("vault1", "notes/test.md")
	if err != nil {
		t.Fatalf("get failed: %v", err)
	}
	if got == nil {
		t.Fatal("expected metadata, got nil")
	}
	if got.RevCounter != 1 {
		t.Errorf("expected rev_counter 1, got %d", got.RevCounter)
	}
}

func TestMetadataStore_UpdateIncrementsCounter(t *testing.T) {
	s := setupTestStore(t)

	meta1, _ := s.Upsert("vault1", "notes/test.md", "hash1", 100, 1000, 0)
	if meta1.RevCounter != 1 {
		t.Fatalf("expected rev 1, got %d", meta1.RevCounter)
	}

	meta2, err := s.Upsert("vault1", "notes/test.md", "hash2", 200, 2000, 1)
	if err != nil {
		t.Fatalf("upsert failed: %v", err)
	}
	if meta2.RevCounter != 2 {
		t.Errorf("expected rev 2, got %d", meta2.RevCounter)
	}
	if meta2.Hash != "hash2" {
		t.Errorf("expected hash hash2, got %s", meta2.Hash)
	}
}

func TestMetadataStore_OCCConflict(t *testing.T) {
	s := setupTestStore(t)

	s.Upsert("vault1", "notes/test.md", "hash1", 100, 1000, 0)

	_, err := s.Upsert("vault1", "notes/test.md", "hash2", 200, 2000, 0)
	if err == nil {
		t.Fatal("expected OCC conflict error")
	}
}

func TestMetadataStore_List(t *testing.T) {
	s := setupTestStore(t)

	s.Upsert("vault1", "a.md", "h1", 10, 1000, 0)
	s.Upsert("vault1", "b.md", "h2", 20, 2000, 0)
	s.Upsert("vault1", "c.md", "h3", 30, 3000, 0)

	result, err := s.List("vault1", 0, 10)
	if err != nil {
		t.Fatalf("list failed: %v", err)
	}
	if len(result.Entries) != 3 {
		t.Errorf("expected 3 entries, got %d", len(result.Entries))
	}
	if result.HasMore {
		t.Error("expected has_more=false")
	}
}

func TestMetadataStore_ListPagination(t *testing.T) {
	s := setupTestStore(t)

	for i := 0; i < 5; i++ {
		s.Upsert("vault1", fmt.Sprintf("file%d.md", i), "hash", int64(i), int64(i*1000), 0)
	}

	result, err := s.List("vault1", 0, 3)
	if err != nil {
		t.Fatalf("list failed: %v", err)
	}
	if !result.HasMore {
		t.Error("expected has_more=true")
	}
	if len(result.Entries) != 3 {
		t.Errorf("expected 3 entries, got %d", len(result.Entries))
	}
}

func TestMetadataStore_GetNonExistent(t *testing.T) {
	s := setupTestStore(t)

	got, err := s.Get("vault1", "nonexistent.md")
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if got != nil {
		t.Error("expected nil for non-existent file")
	}
}

func TestMain(m *testing.M) {
	os.Exit(m.Run())
}
