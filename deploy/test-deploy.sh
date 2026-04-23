#!/bin/bash
# Test script for Docker Compose deployment verification
# Run this after deploying with docker compose up

set -e

HOST="${1:-http://localhost:8080}"

echo "Testing obsync deployment at $HOST"

# 1. Health check
echo -n "Health check... "
STATUS=$(curl -s -o /dev/null -w "%{http_code}" "$HOST/api/health")
if [ "$STATUS" = "200" ]; then echo "OK"; else echo "FAIL (got $STATUS)"; exit 1; fi

# 2. Version endpoint
echo -n "Version endpoint... "
VERSION=$(curl -s "$HOST/api/version")
if [ -n "$VERSION" ]; then echo "OK ($VERSION)"; else echo "FAIL"; exit 1; fi

# 3. Auth endpoint available
echo -n "Auth endpoint... "
STATUS=$(curl -s -o /dev/null -w "%{http_code}" -X POST "$HOST/api/auth/login")
if [ "$STATUS" = "400" ] || [ "$STATUS" = "401" ]; then echo "OK"; else echo "FAIL (got $STATUS)"; exit 1; fi

# 4. WebSocket upgrade
echo -n "WebSocket upgrade... "
STATUS=$(curl -s -o /dev/null -w "%{http_code}" \
  -H "Upgrade: websocket" \
  -H "Connection: Upgrade" \
  -H "Sec-WebSocket-Version: 13" \
  -H "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==" \
  "$HOST/ws/vault/test-vault")
if [ "$STATUS" != "404" ] && [ "$STATUS" != "502" ]; then echo "OK (got $STATUS)"; else echo "FAIL (got $STATUS)"; exit 1; fi

echo ""
echo "All deployment tests passed!"
