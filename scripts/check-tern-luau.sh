#!/usr/bin/env bash
# Shared Tern Luau plugin verifier for Workstation (pre-commit, preflight, test, verify, and CI).
# Always validates clients/tern-plugin/plugin.toml offline via scripts/tern-manifest-check.py,
# then runs all clients/tern-plugin/tests/*_spec.luau headless unit specs and luau-lsp typecheck.
# Zero-Node, offline-ready, compatible with macOS bash 3.2+ and Linux bash.
#
# Usage:
#   bash scripts/check-tern-luau.sh [--strict]
#
# Options:
#   --strict    Fail if headless Luau runtime (lune/luau) or luau-lsp is missing
#               (also enabled automatically when CI=1 or CI=true).
#   -h, --help  Show this help message.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

strict=0
if [ "${CI:-}" = "1" ] || [ "${CI:-}" = "true" ]; then
  strict=1
fi

usage() {
  cat <<'EOF'
Usage: bash scripts/check-tern-luau.sh [--strict]

Options:
  --strict    Fail if headless Luau runtime (lune/luau) or luau-lsp is missing
              (also enabled automatically when CI=1 or CI=true).
  -h, --help  Show this help message.
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --strict)
      strict=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    -*)
      echo "check-tern-luau: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
    *)
      echo "check-tern-luau: unexpected positional argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

# Discover headless Luau runtime matching clients/tern-plugin/scripts/verify.py:find_headless_luau_runtime.
# Returns: 0 if found, 1 if not installed, 2 if an explicit env override points to a missing file.
find_headless_luau_runtime() {
  local wanted_lune="${LUNE_BIN:-${LUNE_PATH:-}}"
  if [ -n "$wanted_lune" ]; then
    if [ -f "$wanted_lune" ]; then
      return 0
    fi
    echo "ERROR: check-tern-luau: lune binary specified via LUNE_BIN/LUNE_PATH not found: $wanted_lune" >&2
    return 2
  fi

  local wanted_luau="${LUAU_BIN:-${LUAU_CLI:-}}"
  if [ -n "$wanted_luau" ]; then
    if [ -f "$wanted_luau" ]; then
      return 0
    fi
    echo "ERROR: check-tern-luau: luau binary specified via LUAU_BIN/LUAU_CLI not found: $wanted_luau" >&2
    return 2
  fi

  local candidate
  for candidate in \
    "$REPO/.workbench-local/tools/lune/lune" \
    "$REPO/.workbench-local/tools/lune/bin/lune" \
    "$REPO/.workbench-local/bin/lune"; do
    if [ -f "$candidate" ]; then
      return 0
    fi
  done
  if command -v lune >/dev/null 2>&1; then
    return 0
  fi

  for candidate in \
    "$REPO/.workbench-local/tools/luau/luau" \
    "$REPO/.workbench-local/bin/luau"; do
    if [ -f "$candidate" ]; then
      return 0
    fi
  done
  if command -v luau >/dev/null 2>&1 || command -v luau-cli >/dev/null 2>&1; then
    return 0
  fi

  return 1
}

# Discover luau-lsp matching clients/tern-plugin/scripts/verify.py:find_luau_lsp.
# Returns: 0 if found, 1 if not installed, 2 if an explicit env override points to a missing file.
find_luau_lsp() {
  local wanted_lsp="${LUAU_LSP_PATH:-${LUAU_LSP:-}}"
  if [ -n "$wanted_lsp" ]; then
    if [ -f "$wanted_lsp" ]; then
      return 0
    fi
    echo "ERROR: check-tern-luau: luau-lsp binary specified via LUAU_LSP_PATH/LUAU_LSP not found: $wanted_lsp" >&2
    return 2
  fi

  local candidate
  for candidate in \
    "$REPO/.workbench-local/tools/luau-lsp/luau-lsp" \
    "$REPO/.workbench-local/tools/luau-lsp/bin/luau-lsp" \
    "$REPO/.workbench-local/tools/luau-lsp/current/luau-lsp" \
    "$REPO/.workbench-local/bin/luau-lsp"; do
    if [ -f "$candidate" ]; then
      return 0
    fi
  done
  if command -v luau-lsp >/dev/null 2>&1; then
    return 0
  fi

  return 1
}

status=0

echo "check-tern-luau: validating clients/tern-plugin/plugin.toml..."
if ! PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/scripts/tern-manifest-check.py" "$REPO/clients/tern-plugin"; then
  exit 1
fi

specs=()
prev_nullglob=0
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
  echo "FAIL: check-tern-luau: no Tern Luau unit specs found matching clients/tern-plugin/tests/*_spec.luau" >&2
  exit 1
fi

runtime_rc=0
find_headless_luau_runtime || runtime_rc=$?
if [ "$runtime_rc" -eq 0 ]; then
  echo "check-tern-luau: running ${#specs[@]} headless Tern Luau unit spec(s)..."
  while IFS= read -r spec_path; do
    spec_rel="${spec_path#clients/tern-plugin/}"
    spec_rc=0
    PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/clients/tern-plugin/scripts/verify.py" --unit-headless "$spec_rel" || spec_rc=$?
    if [ "$spec_rc" -ne 0 ]; then
      status="$spec_rc"
      break
    fi
  done < <(printf '%s\n' "${specs[@]}" | LC_ALL=C sort)
elif [ "$runtime_rc" -eq 2 ]; then
  status=1
elif [ "$strict" -eq 1 ]; then
  echo "ERROR: check-tern-luau: headless Luau runtime ('lune' or 'luau') is required in --strict/CI mode but was not found." >&2
  echo "ERROR: check-tern-luau: install pinned tools via 'bash scripts/install-luau-tools.sh' and add .workbench-local/tools/luau-tools to PATH." >&2
  status=1
else
  echo "check-tern-luau: warning: headless Luau runtime ('lune' or 'luau') not found; skipping ${#specs[@]} headless unit spec(s) (install via 'bash scripts/install-luau-tools.sh' and add .workbench-local/tools/luau-tools to PATH for full local parity)." >&2
fi

lsp_rc=0
find_luau_lsp || lsp_rc=$?
if [ "$lsp_rc" -eq 0 ]; then
  echo "check-tern-luau: running luau-lsp typecheck..."
  typecheck_rc=0
  PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/clients/tern-plugin/scripts/verify.py" --mode typecheck || typecheck_rc=$?
  if [ "$typecheck_rc" -ne 0 ]; then
    status="$typecheck_rc"
  fi
elif [ "$lsp_rc" -eq 2 ]; then
  status=1
elif [ "$strict" -eq 1 ]; then
  echo "ERROR: check-tern-luau: 'luau-lsp' is required in --strict/CI mode but was not found." >&2
  echo "ERROR: check-tern-luau: install pinned tools via 'bash scripts/install-luau-tools.sh' and add .workbench-local/tools/luau-tools to PATH." >&2
  status=1
else
  echo "check-tern-luau: warning: 'luau-lsp' not found; skipping Luau typecheck (install via 'bash scripts/install-luau-tools.sh' and add .workbench-local/tools/luau-tools to PATH for full local parity)." >&2
fi

exit "$status"
