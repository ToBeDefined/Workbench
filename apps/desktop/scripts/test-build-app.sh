#!/usr/bin/env bash
# Regression tests for caller-relative signing and output paths in apps/desktop/scripts/build-app.sh.
# Runs with stubbed signing/inspection tools and NSH_SKIP_BUILD=1 on both Linux and macOS.
# Zero-Node, offline-ready, compatible with macOS bash 3.2+ and Linux bash.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
cd "$REPO"

TMP_WORK="$(mktemp -d "$REPO/.tmp-build-app-test-XXXXXX")"
REL_WORK="${TMP_WORK#"$REPO"/}"
STUB_BIN="$TMP_WORK/stub-bin"
LOG_FILE="$TMP_WORK/codesign.log"
PLUTIL_LOG="$TMP_WORK/plutil.log"
DESKTOP_BIN="$REPO/apps/desktop/target/release/workstation-desktop"
CREATED_STUB_DESKTOP_BIN=0

cleanup() {
  if [ "$CREATED_STUB_DESKTOP_BIN" -eq 1 ]; then
    rm -f "$DESKTOP_BIN"
  fi
  rm -rf "$TMP_WORK"
}
trap cleanup EXIT

mkdir -p "$STUB_BIN"

cat > "$STUB_BIN/otool" <<'EOF'
#!/usr/bin/env bash
printf '%s:\n\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0)\n' "${2:-}"
EOF

cat > "$STUB_BIN/plutil" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "${TEST_PLUTIL_LOG:?}"
if [ "${1:-}" = "-lint" ]; then
  test -f "${2:-}"
fi
EOF

cat > "$STUB_BIN/codesign" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
{
  printf 'CALL'
  for arg in "$@"; do
    printf '|%s' "$arg"
  done
  printf '\n'
} >> "${TEST_CODESIGN_LOG:?}"
EOF

chmod +x "$STUB_BIN/otool" "$STUB_BIN/plutil" "$STUB_BIN/codesign"

if [ ! -x "$DESKTOP_BIN" ]; then
  mkdir -p "$(dirname "$DESKTOP_BIN")"
  cat > "$DESKTOP_BIN" <<'EOF'
#!/bin/sh
exit 0
EOF
  chmod +x "$DESKTOP_BIN"
  CREATED_STUB_DESKTOP_BIN=1
fi

assert_contains() {
  local haystack_file="$1"
  local needle="$2"
  local desc="$3"
  if ! grep -Fq -- "$needle" "$haystack_file"; then
    echo "FAIL: ${desc}" >&2
    echo "  expected to find: ${needle}" >&2
    echo "  actual log:" >&2
    cat "$haystack_file" >&2
    exit 1
  fi
}

assert_not_contains() {
  local haystack_file="$1"
  local needle="$2"
  local desc="$3"
  if grep -Fq -- "$needle" "$haystack_file"; then
    echo "FAIL: ${desc}" >&2
    echo "  did not expect to find: ${needle}" >&2
    echo "  actual log:" >&2
    cat "$haystack_file" >&2
    exit 1
  fi
}

run_build_app() {
  : > "$LOG_FILE"
  : > "$PLUTIL_LOG"
  PATH="$STUB_BIN:$PATH" \
  TEST_CODESIGN_LOG="$LOG_FILE" \
  TEST_PLUTIL_LOG="$PLUTIL_LOG" \
  NSH_SKIP_BUILD=1 \
  NSH_SKIP_DEPS_CHECK=1 \
    bash apps/desktop/scripts/build-app.sh "$@"
}

IDENTITY="Developer ID Application: Test Corp (TEAM123456)"
REL_KEYCHAIN="$REL_WORK/test signing.keychain-db"
touch "$REPO/$REL_KEYCHAIN"

echo "test-build-app: [1/5] relative CODESIGN_ENTITLEMENTS, relative CODESIGN_KEYCHAIN (with space), relative OUT_DIR (with space)"
REL_OUT="$REL_WORK/out dir"
CODESIGN_IDENTITY="$IDENTITY" \
CODESIGN_ENTITLEMENTS="apps/desktop/assets/entitlements.plist" \
CODESIGN_KEYCHAIN="$REL_KEYCHAIN" \
  run_build_app --release "$REL_OUT"

test -x "$REPO/$REL_OUT/Workstation.app/Contents/MacOS/Workstation"
assert_contains "$LOG_FILE" "|--entitlements|$REPO/apps/desktop/assets/entitlements.plist|" "relative CODESIGN_ENTITLEMENTS should resolve against caller PWD"
assert_contains "$LOG_FILE" "|--keychain|$REPO/$REL_KEYCHAIN|" "relative CODESIGN_KEYCHAIN with spaces should resolve against caller PWD"
assert_contains "$LOG_FILE" "|$REPO/$REL_OUT/Workstation.app" "relative OUT_DIR with spaces should resolve against caller PWD"

echo "test-build-app: [2/5] explicit empty CODESIGN_ENTITLEMENTS='' omits --entitlements"
REL_OUT_EMPTY="$REL_WORK/out-empty"
CODESIGN_IDENTITY="$IDENTITY" \
CODESIGN_ENTITLEMENTS="" \
  run_build_app --release "$REL_OUT_EMPTY"

test -x "$REPO/$REL_OUT_EMPTY/Workstation.app/Contents/MacOS/Workstation"
assert_not_contains "$LOG_FILE" "|--entitlements|" "empty CODESIGN_ENTITLEMENTS should omit --entitlements"

echo "test-build-app: [3/5] unset CODESIGN_ENTITLEMENTS defaults to apps/desktop/assets/entitlements.plist"
REL_OUT_DEFAULT="$REL_WORK/out-default"
(
  unset CODESIGN_ENTITLEMENTS || true
  CODESIGN_IDENTITY="$IDENTITY" \
    run_build_app --release "$REL_OUT_DEFAULT"
)

test -x "$REPO/$REL_OUT_DEFAULT/Workstation.app/Contents/MacOS/Workstation"
assert_contains "$LOG_FILE" "|--entitlements|$REPO/apps/desktop/assets/entitlements.plist|" "unset CODESIGN_ENTITLEMENTS should default to apps/desktop/assets/entitlements.plist"

echo "test-build-app: [4/5] absolute CODESIGN_ENTITLEMENTS, CODESIGN_KEYCHAIN, and OUT_DIR remain unchanged"
ABS_OUT="$TMP_WORK/abs-out"
ABS_ENTITLEMENTS="$REPO/apps/desktop/assets/entitlements.plist"
ABS_KEYCHAIN="$REPO/$REL_KEYCHAIN"
CODESIGN_IDENTITY="$IDENTITY" \
CODESIGN_ENTITLEMENTS="$ABS_ENTITLEMENTS" \
CODESIGN_KEYCHAIN="$ABS_KEYCHAIN" \
  run_build_app --release "$ABS_OUT"

test -x "$ABS_OUT/Workstation.app/Contents/MacOS/Workstation"
assert_contains "$LOG_FILE" "|--entitlements|$ABS_ENTITLEMENTS|" "absolute CODESIGN_ENTITLEMENTS should remain unchanged"
assert_contains "$LOG_FILE" "|--keychain|$ABS_KEYCHAIN|" "absolute CODESIGN_KEYCHAIN should remain unchanged"
assert_contains "$LOG_FILE" "|$ABS_OUT/Workstation.app" "absolute OUT_DIR should remain unchanged"

echo "test-build-app: [5/5] missing relative CODESIGN_ENTITLEMENTS fails with resolved path error"
MISSING_OUT="$TMP_WORK/missing-out"
MISSING_ERR="$TMP_WORK/missing.stderr"
if CODESIGN_IDENTITY="$IDENTITY" \
   CODESIGN_ENTITLEMENTS="apps/desktop/assets/does-not-exist.plist" \
   run_build_app --release "$MISSING_OUT" 2>"$MISSING_ERR"; then
  echo "FAIL: expected build-app.sh to fail for missing relative CODESIGN_ENTITLEMENTS" >&2
  exit 1
fi
assert_contains "$MISSING_ERR" "FAIL: CODESIGN_ENTITLEMENTS file not found: $REPO/apps/desktop/assets/does-not-exist.plist" "missing relative CODESIGN_ENTITLEMENTS should report resolved path"

echo "BUILD_APP_SIGNING_PATH_TESTS_PASSED"
