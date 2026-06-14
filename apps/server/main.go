package main

import (
	"crypto/rand"
	"encoding/hex"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/obsync/server/broadcaster"
	"github.com/obsync/server/handler"
	"github.com/obsync/server/middleware"
	"github.com/obsync/server/storage"
	"github.com/obsync/server/store"
	"golang.org/x/term"
)

var serverVersion = "0.1.0-dev"

func main() {
	if len(os.Args) > 1 {
		switch os.Args[1] {
		case "backup":
			cmdBackup()
			return
		case "restore":
			cmdRestore()
			return
		case "migrate":
			cmdMigrate()
			return
		case "export":
			cmdExport()
			return
		case "import":
			cmdImport()
			return
		}
	}

	cfg, err := LoadConfig("config.toml")
	if err != nil {
		slog.Error("failed to load config", "error", err)
		os.Exit(1)
	}

	logLevel := slog.LevelInfo
	switch strings.ToLower(os.Getenv("OBSYNC_LOG_LEVEL")) {
	case "debug":
		logLevel = slog.LevelDebug
	case "warn":
		logLevel = slog.LevelWarn
	case "error":
		logLevel = slog.LevelError
	}
	logger := slog.New(slog.NewTextHandler(os.Stdout, &slog.HandlerOptions{Level: logLevel}))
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

	if err := store.RunMigrations(metaStore.DB()); err != nil {
		slog.Error("failed to run migrations", "error", err)
		os.Exit(1)
	}

	broadcastManager := broadcaster.NewManager(eventLogStore)

	if err := firstTimeSetup(authStore); err != nil {
		slog.Error("failed to create admin account", "error", err)
		os.Exit(1)
	}

	// Initialize storage backend
	var fileStorage storage.FileStorage
	switch cfg.Storage.Backend {
	case "s3":
		s3Storage, err := storage.NewS3Storage(storage.S3Config{
			Endpoint:     cfg.Storage.S3.Endpoint,
			Region:       cfg.Storage.S3.Region,
			Bucket:       cfg.Storage.S3.Bucket,
			AccessKey:    cfg.Storage.S3.AccessKey,
			SecretKey:    cfg.Storage.S3.SecretKey,
			PathPrefix:   cfg.Storage.S3.PathPrefix,
			UsePathStyle: cfg.Storage.S3.UsePathStyle,
		})
		if err != nil {
			slog.Error("failed to initialize S3 storage", "error", err)
			os.Exit(1)
		}
		if err := s3Storage.HealthCheck(); err != nil {
			slog.Error("S3 health check failed", "error", err)
			os.Exit(1)
		}
		fileStorage = s3Storage
		slog.Info("using S3 storage backend", "bucket", cfg.Storage.S3.Bucket)
	default:
		fileStorage = storage.NewDiskStorage(cfg.Storage.DataDir)
		slog.Info("using disk storage backend", "data_dir", cfg.Storage.DataDir)
	}

	diskMonitor := store.NewDiskMonitor(cfg.Storage.DataDir, cfg.Storage.MinFreeMB)
	diskMonitor.Start()
	defer diskMonitor.Stop()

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

	syncKeyStore, err := store.NewSyncKeyStore(metaStore.DB())
	if err != nil {
		slog.Error("failed to initialize sync key store", "error", err)
		os.Exit(1)
	}

	syncKeyHandler := handler.NewSyncKeyHandler(syncKeyStore, authStore, cfg.Auth.JWTSecret)
	mux.HandleFunc("POST /api/sync-keys/generate", syncKeyHandler.Generate)
	mux.HandleFunc("GET /api/sync-keys", syncKeyHandler.List)
	mux.HandleFunc("POST /api/sync-keys/revoke", syncKeyHandler.Revoke)
	mux.HandleFunc("POST /api/sync-keys/pair", syncKeyHandler.Pair)

	deviceHandler := handler.NewDeviceHandler(authStore)
	mux.HandleFunc("POST /api/devices", deviceHandler.Register)
	mux.HandleFunc("GET /api/devices", deviceHandler.List)
	mux.HandleFunc("DELETE /api/devices/{id}", deviceHandler.Revoke)

	fileHandler := handler.NewFileHandler(metaStore, fileStorage, cfg.Storage.DataDir, diskMonitor)
	mux.HandleFunc("PUT /api/vault/{vault_id}/files/{path...}", fileHandler.Upload)
	mux.HandleFunc("GET /api/vault/{vault_id}/files/{path...}", fileHandler.Download)
	mux.HandleFunc("DELETE /api/vault/{vault_id}/files/{path...}", fileHandler.Delete)
	mux.HandleFunc("GET /api/vault/{vault_id}/metadata", fileHandler.ListMetadata)

	// Rename endpoint
	renameHandler := handler.NewRenameHandlerWithBroadcast(metaStore, eventLogStore, broadcastManager, fileStorage, cfg.Storage.DataDir)
	mux.HandleFunc("POST /api/vault/{vault_id}/rename", renameHandler.Rename)

	wsHandler := handler.NewWSHandler(broadcastManager, cfg.Auth.JWTSecret, authStore)
	mux.Handle("/ws/vault/{vault_id}", wsHandler)

	// Disk status (admin)
	diskHandler := handler.NewDiskHandler(diskMonitor)
	mux.HandleFunc("GET /api/status/disk", diskHandler.Status)

	// Export/Import
	exportHandler := handler.NewExportHandler(metaStore)
	mux.HandleFunc("GET /api/export/metadata", exportHandler.ExportMetadata)
	mux.HandleFunc("POST /api/import/metadata", exportHandler.ImportMetadata)

	// Health endpoint (public, no auth)
	healthHandler := handler.NewHealthHandler(metaStore.DB(), cfg.Storage.DataDir)
	mux.HandleFunc("GET /api/health", healthHandler.ServeHTTP)

	protected := middleware.JWTMiddleware(cfg.Auth.JWTSecret, []string{
		"/api/version",
		"/api/auth/login",
		"/api/auth/refresh",
		"/api/health",
		"/api/sync-keys/pair",
	})

	var rootHandler http.Handler = protected(mux)

	// Rate limit sensitive auth endpoints to slow credential brute-forcing.
	// Applied outermost so abusive requests are rejected before auth work.
	if cfg.RateLimit.Enabled {
		trustedProxies, err := middleware.ParseTrustedProxies(cfg.RateLimit.TrustedProxies)
		if err != nil {
			slog.Error("invalid rate_limit.trusted_proxies", "error", err)
			os.Exit(1)
		}
		limiter := middleware.NewRateLimiter(
			float64(cfg.RateLimit.AuthRequestsPerMinute),
			cfg.RateLimit.AuthBurst,
		)
		rootHandler = middleware.RateLimitMiddleware(limiter, []string{
			"/api/auth/login",
			"/api/auth/refresh",
			"/api/sync-keys/pair",
		}, trustedProxies)(rootHandler)
		slog.Info("rate limiting enabled for auth endpoints",
			"requests_per_minute", cfg.RateLimit.AuthRequestsPerMinute,
			"burst", cfg.RateLimit.AuthBurst,
			"trusted_proxies", len(trustedProxies))
	}

	srv := &http.Server{
		Addr:    cfg.Server.Listen,
		Handler: rootHandler,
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

	// Non-interactive bootstrap for Docker / automated setups.
	if envUser := strings.TrimSpace(os.Getenv("OBSYNC_ADMIN_USERNAME")); envUser != "" {
		envPass := os.Getenv("OBSYNC_ADMIN_PASSWORD")
		if len(envPass) < 6 {
			return fmt.Errorf("OBSYNC_ADMIN_PASSWORD must be at least 6 characters")
		}
		if _, err := authStore.CreateUser(envUser, envPass); err != nil {
			return fmt.Errorf("failed to create admin: %w", err)
		}
		slog.Info("admin account created from environment", "username", envUser)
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

func cmdBackup() {
	cfg, err := LoadConfig("config.toml")
	if err != nil {
		slog.Error("failed to load config", "error", err)
		os.Exit(1)
	}

	output := flagSet("backup", "output")
	if output == "" {
		timestamp := fmt.Sprintf("%s", time.Now().Format("2006-01-02"))
		output = filepath.Join(cfg.Storage.DataDir, fmt.Sprintf("obsync-backup-%s.tar.gz", timestamp))
	}

	metaStore, err := store.NewMetadataStore(cfg.Storage.DBPath)
	if err != nil {
		slog.Error("failed to open database", "error", err)
		os.Exit(1)
	}
	defer metaStore.Close()

	slog.Info("creating backup", "output", output)

	dbDump, err := dumpDatabase(metaStore.DB())
	if err != nil {
		slog.Error("failed to dump database", "error", err)
		os.Exit(1)
	}

	filesDir := filepath.Join(cfg.Storage.DataDir, "files")
	manifest := map[string]interface{}{
		"version":   serverVersion,
		"timestamp": time.Now().Unix(),
		"db_driver": "sqlite",
	}

	if err := createBackupArchive(output, dbDump, filesDir, manifest); err != nil {
		slog.Error("backup failed", "error", err)
		os.Exit(1)
	}

	fmt.Printf("Backup created: %s\n", output)
}

func cmdRestore() {
	input := flagSet("restore", "input")
	force := len(os.Args) > 2 && os.Args[2] == "--force"

	if input == "" {
		slog.Error("usage: obsync-server restore --input <backup.tar.gz>")
		os.Exit(1)
	}

	cfg, err := LoadConfig("config.toml")
	if err != nil {
		slog.Error("failed to load config", "error", err)
		os.Exit(1)
	}

	if !force {
		fmt.Print("This will replace all data. Use --force to confirm: ")
		var confirm string
		fmt.Scanln(&confirm)
		if confirm != "--force" && confirm != "yes" {
			fmt.Println("Aborted")
			return
		}
	}

	slog.Info("restoring from backup", "input", input)

	if err := restoreBackup(input, cfg.Storage.DataDir, cfg.Storage.DBPath); err != nil {
		slog.Error("restore failed", "error", err)
		os.Exit(1)
	}

	fmt.Println("Restore complete")
}

func cmdMigrate() {
	cfg, err := LoadConfig("config.toml")
	if err != nil {
		slog.Error("failed to load config", "error", err)
		os.Exit(1)
	}

	if len(os.Args) > 2 {
		switch os.Args[2] {
		case "up":
			dryRun := len(os.Args) > 3 && os.Args[3] == "--dry-run"
			metaStore, err := store.NewMetadataStore(cfg.Storage.DBPath)
			if err != nil {
				slog.Error("failed to open database", "error", err)
				os.Exit(1)
			}
			defer metaStore.Close()

			if dryRun {
				version, _ := store.GetSchemaVersion(metaStore.DB())
				fmt.Printf("Current schema version: %d\n", version)
				fmt.Printf("Target schema version: %d\n", store.CurrentSchemaVersion())
				fmt.Println("Dry run - no changes made")
				return
			}

			if err := store.RunMigrations(metaStore.DB()); err != nil {
				slog.Error("migration failed", "error", err)
				os.Exit(1)
			}
			fmt.Println("Migrations complete")

		case "status":
			metaStore, err := store.NewMetadataStore(cfg.Storage.DBPath)
			if err != nil {
				slog.Error("failed to open database", "error", err)
				os.Exit(1)
			}
			defer metaStore.Close()

			version, err := store.GetSchemaVersion(metaStore.DB())
			if err != nil {
				slog.Error("failed to get version", "error", err)
				os.Exit(1)
			}
			fmt.Printf("Schema version: %d (latest: %d)\n", version, store.CurrentSchemaVersion())
			if version < store.CurrentSchemaVersion() {
				fmt.Println("Pending migrations available. Run 'obsync-server migrate up'")
			} else {
				fmt.Println("Schema is up to date")
			}

		default:
			fmt.Println("Usage: obsync-server migrate [up|status]")
			fmt.Println("  up      - Run pending migrations")
			fmt.Println("  status  - Show current schema version")
		}
	} else {
		fmt.Println("Usage: obsync-server migrate [up|status]")
	}
}

func cmdExport() {
	output := flagSet("export", "output")
	vaultID := flagSet("export", "vault-id")

	cfg, err := LoadConfig("config.toml")
	if err != nil {
		slog.Error("failed to load config", "error", err)
		os.Exit(1)
	}

	metaStore, err := store.NewMetadataStore(cfg.Storage.DBPath)
	if err != nil {
		slog.Error("failed to open database", "error", err)
		os.Exit(1)
	}
	defer metaStore.Close()

	if output == "" {
		output = fmt.Sprintf("obsync-export-%s.tar.gz", time.Now().Format("20060102-150405"))
	}

	slog.Info("exporting vault", "vault_id", vaultID, "output", output)

	if err := exportVault(metaStore, cfg.Storage.DataDir, vaultID, output); err != nil {
		slog.Error("export failed", "error", err)
		os.Exit(1)
	}

	fmt.Printf("Export complete: %s\n", output)
}

func cmdImport() {
	input := flagSet("import", "input")
	vaultID := flagSet("import", "vault-id")

	if input == "" {
		slog.Error("usage: obsync-server import --input <export.tar.gz> --vault-id <id>")
		os.Exit(1)
	}

	cfg, err := LoadConfig("config.toml")
	if err != nil {
		slog.Error("failed to load config", "error", err)
		os.Exit(1)
	}

	metaStore, err := store.NewMetadataStore(cfg.Storage.DBPath)
	if err != nil {
		slog.Error("failed to open database", "error", err)
		os.Exit(1)
	}
	defer metaStore.Close()

	slog.Info("importing vault", "vault_id", vaultID, "input", input)

	if err := importVault(metaStore, cfg.Storage.DataDir, vaultID, input); err != nil {
		slog.Error("import failed", "error", err)
		os.Exit(1)
	}

	fmt.Println("Import complete")
}

func flagSet(command string, name string) string {
	prefix := "--" + name + "="
	for _, arg := range os.Args[2:] {
		if strings.HasPrefix(arg, prefix) {
			return strings.TrimPrefix(arg, prefix)
		}
	}
	return ""
}
