#!/usr/bin/env bash
# Full offline verification of Rust workstation-server, NSH native desktop App, and Tern Luau plugin.
# Zero Node, zero Go, zero WebView, zero QuickJS. Never touches the user's screen or paid models.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

CI_MODE=0
SKIP_TERN=0
SKIP_PREFLIGHT_DUPS=0
UPDATE_SCHEMAS=0
APP_PROFILE="${WORKSTATION_APP_PROFILE:-}"

usage() {
  cat <<'EOF'
Usage: bash scripts/verify.sh [OPTIONS]

Options:
  --ci                   Run headless CI verification (stages 1-7 + Stage 8 Tern static manifest, headless Luau unit specs, and luau-lsp typecheck; skips only Tern.app GUI smoke when absent; uses debug .app bundle unless --release-app is passed)
  --skip-preflight-dups  Skip checks already run by Linux preflight (architecture-guard, cargo fmt, native clippy, desktop deps/source purity, and Stage 8 Tern/Luau checks)
  --debug-app            Build Workstation.app in Stage 6 using the debug profile (fast self-test; default under --ci)
  --release-app          Build Workstation.app in Stage 6 using the release profile (default outside --ci)
  --skip-tern            Skip Stage 8 Tern Luau plugin verification completely
  --update-schemas       Update contracts/workstation-server-schemas.json instead of checking for drift
  -h, --help             Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --ci)
      CI_MODE=1
      ;;
    --skip-preflight-dups)
      SKIP_PREFLIGHT_DUPS=1
      ;;
    --debug-app)
      APP_PROFILE="debug"
      ;;
    --release-app)
      APP_PROFILE="release"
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

if [ -z "$APP_PROFILE" ]; then
  if [ "$CI_MODE" -eq 1 ]; then
    APP_PROFILE="debug"
  else
    APP_PROFILE="release"
  fi
fi

case "$APP_PROFILE" in
  debug|release) ;;
  *)
    echo "Invalid app profile '$APP_PROFILE' (expected 'debug' or 'release')" >&2
    exit 2
    ;;
esac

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

CARGO_LOCKED_ARGS=()
if [ "$CI_MODE" -eq 1 ]; then
  CARGO_LOCKED_ARGS=(--locked)
fi

if [ "$SKIP_PREFLIGHT_DUPS" -eq 1 ]; then
  echo "==> [1/8] Skipping architecture & layering guards (--skip-preflight-dups; covered by Linux preflight)"
else
  echo "==> [1/8] Architecture & layering guards (Cargo tree purity, UI-kit purity, design-token sync, View/Signal boundary, thin RPC arms)"
  bash "$REPO/scripts/architecture-guard.sh"
fi

if [ "$SKIP_PREFLIGHT_DUPS" -eq 1 ]; then
  echo "==> [2/8] macOS Desktop Clippy lint gate (skipping cargo fmt and native/ + desktop-core/ui-kit clippy via --skip-preflight-dups)"
  (
    cd apps/desktop
    cargo clippy -p workstation-desktop --all-targets ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"} -- -D warnings
  )
else
  echo "==> [2/8] Rust formatting & Clippy lint gates (native/ and apps/desktop/)"
  cargo fmt --manifest-path native/Cargo.toml --all -- --check
  cargo fmt --manifest-path apps/desktop/Cargo.toml --all -- --check
  cargo clippy --manifest-path native/Cargo.toml --workspace --all-targets ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"} -- -D warnings
  (
    cd apps/desktop
    cargo clippy --workspace --all-targets ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"} -- -D warnings
  )
fi

echo "==> [3/8] cargo build native workspace tests + workstation-server / workstation / workstation-stdio-bridge"
cargo test --manifest-path native/Cargo.toml --workspace --no-run ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"}
for bin in workstation-server workstation workstation-stdio-bridge; do
  if [ ! -x "$BINS/$bin" ]; then
    echo "FAIL: expected native binary not built: $BINS/$bin" >&2
    exit 1
  fi
done

echo "==> [4/8] cargo test native workspace (native crates unit tests + workstation-server integration suites)"
cargo test --manifest-path native/Cargo.toml --workspace ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"} -- --test-threads=4

echo "==> [5/8] NSH desktop purity gates (zero QuickJS / WebView) + cargo tests (workstation-desktop-core + unit, Headless UI, PTY, UDS reconnect, TLS WSS+DPoP+TOTP)"
if [ "$SKIP_PREFLIGHT_DUPS" -eq 1 ]; then
  echo "  Skipping desktop deps/source purity checks (--skip-preflight-dups; covered by Linux preflight)"
else
  bash "$REPO/scripts/desktop-purity-check.sh" deps --manifest-path "$REPO/apps/desktop/Cargo.toml" ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"}
  bash "$REPO/scripts/desktop-purity-check.sh" source
fi
(
  cd apps/desktop
  WORKSTATION_SERVER_BIN="$BINS/workstation-server" cargo test --workspace ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"} -- --test-threads=4
)

echo "==> [6/8] Build Workstation.app (profile: $APP_PROFILE, pure Rust NSH, zero WebView/QuickJS) + codesign verify + .app --self-test"
NSH_SKIP_DEPS_CHECK=1 bash apps/desktop/scripts/build-app.sh "--$APP_PROFILE" "$REPO/dist/desktop"
APP_DIR="$REPO/dist/desktop/Workstation.app"
codesign --verify --verbose=1 "$APP_DIR"
bash "$REPO/scripts/desktop-purity-check.sh" binary "$APP_DIR/Contents/MacOS/Workstation"

EXPECTED_DESKTOP_VERSION="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$REPO/apps/desktop/Cargo.toml" <<'PY'
import pathlib, sys, tomllib
data = tomllib.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
version = data.get("package", {}).get("version", "")
if version == {"workspace": True}:
    version = data.get("workspace", {}).get("package", {}).get("version", "")
if not isinstance(version, str) or not version.strip():
    sys.exit("FAIL: [package].version in Cargo.toml must resolve to a non-empty string")
print(version.strip())
PY
)"
PLIST_SHORT_VERSION="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$APP_DIR/Contents/Info.plist" <<'PY'
import plistlib, sys
with open(sys.argv[1], "rb") as f:
    plist = plistlib.load(f)
assert plist.get("CFBundleVersion"), "CFBundleVersion must be non-empty"
print(plist.get("CFBundleShortVersionString", ""))
PY
)"
if [ "$PLIST_SHORT_VERSION" != "$EXPECTED_DESKTOP_VERSION" ]; then
  echo "FAIL: Info.plist CFBundleShortVersionString ('$PLIST_SHORT_VERSION') != apps/desktop/Cargo.toml ('$EXPECTED_DESKTOP_VERSION')" >&2
  exit 1
fi
VERSION_OUT="$("$APP_DIR/Contents/MacOS/Workstation" --version)"
echo "  .app --version output: $VERSION_OUT"
case "$VERSION_OUT" in
  "workstation-desktop $EXPECTED_DESKTOP_VERSION "*) ;;
  *)
    echo "FAIL: .app --version output ('$VERSION_OUT') does not match expected version '$EXPECTED_DESKTOP_VERSION'" >&2
    exit 1
    ;;
esac

SOCK="$TMP/workstation.sock"
mkdir -p "$TMP/home"
"$BINS/workstation-server" serve --home "$TMP/home" --socket "$SOCK" > "$TMP/server.stdout" 2> "$TMP/server.stderr" &
SRV_PID=$!
for _ in $(seq 1 50); do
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

has_tern_bin() {
  if [ -n "${WORKSTATION_TERN_BIN:-}" ]; then
    [ -x "${WORKSTATION_TERN_BIN}" ]
    return
  fi
  [ -x "/Applications/Tern.app/Contents/MacOS/tern" ] || command -v tern >/dev/null 2>&1
}

has_luau_lsp() {
  if [ -n "${LUAU_LSP_PATH:-}" ]; then
    [ -x "${LUAU_LSP_PATH}" ]
    return
  fi
  if [ -n "${LUAU_LSP:-}" ]; then
    [ -x "${LUAU_LSP}" ]
    return
  fi
  [ -x "$REPO/.workbench-local/tools/luau-lsp/luau-lsp" ] \
    || [ -x "$REPO/.workbench-local/tools/luau-lsp/bin/luau-lsp" ] \
    || [ -x "$REPO/.workbench-local/tools/luau-lsp/current/luau-lsp" ] \
    || [ -x "$REPO/.workbench-local/bin/luau-lsp" ] \
    || command -v luau-lsp >/dev/null 2>&1
}

run_tern_unit_specs() {
  local unit_flag="$1"
  local specs=()
  local spec_path
  local spec_rel
  local prev_nullglob=0

  if shopt -q nullglob; then
    prev_nullglob=1
  else
    shopt -s nullglob
  fi
  specs=(clients/tern-plugin/tests/*_spec.luau)
  if [ "$prev_nullglob" -eq 0 ]; then
    shopt -u nullglob
  fi

  if [ "${#specs[@]}" -eq 0 ]; then
    echo "FAIL: no Tern Luau unit specs found matching clients/tern-plugin/tests/*_spec.luau" >&2
    return 1
  fi

  while IFS= read -r spec_path; do
    spec_rel="${spec_path#clients/tern-plugin/}"
    python3 clients/tern-plugin/scripts/verify.py "$unit_flag" "$spec_rel" 2>&1 | grep -E "^unit OK"
  done < <(printf '%s\n' "${specs[@]}" | LC_ALL=C sort)
}

if [ "$SKIP_TERN" -eq 1 ]; then
  echo "==> [8/8] Skipping Tern Luau plugin verification (--skip-tern)"
elif [ "$SKIP_PREFLIGHT_DUPS" -eq 1 ]; then
  echo "==> [8/8] Skipping Tern Luau plugin verification (--skip-preflight-dups; covered by Linux preflight)"
elif [ "$CI_MODE" -eq 1 ]; then
  echo "==> [8/8] Headless CI Tern Luau plugin verification (manifest, all Luau unit specs, luau-lsp typecheck)"
  PYTHONPYCACHEPREFIX="$TMP/pycache" python3 -m py_compile "$REPO/clients/tern-plugin/scripts/verify.py"
  PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/scripts/tern-manifest-check.py" "$REPO/clients/tern-plugin"
  run_tern_unit_specs --unit-headless
  python3 clients/tern-plugin/scripts/verify.py --mode typecheck 2>&1 | grep -E "typecheck OK"
  if has_tern_bin; then
    echo "  Tern binary detected in CI; running GUI smoke check"
    python3 clients/tern-plugin/scripts/verify.py --mode smoke 2>&1 | grep -E "^smoke OK"
  else
    echo "  Note: Tern binary not installed in CI; skipped GUI smoke check (headless Luau unit specs + luau-lsp typecheck passed)"
  fi
else
  if has_tern_bin; then
    echo "==> [8/8] Tern Luau plugin unit suites + smoke (+ typecheck when luau-lsp is available)"
    run_tern_unit_specs --unit
    python3 clients/tern-plugin/scripts/verify.py --mode smoke 2>&1 | grep -E "^smoke OK"
  else
    echo "==> [8/8] Headless Tern Luau plugin unit suites (+ typecheck when luau-lsp is available; Tern.app absent)"
    run_tern_unit_specs --unit-headless
  fi
  if has_luau_lsp; then
    python3 clients/tern-plugin/scripts/verify.py --mode typecheck 2>&1 | grep -E "typecheck OK"
  fi
fi

echo "ALL_OFFLINE_VERIFICATION_PASSED"
