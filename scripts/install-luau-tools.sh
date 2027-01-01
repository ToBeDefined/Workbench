#!/usr/bin/env bash
# Install pinned, SHA-256 checksum-verified Luau tools (lune and luau-lsp).
# Single source of truth for CI, release workflows, and local verification parity.
# Zero-Node, compatible with macOS bash 3.2+ and Linux bash.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"

LUNE_VERSION="0.11.2"
LUAU_LSP_VERSION="1.71.0"

LUNE_SHA256_LINUX_X86_64="319d7ffaca3a0c18ce3bea918f05a9c4d92baec66b9dde4b497d528bdead6b7e"
LUNE_SHA256_MACOS_ARM64="36f4fddf552d1f18d33dfde431085a57a849f4f76b400dcaeca4d81a95557593"
LUNE_SHA256_MACOS_X86_64="6cc504d9910ec77f0c5b06bfe3d0a3bbf0d68220115eb8a84418ec0d0f71988a"

LUAU_LSP_SHA256_LINUX_X86_64="8da6ed202c577bca5907ba40d43eb8f50c8807f427a866622c8831fdc11418c2"
LUAU_LSP_SHA256_MACOS="612629aebc90b80d5925409d42958bacbca4921879ed01474308af1324dea726"

TARGET_DIR=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      cat <<'EOF'
Usage: bash scripts/install-luau-tools.sh [TARGET_DIR]

Downloads pinned lune and luau-lsp release archives for the current OS/arch
(linux/x86_64, macos/arm64, macos/x86_64), verifies SHA-256 checksums before
unpacking, installs executable binaries into TARGET_DIR, appends TARGET_DIR to
GITHUB_PATH when set, and prints both tool versions.

Default TARGET_DIR:
  - ${RUNNER_TEMP}/luau-tools when RUNNER_TEMP is set (GitHub Actions)
  - <repo>/.workbench-local/tools/luau-tools otherwise
EOF
      exit 0
      ;;
    -*)
      echo "install-luau-tools: unknown option: $1" >&2
      echo "Usage: bash scripts/install-luau-tools.sh [TARGET_DIR]" >&2
      exit 2
      ;;
    *)
      if [ -z "$TARGET_DIR" ]; then
        TARGET_DIR="$1"
      else
        echo "install-luau-tools: unexpected positional argument: $1" >&2
        exit 2
      fi
      ;;
  esac
  shift
done

if [ -z "$TARGET_DIR" ]; then
  if [ -n "${RUNNER_TEMP:-}" ]; then
    TARGET_DIR="${RUNNER_TEMP}/luau-tools"
  else
    TARGET_DIR="$REPO/.workbench-local/tools/luau-tools"
  fi
fi

OS="$(uname -s)"
ARCH="$(uname -m)"

case "${OS}:${ARCH}" in
  Linux:x86_64)
    LUNE_ASSET="lune-${LUNE_VERSION}-linux-x86_64.zip"
    LUNE_SHA256="$LUNE_SHA256_LINUX_X86_64"
    LUAU_LSP_ASSET="luau-lsp-linux-x86_64.zip"
    LUAU_LSP_SHA256="$LUAU_LSP_SHA256_LINUX_X86_64"
    ;;
  Darwin:arm64|Darwin:aarch64)
    LUNE_ASSET="lune-${LUNE_VERSION}-macos-aarch64.zip"
    LUNE_SHA256="$LUNE_SHA256_MACOS_ARM64"
    LUAU_LSP_ASSET="luau-lsp-macos.zip"
    LUAU_LSP_SHA256="$LUAU_LSP_SHA256_MACOS"
    ;;
  Darwin:x86_64)
    LUNE_ASSET="lune-${LUNE_VERSION}-macos-x86_64.zip"
    LUNE_SHA256="$LUNE_SHA256_MACOS_X86_64"
    LUAU_LSP_ASSET="luau-lsp-macos.zip"
    LUAU_LSP_SHA256="$LUAU_LSP_SHA256_MACOS"
    ;;
  *)
    echo "ERROR: unsupported platform for Luau tools: ${OS}/${ARCH} (supported: linux/x86_64, macos/arm64, macos/x86_64)" >&2
    exit 1
    ;;
esac

sha256_file() {
  local file="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$file" | awk '{print $1}'
  else
    echo "ERROR: neither sha256sum nor shasum found in PATH" >&2
    return 1
  fi
}

verify_sha256() {
  local label="$1"
  local file="$2"
  local expected="$3"
  local actual=""
  actual="$(sha256_file "$file")"
  if [ "$actual" != "$expected" ]; then
    echo "ERROR: SHA-256 mismatch for ${label}: expected ${expected}, got ${actual}" >&2
    exit 1
  fi
}

mkdir -p "$TARGET_DIR"
TARGET_DIR="$(cd "$TARGET_DIR" && pwd)"

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/workstation-luau-tools-XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

LUNE_URL="https://github.com/lune-org/lune/releases/download/v${LUNE_VERSION}/${LUNE_ASSET}"
LUAU_LSP_URL="https://github.com/JohnnyMorganz/luau-lsp/releases/download/${LUAU_LSP_VERSION}/${LUAU_LSP_ASSET}"

LUNE_ARCHIVE="${TMP_DIR}/${LUNE_ASSET}"
LUAU_LSP_ARCHIVE="${TMP_DIR}/${LUAU_LSP_ASSET}"

echo "Installing pinned lune ${LUNE_VERSION} (${LUNE_ASSET})..."
curl -fsSL "$LUNE_URL" -o "$LUNE_ARCHIVE"
verify_sha256 "$LUNE_ASSET" "$LUNE_ARCHIVE" "$LUNE_SHA256"
mkdir -p "${TMP_DIR}/lune-unpack"
unzip -oq "$LUNE_ARCHIVE" -d "${TMP_DIR}/lune-unpack"
if [ ! -f "${TMP_DIR}/lune-unpack/lune" ]; then
  echo "ERROR: expected 'lune' binary not found in ${LUNE_ASSET}" >&2
  exit 1
fi
cp "${TMP_DIR}/lune-unpack/lune" "${TARGET_DIR}/lune"
chmod +x "${TARGET_DIR}/lune"

echo "Installing pinned luau-lsp ${LUAU_LSP_VERSION} (${LUAU_LSP_ASSET})..."
curl -fsSL "$LUAU_LSP_URL" -o "$LUAU_LSP_ARCHIVE"
verify_sha256 "$LUAU_LSP_ASSET" "$LUAU_LSP_ARCHIVE" "$LUAU_LSP_SHA256"
mkdir -p "${TMP_DIR}/luau-lsp-unpack"
unzip -oq "$LUAU_LSP_ARCHIVE" -d "${TMP_DIR}/luau-lsp-unpack"
if [ ! -f "${TMP_DIR}/luau-lsp-unpack/luau-lsp" ]; then
  echo "ERROR: expected 'luau-lsp' binary not found in ${LUAU_LSP_ASSET}" >&2
  exit 1
fi
cp "${TMP_DIR}/luau-lsp-unpack/luau-lsp" "${TARGET_DIR}/luau-lsp"
chmod +x "${TARGET_DIR}/luau-lsp"

if [ -n "${GITHUB_PATH:-}" ]; then
  printf '%s\n' "$TARGET_DIR" >> "$GITHUB_PATH"
fi

"${TARGET_DIR}/lune" --version
"${TARGET_DIR}/luau-lsp" --version
