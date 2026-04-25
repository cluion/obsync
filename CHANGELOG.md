# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2025-04-23

### Added

- Server: File upload, download, delete, and metadata listing via REST API
- Server: WebSocket-based real-time event broadcasting for vault changes
- Server: Event replay on WebSocket reconnect via `last_seen_seq`
- Server: File rename support (single file and directory batch rename)
- Server: JWT authentication with rotating refresh tokens
- Server: Device registration, listing, and revocation
- Server: SQLite metadata store with optimistic concurrency control (OCC)
- Server: Disk space monitoring with configurable minimum free space threshold
- Server: Health check endpoint (`GET /api/health`)
- Server: Version compatibility endpoint (`GET /api/version`)
- Server: Backup and restore commands (`obsync-server backup`, `obsync-server restore`)
- Server: Database migration commands (`obsync-server migrate up`, `obsync-server migrate status`)
- Server: Vault export and import commands
- Server: Docker deployment support with `docker-compose.yml`
- Server: Nginx reverse proxy configuration example
- Client: Interactive `obsync init` setup wizard
- Client: `obsync login` with keychain-based token storage
- Client: Background daemon mode with filesystem watching
- Client: File watcher with debouncing and automatic rename detection
- Client: WebSocket client with exponential backoff reconnection
- Client: Catchup sync on daemon start (event log replay + full metadata fallback)
- Client: Conflict detection with `.sync-conflict-*` file generation
- Client: `obsync doctor` diagnostic command with JSON output support
- Client: `obsync status` with server version and token validity checks
- Client: `obsync log` with follow mode and level filtering
- Client: System service installation (`obsync install`) for macOS (launchd) and Linux (systemd)
- Client: `obsync rename` command for coordinated file renames
- Client: Local SQLite index with WAL journal mode
- Client: SHA-256 hash computation for file integrity verification
- Client: Parallel file scanning with rayon
- Client: Configurable ignore patterns and file size limits
- Client: Option to sync or skip `.obsidian/` config directory

### Fixed

- Nothing yet (initial release)

### Security

- bcrypt password hashing (cost 12)
- JWT token authentication with refresh token rotation
- Refresh token reuse detection with automatic device invalidation
- Path traversal protection on all file operations
- Hash verification for uploaded and downloaded files
