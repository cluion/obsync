package main

import (
	"crypto/rand"
	"encoding/hex"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"strings"
	"syscall"

	"github.com/obsync/server/broadcaster"
	"github.com/obsync/server/handler"
	"github.com/obsync/server/middleware"
	"github.com/obsync/server/store"
	"golang.org/x/term"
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

	authStore, err := store.NewAuthStore(metaStore.DB())
	if err != nil {
		slog.Error("failed to initialize auth store", "error", err)
		os.Exit(1)
	}

	eventLogStore, err := store.NewEventLogStore(metaStore.DB())
	if err != nil {
		slog.Error("failed to initialize event log store", "error", err)
		os.Exit(1)
	}

	broadcastManager := broadcaster.NewManager(eventLogStore)

	if err := firstTimeSetup(authStore); err != nil {
		slog.Error("failed to create admin account", "error", err)
		os.Exit(1)
	}

	if cfg.Auth.JWTSecret == "" {
		secret, err := loadOrGenerateJWTSecret(cfg.Storage.DataDir)
		if err != nil {
			slog.Error("failed to setup JWT secret", "error", err)
			os.Exit(1)
		}
		cfg.Auth.JWTSecret = secret
	}

	mux := http.NewServeMux()

	versionHandler := &handler.VersionHandler{
		ServerVersion:          serverVersion,
		MinClientVersion:       cfg.Compatibility.MinClientVersion,
		APIVersion:             cfg.Compatibility.APIVersion,
		MinSupportedAPIVersion: cfg.Compatibility.MinSupportedAPIVersion,
	}
	mux.HandleFunc("GET /api/version", versionHandler.ServeHTTP)

	authHandler := handler.NewAuthHandler(authStore, cfg.Auth.JWTSecret)
	mux.HandleFunc("POST /api/auth/login", authHandler.Login)
	mux.HandleFunc("POST /api/auth/refresh", authHandler.Refresh)

	deviceHandler := handler.NewDeviceHandler(authStore)
	mux.HandleFunc("POST /api/devices", deviceHandler.Register)
	mux.HandleFunc("GET /api/devices", deviceHandler.List)
	mux.HandleFunc("DELETE /api/devices/{id}", deviceHandler.Revoke)

	fileHandler := handler.NewFileHandler(metaStore, cfg.Storage.DataDir)
	mux.HandleFunc("PUT /api/vault/{vault_id}/files/{path...}", fileHandler.Upload)
	mux.HandleFunc("GET /api/vault/{vault_id}/files/{path...}", fileHandler.Download)
	mux.HandleFunc("GET /api/vault/{vault_id}/metadata", fileHandler.ListMetadata)

	wsHandler := handler.NewWSHandler(broadcastManager, cfg.Auth.JWTSecret, authStore)
	mux.Handle("/ws/vault/{vault_id}", wsHandler)

	protected := middleware.JWTMiddleware(cfg.Auth.JWTSecret, []string{
		"/api/version",
		"/api/auth/login",
		"/api/auth/refresh",
	})

	srv := &http.Server{
		Addr:    cfg.Server.Listen,
		Handler: protected(mux),
	}

	slog.Info("server listening", "addr", cfg.Server.Listen)
	if err := srv.ListenAndServe(); err != nil {
		slog.Error("server stopped", "error", err)
		os.Exit(1)
	}

	_ = fmt.Sprintf("server %s", serverVersion)
}

func firstTimeSetup(authStore *store.AuthStore) error {
	hasUsers, err := authStore.HasUsers()
	if err != nil {
		return fmt.Errorf("failed to check users: %w", err)
	}
	if hasUsers {
		return nil
	}

	fmt.Print("Enter admin username: ")
	var username string
	fmt.Scanln(&username)
	username = strings.TrimSpace(username)
	if username == "" {
		return fmt.Errorf("username cannot be empty")
	}

	fmt.Print("Enter admin password: ")
	passwordBytes, err := term.ReadPassword(int(syscall.Stdin))
	fmt.Println()
	if err != nil {
		return fmt.Errorf("failed to read password: %w", err)
	}
	password := strings.TrimSpace(string(passwordBytes))
	if len(password) < 6 {
		return fmt.Errorf("password must be at least 6 characters")
	}

	_, err = authStore.CreateUser(username, password)
	if err != nil {
		return fmt.Errorf("failed to create admin: %w", err)
	}

	slog.Info("admin account created", "username", username)
	return nil
}

func loadOrGenerateJWTSecret(dataDir string) (string, error) {
	secretPath := dataDir + "/.jwt_secret"
	data, err := os.ReadFile(secretPath)
	if err == nil && len(data) > 0 {
		return strings.TrimSpace(string(data)), nil
	}

	secret := make([]byte, 32)
	if _, err := rand.Read(secret); err != nil {
		return "", fmt.Errorf("failed to generate JWT secret: %w", err)
	}

	encoded := hex.EncodeToString(secret)
	if err := os.WriteFile(secretPath, []byte(encoded+"\n"), 0600); err != nil {
		return "", fmt.Errorf("failed to save JWT secret: %w", err)
	}

	return encoded, nil
}
