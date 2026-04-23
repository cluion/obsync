package main

import (
	"fmt"
	"log/slog"
	"net/http"
	"os"

	"github.com/obsync/server/handler"
	"github.com/obsync/server/store"
)

var serverVersion = "0.1.0-dev"

func main() {
	cfg, err := LoadConfig("config.toml")
	if err != nil {
		slog.Error("failed to load config", "error", err)
		os.Exit(1)
	}

	logger := slog.New(slog.NewTextHandler(os.Stdout, &slog.HandlerOptions{Level: slog.LevelInfo}))
	slog.SetDefault(logger)

	slog.Info("starting obsync server", "version", serverVersion, "listen", cfg.Server.Listen)

	if err := os.MkdirAll(cfg.Storage.DataDir, 0755); err != nil {
		slog.Error("failed to create data directory", "path", cfg.Storage.DataDir, "error", err)
		os.Exit(1)
	}

	metaStore, err := store.NewMetadataStore(cfg.Storage.DBPath)
	if err != nil {
		slog.Error("failed to initialize metadata store", "error", err)
		os.Exit(1)
	}
	defer metaStore.Close()

	mux := http.NewServeMux()

	versionHandler := &handler.VersionHandler{
		ServerVersion:          serverVersion,
		MinClientVersion:       cfg.Compatibility.MinClientVersion,
		APIVersion:             cfg.Compatibility.APIVersion,
		MinSupportedAPIVersion: cfg.Compatibility.MinSupportedAPIVersion,
	}
	mux.HandleFunc("GET /api/version", versionHandler.ServeHTTP)

	fileHandler := handler.NewFileHandler(metaStore, cfg.Storage.DataDir)
	mux.HandleFunc("PUT /api/vault/{vault_id}/files/{path...}", fileHandler.Upload)
	mux.HandleFunc("GET /api/vault/{vault_id}/files/{path...}", fileHandler.Download)
	mux.HandleFunc("GET /api/vault/{vault_id}/metadata", fileHandler.ListMetadata)

	srv := &http.Server{
		Addr:    cfg.Server.Listen,
		Handler: mux,
	}

	slog.Info("server listening", "addr", cfg.Server.Listen)
	if err := srv.ListenAndServe(); err != nil {
		slog.Error("server stopped", "error", err)
		os.Exit(1)
	}

	_ = fmt.Sprintf("server %s", serverVersion)
}
