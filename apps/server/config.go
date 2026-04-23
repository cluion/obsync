package main

import (
	"fmt"
	"os"

	"github.com/BurntSushi/toml"
)

type Config struct {
	Server       ServerConfig       `toml:"server"`
	Storage      StorageConfig      `toml:"storage"`
	Compatibility CompatibilityConfig `toml:"compatibility"`
	Auth         AuthConfig         `toml:"auth"`
}

type AuthConfig struct {
	JWTSecret string `toml:"jwt_secret"`
}

type ServerConfig struct {
	Listen string `toml:"listen"`
}

type StorageConfig struct {
	DataDir    string `toml:"data_dir"`
	DBPath     string `toml:"db_path"`
	MinFreeMB  int    `toml:"min_free_mb"`
}

type CompatibilityConfig struct {
	MinClientVersion        string `toml:"min_client_version"`
	APIVersion              int    `toml:"api_version"`
	MinSupportedAPIVersion  int    `toml:"min_supported_api_version"`
}

func DefaultConfig() *Config {
	return &Config{
		Server: ServerConfig{
			Listen: "0.0.0.0:8080",
		},
		Storage: StorageConfig{
			DataDir: "./data",
			DBPath:  "obsync.db",
		},
		Compatibility: CompatibilityConfig{
			MinClientVersion:       "0.1.0",
			APIVersion:             1,
			MinSupportedAPIVersion: 1,
		},
	}
}

func LoadConfig(path string) (*Config, error) {
	cfg := DefaultConfig()

	if _, err := os.Stat(path); os.IsNotExist(err) {
		return cfg, nil
	}

	if _, err := toml.DecodeFile(path, cfg); err != nil {
		return nil, fmt.Errorf("failed to parse config %s: %w", path, err)
	}

	return cfg, nil
}
