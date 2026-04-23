package handler

import (
	"encoding/json"
	"net/http"
)

type VersionResponse struct {
	ServerVersion         string `json:"server_version"`
	MinClientVersion      string `json:"min_client_version"`
	APIVersion            int    `json:"api_version"`
	MinSupportedAPIVersion int   `json:"min_supported_api_version"`
}

type VersionHandler struct {
	ServerVersion          string
	MinClientVersion       string
	APIVersion             int
	MinSupportedAPIVersion int
}

func (h *VersionHandler) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	resp := VersionResponse{
		ServerVersion:          h.ServerVersion,
		MinClientVersion:       h.MinClientVersion,
		APIVersion:             h.APIVersion,
		MinSupportedAPIVersion: h.MinSupportedAPIVersion,
	}

	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(resp)
}
