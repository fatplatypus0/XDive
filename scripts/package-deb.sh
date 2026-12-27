#!/usr/bin/env bash
set -euo pipefail
# Build and package BUA Dive .deb for X11 Linux (amd64)
# Requires: cargo-deb (cargo install cargo-deb), dpkg, strip

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "==> Building buadive release (x86_64-unknown-linux-gnu)..."
cargo build --locked --release -p buadive-app --bin buadive

BIN="target/release/buadive"
if [[ ! -f "$BIN" ]]; then
  echo "ERROR: $BIN not found after cargo build"
  exit 1
fi

# Strip symbols for smaller .deb (cargo release already strips symbols via Cargo.toml, but do again)
if command -v strip >/dev/null 2>&1; then
  strip "$BIN" || true
fi

echo "==> Version: $($BIN --version || echo 'unknown')"

if ! command -v cargo-deb >/dev/null 2>&1; then
  echo "Installing cargo-deb..."
  cargo install cargo-deb
fi

echo "==> Building .deb via cargo-deb..."
cargo deb --no-build -p buadive-app

DEB=$(ls -1 target/debian/*.deb 2>/dev/null | head -n1 || true)
if [[ -z "$DEB" ]]; then
  echo "ERROR: no .deb produced in target/debian/"
  exit 1
fi

echo "==> .deb built: $DEB"
sha256sum "$DEB" || true
ls -lh "$DEB"

# Validate
if command -v lintian >/dev/null 2>&1; then
  echo "==> Running lintian..."
  lintian "$DEB" || true
fi
if command -v desktop-file-validate >/dev/null 2>&1; then
  echo "==> Validating desktop file..."
  desktop-file-validate debian/buadive.desktop || true
fi

echo "==> Done. Install with: sudo dpkg -i $DEB && sudo apt-get install -f"
