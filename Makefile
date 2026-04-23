.PHONY: build build-client build-server test test-client test-server lint lint-client lint-server release clean dev-up dev-down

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
	cd apps/server && go test -race -cover -tags "fts5" ./...

# Lint
lint: lint-client lint-server

lint-client:
	cd apps/client && cargo clippy -- -D warnings

lint-server:
	cd apps/server && go vet ./...

# Release builds for multiple platforms
RELEASE_VERSION ?= $(shell git describe --tags --always 2>/dev/null || echo "v0.1.0")
RELEASE_DIR := dist/$(RELEASE_VERSION)

release: release-darwin-amd64 release-darwin-arm64 release-linux-amd64 release-linux-arm64 release-windows-amd64

release-darwin-amd64:
	@mkdir -p $(RELEASE_DIR)
	cd apps/client && CGO_ENABLED=1 GOOS=darwin GOARCH=amd64 cargo build --release --target x86_64-apple-darwin
	cd apps/server && GOOS=darwin GOARCH=amd64 go build -o ../../$(RELEASE_DIR)/obsync-server-darwin-amd64 .

release-darwin-arm64:
	@mkdir -p $(RELEASE_DIR)
	cd apps/client && CGO_ENABLED=1 GOOS=darwin GOARCH=arm64 cargo build --release --target aarch64-apple-darwin
	cd apps/server && GOOS=darwin GOARCH=arm64 go build -o ../../$(RELEASE_DIR)/obsync-server-darwin-arm64 .

release-linux-amd64:
	@mkdir -p $(RELEASE_DIR)
	cd apps/server && GOOS=linux GOARCH=amd64 go build -o ../../$(RELEASE_DIR)/obsync-server-linux-amd64 .

release-linux-arm64:
	@mkdir -p $(RELEASE_DIR)
	cd apps/server && GOOS=linux GOARCH=arm64 go build -o ../../$(RELEASE_DIR)/obsync-server-linux-arm64 .

release-windows-amd64:
	@mkdir -p $(RELEASE_DIR)
	cd apps/server && GOOS=windows GOARCH=amd64 go build -o ../../$(RELEASE_DIR)/obsync-server-windows-amd64.exe .

# Development environment
dev-up:
	docker compose -f docker-compose.dev.yml up -d

dev-down:
	docker compose -f docker-compose.dev.yml down

# Clean
clean:
	cd apps/client && cargo clean
	rm -rf bin/ dist/
	cd apps/server && go clean
