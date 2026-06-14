package main

import (
	"fmt"
	"os"
	"strconv"

	"github.com/BurntSushi/toml"
)

type Config struct {
	Server        ServerConfig        `toml:"server"`
	Storage       StorageConfig       `toml:"storage"`
	Compatibility CompatibilityConfig `toml:"compatibility"`
	Auth          AuthConfig          `toml:"auth"`
	RateLimit     RateLimitConfig     `toml:"rate_limit"`
}

type AuthConfig struct {
	JWTSecret string `toml:"jwt_secret"`
}

// RateLimitConfig controls in-process rate limiting for sensitive auth
// endpoints (login, refresh, sync-key pairing).
type RateLimitConfig struct {
	Enabled               bool `toml:"enabled"`
	AuthRequestsPerMinute int  `toml:"auth_requests_per_minute"`
	AuthBurst             int  `toml:"auth_burst"`
	// TrustedProxies lists reverse-proxy networks (CIDR or bare IP) whose
	// X-Real-IP / X-Forwarded-For headers may be trusted for client
	// identification. Leave empty when the server is exposed directly; only
	// add your proxy here, or clients could spoof headers to evade limits.
	TrustedProxies []string `toml:"trusted_proxies"`
}

type ServerConfig struct {
	Listen string `toml:"listen"`
}

type StorageConfig struct {
	Backend   string       `toml:"backend"`
	DataDir   string       `toml:"data_dir"`
	DBPath    string       `toml:"db_path"`
	MinFreeMB int          `toml:"min_free_mb"`
	S3        S3ConfigToml `toml:"s3"`
}

type S3ConfigToml struct {
	Endpoint     string `toml:"endpoint"`
	Region       string `toml:"region"`
	Bucket       string `toml:"bucket"`
	AccessKey    string `toml:"access_key"`
	SecretKey    string `toml:"secret_key"`
	PathPrefix   string `toml:"path_prefix"`
	UsePathStyle bool   `toml:"use_path_style"`
}

type CompatibilityConfig struct {
	MinClientVersion       string `toml:"min_client_version"`
	APIVersion             int    `toml:"api_version"`
	MinSupportedAPIVersion int    `toml:"min_supported_api_version"`
}

func DefaultConfig() *Config {
	return &Config{
		Server: ServerConfig{
			Listen: "0.0.0.0:8080",
		},
		Storage: StorageConfig{
			Backend: "disk",
			DataDir: "./data",
			DBPath:  "obsync.db",
		},
		Compatibility: CompatibilityConfig{
			MinClientVersion:       "0.1.0",
			APIVersion:             1,
			MinSupportedAPIVersion: 1,
		},
		RateLimit: RateLimitConfig{
			Enabled:               true,
			AuthRequestsPerMinute: 10,
			AuthBurst:             5,
		},
	}
}

func LoadConfig(path string) (*Config, error) {
	cfg := DefaultConfig()

	// Layer config.toml over the defaults when it exists. When it is absent
	// (e.g. the Docker image, which ships no config.toml) we still apply the
	// environment overrides below — so this is not an error.
	if _, err := os.Stat(path); err == nil {
		if _, err := toml.DecodeFile(path, cfg); err != nil {
			return nil, fmt.Errorf("failed to parse config %s: %w", path, err)
		}
	}

	// Apply environment variable overrides for core settings (used by the
	// Docker image and other automated deployments that have no config.toml).
	if v := os.Getenv("OBSYNC_LISTEN"); v != "" {
		cfg.Server.Listen = v
	}
	if v := os.Getenv("OBSYNC_DATA_DIR"); v != "" {
		cfg.Storage.DataDir = v
	}
	if v := os.Getenv("OBSYNC_DB_PATH"); v != "" {
		cfg.Storage.DBPath = v
	}
	if v := os.Getenv("OBSYNC_JWT_SECRET"); v != "" {
		cfg.Auth.JWTSecret = v
	}
	if v := os.Getenv("OBSYNC_MIN_FREE_SPACE"); v != "" {
		if n, err := strconv.Atoi(v); err == nil {
			cfg.Storage.MinFreeMB = n
		}
	}

	// Apply environment variable overrides for S3
	if v := os.Getenv("OBSYNC_S3_ENDPOINT"); v != "" {
		cfg.Storage.S3.Endpoint = v
	}
	if v := os.Getenv("OBSYNC_S3_BUCKET"); v != "" {
		cfg.Storage.S3.Bucket = v
	}
	if v := os.Getenv("OBSYNC_S3_ACCESS_KEY"); v != "" {
		cfg.Storage.S3.AccessKey = v
	}
	if v := os.Getenv("OBSYNC_S3_SECRET_KEY"); v != "" {
		cfg.Storage.S3.SecretKey = v
	}
	if v := os.Getenv("OBSYNC_S3_REGION"); v != "" {
		cfg.Storage.S3.Region = v
	}
	if v := os.Getenv("OBSYNC_STORAGE_BACKEND"); v != "" {
		cfg.Storage.Backend = v
	}

	if cfg.Storage.Backend == "" {
		cfg.Storage.Backend = "disk"
	}

	return cfg, nil
}
