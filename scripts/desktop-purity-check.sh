#!/usr/bin/env bash
# Shared desktop purity checks for Workstation (zero QuickJS / nsh-js, zero WebView, zero WebKit/JavaScriptCore linkage).
# Fails loudly on command errors without masking exit codes or triggering pipefail SIGPIPE races.
# Compatible with macOS bash 3.2+ and Linux bash.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"

usage() {
  cat <<'EOF'
Usage:
  bash scripts/desktop-purity-check.sh deps [--manifest-path <path>] [--locked]
  bash scripts/desktop-purity-check.sh source [<dir> ...]
  bash scripts/desktop-purity-check.sh binary <binary-path>

Modes:
  deps    Check Cargo normal dependency tree for forbidden quickjs / nsh-js crates.
          Defaults to apps/desktop/Cargo.toml when --manifest-path is omitted.
  source  Scan desktop and UI-kit source directories for forbidden web_view( calls.
          Defaults to apps/desktop/src and apps/desktop/crates/workstation-ui-kit/src.
  binary  Verify Mach-O binary does not link WebKit or JavaScriptCore via otool -L.
EOF
}

check_deps() {
  local manifest_path="$REPO/apps/desktop/Cargo.toml"
  local locked_args=()

  while [ "$#" -gt 0 ]; do
    case "$1" in
      --manifest-path)
        if [ "$#" -lt 2 ] || [ -z "$2" ]; then
          echo "FAIL: --manifest-path requires a path argument" >&2
          exit 2
        fi
        manifest_path="$2"
        shift 2
        ;;
      --manifest-path=*)
        manifest_path="${1#--manifest-path=}"
        if [ -z "$manifest_path" ]; then
          echo "FAIL: --manifest-path requires a path argument" >&2
          exit 2
        fi
        shift
        ;;
      --locked)
        locked_args=(--locked)
        shift
        ;;
      -h|--help)
        usage
        exit 0
        ;;
      *)
        echo "FAIL: unknown option for deps mode: $1" >&2
        usage >&2
        exit 2
        ;;
    esac
  done

  local tree_output=""
  local cargo_rc=0
  tree_output="$(cargo tree --manifest-path "$manifest_path" ${locked_args[@]+"${locked_args[@]}"} --edges normal)" || cargo_rc=$?
  if [ "$cargo_rc" -ne 0 ]; then
    echo "FAIL: cargo tree failed for $manifest_path (exit $cargo_rc)" >&2
    exit "$cargo_rc"
  fi

  local matches=""
  local grep_rc=0
  matches="$(grep -iE 'quickjs|nsh-js' <<< "$tree_output")" || grep_rc=$?
  if [ "$grep_rc" -eq 0 ]; then
    printf '%s\n' "$matches" >&2
    echo "FAIL: QuickJS / nsh-js found in NSH desktop normal dependencies" >&2
    exit 1
  elif [ "$grep_rc" -ne 1 ]; then
    echo "FAIL: grep failed while scanning cargo tree output for $manifest_path (exit $grep_rc)" >&2
    exit "$grep_rc"
  fi
}

check_source() {
  local dirs=()
  while [ "$#" -gt 0 ]; do
    case "$1" in
      -h|--help)
        usage
        exit 0
        ;;
      -*)
        echo "FAIL: unknown option for source mode: $1" >&2
        usage >&2
        exit 2
        ;;
      *)
        dirs+=("$1")
        shift
        ;;
    esac
  done

  if [ "${#dirs[@]}" -eq 0 ]; then
    dirs=(
      "$REPO/apps/desktop/src"
      "$REPO/apps/desktop/crates/workstation-ui-kit/src"
    )
  fi

  local dir=""
  for dir in "${dirs[@]}"; do
    if [ ! -d "$dir" ]; then
      echo "FAIL: desktop purity source directory not found: $dir" >&2
      exit 1
    fi
  done

  local matches=""
  local grep_rc=0
  matches="$(grep -rn "web_view(" -- "${dirs[@]}")" || grep_rc=$?
  if [ "$grep_rc" -eq 0 ]; then
    printf '%s\n' "$matches" >&2
    echo "FAIL: WebView element constructed in desktop or ui-kit src" >&2
    exit 1
  elif [ "$grep_rc" -ne 1 ]; then
    echo "FAIL: grep failed while scanning desktop sources for web_view( (exit $grep_rc)" >&2
    exit "$grep_rc"
  fi
}

check_binary() {
  if [ "$#" -eq 1 ] && { [ "$1" = "-h" ] || [ "$1" = "--help" ]; }; then
    usage
    exit 0
  fi

  if [ "$#" -ne 1 ] || [ -z "$1" ]; then
    echo "FAIL: binary mode requires a single binary path argument" >&2
    usage >&2
    exit 2
  fi

  local bin_path="$1"
  if [ ! -f "$bin_path" ] || [ ! -r "$bin_path" ]; then
    echo "FAIL: binary not found or not readable: $bin_path" >&2
    exit 1
  fi

  local otool_output=""
  local otool_rc=0
  otool_output="$(otool -L "$bin_path")" || otool_rc=$?
  if [ "$otool_rc" -ne 0 ]; then
    echo "FAIL: otool -L failed for $bin_path (exit $otool_rc)" >&2
    exit "$otool_rc"
  fi

  local matches=""
  local grep_rc=0
  matches="$(grep -E 'WebKit|JavaScriptCore' <<< "$otool_output")" || grep_rc=$?
  if [ "$grep_rc" -eq 0 ]; then
    printf '%s\n' "$matches" >&2
    echo "FAIL: binary links WebKit or JavaScriptCore: $bin_path" >&2
    exit 1
  elif [ "$grep_rc" -ne 1 ]; then
    echo "FAIL: grep failed while scanning otool -L output for $bin_path (exit $grep_rc)" >&2
    exit "$grep_rc"
  fi
}

if [ "$#" -lt 1 ]; then
  usage >&2
  exit 2
fi

MODE="$1"
shift

case "$MODE" in
  deps)
    check_deps "$@"
    ;;
  source)
    check_source "$@"
    ;;
  binary)
    check_binary "$@"
    ;;
  -h|--help)
    usage
    exit 0
    ;;
  *)
    echo "FAIL: unknown mode: $MODE" >&2
    usage >&2
    exit 2
    ;;
esac
