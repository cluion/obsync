# Contributing to obsync

Thank you for your interest in contributing to obsync. This document covers the process for contributing code, reporting bugs, and proposing changes.

## Contribution Workflow

1. **Fork** the repository
2. Create a **feature branch** from `main`:
   ```bash
   git checkout -b feat/your-feature-name
   ```
3. Make your changes
4. Ensure all tests pass and code is properly formatted
5. Push your branch and open a **Pull Request**

### Branch Naming

Use a descriptive prefix:
- `feat/` for new features
- `fix/` for bug fixes
- `refactor/` for code refactoring
- `docs/` for documentation changes
- `chore/` for maintenance tasks

## Development Environment

### Prerequisites

- **Go 1.23+** (for the server)
- **Rust stable** (for the client)
- **SQLite 3** with FTS5 support
- **Git**
- **Make** (optional, for build automation)

### Setup

```bash
# Clone your fork
git clone https://github.com/YOUR_USERNAME/obsync.git
cd obsync

# Build both server and client
make build

# Or build individually
make build-server   # outputs bin/obsync-server
make build-client   # outputs apps/client/target/release/obsync
```

### Running Tests

```bash
# Run all tests (server + client)
make test

# Server tests only (with race detection and coverage)
cd apps/server && go test -race -cover -tags "fts5" ./...

# Client tests only
cd apps/client && cargo test

# Integration tests
cd apps/server && go test -race -tags "fts5" -run Integration ./...
cd apps/client && cargo test --test '*_integration_test'
```

### Linting

```bash
# Run all linters
make lint

# Server
cd apps/server && go vet ./...
cd apps/server && gofmt -l .

# Client
cd apps/client && cargo fmt --check
cd apps/client && cargo clippy -- -D warnings
```

## Code Standards

### Go (Server)

- Run `gofmt` before committing -- no formatting debates
- Run `go vet ./...` and fix all warnings
- Wrap errors with context: `fmt.Errorf("failed to create user: %w", err)`
- Use table-driven tests for handler and store tests
- Keep interfaces small (1-3 methods)
- Accept interfaces, return structs

### Rust (Client)

- Run `cargo fmt` before committing
- Run `cargo clippy -- -D warnings` and fix all warnings
- Use `anyhow::Result` for error handling in the CLI
- Use `thiserror` for library-level error types
- Write unit tests in the same file under `#[cfg(test)]` modules
- Write integration tests in the `tests/` directory

## Commit Messages

Use the following format:

```
<type>: <description>
```

Types:
- `feat` -- new feature
- `fix` -- bug fix
- `refactor` -- code restructuring without behavior change
- `docs` -- documentation changes
- `test` -- adding or updating tests
- `chore` -- maintenance tasks (build, CI, dependencies)
- `perf` -- performance improvements
- `ci` -- CI/CD configuration changes

Examples:
```
feat: add file rename endpoint
fix: resolve WebSocket reconnection loop
docs: update server setup guide
test: add sync plan unit tests
```

## Pull Request Requirements

Before submitting a PR, verify:

- [ ] All tests pass (`make test`)
- [ ] Code is formatted (`gofmt`, `cargo fmt`)
- [ ] Linters pass (`go vet`, `cargo clippy`)
- [ ] New code has tests
- [ ] Documentation is updated if applicable
- [ ] No breaking changes (or clearly documented if necessary)
- [ ] You have self-reviewed your changes

### PR Description

Include the following in your PR description:

1. **What** -- summary of changes
2. **Why** -- motivation and context
3. **How** -- implementation approach
4. **Testing** -- how you tested the changes

## Code Review Expectations

- Be respectful and constructive
- Focus on correctness, readability, and maintainability
- Flag security concerns immediately
- Approve only when you are confident the change is correct
- Request changes for anything that could introduce bugs or regressions

## Project Structure

```
obsync/
  apps/
    server/           # Go server
      handler/        # HTTP and WebSocket handlers
      store/          # SQLite data stores
      middleware/     # JWT authentication middleware
      broadcaster/    # WebSocket event broadcasting
      util/           # Shared utilities
    client/           # Rust client
      src/
        auth.rs       # Authentication and token management
        sync.rs       # File synchronization engine
        watcher.rs    # Filesystem watcher
        ws.rs         # WebSocket client
        daemon.rs     # Background daemon management
        doctor.rs     # Diagnostic checks
        ...
      tests/          # Integration tests
  deploy/             # Docker and deployment configs
```

## License

By contributing to obsync, you agree that your contributions will be licensed under the same license as the project.
