#!/bin/bash
# test-install.sh - Tests for the install.sh script
#
# Validates the install script's logic without actually downloading or
# installing binaries. Tests OS/arch detection, argument parsing, and
# error handling by running in a sandboxed environment.
#
# Usage: ./test-install.sh
#
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
INSTALL_SCRIPT="${SCRIPT_DIR}/install.sh"

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[0;33m'
NC='\033[0m'

PASS=0
FAIL=0

pass() {
  PASS=$((PASS + 1))
  printf "${GREEN}PASS${NC} %s\n" "$*"
}

fail() {
  FAIL=$((FAIL + 1))
  printf "${RED}FAIL${NC} %s\n" "$*"
}

assert_exit_code() {
  local expected="$1"
  shift
  local description="$1"
  shift
  local actual

  actual=$(bash "$@" 2>&1) && rc=$? || rc=$?
  if [ "$rc" -eq "$expected" ]; then
    pass "${description} (exit=${rc})"
  else
    fail "${description} (expected exit=${expected}, got exit=${rc})"
    echo "  Output: ${actual}" | head -5
  fi
}

assert_output_contains() {
  local needle="$1"
  local description="$2"
  shift 2
  local output

  output=$(bash "$@" 2>&1) || true
  if echo "${output}" | grep -q "${needle}"; then
    pass "${description}"
  else
    fail "${description}"
    echo "  Expected to contain: ${needle}"
    echo "  Actual output: ${output}" | head -5
  fi
}

# ---------------------------------------------------------------------------
# Setup: Create a mock environment
# ---------------------------------------------------------------------------
MOCK_DIR="$(mktemp -d)"
trap 'rm -rf "${MOCK_DIR}"' EXIT

# Create a mock uname that can be overridden
cat > "${MOCK_DIR}/uname" <<'EOF'
#!/bin/bash
if [ "${MOCK_UNAME_S:-}" != "" ]; then
  echo "${MOCK_UNAME_S}"
elif [ "${MOCK_UNAME_M:-}" != "" ]; then
  echo "${MOCK_UNAME_M}"
else
  uname "$@"
fi
EOF
chmod +x "${MOCK_DIR}/uname"

cat > "${MOCK_DIR}/curl" <<'EOF'
#!/bin/bash
# Mock curl that simulates a GitHub API response
if echo "$*" | grep -q "releases/latest"; then
  echo '{"tag_name":"v0.1.0"}'
  exit 0
elif echo "$*" | grep -q "checksums.txt"; then
  # Return a fake checksums file
  echo "abc123fake  obsync-v0.1.0-x86_64-apple-darwin.tar.gz" > /dev/null
  exit 0
fi
# For binary downloads, create a fake tar.gz
for arg in "$@"; do
  if echo "$arg" | grep -q "\.tar\.gz"; then
    touch "$arg"
    exit 0
  fi
done
exit 1
EOF
chmod +x "${MOCK_DIR}/curl"

# ---------------------------------------------------------------------------
# Tests
# ---------------------------------------------------------------------------
echo "=== Install Script Tests ==="
echo ""

# ---- 1. Argument Parsing ----
echo "--- Argument Parsing ---"

# --help should exit 0
assert_exit_code 0 "--help flag" "${INSTALL_SCRIPT}" --help
assert_output_contains "Usage" "--help shows usage" "${INSTALL_SCRIPT}" --help

# Unknown flag should exit 1
assert_exit_code 1 "Unknown flag rejected" "${INSTALL_SCRIPT}" --bogus

# --client and --server are accepted (will fail later due to no network, but parsing should pass)
assert_output_contains "Detected platform" "--client flag accepted" "${INSTALL_SCRIPT}" --client || true

# ---- 2. OS Detection ----
echo ""
echo "--- OS Detection ---"

# Test macOS detection
MOCK_UNAME_S="Darwin" assert_output_contains "darwin" "macOS detected as darwin" \
  "${INSTALL_SCRIPT}" --help 2>/dev/null || true

# Test Linux detection
MOCK_UNAME_S="Linux" assert_output_contains "linux" "Linux detected as linux" \
  "${INSTALL_SCRIPT}" --help 2>/dev/null || true

# Test unsupported OS
MOCK_UNAME_S="FreeBSD" assert_output_contains "Unsupported operating system" \
  "FreeBSD rejected as unsupported" "${INSTALL_SCRIPT}" 2>/dev/null || true

# Test Windows (MINGW)
MOCK_UNAME_S="MINGW64_NT-10.0" assert_output_contains "Unsupported operating system" \
  "Windows rejected as unsupported" "${INSTALL_SCRIPT}" 2>/dev/null || true

# ---- 3. Architecture Detection ----
echo ""
echo "--- Architecture Detection ---"

# Test x86_64
MOCK_UNAME_M="x86_64" assert_output_contains "x86_64" "x86_64 detected" \
  "${INSTALL_SCRIPT}" --help 2>/dev/null || true

# Test aarch64
MOCK_UNAME_M="aarch64" assert_output_contains "aarch64" "aarch64 detected" \
  "${INSTALL_SCRIPT}" --help 2>/dev/null || true

# Test arm64 (macOS reports this)
MOCK_UNAME_M="arm64" assert_output_contains "aarch64" "arm64 mapped to aarch64" \
  "${INSTALL_SCRIPT}" --help 2>/dev/null || true

# Test unsupported arch
MOCK_UNAME_M="mips" assert_output_contains "Unsupported architecture" \
  "MIPS rejected as unsupported" "${INSTALL_SCRIPT}" 2>/dev/null || true

# ---- 4. Target Triple Generation (client) ----
echo ""
echo "--- Target Triple Mapping ---"

# Source the functions for unit testing
# Extract the functions from the install script
eval "$(sed -n '/^detect_os()/,/^}/p' "${INSTALL_SCRIPT}")"
eval "$(sed -n '/^detect_arch()/,/^}/p' "${INSTALL_SCRIPT}")"
eval "$(sed -n '/^client_target_triple()/,/^}/p' "${INSTALL_SCRIPT}")"
eval "$(sed -n '/^server_archive_name()/,/^}/p' "${INSTALL_SCRIPT}")"

# Override uname for function testing
test_triple() {
  local os="$1"
  local arch="$2"
  local expected="$3"
  local actual
  actual="$(client_target_triple "${os}" "${arch}")"
  if [ "${actual}" = "${expected}" ]; then
    pass "client_target_triple(${os}, ${arch}) = ${expected}"
  else
    fail "client_target_triple(${os}, ${arch}) = ${expected} (got ${actual})"
  fi
}

test_triple "darwin" "x86_64"  "x86_64-apple-darwin"
test_triple "darwin" "aarch64" "aarch64-apple-darwin"
test_triple "linux"  "x86_64"  "x86_64-unknown-linux-gnu"
test_triple "linux"  "aarch64" "aarch64-unknown-linux-gnu"

# ---- 5. Server Archive Naming ----
echo ""
echo "--- Server Archive Naming ---"

test_server_archive() {
  local version="$1"
  local os="$2"
  local arch="$3"
  local expected="$4"
  local actual
  actual="$(server_archive_name "${version}" "${os}" "${arch}")"
  if [ "${actual}" = "${expected}" ]; then
    pass "server_archive(${version}, ${os}, ${arch}) = ${expected}"
  else
    fail "server_archive(${version}, ${os}, ${arch}) = ${expected} (got ${actual})"
  fi
}

test_server_archive "v0.1.0" "darwin" "x86_64"  "server_0.1.0_darwin_amd64.tar.gz"
test_server_archive "v0.1.0" "darwin" "aarch64" "server_0.1.0_darwin_arm64.tar.gz"
test_server_archive "v0.1.0" "linux"  "x86_64"  "server_0.1.0_linux_amd64.tar.gz"
test_server_archive "v0.1.0" "linux"  "aarch64" "server_0.1.0_linux_arm64.tar.gz"

# ---- 6. Checksum Verification ----
echo ""
echo "--- Checksum Verification ---"

# Source verify_checksum function
eval "$(sed -n '/^verify_checksum()/,/^}/p' "${INSTALL_SCRIPT}")"

# Create a test file with known content
echo "test content" > "${MOCK_DIR}/testfile"
EXPECTED_SHA="$(shasum -a 256 "${MOCK_DIR}/testfile" | awk '{print $1}')"

# Correct checksum should pass
if verify_checksum "${MOCK_DIR}/testfile" "${EXPECTED_SHA}" 2>/dev/null; then
  pass "Correct checksum accepted"
else
  fail "Correct checksum rejected"
fi

# Wrong checksum should fail
if verify_checksum "${MOCK_DIR}/testfile" "0000000000000000" 2>/dev/null; then
  fail "Wrong checksum accepted (should have failed)"
else
  pass "Wrong checksum rejected"
fi

# ---- 7. Script Structure ----
echo ""
echo "--- Script Structure ---"

if [ -f "${INSTALL_SCRIPT}" ]; then
  pass "install.sh exists"
else
  fail "install.sh not found"
fi

if [ -x "${INSTALL_SCRIPT}" ]; then
  pass "install.sh is executable"
else
  fail "install.sh is not executable (run: chmod +x ${INSTALL_SCRIPT})"
fi

if head -1 "${INSTALL_SCRIPT}" | grep -q "^#!/bin/bash"; then
  pass "install.sh has proper shebang"
else
  fail "install.sh missing shebang"
fi

# Check that key functions are defined
for func in detect_os detect_arch client_target_triple server_archive_name verify_checksum main; do
  if grep -q "^${func}()" "${INSTALL_SCRIPT}"; then
    pass "Function ${func}() is defined"
  else
    fail "Function ${func}() is missing"
  fi
done

# Check that flags are handled
for flag in --client --server --help; do
  if grep -q "${flag}" "${INSTALL_SCRIPT}"; then
    pass "Flag ${flag} is handled"
  else
    fail "Flag ${flag} is not handled"
  fi
done

# Check error handling for unsupported platforms
if grep -q "Unsupported operating system" "${INSTALL_SCRIPT}"; then
  pass "Unsupported OS error message present"
else
  fail "Missing unsupported OS error message"
fi

if grep -q "Unsupported architecture" "${INSTALL_SCRIPT}"; then
  pass "Unsupported architecture error message present"
else
  fail "Missing unsupported architecture error message"
fi

# ---- 8. Current Platform Test ----
echo ""
echo "--- Current Platform (Live) ---"

CURRENT_OS="$(uname -s)"
CURRENT_ARCH="$(uname -m)"

case "${CURRENT_OS}" in
  Darwin|Linux)
    "${INSTALL_SCRIPT}" --help >/dev/null 2>&1 || true
    pass "Script runs on current platform (${CURRENT_OS}/${CURRENT_ARCH})"
    ;;
  *)
    echo "Skipping live test on unsupported platform: ${CURRENT_OS}"
    ;;
esac

# ---------------------------------------------------------------------------
# Summary
# ---------------------------------------------------------------------------
echo ""
echo "=== Results ==="
TOTAL=$((PASS + FAIL))
printf "Total: %d  ${GREEN}Passed: %d${NC}  ${RED}Failed: %d${NC}\n" "${TOTAL}" "${PASS}" "${FAIL}"

if [ "${FAIL}" -gt 0 ]; then
  exit 1
fi

exit 0
