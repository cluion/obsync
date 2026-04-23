package handler

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestVersionHandler(t *testing.T) {
	h := &VersionHandler{
		ServerVersion:          "0.1.0",
		MinClientVersion:       "0.1.0",
		APIVersion:             1,
		MinSupportedAPIVersion: 1,
	}

	req := httptest.NewRequest(http.MethodGet, "/api/version", nil)
	w := httptest.NewRecorder()
	h.ServeHTTP(w, req)

	if w.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d", w.Code)
	}

	ct := w.Header().Get("Content-Type")
	if ct != "application/json" {
		t.Fatalf("expected application/json, got %s", ct)
	}

	var resp VersionResponse
	if err := json.NewDecoder(w.Body).Decode(&resp); err != nil {
		t.Fatalf("failed to decode response: %v", err)
	}

	if resp.ServerVersion != "0.1.0" {
		t.Errorf("expected server_version 0.1.0, got %s", resp.ServerVersion)
	}
	if resp.MinClientVersion != "0.1.0" {
		t.Errorf("expected min_client_version 0.1.0, got %s", resp.MinClientVersion)
	}
	if resp.APIVersion != 1 {
		t.Errorf("expected api_version 1, got %d", resp.APIVersion)
	}
	if resp.MinSupportedAPIVersion != 1 {
		t.Errorf("expected min_supported_api_version 1, got %d", resp.MinSupportedAPIVersion)
	}
}
