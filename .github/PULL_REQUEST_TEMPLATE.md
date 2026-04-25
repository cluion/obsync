## Description

<!-- Summarize the changes in this PR. Link to relevant issues. -->

## Type of Change

- [ ] `feat` -- New feature
- [ ] `fix` -- Bug fix
- [ ] `refactor` -- Code restructuring without behavior change
- [ ] `docs` -- Documentation update
- [ ] `test` -- Adding or updating tests
- [ ] `chore` -- Maintenance task
- [ ] `perf` -- Performance improvement
- [ ] `ci` -- CI/CD change

## Checklist

- [ ] I have self-reviewed my changes
- [ ] Tests added or updated (`make test` passes)
- [ ] Documentation updated (if applicable)
- [ ] No breaking changes, or breaking changes are documented below
- [ ] Code is formatted (`gofmt` / `cargo fmt`)
- [ ] Linters pass (`go vet` / `cargo clippy`)

### Breaking Changes

<!-- If this PR introduces breaking changes, describe them here. Include migration steps. -->
<!-- Remove this section if there are no breaking changes. -->

## Testing Instructions

<!-- Describe how to test these changes. Include commands, configuration, or manual steps. -->

```
# Example:
make test
cd apps/server && go test -race -tags "fts5" ./handler/...
cd apps/client && cargo test
```
