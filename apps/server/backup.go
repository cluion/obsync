package main

import (
	"archive/tar"
	"compress/gzip"
	"database/sql"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/obsync/server/store"
)

func dumpDatabase(db *sql.DB) ([]byte, error) {
	rows, err := db.Query("SELECT sql FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
	if err != nil {
		return nil, fmt.Errorf("failed to query schema: %w", err)
	}
	defer rows.Close()

	var schemaStatements []string
	for rows.Next() {
		var stmt string
		if err := rows.Scan(&stmt); err != nil {
			return nil, err
		}
		schemaStatements = append(schemaStatements, stmt+";")
	}

	tables := []string{"file_metadata", "users", "devices", "refresh_tokens", "event_log", "config", "schema_version", "event_cursor", "backup_history"}
	var dataStatements []string

	for _, table := range tables {
		dataRows, err := db.Query(fmt.Sprintf("SELECT * FROM %s", table))
		if err != nil {
			continue // table might not exist
		}
		cols, _ := dataRows.Columns()

		for dataRows.Next() {
			vals := make([]interface{}, len(cols))
			ptrs := make([]interface{}, len(cols))
			for i := range vals {
				ptrs[i] = &vals[i]
			}
			if err := dataRows.Scan(ptrs...); err != nil {
				dataRows.Close()
				continue
			}

			var valStrs []string
			for _, v := range vals {
				switch tv := v.(type) {
				case string:
					valStrs = append(valStrs, fmt.Sprintf("'%s'", strings.ReplaceAll(tv, "'", "''")))
				case int64:
					valStrs = append(valStrs, fmt.Sprintf("%d", tv))
				case []byte:
					valStrs = append(valStrs, fmt.Sprintf("'%s'", strings.ReplaceAll(string(tv), "'", "''")))
				case nil:
					valStrs = append(valStrs, "NULL")
				default:
					valStrs = append(valStrs, fmt.Sprintf("'%v'", tv))
				}
			}
			colNames := strings.Join(cols, ", ")
			valValues := strings.Join(valStrs, ", ")
			dataStatements = append(dataStatements, fmt.Sprintf("INSERT OR IGNORE INTO %s (%s) VALUES (%s);", table, colNames, valValues))
		}
		dataRows.Close()
	}

	var dump strings.Builder
	for _, s := range schemaStatements {
		dump.WriteString(s + "\n")
	}
	for _, s := range dataStatements {
		dump.WriteString(s + "\n")
	}

	return []byte(dump.String()), nil
}

func createBackupArchive(outputPath string, dbDump []byte, filesDir string, manifest map[string]interface{}) error {
	if err := os.MkdirAll(filepath.Dir(outputPath), 0755); err != nil {
		return err
	}

	f, err := os.Create(outputPath)
	if err != nil {
		return err
	}
	defer f.Close()

	gw := gzip.NewWriter(f)
	defer gw.Close()
	tw := tar.NewWriter(gw)
	defer tw.Close()

	// Write manifest
	manifestData, _ := json.MarshalIndent(manifest, "", "  ")
	if err := writeTarFile(tw, "manifest.json", manifestData); err != nil {
		return err
	}

	// Write database dump
	if err := writeTarFile(tw, "database.sql", dbDump); err != nil {
		return err
	}

	// Write vault files
	if _, err := os.Stat(filesDir); err == nil {
		err := filepath.Walk(filesDir, func(path string, info os.FileInfo, err error) error {
			if err != nil || info.IsDir() {
				return err
			}
			relPath, err := filepath.Rel(filepath.Dir(filesDir), path)
			if err != nil {
				return err
			}
			data, err := os.ReadFile(path)
			if err != nil {
				return err
			}
			return writeTarFile(tw, relPath, data)
		})
		if err != nil {
			return err
		}
	}

	return nil
}

func writeTarFile(tw *tar.Writer, name string, data []byte) error {
	hdr := &tar.Header{
		Name: name,
		Mode: 0644,
		Size: int64(len(data)),
	}
	if err := tw.WriteHeader(hdr); err != nil {
		return err
	}
	_, err := tw.Write(data)
	return err
}

func restoreBackup(inputPath string, dataDir string, dbPath string) error {
	f, err := os.Open(inputPath)
	if err != nil {
		return err
	}
	defer f.Close()

	gr, err := gzip.NewReader(f)
	if err != nil {
		return err
	}
	defer gr.Close()

	tr := tar.NewReader(gr)

	// Read all files from archive into memory
	files := make(map[string][]byte)
	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			break
		}
		if err != nil {
			return err
		}
		data, err := io.ReadAll(tr)
		if err != nil {
			return err
		}
		files[hdr.Name] = data
	}

	// Check manifest
	if manifestData, ok := files["manifest.json"]; ok {
		var manifest map[string]interface{}
		json.Unmarshal(manifestData, &manifest)
		fmt.Printf("Backup version: %v\n", manifest["version"])
		fmt.Printf("Backup timestamp: %v\n", manifest["timestamp"])
	}

	// Restore database
	if dbDump, ok := files["database.sql"]; ok {
		os.Remove(dbPath)
		db, err := sql.Open("sqlite3", dbPath)
		if err != nil {
			return err
		}
		_, err = db.Exec(string(dbDump))
		db.Close()
		if err != nil {
			return fmt.Errorf("failed to restore database: %w", err)
		}
	}

	// Restore files
	for name, data := range files {
		if name == "manifest.json" || name == "database.sql" {
			continue
		}
		destPath := filepath.Join(dataDir, name)
		if err := os.MkdirAll(filepath.Dir(destPath), 0755); err != nil {
			return err
		}
		if err := os.WriteFile(destPath, data, 0644); err != nil {
			return err
		}
	}

	// Run migrations
	db, err := sql.Open("sqlite3", dbPath)
	if err == nil {
		store.RunMigrations(db)
		db.Close()
	}

	return nil
}

func exportVault(metaStore *store.MetadataStore, dataDir string, vaultID string, outputPath string) error {
	f, err := os.Create(outputPath)
	if err != nil {
		return err
	}
	defer f.Close()

	gw := gzip.NewWriter(f)
	defer gw.Close()
	tw := tar.NewWriter(gw)
	defer tw.Close()

	// Export metadata
	var allEntries []map[string]interface{}
	cursor := int64(0)
	for {
		result, err := metaStore.List(vaultID, cursor, 1000)
		if err != nil {
			return err
		}
		for _, e := range result.Entries {
			allEntries = append(allEntries, map[string]interface{}{
				"path":        e.Path,
				"rev_counter": e.RevCounter,
				"hash":        e.Hash,
				"size":        e.Size,
				"mtime":       e.Mtime,
			})
		}
		if !result.HasMore {
			break
		}
		cursor = result.NextCursor
	}

	metaData, _ := json.MarshalIndent(map[string]interface{}{
		"vault_id": vaultID,
		"entries":  allEntries,
		"count":    len(allEntries),
	}, "", "  ")
	writeTarFile(tw, "metadata.json", metaData)

	// Export files
	filesDir := filepath.Join(dataDir, "files", vaultID)
	if _, err := os.Stat(filesDir); err == nil {
		filepath.Walk(filesDir, func(path string, info os.FileInfo, err error) error {
			if err != nil || info.IsDir() {
				return err
			}
			relPath, _ := filepath.Rel(filesDir, path)
			data, err := os.ReadFile(path)
			if err != nil {
				return err
			}
			return writeTarFile(tw, "files/"+relPath, data)
		})
	}

	return nil
}

func importVault(metaStore *store.MetadataStore, dataDir string, vaultID string, inputPath string) error {
	f, err := os.Open(inputPath)
	if err != nil {
		return err
	}
	defer f.Close()

	gr, err := gzip.NewReader(f)
	if err != nil {
		return err
	}
	defer gr.Close()

	tr := tar.NewReader(gr)

	type metaEntry struct {
		Path       string `json:"path"`
		RevCounter int    `json:"rev_counter"`
		Hash       string `json:"hash"`
		Size       int64  `json:"size"`
		Mtime      int64  `json:"mtime"`
	}

	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			break
		}
		if err != nil {
			return err
		}

		data, err := io.ReadAll(tr)
		if err != nil {
			return err
		}

		if hdr.Name == "metadata.json" {
			var result struct {
				Entries []metaEntry `json:"entries"`
			}
			json.Unmarshal(data, &result)

			imported := 0
			for _, entry := range result.Entries {
				_, err := metaStore.Upsert(vaultID, entry.Path, entry.Hash, entry.Size, entry.Mtime, 0)
				if err == nil {
					imported++
				}
			}
			fmt.Printf("Imported %d/%d metadata entries\n", imported, len(result.Entries))
		} else if strings.HasPrefix(hdr.Name, "files/") {
			relPath := strings.TrimPrefix(hdr.Name, "files/")
			destPath := filepath.Join(dataDir, "files", vaultID, relPath)
			os.MkdirAll(filepath.Dir(destPath), 0755)
			os.WriteFile(destPath, data, 0644)
		}
	}

	return nil
}
