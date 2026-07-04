.PHONY: build build-client build-server test test-client test-server lint lint-client lint-server clean dev-up dev-down

# Build
build: build-client build-server

build-client:
	cd apps/client && cargo build --release

SERVER_VERSION ?= $(shell git describe --tags --always 2>/dev/null || echo "v0.1.0")
LDFLAGS := -X main.serverVersion=$(SERVER_VERSION)

build-server:
	cd apps/server && go build -ldflags "$(LDFLAGS)" -o ../../bin/obsync-server .

# Test
test: test-client test-server

test-client:
	cd apps/client && cargo test

test-server:
	cd apps/server && go test -race -cover ./...

# Lint
lint: lint-client lint-server

lint-client:
	cd apps/client && cargo clippy -- -D warnings

lint-server:
	cd apps/server && go vet ./...

# Releases are produced by .github/workflows/release.yml on v* tags (native
# per-OS runners, version stamped from the tag). There is no local release
# target — the previous one passed Go env vars (GOOS/GOARCH) to cargo, which
# ignores them, and never copied the client binary into dist/, so it never
# produced a usable release.

# Development environment
dev-up:
	docker compose -f deploy/docker-compose.yml up -d

dev-down:
	docker compose -f deploy/docker-compose.yml down

# Clean
clean:
	cd apps/client && cargo clean
	rm -rf bin/ dist/
	cd apps/server && go clean
