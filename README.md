# obsync

Self-hosted file synchronization for Obsidian Vault notes.

obsync keeps your Obsidian vault in sync across multiple devices using your own server. A Go server stores files and metadata, while a Rust client watches your vault and syncs changes in real time over WebSocket.

## Features

- Real-time sync via WebSocket with automatic reconnection
- Conflict detection with local backup files
- File rename support coordinated between devices
- JWT authentication with device management
- SHA-256 hash verification for file integrity
- Local SQLite index for offline-capable metadata
- Configurable ignore patterns and file size limits
- Self-hosted -- your data stays on your server
- System service integration (launchd on macOS, systemd on Linux)
- Docker deployment support

## Quick Start

```bash
# 1. Install the client
curl -sSL https://github.com/ngame/obsync/releases/latest/download/obsync-install.sh | sh

# 2. Set up your server (or use an existing one)
docker compose -f deploy/docker-compose.yml up -d

# 3. Connect and sync
obsync init       # enter server URL, username, and vault path
obsync login      # authenticate with the server
obsync start      # start the sync daemon
```

## Installation

### Client

**Binary (macOS / Linux):**

Download the latest release from [GitHub Releases](https://github.com/ngame/obsync/releases).

**Homebrew:**

```bash
brew tap ngame/obsync
brew install obsync
```

**Install script:**

```bash
curl -sSL https://github.com/ngame/obsync/releases/latest/download/obsync-install.sh | sh
```

**From source:**

```bash
git clone https://github.com/ngame/obsync.git
cd obsync
make build-client
# binary at apps/client/target/release/obsync
```

### Server

**Binary:**

Download from [GitHub Releases](https://github.com/ngame/obsync/releases).

**Docker:**

```bash
docker compose -f deploy/docker-compose.yml up -d
```

**From source:**

```bash
make build-server
# binary at bin/obsync-server
```

## Documentation

- [Development Guide](docs/development.md) -- setting up the dev environment and architecture overview
- [Server Setup](docs/server-setup.md) -- deploying the server (binary, Docker, TLS, reverse proxy)
- [Client Setup](docs/client-setup.md) -- installing and configuring the client
- [Troubleshooting](docs/troubleshooting.md) -- common issues and solutions
- [API Reference](docs/api.md) -- REST API endpoints
- [Contributing](CONTRIBUTING.md) -- how to contribute

## Usage

```bash
obsync init                    # Interactive setup (server URL, vault path)
obsync login                   # Authenticate with the server
obsync start                   # Start sync daemon in background
obsync stop                    # Stop the sync daemon
obsync sync                    # One-time manual sync
obsync status                  # Show daemon and sync status
obsync doctor                  # Run diagnostic checks
obsync log --follow            # Follow daemon logs
obsync rename old.md new.md    # Rename a file across devices
```

## Architecture

obsync uses a client-server model:

- **Server** (Go): Stores files on disk and metadata in SQLite. Broadcasts change events to connected clients over WebSocket. Provides a REST API for file operations, authentication, and device management.
- **Client** (Rust): Watches the local vault for filesystem changes. Syncs with the server via REST API and receives real-time updates over WebSocket. Maintains a local SQLite index for tracking file state and sync progress.

## Building

```bash
make build          # Build both server and client
make test           # Run all tests
make lint           # Run all linters
```

## License

This project is licensed under the terms found in the [LICENSE](LICENSE) file.
