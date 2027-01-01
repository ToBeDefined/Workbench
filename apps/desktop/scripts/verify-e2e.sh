#!/usr/bin/env bash
# Repeatable, self-contained verification for the NSH desktop client.
# Never touches ~/.workstation tasks, never calls a paid model, cleans up its processes.
set -euo pipefail

HERE="$(cd "$(dirname "$0")/.." && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
NSH_BIN="${NSH_BIN:-$REPO/.workbench-local/tools/nsh-0.11.1/nsh/bin/nsh}"
DEMO_DIR="${DEMO_DIR:-/tmp/workstation-nsh-e2e-verify}"
CI_MODE=0
SHOTS_OUT=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --ci)
      CI_MODE=1
      ;;
    -h|--help)
      cat <<'EOF'
Usage: bash apps/desktop/scripts/verify-e2e.sh [--ci] [SHOTS_OUT]

Options:
  --ci        Skip architecture-guard, QuickJS dep check, and desktop cargo tests
              (already enforced by preflight and native-and-desktop CI jobs),
              and build only the workstation-server binary needed by demo_fixture.py.
  -h, --help  Show this help message.

Environment variables:
  NSH_BIN               Path to pinned nsh 0.11.1 CLI binary.
  NSH_CARGO_TARGET_DIR  Optional CARGO_TARGET_DIR dedicated to nsh Rust/dev-host builds.
  DEMO_DIR              Isolated demo fixture directory (default: /tmp/workstation-nsh-e2e-verify).
EOF
      exit 0
      ;;
    -*)
      echo "Unknown option: $1" >&2
      echo "Usage: bash apps/desktop/scripts/verify-e2e.sh [--ci] [SHOTS_OUT]" >&2
      exit 2
      ;;
    *)
      if [ -z "$SHOTS_OUT" ]; then
        SHOTS_OUT="$1"
      else
        echo "Unexpected positional argument: $1" >&2
        exit 2
      fi
      ;;
  esac
  shift
done

SHOTS_OUT="${SHOTS_OUT:-/tmp/workstation-nsh-gallery}"

cleanup() {
  python3 "$HERE/scripts/demo_fixture.py" stop --dir "$DEMO_DIR" >/dev/null 2>&1 || true
}
trap cleanup EXIT

if [ ! -x "$NSH_BIN" ]; then
  echo "Pinned NSH 0.11.1 CLI not found at $NSH_BIN. Install via:" >&2
  echo "  NSH_VERSION=v0.11.1 NSH_INSTALL_DIR=/tmp/nsh-cli curl -fsSL https://nsh.dev/install.sh | sh" >&2
  echo "Or set NSH_BIN to a working nsh 0.11.1 binary." >&2
  exit 1
fi

if [ "$CI_MODE" -eq 1 ]; then
  echo "==> [1/6] Skipping architecture-guard & QuickJS dep check in --ci mode (already enforced in preflight)"
  echo "==> [2/6] Build workstation-server binary for E2E fixture (--ci: desktop cargo tests run in native-and-desktop)"
  cargo build --manifest-path "$REPO/native/Cargo.toml" -p workstation-server --bin workstation-server --locked
else
  bash "$REPO/scripts/architecture-guard.sh"

  echo "==> [1/6] Verify zero QuickJS / nsh-js in normal dependency tree"
  bash "$REPO/scripts/desktop-purity-check.sh" deps --manifest-path "$HERE/Cargo.toml" --locked
  echo "  OK: pure Rust NSH dependency tree has no QuickJS"

  echo "==> [2/6] Build workstation-server and run cargo unit + integration tests (PTY, UDS reconnect, TLS WSS + DPoP + TOTP)"
  cargo build --manifest-path "$REPO/native/Cargo.toml" -p workstation-server --locked
  (cd "$HERE" && cargo test -q --workspace --locked -- --test-threads=1)
fi

rm -rf "$SHOTS_OUT"
mkdir -p "$SHOTS_OUT"

run_nsh_test() {
  local log_name="$1"
  shift
  local log_file="$SHOTS_OUT/${log_name}.log"
  echo "  log: $log_file"
  if [ -n "${NSH_CARGO_TARGET_DIR:-}" ]; then
    (cd "$HERE" && CARGO_TARGET_DIR="$NSH_CARGO_TARGET_DIR" "$@" 2>&1 | tee "$log_file")
  else
    (cd "$HERE" && "$@" 2>&1 | tee "$log_file")
  fi
}

echo "==> [3/6] Pre-build macOS NSH dev host and run offline desktop shell smoke test"
# Run App.test.tsx BEFORE starting demo_fixture.py so cold-runner macOS dev-host
# compilation (~14m) cannot eat into workstation-server's 15-minute gate_timeout_ms
# before e2e/workstation_e2e.test.tsx inspects the seeded pending permission gate.
mkdir -p "$DEMO_DIR"
run_nsh_test "03-app-smoke" \
  env WORKSTATION_CORE_SOCKET="$DEMO_DIR/offline-smoke.sock" WORKSTATION_THEME_FILE="$DEMO_DIR/offline-smoke-theme" \
  "$NSH_BIN" test App.test.tsx --target macos --headless

echo "==> [4/6] Set up fresh isolated workstation-server demo fixture (self-heal + open permission gate)"
python3 "$HERE/scripts/demo_fixture.py" setup --dir "$DEMO_DIR" --fresh > /tmp/workstation-nsh-e2e-manifest.json
SOCK="$(python3 -c "import json; print(json.load(open('$DEMO_DIR/demo.json'))['socketPath'])")"
REPO_PATH="$(python3 -c "import json; print(json.load(open('$DEMO_DIR/demo.json'))['repoPath'])")"
echo "  demo socket: $SOCK"

echo "==> [5/6] Platform AppKit headless E2E against live demo fixture (offscreen PNG capture)"
run_nsh_test "05-workstation-e2e" \
  env WORKSTATION_CORE_SOCKET="$SOCK" WORKSTATION_NSH_E2E_REPO="$REPO_PATH" WORKSTATION_NSH_SHOTS="$SHOTS_OUT" WORKSTATION_THEME_FILE="$DEMO_DIR/main-theme" \
  "$NSH_BIN" test e2e/workstation_e2e.test.tsx --target macos --headless

echo "==> [5b/6] Theme presets live switching, pixel screenshots and cross-instance persistence"
mkdir -p "$SHOTS_OUT/themes"
THEME_FILE="$DEMO_DIR/desktop-theme"
run_nsh_test "05b-theme-presets" \
  env WORKSTATION_CORE_SOCKET="$SOCK" WORKSTATION_NSH_E2E_REPO="$REPO_PATH" WORKSTATION_NSH_THEME_SHOTS="$SHOTS_OUT/themes" WORKSTATION_THEME_FILE="$THEME_FILE" \
  "$NSH_BIN" test e2e/theme_presets.test.tsx --target macos --headless
test "$(cat "$THEME_FILE")" = "glacier"

echo "==> [5c/6] Dynamic workflow DAG online add/remove/retry E2E (real server mutation + auto-run)"
run_nsh_test "05c-workflow-dynamic" \
  env WORKSTATION_CORE_SOCKET="$SOCK" WORKSTATION_NSH_E2E_REPO="$REPO_PATH" WORKSTATION_NSH_SHOTS="$SHOTS_OUT" WORKSTATION_THEME_FILE="$DEMO_DIR/main-theme" \
  "$NSH_BIN" test e2e/workflow_dynamic_e2e.test.tsx --target macos --headless

echo "==> [5d/6] Workflow Studio template versioning + canvas orchestration + instance apply E2E (real server)"
mkdir -p "$DEMO_DIR/studio-ws"
run_nsh_test "05d-workflow-studio" \
  env WORKSTATION_CORE_SOCKET="$SOCK" WORKSTATION_NSH_E2E_REPO="$REPO_PATH" WORKSTATION_NSH_STUDIO_WORK="$DEMO_DIR/studio-ws" WORKSTATION_NSH_SHOTS="$SHOTS_OUT" WORKSTATION_THEME_FILE="$DEMO_DIR/main-theme" \
  "$NSH_BIN" test e2e/workflow_studio_e2e.test.tsx --target macos --headless

echo "==> [5e/6] Multi-window Studio modal owner isolation + detached modal host E2E"
run_nsh_test "05e-studio-multiwindow" \
  env WORKSTATION_CORE_SOCKET="$SOCK" WORKSTATION_NSH_E2E_REPO="$REPO_PATH" WORKSTATION_NSH_SHOTS="$SHOTS_OUT" WORKSTATION_THEME_FILE="$DEMO_DIR/main-theme" \
  "$NSH_BIN" test e2e/studio_multiwindow_e2e.test.tsx --target macos --headless

echo "==> [6/6] Assert expected gallery screenshots were produced"
for f in \
  01-task-session-gate.png \
  02-diff-with-pinned-gate.png \
  05-selfheal-timeline.png \
  07-composer-modal-filled.png \
  09-embedded-pty-terminal.png \
  10-context-capsule.png \
  11-board.png \
  12-code-browser-editor.png \
  13-settings-remote-security.png   16-detached-diff-window.png   17-detached-terminal-window.png \
  18-dynamic-wf-add-modal.png \
  19-dynamic-wf-after-add-done.png \
  20-dynamic-wf-remove-preview.png \
  21-dynamic-wf-after-remove-and-retry.png \
  22-studio-template-library.png \
  23-studio-ios-template-canvas.png \
  24-studio-cycle-rejected-toast.png \
  25-studio-custom-blueprint-editing.png \
  26-studio-save-as-modal.png \
  27-studio-published-v1.png \
  28-studio-publish-v2-modal.png \
  29-studio-history-version-diff.png \
  30-studio-after-rollback-v3.png \
  31-studio-launch-modal.png \
  32-studio-launched-dag-done.png \
  33-studio-instance-canvas-done.png \
  34-studio-instance-continue-after-done.png \
  35-studio-preflight-check-tab.png \
  36-studio-detached-modal-owner.png \
  37-studio-main-no-detached-modal.png; do
  test -s "$SHOTS_OUT/$f" || { echo "missing screenshot $f" >&2; exit 1; }
done

for tf in \
  theme-01-glacier.png \
  theme-02-monochrome.png \
  theme-03-copper.png \
  theme-04-violet.png \
  theme-07-porcelain.png \
  theme-08-porcelain-diff.png \
  theme-09-ivory.png \
  theme-10-frost.png \
  theme-11-picker-light-modal.png \
  theme-00-picker-modal.png \
  theme-05-persisted-violet-relaunch.png \
  theme-06-settings-glacier.png; do
  test -s "$SHOTS_OUT/themes/$tf" || { echo "missing theme screenshot $tf" >&2; exit 1; }
done

COUNT="$(find "$SHOTS_OUT" -maxdepth 1 -name '*.png' | wc -l | tr -d ' ')"
echo "ALL_NSH_VERIFICATION_PASSED (screenshots: $COUNT in $SHOTS_OUT)"
