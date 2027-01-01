#!/usr/bin/env bash
# Build the pure-Rust Native Shell (NSH) Workstation.app bundle (zero WebView, zero QuickJS).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO="$(cd "$ROOT/../.." && pwd)"
CALLER_PWD="$PWD"
PROFILE="${BUILD_PROFILE:-release}"
OUT=""

resolve_caller_path() {
  local path="$1"
  if [ -z "$path" ]; then
    printf '%s' ""
  elif [[ "$path" == /* ]]; then
    printf '%s' "$path"
  else
    printf '%s' "$CALLER_PWD/$path"
  fi
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --debug)
      PROFILE="debug"
      ;;
    --release)
      PROFILE="release"
      ;;
    -h|--help)
      cat <<'EOF'
Usage: bash apps/desktop/scripts/build-app.sh [--debug|--release] [OUT_DIR]

Optional signing environment variables:
  CODESIGN_IDENTITY      Signing identity (default: "-" for ad-hoc signing with --timestamp=none).
                         When set to a Developer ID identity, signs with --options runtime --timestamp.
  CODESIGN_ENTITLEMENTS  Entitlements plist path (default: apps/desktop/assets/entitlements.plist
                         when CODESIGN_IDENTITY is set; set to "" to omit --entitlements).
  CODESIGN_KEYCHAIN      Keychain path passed to codesign --keychain when CODESIGN_IDENTITY is set.
EOF
      exit 0
      ;;
    -*)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
    *)
      if [ -z "$OUT" ]; then
        OUT="$1"
      else
        echo "Unexpected positional argument: $1" >&2
        exit 2
      fi
      ;;
  esac
  shift
done

case "$PROFILE" in
  debug|release) ;;
  *)
    echo "Invalid BUILD_PROFILE '$PROFILE' (expected 'debug' or 'release')" >&2
    exit 2
    ;;
esac

OUT="$(resolve_caller_path "${OUT:-$REPO/dist/desktop}")"
APP_DIR="$OUT/Workstation.app"
CONTENTS="$APP_DIR/Contents"
MACOS="$CONTENTS/MacOS"

if [ "${WORKSTATION_VERSION+x}" = "x" ]; then
  BUNDLE_SHORT_VERSION="$WORKSTATION_VERSION"
else
  BUNDLE_SHORT_VERSION="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$ROOT/Cargo.toml" <<'PY'
import pathlib, sys, tomllib

data = tomllib.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
version = data.get("package", {}).get("version", "")
if version == {"workspace": True}:
    version = data.get("workspace", {}).get("package", {}).get("version", "")
if not isinstance(version, str):
    sys.exit("FAIL: [package].version in Cargo.toml must resolve to a string")
print(version.strip())
PY
)"
fi

if [ "${WORKSTATION_BUILD_NUMBER+x}" = "x" ]; then
  BUNDLE_VERSION="$WORKSTATION_BUILD_NUMBER"
else
  BUNDLE_VERSION="$(git -C "$REPO" rev-list --count HEAD 2>/dev/null || true)"
  if ! [[ "$BUNDLE_VERSION" =~ ^[1-9][0-9]*$ ]]; then
    BUNDLE_VERSION="1"
  fi
fi

SEMVER_RE='^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$'
BUILD_NUMBER_RE='^[1-9][0-9]*(\.[0-9]+)*$'

if [ -z "$BUNDLE_SHORT_VERSION" ] || ! [[ "$BUNDLE_SHORT_VERSION" =~ $SEMVER_RE ]]; then
  echo "FAIL: invalid CFBundleShortVersionString '$BUNDLE_SHORT_VERSION' (expected semantic version such as 0.1.0)" >&2
  exit 1
fi

if [ -z "$BUNDLE_VERSION" ] || ! [[ "$BUNDLE_VERSION" =~ $BUILD_NUMBER_RE ]]; then
  echo "FAIL: invalid CFBundleVersion '$BUNDLE_VERSION' (expected positive numeric build version such as 1)" >&2
  exit 1
fi

cd "$ROOT"

if [ "${NSH_SKIP_BUILD:-0}" != "1" ]; then
  if [ "$PROFILE" = "release" ]; then
    cargo build --release --locked
  else
    cargo build --locked
  fi
fi

BIN="$ROOT/target/$PROFILE/workstation-desktop"
test -x "$BIN"

bash "$REPO/scripts/desktop-purity-check.sh" binary "$BIN"
if [ "${NSH_SKIP_DEPS_CHECK:-0}" != "1" ]; then
  bash "$REPO/scripts/desktop-purity-check.sh" deps --manifest-path "$ROOT/Cargo.toml" --locked
fi

rm -rf "$APP_DIR"
if [ "$APP_DIR" != "$OUT/Workstation.app" ]; then rm -rf "$OUT/Workstation.app"; fi
mkdir -p "$MACOS" "$CONTENTS/Resources"
cp "$BIN" "$MACOS/Workstation"
chmod 755 "$MACOS/Workstation"
cp "$ROOT/assets/AppIcon.icns" "$CONTENTS/Resources/AppIcon.icns"
cp "$ROOT/assets/AppIcon.png" "$CONTENTS/Resources/AppIcon.png"

cat > "$CONTENTS/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Workstation</string>
  <key>CFBundleDisplayName</key><string>Workstation</string>
  <key>CFBundleIdentifier</key><string>dev.workstation.superagent</string>
  <key>CFBundleVersion</key><string>${BUNDLE_VERSION}</string>
  <key>CFBundleShortVersionString</key><string>${BUNDLE_SHORT_VERSION}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>Workstation</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>Workstation Deep Links</string>
      <key>CFBundleURLSchemes</key>
      <array><string>workstation</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST

plutil -lint "$CONTENTS/Info.plist"

SIGN_IDENTITY="${CODESIGN_IDENTITY:-}"
SIGN_KEYCHAIN="$(resolve_caller_path "${CODESIGN_KEYCHAIN:-}")"

if [ -z "$SIGN_IDENTITY" ] || [ "$SIGN_IDENTITY" = "-" ]; then
  codesign --force --sign - --timestamp=none "$APP_DIR"
  codesign --verify --verbose=1 "$APP_DIR"
else
  if [ "${CODESIGN_ENTITLEMENTS+x}" = "x" ]; then
    SIGN_ENTITLEMENTS="$(resolve_caller_path "$CODESIGN_ENTITLEMENTS")"
  elif [ -f "$ROOT/assets/entitlements.plist" ]; then
    SIGN_ENTITLEMENTS="$ROOT/assets/entitlements.plist"
  else
    SIGN_ENTITLEMENTS=""
  fi

  codesign_args=(
    --force
    --sign "$SIGN_IDENTITY"
    --options runtime
    --timestamp
  )
  if [ -n "$SIGN_ENTITLEMENTS" ]; then
    if [ ! -f "$SIGN_ENTITLEMENTS" ]; then
      echo "FAIL: CODESIGN_ENTITLEMENTS file not found: $SIGN_ENTITLEMENTS" >&2
      exit 1
    fi
    plutil -lint "$SIGN_ENTITLEMENTS"
    codesign_args+=(--entitlements "$SIGN_ENTITLEMENTS")
  fi
  if [ -n "$SIGN_KEYCHAIN" ]; then
    codesign_args+=(--keychain "$SIGN_KEYCHAIN")
  fi

  codesign "${codesign_args[@]}" "$APP_DIR"
  codesign --verify --deep --strict --verbose=2 "$APP_DIR"
fi

SIZE="$(du -h "$MACOS/Workstation" | awk '{print $1}')"
echo "APP_BUNDLE_BUILT $APP_DIR (binary: $SIZE, pure Rust NSH 0.11.1, zero WebView, zero QuickJS)"
