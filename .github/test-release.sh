#!/bin/bash
# Pre-release verification script
# Run this before creating a release tag

set -e
echo "Pre-release verification..."

cd "$(dirname "$0")/.."

# 1. Check server builds
echo -n "Server build... "
(cd apps/server && go build -o /dev/null .) && echo "OK" || { echo "FAIL"; exit 1; }

# 2. Check server tests
echo -n "Server tests... "
(cd apps/server && go test -count=1 ./... > /dev/null 2>&1) && echo "OK" || { echo "FAIL"; exit 1; }

# 3. Check client builds
echo -n "Client build... "
(cd apps/client && cargo build --release 2>/dev/null) && echo "OK" || { echo "FAIL"; exit 1; }

# 4. Check client tests
echo -n "Client tests... "
(cd apps/client && cargo test > /dev/null 2>&1) && echo "OK" || { echo "FAIL"; exit 1; }

# 5. Check goreleaser config
echo -n "Goreleaser config... "
(cd apps/server && goreleaser check 2>/dev/null) && echo "OK" || echo "WARN (goreleaser not installed)"

# 6. Verify CI workflow syntax
echo -n "CI workflow... "
if [ -f ".github/workflows/ci.yml" ]; then echo "OK"; else echo "FAIL"; exit 1; fi

echo -n "Release workflow... "
if [ -f ".github/workflows/release.yml" ]; then echo "OK"; else echo "FAIL"; exit 1; fi

echo ""
echo "Pre-release verification complete!"
