package util

import (
	"fmt"
	"path/filepath"
	"strings"
)

func SanitizePath(rawPath, vaultRoot string) (string, error) {
	if strings.ContainsRune(rawPath, '\x00') {
		return "", fmt.Errorf("null byte in path")
	}

	if strings.HasPrefix(rawPath, "/") || len(rawPath) >= 2 && rawPath[1] == ':' {
		return "", fmt.Errorf("absolute path rejected")
	}

	if strings.Contains(rawPath, "..") {
		return "", fmt.Errorf("path traversal detected")
	}

	normalized := filepath.Clean(rawPath)

	fullPath := filepath.Join(vaultRoot, normalized)
	if !strings.HasPrefix(fullPath, vaultRoot+string(filepath.Separator)) && fullPath != vaultRoot {
		return "", fmt.Errorf("path escapes vault boundary")
	}

	return normalized, nil
}
