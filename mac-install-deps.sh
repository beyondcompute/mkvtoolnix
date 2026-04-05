#!/usr/bin/env bash
set -euo pipefail

# Installs the Homebrew dependencies needed to build MKVToolNix on macOS.

if ! command -v brew >/dev/null 2>&1; then
  echo "Homebrew not found. Install it from https://brew.sh first." >&2
  exit 1
fi

deps=(
  autoconf automake libtool pkg-config cmake ninja
  docbook-xsl libxslt boost cmark libogg libvorbis flac zlib fmt
  qt@6 gettext
)

echo "Installing build dependencies with Homebrew..."
brew install "${deps[@]}"

if qt_prefix=$(brew --prefix qt@6 2>/dev/null); then
  echo
  echo "Add Qt to PATH for this shell (Apple Silicon path shown; adjust on Intel):"
  echo "  export PATH=\"${qt_prefix}/bin:\$PATH\""
  echo "  export PKG_CONFIG_PATH=\"${qt_prefix}/lib/pkgconfig:\$PKG_CONFIG_PATH\""
fi
