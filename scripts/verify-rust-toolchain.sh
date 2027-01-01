#!/usr/bin/env bash
# Verify that the active Rust toolchain matches the channel pinned in rust-toolchain.toml.
# Zero-Node, offline-ready, compatible with macOS bash 3.2+ and Linux bash.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
TOOLCHAIN_FILE="$REPO/rust-toolchain.toml"
with_components=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    --with-components)
      with_components=1
      ;;
    -h|--help)
      cat <<'EOF'
Usage: bash scripts/verify-rust-toolchain.sh [--with-components]

Reads toolchain.channel from rust-toolchain.toml, prints active rustc and cargo
versions (plus cargo fmt and cargo clippy when --with-components is passed), and
exits non-zero if the active rustc version does not match the pinned channel.
EOF
      exit 0
      ;;
    *)
      echo "verify-rust-toolchain: unknown option: $1" >&2
      echo "Usage: bash scripts/verify-rust-toolchain.sh [--with-components]" >&2
      exit 2
      ;;
  esac
  shift
done

if [ ! -f "$TOOLCHAIN_FILE" ]; then
  echo "ERROR: rust-toolchain.toml not found at $TOOLCHAIN_FILE" >&2
  exit 1
fi

PINNED_RUST="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$TOOLCHAIN_FILE" <<'PY'
import pathlib
import sys
import tomllib

data = tomllib.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
channel = data.get("toolchain", {}).get("channel", "")
if not isinstance(channel, str) or not channel.strip():
    sys.exit("ERROR: missing or invalid [toolchain].channel in rust-toolchain.toml")
print(channel.strip())
PY
)"

RUSTC_VERSION_LINE="$(rustc --version)"
echo "$RUSTC_VERSION_LINE"
cargo --version
if [ "$with_components" -eq 1 ]; then
  cargo fmt --version
  cargo clippy --version
fi

ACTUAL_RUST="$(printf '%s\n' "$RUSTC_VERSION_LINE" | awk '{print $2}')"
if [ "$ACTUAL_RUST" != "$PINNED_RUST" ]; then
  echo "ERROR: active rustc version '$ACTUAL_RUST' does not match pinned '$PINNED_RUST' in rust-toolchain.toml" >&2
  exit 1
fi
