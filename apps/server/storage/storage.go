package storage

import (
	"fmt"
	"io"
	"os"
	"path/filepath"
)

type FileStorage interface {
	Write(vaultID, path string, data []byte) error
	Read(vaultID, path string) ([]byte, error)
	Delete(vaultID, path string) error
	Rename(vaultID, oldPath, newPath string) error
	Exists(vaultID, path string) bool
	HealthCheck() error
}

type DiskStorage struct {
	dataDir string
}

func NewDiskStorage(dataDir string) *DiskStorage {
	return &DiskStorage{dataDir: dataDir}
}

func (d *DiskStorage) vaultDir(vaultID string) string {
	return filepath.Join(d.dataDir, "files", vaultID)
}

func (d *DiskStorage) Write(vaultID, path string, data []byte) error {
	destPath := filepath.Join(d.vaultDir(vaultID), path)
	if err := os.MkdirAll(filepath.Dir(destPath), 0755); err != nil {
		return fmt.Errorf("failed to create directory: %w", err)
	}

	tmpPath := destPath + ".tmp"
	if err := os.WriteFile(tmpPath, data, 0644); err != nil {
		return fmt.Errorf("failed to write temp file: %w", err)
	}

	if err := os.Rename(tmpPath, destPath); err != nil {
		os.Remove(tmpPath)
		return fmt.Errorf("failed to rename temp file: %w", err)
	}

	return nil
}

func (d *DiskStorage) Read(vaultID, path string) ([]byte, error) {
	filePath := filepath.Join(d.vaultDir(vaultID), path)
	data, err := os.ReadFile(filePath)
	if err != nil {
		if os.IsNotExist(err) {
			return nil, fmt.Errorf("file not found")
		}
		return nil, fmt.Errorf("failed to read file: %w", err)
	}
	return data, nil
}

func (d *DiskStorage) Delete(vaultID, path string) error {
	filePath := filepath.Join(d.vaultDir(vaultID), path)
	err := os.Remove(filePath)
	if err != nil && !os.IsNotExist(err) {
		return fmt.Errorf("failed to delete file: %w", err)
	}
	return nil
}

func (d *DiskStorage) Rename(vaultID, oldPath, newPath string) error {
	oldFullPath := filepath.Join(d.vaultDir(vaultID), oldPath)
	newFullPath := filepath.Join(d.vaultDir(vaultID), newPath)

	if err := os.MkdirAll(filepath.Dir(newFullPath), 0755); err != nil {
		return fmt.Errorf("failed to create directory: %w", err)
	}

	if err := os.Rename(oldFullPath, newFullPath); err != nil {
		return fmt.Errorf("failed to rename file: %w", err)
	}
	return nil
}

func (d *DiskStorage) Exists(vaultID, path string) bool {
	filePath := filepath.Join(d.vaultDir(vaultID), path)
	_, err := os.Stat(filePath)
	return err == nil
}

func (d *DiskStorage) HealthCheck() error {
	if err := os.MkdirAll(d.dataDir, 0755); err != nil {
		return fmt.Errorf("data directory not accessible: %w", err)
	}
	return nil
}

func (d *DiskStorage) DataDir() string {
	return d.dataDir
}

// ReadAll streams all files from the storage backend for migration purposes.
func (d *DiskStorage) WalkFiles(vaultID string, fn func(relPath string, reader io.Reader) error) error {
	vaultDir := d.vaultDir(vaultID)
	return filepath.Walk(vaultDir, func(path string, info os.FileInfo, err error) error {
		if err != nil {
			return err
		}
		if info.IsDir() {
			return nil
		}

		relPath, err := filepath.Rel(vaultDir, path)
		if err != nil {
			return err
		}

		f, err := os.Open(path)
		if err != nil {
			return err
		}
		defer f.Close()

		return fn(relPath, f)
	})
}
