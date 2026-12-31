#!/usr/bin/env bash
# Full offline verification of Rust workstation-server, NSH native desktop App, and Tern Luau plugin.
# Zero Node, zero Go, zero WebView, zero QuickJS. Never touches the user's screen or paid models.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

CI_MODE=0
SKIP_TERN=0
UPDATE_SCHEMAS=0

usage() {
  cat <<'EOF'
Usage: bash scripts/verify.sh [OPTIONS]

Options:
  --ci              Run headless CI verification (stages 1-7; skips Stage 8 Tern plugin verification)
  --skip-tern       Skip Stage 8 Tern Luau plugin verification
  --update-schemas  Update contracts/workstation-server-schemas.json instead of checking for drift
  -h, --help        Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --ci)
      CI_MODE=1
      SKIP_TERN=1
      ;;
    --skip-tern)
      SKIP_TERN=1
      ;;
    --update-schemas)
      UPDATE_SCHEMAS=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

BINS="$REPO/native/target/debug"
TMP="$(mktemp -d /tmp/workstation-verify-XXXXXX)"
SRV_PID=""
cleanup() {
  if [ -n "${SRV_PID}" ] && kill -0 "${SRV_PID}" 2>/dev/null; then
    kill -TERM "${SRV_PID}" 2>/dev/null || true
    sleep 0.3
    kill -KILL "${SRV_PID}" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

CARGO_LOCKED=""
if [ "$CI_MODE" -eq 1 ]; then
  CARGO_LOCKED="--locked"
fi

echo "==> [1/8] Architecture & layering guards (Cargo tree purity, UI-kit purity, design-token sync, View/Signal boundary, thin RPC arms)"
bash "$REPO/scripts/architecture-guard.sh"

echo "==> [2/8] Rust formatting & Clippy lint gates (native/ and apps/desktop/)"
cargo fmt --manifest-path native/Cargo.toml --all -- --check
cargo fmt --manifest-path apps/desktop/Cargo.toml --all -- --check
cargo clippy --manifest-path native/Cargo.toml --workspace --all-targets ${CARGO_LOCKED:+$CARGO_LOCKED} -- -D warnings
(
  cd apps/desktop
  cargo clippy --workspace --all-targets ${CARGO_LOCKED:+$CARGO_LOCKED} -- -D warnings
)

echo "==> [3/8] cargo build workstation-server + workstation + workstation-stdio-bridge"
cargo build --manifest-path native/Cargo.toml -p workstation-server ${CARGO_LOCKED:+$CARGO_LOCKED}
cargo build --manifest-path native/Cargo.toml -p workstation-server --bins ${CARGO_LOCKED:+$CARGO_LOCKED}

echo "==> [4/8] cargo test native workspace (native crates unit tests + workstation-server integration suites)"
cargo test --manifest-path native/Cargo.toml --workspace ${CARGO_LOCKED:+$CARGO_LOCKED} -- --test-threads=4

echo "==> [5/8] NSH desktop purity gates (zero QuickJS / WebView) + cargo tests (workstation-desktop-core + unit, Headless UI, PTY, UDS reconnect, TLS WSS+DPoP+TOTP)"
if cargo tree --manifest-path apps/desktop/Cargo.toml ${CARGO_LOCKED:+$CARGO_LOCKED} --edges normal | grep -qiE 'quickjs|nsh-js'; then
  echo "FAIL: QuickJS / nsh-js found in NSH desktop normal dependencies" >&2
  exit 1
fi
if grep -rn "web_view(" apps/desktop/src apps/desktop/crates/workstation-ui-kit/src; then
  echo "FAIL: WebView element constructed in desktop or ui-kit src" >&2
  exit 1
fi
(
  cd apps/desktop
  WORKSTATION_SERVER_BIN="$BINS/workstation-server" cargo test --workspace ${CARGO_LOCKED:+$CARGO_LOCKED} -- --test-threads=1
)

echo "==> [6/8] Build Workstation.app (pure Rust NSH, zero WebView/QuickJS) + codesign verify + .app --self-test"
bash apps/desktop/scripts/build-app.sh "$REPO/dist/desktop"
APP_DIR="$REPO/dist/desktop/Workstation.app"
codesign --verify --verbose=1 "$APP_DIR"
if otool -L "$APP_DIR/Contents/MacOS/Workstation" | grep -E 'WebKit|JavaScriptCore'; then
  echo "FAIL: packaged Workstation binary links WebKit or JavaScriptCore" >&2
  exit 1
fi

SOCK="$TMP/workstation.sock"
mkdir -p "$TMP/home"
"$BINS/workstation-server" serve --home "$TMP/home" --socket "$SOCK" > "$TMP/server.stdout" 2> "$TMP/server.stderr" &
SRV_PID=$!
for i in $(seq 1 50); do
  if grep -q "WORKSTATION_SERVER_READY" "$TMP/server.stderr" 2>/dev/null; then break; fi
  sleep 0.1
done
grep -q "WORKSTATION_SERVER_READY" "$TMP/server.stderr"

SELF_OUT="$("$APP_DIR/Contents/MacOS/Workstation" --self-test --server-socket "$SOCK")"
echo "  .app --self-test output: $SELF_OUT"
echo "$SELF_OUT" | python3 -c "import sys,json; d=json.load(sys.stdin); assert d['ok'] and d['engine']=='rust-workstation-server' and 'NSH' in d.get('ui','')"

echo "==> [7/8] Rust workstation CLI over UDS + schema export check + cross-client sync via CLI"
"$BINS/workstation" --socket "$SOCK" doctor | python3 -c "import sys,json; d=json.load(sys.stdin); assert 'checks' in d"
"$BINS/workstation" --socket "$SOCK" launch --goal "CLI smoke task" --no-start | python3 -c "import sys,json; d=json.load(sys.stdin); assert d['mode']=='autonomy' and d['taskId']"
"$BINS/workstation" --socket "$SOCK" overview | python3 -c "import sys,json; d=json.load(sys.stdin); assert d['missions']"
SCHEMA_FILE="contracts/workstation-server-schemas.json"
TMP_SCHEMA="$TMP/workstation-server-schemas.json"
"$BINS/workstation-server" schema > "$TMP_SCHEMA"
python3 - "$TMP_SCHEMA" <<'PY'
import json, sys
s = json.load(open(sys.argv[1]))
assert len(s) >= 20, list(s.keys())
PY
if [ "$UPDATE_SCHEMAS" -eq 1 ]; then
  cp "$TMP_SCHEMA" "$SCHEMA_FILE"
  echo "  Updated $SCHEMA_FILE"
else
  if ! diff -u "$SCHEMA_FILE" "$TMP_SCHEMA"; then
    echo "FAIL: $SCHEMA_FILE is out of date. Run 'make update-schemas' (or 'bash scripts/verify.sh --update-schemas') to refresh it." >&2
    exit 1
  fi
fi

if [ "$SKIP_TERN" -eq 1 ]; then
  if [ "$CI_MODE" -eq 1 ]; then
    echo "==> [8/8] Skipping Tern Luau plugin verification (--ci)"
  else
    echo "==> [8/8] Skipping Tern Luau plugin verification (--skip-tern)"
  fi
else
  echo "==> [8/8] Tern Luau plugin unit suites + smoke (+ typecheck when luau-lsp is available)"
  for spec in window_spec host_store_spec model_spec mr_spec mr_window_spec launcher_spec ui_reconcile_spec a11y_spec; do
    python3 clients/tern-plugin/scripts/verify.py --unit "tests/${spec}.luau" 2>&1 | grep -E "^unit OK"
  done
  python3 clients/tern-plugin/scripts/verify.py --mode smoke 2>&1 | grep -E "^smoke OK"
  if [ -x "$REPO/.workbench-local/tools/luau-lsp/luau-lsp" ] || command -v luau-lsp >/dev/null 2>&1; then
    python3 clients/tern-plugin/scripts/verify.py --mode typecheck 2>&1 | grep -E "typecheck OK"
  fi
fi

echo "ALL_OFFLINE_VERIFICATION_PASSED"
