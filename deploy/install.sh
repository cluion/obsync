#!/bin/bash
# install.sh - One-line installer for obsync client and server
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/cluion/obsync/main/deploy/install.sh | bash
#   curl -fsSL https://raw.githubusercontent.com/cluion/obsync/main/deploy/install.sh | bash -s -- --server
#
# Flags:
#   --client   Install the obsync client (default)
#   --server   Install the obsync server
#   -h, --help Show usage information
#
set -euo pipefail

REPO="cluion/obsync"
GITHUB_API="https://api.github.com/repos/${REPO}"
GITHUB_RELEASES="https://github.com/${REPO}/releases/download"

BINARY_CLIENT="obsync"
BINARY_SERVER="obsync-server"

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[0;33m'
NC='\033[0m'

info()  { printf "${GREEN}[INFO]${NC}  %s\n" "$*"; }
warn()  { printf "${YELLOW}[WARN]${NC}  %s\n" "$*"; }
error() { printf "${RED}[ERROR]${NC} %s\n" "$*" >&2; }

# ---------------------------------------------------------------------------
# Argument parsing
# ---------------------------------------------------------------------------
INSTALL_COMPONENT="client"

for arg in "$@"; do
  case "$arg" in
    --client)  INSTALL_COMPONENT="client" ;;
    --server)  INSTALL_COMPONENT="server" ;;
    -h|--help)
      echo "Usage: $0 [--client|--server] [--help]"
      echo ""
      echo "  --client   Install the obsync client (default)"
      echo "  --server   Install the obsync server"
      echo "  -h, --help Show this help message"
      exit 0
      ;;
    *)
      error "Unknown argument: ${arg}"
      exit 1
      ;;
  esac
done

# ---------------------------------------------------------------------------
# OS detection
# ---------------------------------------------------------------------------
detect_os() {
  local uname_out
  uname_out="$(uname -s)"

  case "${uname_out}" in
    Darwin*) echo "darwin" ;;
    Linux*)  echo "linux" ;;
    *)
      error "Unsupported operating system: ${uname_out}"
      error "obsync is supported on macOS and Linux only."
      exit 1
      ;;
  esac
}

# ---------------------------------------------------------------------------
# Architecture detection
# ---------------------------------------------------------------------------
detect_arch() {
  local uname_m
  uname_m="$(uname -m)"

  case "${uname_m}" in
    x86_64|amd64)   echo "x86_64" ;;
    arm64|aarch64)  echo "aarch64" ;;
    *)
      error "Unsupported architecture: ${uname_m}"
      error "obsync is available for x86_64 and arm64/aarch64 only."
      exit 1
      ;;
  esac
}

# ---------------------------------------------------------------------------
# Determine the Rust target triple for client downloads
# ---------------------------------------------------------------------------
client_target_triple() {
  local os="$1"
  local arch="$2"

  case "${os}-${arch}" in
    darwin-x86_64)  echo "x86_64-apple-darwin" ;;
    darwin-aarch64) echo "aarch64-apple-darwin" ;;
    linux-x86_64)   echo "x86_64-unknown-linux-gnu" ;;
    linux-aarch64)  echo "aarch64-unknown-linux-gnu" ;;
    *)
      error "No client binary available for ${os}-${arch}"
      exit 1
      ;;
  esac
}

# ---------------------------------------------------------------------------
# Determine the GoReleaser archive name for server downloads
# ---------------------------------------------------------------------------
server_archive_name() {
  local version="$1"
  local os="$2"
  local arch="$3"

  case "${os}-${arch}" in
    darwin-x86_64)  echo "server_${version#v}_darwin_amd64.tar.gz" ;;
    darwin-aarch64) echo "server_${version#v}_darwin_arm64.tar.gz" ;;
    linux-x86_64)   echo "server_${version#v}_linux_amd64.tar.gz" ;;
    linux-aarch64)  echo "server_${version#v}_linux_arm64.tar.gz" ;;
    *)
      error "No server binary available for ${os}-${arch}"
      exit 1
      ;;
  esac
}

# ---------------------------------------------------------------------------
# Get the latest release version tag from GitHub
# ---------------------------------------------------------------------------
get_latest_version() {
  local version

  if command -v gh &>/dev/null; then
    version="$(gh release view --repo "${REPO}" --json tagName --jq '.tagName' 2>/dev/null || true)"
  fi

  if [ -z "${version}" ]; then
    version="$(curl -fsSL "${GITHUB_API}/releases/latest" 2>/dev/null | grep '"tag_name"' | head -1 | sed -E 's/.*"tag_name":\s*"([^"]+)".*/\1/')"
  fi

  if [ -z "${version}" ]; then
    error "Could not determine the latest release version."
    error "Please check your internet connection and that the repository exists."
    exit 1
  fi

  echo "${version}"
}

# ---------------------------------------------------------------------------
# Verify SHA256 checksum
# ---------------------------------------------------------------------------
verify_checksum() {
  local filepath="$1"
  local expected="$2"
  local actual

  if ! command -v shasum &>/dev/null && ! command -v sha256sum &>/dev/null; then
    warn "Neither shasum nor sha256sum found; skipping checksum verification."
    return 0
  fi

  if command -v shasum &>/dev/null; then
    actual="$(shasum -a 256 "${filepath}" | awk '{print $1}')"
  else
    actual="$(sha256sum "${filepath}" | awk '{print $1}')"
  fi

  if [ "${actual}" != "${expected}" ]; then
    error "Checksum mismatch!"
    error "  Expected: ${expected}"
    error "  Actual:   ${actual}"
    error "The downloaded file may be corrupted or tampered with. Aborting."
    rm -f "${filepath}"
    exit 1
  fi

  info "Checksum verified."
}

# ---------------------------------------------------------------------------
# Main installation
# ---------------------------------------------------------------------------
main() {
  local os arch target archive_name binary_name version version_stripped
  local tmpdir download_url checksum_url expected_checksum

  os="$(detect_os)"
  arch="$(detect_arch)"
  info "Detected platform: ${os}/${arch}"

  # Resolve latest version
  version="$(get_latest_version)"
  version_stripped="${version#v}"
  info "Latest version: ${version}"

  # Determine binary and download artifact based on component
  if [ "${INSTALL_COMPONENT}" = "client" ]; then
    binary_name="${BINARY_CLIENT}"
    target="$(client_target_triple "${os}" "${arch}")"
    archive_name="obsync-${version}-${target}.tar.gz"
  else
    binary_name="${BINARY_SERVER}"
    archive_name="$(server_archive_name "${version}" "${os}" "${arch}")"
  fi

  download_url="${GITHUB_RELEASES}/${version}/${archive_name}"
  checksum_url="${GITHUB_RELEASES}/${version}/checksums.txt"

  info "Downloading ${binary_name} ${version}..."

  # Create a temporary directory for the download
  tmpdir="$(mktemp -d)"
  trap 'rm -rf "${tmpdir}"' EXIT

  # Download the archive
  if ! curl -fsSL -o "${tmpdir}/${archive_name}" "${download_url}"; then
    error "Failed to download ${download_url}"
    error "The release for your platform may not be available yet."
    exit 1
  fi

  # Download and verify checksum
  if curl -fsSL -o "${tmpdir}/checksums.txt" "${checksum_url}"; then
    expected_checksum="$(grep "${archive_name}" "${tmpdir}/checksums.txt" | awk '{print $1}')"
    if [ -n "${expected_checksum}" ]; then
      verify_checksum "${tmpdir}/${archive_name}" "${expected_checksum}"
    else
      warn "No checksum found for ${archive_name} in checksums.txt; skipping verification."
    fi
  else
    warn "Could not download checksums.txt; skipping checksum verification."
  fi

  # Extract the archive
  info "Extracting..."
  tar xzf "${tmpdir}/${archive_name}" -C "${tmpdir}"

  # Locate the binary inside the extracted contents
  local extracted_binary
  if [ "${INSTALL_COMPONENT}" = "client" ]; then
    # Client archives contain obsync-v{VERSION}-{TARGET}
    extracted_binary="${tmpdir}/obsync-${version}-${target}"
    if [ ! -f "${extracted_binary}" ]; then
      # Fallback: look for just "obsync" in the extracted dir
      extracted_binary="${tmpdir}/obsync"
    fi
  else
    extracted_binary="${tmpdir}/obsync-server"
  fi

  if [ ! -f "${extracted_binary}" ]; then
    error "Binary not found in archive. Contents:"
    ls -la "${tmpdir}/"
    exit 1
  fi

  chmod +x "${extracted_binary}"

  # Determine install location
  local install_dir="${INSTALL_DIR:-}"
  local install_path

  if [ -n "${install_dir}" ]; then
    install_path="${install_dir}/${binary_name}"
  else
    # Try /usr/local/bin first, fall back to ~/.local/bin
    if [ -w "/usr/local/bin" ] || [ -w "/usr/local" ]; then
      install_dir="/usr/local/bin"
    else
      install_dir="${HOME}/.local/bin"
      mkdir -p "${install_dir}"
    fi
    install_path="${install_dir}/${binary_name}"
  fi

  # Install the binary
  info "Installing ${binary_name} to ${install_path}..."

  if [ -w "${install_dir}" ] 2>/dev/null; then
    cp "${extracted_binary}" "${install_path}"
  else
    # Try with sudo
    if command -v sudo &>/dev/null; then
      info "Write permission denied. Retrying with sudo..."
      sudo cp "${extracted_binary}" "${install_path}"
    else
      error "Cannot write to ${install_dir} and sudo is not available."
      error ""
      error "Try one of the following:"
      error "  1. Run this script with sudo"
      error "  2. Set INSTALL_DIR: INSTALL_DIR=~/.local/bin $0 ${INSTALL_COMPONENT}"
      error "  3. Manually copy: cp ${extracted_binary} /usr/local/bin/${binary_name}"
      exit 1
    fi
  fi

  # Verify installation
  if command -v "${binary_name}" &>/dev/null; then
    local installed_version
    installed_version="$("${binary_name}" --version 2>/dev/null || echo "unknown")"
    info "Successfully installed ${binary_name} ${installed_version}"
  else
    info "Successfully installed ${binary_name} to ${install_path}"
    if ! echo "${PATH}" | tr ':' '\n' | grep -q "${install_dir}"; then
      warn "${install_dir} is not in your PATH."
      warn "Add it by running:"
      warn "  echo 'export PATH=\"${install_dir}:\$PATH\"' >> ~/.bashrc"
      if [ -n "${ZSH_VERSION:-}" ]; then
        warn "  echo 'export PATH=\"${install_dir}:\$PATH\"' >> ~/.zshrc"
      fi
    fi
  fi
}

main "$@"
