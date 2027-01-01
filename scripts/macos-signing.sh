#!/usr/bin/env bash
# Shared macOS Developer ID signing setup and cleanup helper for GitHub Actions release jobs.
# Compatible with macOS bash 3.2+ and Linux bash.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: bash scripts/macos-signing.sh <check-config|import-cert|cleanup>

Subcommands:
  check-config  Validate required APPLE_* signing/notarization secrets and emit enabled=true|false to GITHUB_OUTPUT.
                Fails fast on refs/tags/v* when any secret is missing; warns and falls back to ad-hoc signing otherwise.
  import-cert   Decode APPLE_CERTIFICATE_P12_BASE64 into an ephemeral keychain under RUNNER_TEMP/workstation-signing
                and emit keychain_path and signing_dir to GITHUB_OUTPUT.
  cleanup       Delete the ephemeral keychain (if present) and remove temporary signing files.
EOF
}

cmd_check_config() {
  local missing=()
  local var
  for var in \
    APPLE_CERTIFICATE_P12_BASE64 \
    APPLE_CERTIFICATE_PASSWORD \
    APPLE_SIGNING_IDENTITY \
    APPLE_ID \
    APPLE_APP_SPECIFIC_PASSWORD \
    APPLE_TEAM_ID; do
    if [ -z "${!var:-}" ]; then
      missing+=("$var")
    fi
  done

  if [ "${#missing[@]}" -eq 0 ]; then
    echo "Apple Developer ID signing and notarization secrets are configured."
    if [ -n "${GITHUB_OUTPUT:-}" ]; then
      echo "enabled=true" >> "$GITHUB_OUTPUT"
    fi
  elif [[ "${GITHUB_REF:-}" == refs/tags/v* ]]; then
    echo "::error::Missing required Apple signing/notarization secrets for tagged release (${GITHUB_REF}): ${missing[*]}" >&2
    exit 1
  else
    echo "::warning::Missing Apple signing/notarization secrets (${missing[*]}) for ${GITHUB_EVENT_NAME:-unknown} (${GITHUB_REF:-unknown}); falling back to ad-hoc signing without notarization."
    if [ -n "${GITHUB_OUTPUT:-}" ]; then
      echo "enabled=false" >> "$GITHUB_OUTPUT"
    fi
  fi
}

cmd_import_cert() {
  : "${APPLE_CERTIFICATE_P12_BASE64:?APPLE_CERTIFICATE_P12_BASE64 must be set}"
  : "${APPLE_CERTIFICATE_PASSWORD:?APPLE_CERTIFICATE_PASSWORD must be set}"

  local signing_dir="${SIGNING_DIR:-${RUNNER_TEMP:?RUNNER_TEMP must be set}/workstation-signing}"
  mkdir -p "$signing_dir"
  chmod 700 "$signing_dir"

  local cert_path="$signing_dir/certificate.p12"
  local keychain_path="$signing_dir/signing.keychain-db"
  local keychain_password
  keychain_password="$(openssl rand -hex 32)"
  echo "::add-mask::$keychain_password"

  # shellcheck disable=SC2064
  trap "rm -f '$cert_path'" EXIT

  printf '%s' "$APPLE_CERTIFICATE_P12_BASE64" | tr -d '\r\n' | base64 --decode > "$cert_path"
  chmod 600 "$cert_path"

  security create-keychain -p "$keychain_password" "$keychain_path"
  security set-keychain-settings -lut 21600 "$keychain_path"
  security unlock-keychain -p "$keychain_password" "$keychain_path"
  security import "$cert_path" \
    -P "$APPLE_CERTIFICATE_PASSWORD" \
    -A -t cert -f pkcs12 \
    -k "$keychain_path"
  rm -f "$cert_path"

  security set-key-partition-list \
    -S apple-tool:,apple:,codesign: \
    -s -k "$keychain_password" \
    "$keychain_path"

  local existing_keychains=()
  local kc
  while IFS= read -r kc; do
    kc="${kc#"${kc%%[![:space:]]*}"}"
    kc="${kc%"${kc##*[![:space:]]}"}"
    kc="${kc#\"}"
    kc="${kc%\"}"
    if [ -n "$kc" ]; then
      existing_keychains+=("$kc")
    fi
  done < <(security list-keychains -d user)
  security list-keychains -d user -s "$keychain_path" ${existing_keychains[@]+"${existing_keychains[@]}"}
  security find-identity -v -p codesigning "$keychain_path"

  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    echo "keychain_path=$keychain_path" >> "$GITHUB_OUTPUT"
    echo "signing_dir=$signing_dir" >> "$GITHUB_OUTPUT"
  fi
}

cmd_cleanup() {
  local fallback_dir="${RUNNER_TEMP:+${RUNNER_TEMP}/workstation-signing}"
  local target_keychain="${KEYCHAIN_PATH:-${fallback_dir:+${fallback_dir}/signing.keychain-db}}"

  if [ -n "$target_keychain" ] && [ -f "$target_keychain" ]; then
    security delete-keychain "$target_keychain" || true
  fi
  if [ -n "${SIGNING_DIR:-}" ] && [ -d "$SIGNING_DIR" ]; then
    rm -rf "$SIGNING_DIR"
  fi
  if [ -n "$fallback_dir" ] && [ -d "$fallback_dir" ]; then
    rm -rf "$fallback_dir"
  fi
}

if [ "$#" -ne 1 ]; then
  usage >&2
  exit 2
fi

case "$1" in
  check-config)
    cmd_check_config
    ;;
  import-cert)
    cmd_import_cert
    ;;
  cleanup)
    cmd_cleanup
    ;;
  -h|--help)
    usage
    exit 0
    ;;
  *)
    echo "macos-signing: unknown subcommand: $1" >&2
    usage >&2
    exit 2
    ;;
esac
