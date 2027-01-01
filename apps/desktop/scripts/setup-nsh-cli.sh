#!/usr/bin/env bash
# Install pinned nsh 0.11.1 CLI into the gitignored .workbench-local directory,
# never overwriting the user's global `nsh` installation.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
DEST="$REPO/.workbench-local/tools/nsh-0.11.1"
VERSION="v0.11.1"
NSH_SHA256_MACOS_ARM64="d9256eac09a4ace10a65efadf1b0251a7bd8da655676c7fa828d42bcad7ecbbd"
NSH_SHA256_MACOS_X86_64="e55aea7dc651340f83a15d0a3e35955ccd40bd8e31e25bb5a3bed71bae8aa607"

ARCH="$(uname -m)"
case "$ARCH" in
  arm64|aarch64)
    ASSET_ARCH="arm64"
    EXPECTED_SHA256="$NSH_SHA256_MACOS_ARM64"
    ;;
  x86_64)
    ASSET_ARCH="x86_64"
    EXPECTED_SHA256="$NSH_SHA256_MACOS_X86_64"
    ;;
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

ACTUAL_SHA256="$(shasum -a 256 "$TMP/nsh.tar.gz" | awk '{print $1}')"
if [ "$EXPECTED_SHA256" != "$ACTUAL_SHA256" ]; then
  echo "SHA256 mismatch for nsh CLI archive ($ASSET_ARCH): expected $EXPECTED_SHA256, got $ACTUAL_SHA256" >&2
  exit 1
fi

mkdir -p "$DEST"
rm -rf "$DEST/nsh"
tar -xzf "$TMP/nsh.tar.gz" -C "$DEST"

"$DEST/nsh/bin/nsh" --version
echo "NSH_CLI_READY $DEST/nsh/bin/nsh"
