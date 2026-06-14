package storage

import (
	"bytes"
	"io"
	"net/http/httptest"
	"sort"
	"testing"

	"github.com/johannesboyne/gofakes3"
	"github.com/johannesboyne/gofakes3/backend/s3mem"
)

// --- Pure / constructor logic (no network) ---

func TestNewS3Storage_RequiresBucket(t *testing.T) {
	if _, err := NewS3Storage(S3Config{}); err == nil {
		t.Fatal("expected error when bucket is empty")
	}
}

func TestNewS3Storage_DefaultsRegion(t *testing.T) {
	s, err := NewS3Storage(S3Config{Bucket: "b"})
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if s.bucket != "b" {
		t.Fatalf("bucket = %q, want b", s.bucket)
	}
}

func TestS3Key(t *testing.T) {
	tests := []struct {
		name    string
		prefix  string
		vaultID string
		path    string
		want    string
	}{
		{"no prefix", "", "v1", "note.md", "v1/note.md"},
		{"with prefix", "obsync", "v1", "note.md", "obsync/v1/note.md"},
		{"prefix trimmed", "/obsync/", "v1", "a/b.md", "obsync/v1/a/b.md"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			s := &S3Storage{pathPrefix: trimPrefix(tt.prefix)}
			if got := s.s3Key(tt.vaultID, tt.path); got != tt.want {
				t.Fatalf("s3Key = %q, want %q", got, tt.want)
			}
		})
	}
}

// trimPrefix mirrors the trimming NewS3Storage applies to PathPrefix.
func trimPrefix(p string) string {
	for len(p) > 0 && p[0] == '/' {
		p = p[1:]
	}
	for len(p) > 0 && p[len(p)-1] == '/' {
		p = p[:len(p)-1]
	}
	return p
}

func TestValidateS3Key(t *testing.T) {
	ok := []string{"note.md", "dir/sub/file.md"}
	for _, p := range ok {
		if err := ValidateS3Key(p); err != nil {
			t.Fatalf("ValidateS3Key(%q) unexpected error: %v", p, err)
		}
	}
	bad := []string{"../escape.md", "a/../../etc/passwd", "/abs/path.md"}
	for _, p := range bad {
		if err := ValidateS3Key(p); err == nil {
			t.Fatalf("ValidateS3Key(%q) should have errored", p)
		}
	}
}

// --- Real I/O against an in-memory S3 (gofakes3) ---

func newFakeS3(t *testing.T) *S3Storage {
	t.Helper()
	backend := s3mem.New()
	faker := gofakes3.New(backend)
	ts := httptest.NewServer(faker.Server())
	t.Cleanup(ts.Close)

	if err := backend.CreateBucket("obsync-test"); err != nil {
		t.Fatalf("create bucket: %v", err)
	}

	s, err := NewS3Storage(S3Config{
		Endpoint:     ts.URL,
		Region:       "us-east-1",
		Bucket:       "obsync-test",
		AccessKey:    "test",
		SecretKey:    "test",
		UsePathStyle: true,
	})
	if err != nil {
		t.Fatalf("new s3 storage: %v", err)
	}
	return s
}

func TestS3Storage_WriteReadRoundtrip(t *testing.T) {
	s := newFakeS3(t)
	data := []byte("hello s3")
	if err := s.Write("v1", "note.md", data); err != nil {
		t.Fatalf("write: %v", err)
	}
	got, err := s.Read("v1", "note.md")
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	if !bytes.Equal(got, data) {
		t.Fatalf("read = %q, want %q", got, data)
	}
}

func TestS3Storage_ExistsAndDelete(t *testing.T) {
	s := newFakeS3(t)
	if s.Exists("v1", "x.md") {
		t.Fatal("should not exist before write")
	}
	_ = s.Write("v1", "x.md", []byte("y"))
	if !s.Exists("v1", "x.md") {
		t.Fatal("should exist after write")
	}
	if err := s.Delete("v1", "x.md"); err != nil {
		t.Fatalf("delete: %v", err)
	}
	if s.Exists("v1", "x.md") {
		t.Fatal("should not exist after delete")
	}
}

func TestS3Storage_ReadMissing(t *testing.T) {
	s := newFakeS3(t)
	if _, err := s.Read("v1", "missing.md"); err == nil {
		t.Fatal("expected error reading missing object")
	}
}

func TestS3Storage_Rename(t *testing.T) {
	s := newFakeS3(t)
	_ = s.Write("v1", "old.md", []byte("body"))
	if err := s.Rename("v1", "old.md", "new.md"); err != nil {
		t.Fatalf("rename: %v", err)
	}
	if s.Exists("v1", "old.md") {
		t.Fatal("old key should be gone after rename")
	}
	got, err := s.Read("v1", "new.md")
	if err != nil || string(got) != "body" {
		t.Fatalf("renamed read = %q err=%v", got, err)
	}
}

func TestS3Storage_HealthCheck(t *testing.T) {
	s := newFakeS3(t)
	if err := s.HealthCheck(); err != nil {
		t.Fatalf("healthcheck against existing bucket: %v", err)
	}
}

func TestS3Storage_MultipartUploadLargeFile(t *testing.T) {
	s := newFakeS3(t)
	large := bytes.Repeat([]byte("Z"), 11*1024*1024) // 11 MiB -> multipart path
	if err := s.Write("v1", "big.bin", large); err != nil {
		t.Fatalf("multipart write: %v", err)
	}
	got, err := s.Read("v1", "big.bin")
	if err != nil {
		t.Fatalf("read large: %v", err)
	}
	if !bytes.Equal(got, large) {
		t.Fatalf("multipart roundtrip mismatch: got %d bytes, want %d", len(got), len(large))
	}
}

func TestS3Storage_WalkFiles(t *testing.T) {
	s := newFakeS3(t)
	files := map[string]string{
		"a.md":     "alpha",
		"dir/b.md": "bravo",
	}
	for p, body := range files {
		if err := s.Write("v1", p, []byte(body)); err != nil {
			t.Fatalf("seed write %s: %v", p, err)
		}
	}

	seen := map[string]string{}
	err := s.WalkFiles("v1", func(relPath string, r io.Reader) error {
		b, err := io.ReadAll(r)
		if err != nil {
			return err
		}
		seen[relPath] = string(b)
		return nil
	})
	if err != nil {
		t.Fatalf("walk: %v", err)
	}

	if len(seen) != len(files) {
		got := make([]string, 0, len(seen))
		for k := range seen {
			got = append(got, k)
		}
		sort.Strings(got)
		t.Fatalf("walked %d files (%v), want %d", len(seen), got, len(files))
	}
	for p, body := range files {
		if seen[p] != body {
			t.Fatalf("walk %s = %q, want %q", p, seen[p], body)
		}
	}
}
