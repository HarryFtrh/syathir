#!/usr/bin/env bash
# Install Kiri (https://github.com/libracoder/kiri) — lightweight Rust container runtime
# replacement for Docker Desktop on Linux, WSL2, and macOS.
#
# Options:
#   KIRI_LITE=1 bash scripts/install-kiri.sh   # Headless engine only (no GTK/WebKit desktop window)

set -euo pipefail

SITE="https://download.runkiri.com"
OS="$(uname -s)"

if [[ "$OS" == "Darwin" ]]; then
  if command -v brew >/dev/null 2>&1; then
    echo "Installing Kiri via Homebrew Cask..."
    brew install --cask libracoder/kiri/kiri
    exit 0
  fi
  echo "Installing Kiri via official macOS installer..."
  curl -fsSL https://runkiri.com/install.sh | bash
  exit 0
fi

if [[ "$OS" != "Linux" ]]; then
  echo "For Windows native installer (.msi), download from: https://runkiri.com/releases"
  exit 1
fi

ARCH="$(uname -m)"
case "$ARCH" in
  x86_64|amd64) DEB_ARCH="amd64" ;;
  aarch64|arm64) DEB_ARCH="arm64" ;;
  *)
    echo "Unsupported Linux architecture: $ARCH" >&2
    exit 1
    ;;
esac

PKG_NAME="kiri"
if [[ "${KIRI_LITE:-0}" == "1" ]]; then
  PKG_NAME="kiri-lite"
fi

echo "Fetching official SHA256SUMS-linux from $SITE..."
SUMS="$(curl -fsSL "$SITE/SHA256SUMS-linux")"
DEB_FILE="$(printf '%s\n' "$SUMS" | awk '{print $2}' | grep -E "^${PKG_NAME}_[0-9.]+_${DEB_ARCH}\.deb$" | head -n 1)"

if [[ -z "$DEB_FILE" ]]; then
  echo "Could not find ${PKG_NAME} .deb for ${DEB_ARCH} in SHA256SUMS-linux" >&2
  exit 1
fi

CACHED_DEB="/tmp/${DEB_FILE}"
if [[ -f "$CACHED_DEB" ]]; then
  echo "Found cached package at $CACHED_DEB — verifying SHA-256..."
else
  echo "Downloading $SITE/$DEB_FILE to $CACHED_DEB..."
  curl -fL --progress-bar "$SITE/$DEB_FILE" -o "$CACHED_DEB"
fi

(cd /tmp && printf '%s\n' "$SUMS" | grep "  ${DEB_FILE}\$" | sha256sum -c --quiet -)
echo "SHA-256 verified OK for $DEB_FILE!"

echo "Installing $CACHED_DEB via apt-get (sudo password may be prompted)..."
sudo apt-get install -y "$CACHED_DEB"

echo "Enabling Kiri systemd daemon & granting '$USER' access to /run/kiri/docker.sock..."
sudo kiri host-access "$USER"

echo ""
echo "Kiri is installed and active! Open a new shell (or run 'newgrp kiri'), then verify with:"
echo "  kiri ps"
echo "  syathir kiri status"
