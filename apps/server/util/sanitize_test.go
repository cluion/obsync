package util

import "testing"

func TestSanitizePath(t *testing.T) {
	tests := []struct {
		name      string
		input     string
		vaultRoot string
		want      string
		wantErr   bool
	}{
		{"valid path", "notes/daily/2026.md", "/vault", "notes/daily/2026.md", false},
		{"dot slash collapse", "notes/./meeting.md", "/vault", "notes/meeting.md", false},
		{"double slash", "notes//double//slash.md", "/vault", "notes/double/slash.md", false},
		{"traversal", "../../etc/passwd", "/vault", "", true},
		{"null byte", "file.md\x00.exe", "/vault", "", true},
		{"absolute unix", "/etc/shadow", "/vault", "", true},
		{"traversal in middle", "notes/../private/secret.md", "/vault", "", true},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			got, err := SanitizePath(tt.input, tt.vaultRoot)
			if tt.wantErr {
				if err == nil {
					t.Errorf("expected error, got nil")
				}
			} else {
				if err != nil {
					t.Errorf("unexpected error: %v", err)
				}
				if got != tt.want {
					t.Errorf("expected %q, got %q", tt.want, got)
				}
			}
		})
	}
}
