#!/usr/bin/env bash
# Run cargo-llvm-cov across native/, workstation-desktop-core, and workstation-ui-kit,
# emit combined LCOV and per-crate Markdown summary, and enforce baseline-ratcheted
# line-coverage floors across all Linux-compatible crates.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

CARGO_BIN="${CARGO:-cargo}"
CI_MODE=0
ENFORCE=1
OUT_DIR="$REPO/coverage"

usage() {
  cat <<'EOF'
Usage: bash scripts/coverage.sh [OPTIONS]

Options:
  --ci              Use --locked for Cargo invocations (CI parity)
  --out-dir <DIR>   Output directory for LCOV and summary files (default: coverage/)
  --no-enforce      Report coverage without failing when a crate is below its floor
  -h, --help        Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --ci)
      CI_MODE=1
      ;;
    --out-dir)
      if [ "$#" -lt 2 ]; then
        echo "Missing value for --out-dir" >&2
        exit 2
      fi
      shift
      OUT_DIR="$1"
      ;;
    --no-enforce)
      ENFORCE=0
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

if ! "$CARGO_BIN" llvm-cov --version >/dev/null 2>&1; then
  echo "cargo-llvm-cov is not installed." >&2
  echo "Install llvm-tools-preview and cargo-llvm-cov via:" >&2
  echo "  rustup component add llvm-tools-preview" >&2
  echo "  cargo install --locked cargo-llvm-cov" >&2
  exit 1
fi

CARGO_LOCKED_ARGS=()
if [ "$CI_MODE" -eq 1 ]; then
  CARGO_LOCKED_ARGS=(--locked)
fi

mkdir -p "$OUT_DIR"

echo "==> [1/4] Measuring line coverage for native/ workspace"
"$CARGO_BIN" llvm-cov \
  --manifest-path "$REPO/native/Cargo.toml" \
  --workspace \
  ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"} \
  --no-report \
  -- --test-threads=4

"$CARGO_BIN" llvm-cov report \
  --manifest-path "$REPO/native/Cargo.toml" \
  --lcov \
  --output-path "$OUT_DIR/native.lcov"

"$CARGO_BIN" llvm-cov report \
  --manifest-path "$REPO/native/Cargo.toml" \
  --json \
  --summary-only \
  --output-path "$OUT_DIR/native-summary.json"

echo "==> [2/4] Measuring line coverage for workstation-desktop-core"
"$CARGO_BIN" llvm-cov \
  --manifest-path "$REPO/apps/desktop/Cargo.toml" \
  -p workstation-desktop-core \
  ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"} \
  --no-report

"$CARGO_BIN" llvm-cov report \
  --manifest-path "$REPO/apps/desktop/Cargo.toml" \
  -p workstation-desktop-core \
  --lcov \
  --output-path "$OUT_DIR/desktop-core.lcov"

"$CARGO_BIN" llvm-cov report \
  --manifest-path "$REPO/apps/desktop/Cargo.toml" \
  -p workstation-desktop-core \
  --json \
  --summary-only \
  --output-path "$OUT_DIR/desktop-core-summary.json"

echo "==> [3/4] Measuring line coverage for workstation-ui-kit"
"$CARGO_BIN" llvm-cov \
  --manifest-path "$REPO/apps/desktop/Cargo.toml" \
  -p workstation-ui-kit \
  ${CARGO_LOCKED_ARGS[@]+"${CARGO_LOCKED_ARGS[@]}"} \
  --no-report

"$CARGO_BIN" llvm-cov report \
  --manifest-path "$REPO/apps/desktop/Cargo.toml" \
  -p workstation-ui-kit \
  --lcov \
  --output-path "$OUT_DIR/ui-kit.lcov"

"$CARGO_BIN" llvm-cov report \
  --manifest-path "$REPO/apps/desktop/Cargo.toml" \
  -p workstation-ui-kit \
  --json \
  --summary-only \
  --output-path "$OUT_DIR/ui-kit-summary.json"

cat "$OUT_DIR/native.lcov" "$OUT_DIR/desktop-core.lcov" "$OUT_DIR/ui-kit.lcov" > "$OUT_DIR/lcov.info"

echo "==> [4/4] Generating per-crate summary and checking line-coverage floors"
REPORT_ARGS=(
  --repo-root "$REPO"
  --json "$OUT_DIR/native-summary.json"
  --json "$OUT_DIR/desktop-core-summary.json"
  --json "$OUT_DIR/ui-kit-summary.json"
  --markdown-out "$OUT_DIR/summary.md"
)
if [ "$ENFORCE" -eq 1 ]; then
  REPORT_ARGS+=(--enforce)
fi

STATUS=0
PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/scripts/coverage_report.py" "${REPORT_ARGS[@]}" || STATUS=$?

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  cat "$OUT_DIR/summary.md" >> "$GITHUB_STEP_SUMMARY"
fi

echo "LCOV report written to: $OUT_DIR/lcov.info"
exit "$STATUS"
