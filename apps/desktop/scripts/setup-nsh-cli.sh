#!/usr/bin/env bash
# Install pinned nsh 0.11.1 CLI into the gitignored .workbench-local directory,
# never overwriting the user's global `nsh` installation.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
DEST="$REPO/.workbench-local/tools/nsh-0.11.1"
VERSION="v0.11.1"

ARCH="$(uname -m)"
case "$ARCH" in
  arm64|aarch64) ASSET_ARCH="arm64" ;;
  x86_64) ASSET_ARCH="x86_64" ;;
  *) echo "unsupported arch: $ARCH" >&2; exit 1 ;;
esac

if [ -x "$DEST/nsh/bin/nsh" ] && [ "$("$DEST/nsh/bin/nsh" --version 2>/dev/null | awk '{print $2}')" = "0.11.1" ]; then
  echo "NSH_CLI_READY $DEST/nsh/bin/nsh"
  exit 0
fi

TMP="$(mktemp -d /tmp/nsh-cli-install-XXXXXX)"
trap 'rm -rf "$TMP"' EXIT

BASE="https://github.com/longbridge/nsh/releases/download/$VERSION"
curl -fsSL "$BASE/nsh-macos-$ASSET_ARCH.tar.gz" -o "$TMP/nsh.tar.gz"
curl -fsSL "$BASE/nsh-macos-$ASSET_ARCH.tar.gz.sha256" -o "$TMP/nsh.tar.gz.sha256"

# The published .sha256 references its original file name; verify hash explicitly.
EXPECTED="$(awk '{print $1}' "$TMP/nsh.tar.gz.sha256")"
ACTUAL="$(shasum -a 256 "$TMP/nsh.tar.gz" | awk '{print $1}')"
if [ "$EXPECTED" != "$ACTUAL" ]; then
  echo "SHA256 mismatch for nsh CLI archive" >&2
  exit 1
fi

mkdir -p "$DEST"
rm -rf "$DEST/nsh"
tar -xzf "$TMP/nsh.tar.gz" -C "$DEST"

"$DEST/nsh/bin/nsh" --version
echo "NSH_CLI_READY $DEST/nsh/bin/nsh"
