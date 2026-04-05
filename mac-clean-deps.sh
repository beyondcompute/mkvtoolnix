#!/usr/bin/env bash
set -euo pipefail

# Removes build/install artifacts created during a local macOS build.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${PREFIX:-${REPO_ROOT}/local}"
TARGET_ROOT="${TARGET_ROOT:-$HOME/opt}"
SRCDIR="${SRCDIR:-${TARGET_ROOT}/source}"
PACKAGE_DIR="${PACKAGE_DIR:-${TARGET_ROOT}/packages}"
DOCBOOK_DIR="${DOCBOOK_XSL_ROOT_DIR:-${TARGET_ROOT}/xsl-stylesheets}"
BUILD_DIR="${BUILD_DIR:-$HOME/tmp/compile}"

paths=(
  "$PREFIX"
  "$SRCDIR"
  "$PACKAGE_DIR"
  "$DOCBOOK_DIR"
  "$BUILD_DIR"
)

for path in "${paths[@]}"; do
  [[ -z "$path" ]] && continue
  if [[ "$path" == "/" || "$path" == "$HOME" ]]; then
    echo "Refusing to remove unsafe path: $path" >&2
    continue
  fi
  if [[ -e "$path" ]]; then
    echo "Removing $path"
    rm -rf "$path"
  fi
done

if [[ "${SKIP_BREW_CLEAN:-0}" != "1" ]] && command -v brew >/dev/null 2>&1; then
  echo "Running 'brew cleanup' to clear Homebrew caches (set SKIP_BREW_CLEAN=1 to skip)..."
  brew cleanup
fi
