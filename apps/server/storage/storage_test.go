package storage

import (
	"bytes"
	"io"
	"os"
	"path/filepath"
	"sort"
	"testing"
)

func newDiskStorage(t *testing.T) *DiskStorage {
	t.Helper()
	return NewDiskStorage(t.TempDir())
}

func TestDiskStorage_WriteReadRoundtrip(t *testing.T) {
	d := newDiskStorage(t)
	data := []byte("hello obsidian")

	if err := d.Write("vault1", "note.md", data); err != nil {
		t.Fatalf("write: %v", err)
	}
	got, err := d.Read("vault1", "note.md")
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	if !bytes.Equal(got, data) {
		t.Fatalf("read = %q, want %q", got, data)
	}
}

func TestDiskStorage_WriteCreatesNestedDirs(t *testing.T) {
	d := newDiskStorage(t)
	if err := d.Write("v", "a/b/c/deep.md", []byte("x")); err != nil {
		t.Fatalf("write nested: %v", err)
	}
	if !d.Exists("v", "a/b/c/deep.md") {
		t.Fatal("nested file should exist after write")
	}
}

func TestDiskStorage_WriteIsAtomic_NoTmpLeftover(t *testing.T) {
	d := newDiskStorage(t)
	if err := d.Write("v", "note.md", []byte("data")); err != nil {
		t.Fatalf("write: %v", err)
	}
	// The temp file used during atomic write must not survive.
	tmp := filepath.Join(d.vaultDir("v"), "note.md.tmp")
	if _, err := os.Stat(tmp); !os.IsNotExist(err) {
		t.Fatalf("temp file should not remain, stat err = %v", err)
	}
}

func TestDiskStorage_WriteOverwrites(t *testing.T) {
	d := newDiskStorage(t)
	_ = d.Write("v", "n.md", []byte("first"))
	if err := d.Write("v", "n.md", []byte("second")); err != nil {
		t.Fatalf("overwrite: %v", err)
	}
	got, _ := d.Read("v", "n.md")
	if string(got) != "second" {
		t.Fatalf("overwrite read = %q, want %q", got, "second")
	}
}

func TestDiskStorage_ReadNotFound(t *testing.T) {
	d := newDiskStorage(t)
	if _, err := d.Read("v", "missing.md"); err == nil {
		t.Fatal("expected error reading missing file")
	}
}

func TestDiskStorage_DeleteIsIdempotent(t *testing.T) {
	d := newDiskStorage(t)
	_ = d.Write("v", "n.md", []byte("x"))
	if err := d.Delete("v", "n.md"); err != nil {
		t.Fatalf("delete existing: %v", err)
	}
	if d.Exists("v", "n.md") {
		t.Fatal("file should be gone after delete")
	}
	// Deleting a non-existent file must not error.
	if err := d.Delete("v", "n.md"); err != nil {
		t.Fatalf("delete missing should be no-op, got: %v", err)
	}
}

func TestDiskStorage_Rename(t *testing.T) {
	d := newDiskStorage(t)
	_ = d.Write("v", "old.md", []byte("body"))
	if err := d.Rename("v", "old.md", "sub/new.md"); err != nil {
		t.Fatalf("rename: %v", err)
	}
	if d.Exists("v", "old.md") {
		t.Fatal("old path should not exist after rename")
	}
	got, err := d.Read("v", "sub/new.md")
	if err != nil || string(got) != "body" {
		t.Fatalf("renamed read = %q err=%v", got, err)
	}
}

func TestDiskStorage_Exists(t *testing.T) {
	d := newDiskStorage(t)
	if d.Exists("v", "nope.md") {
		t.Fatal("Exists should be false for missing file")
	}
	_ = d.Write("v", "yes.md", []byte("x"))
	if !d.Exists("v", "yes.md") {
		t.Fatal("Exists should be true after write")
	}
}

func TestDiskStorage_HealthCheck(t *testing.T) {
	d := newDiskStorage(t)
	if err := d.HealthCheck(); err != nil {
		t.Fatalf("healthcheck on writable dir: %v", err)
	}
}

func TestDiskStorage_LargeFile(t *testing.T) {
	d := newDiskStorage(t)
	large := bytes.Repeat([]byte("A"), 6*1024*1024) // 6 MiB
	if err := d.Write("v", "big.bin", large); err != nil {
		t.Fatalf("write large: %v", err)
	}
	got, err := d.Read("v", "big.bin")
	if err != nil {
		t.Fatalf("read large: %v", err)
	}
	if len(got) != len(large) {
		t.Fatalf("large read len = %d, want %d", len(got), len(large))
	}
}

func TestDiskStorage_WalkFiles(t *testing.T) {
	d := newDiskStorage(t)
	files := map[string]string{
		"a.md":       "alpha",
		"dir/b.md":   "bravo",
		"dir/c/d.md": "delta",
	}
	for p, body := range files {
		if err := d.Write("v", p, []byte(body)); err != nil {
			t.Fatalf("seed write %s: %v", p, err)
		}
	}

	seen := map[string]string{}
	err := d.WalkFiles("v", func(relPath string, r io.Reader) error {
		b, err := io.ReadAll(r)
		if err != nil {
			return err
		}
		seen[filepath.ToSlash(relPath)] = string(b)
		return nil
	})
	if err != nil {
		t.Fatalf("walk: %v", err)
	}

	if len(seen) != len(files) {
		gotPaths := make([]string, 0, len(seen))
		for k := range seen {
			gotPaths = append(gotPaths, k)
		}
		sort.Strings(gotPaths)
		t.Fatalf("walked %d files (%v), want %d", len(seen), gotPaths, len(files))
	}
	for p, body := range files {
		if seen[p] != body {
			t.Fatalf("walk %s = %q, want %q", p, seen[p], body)
		}
	}
}
