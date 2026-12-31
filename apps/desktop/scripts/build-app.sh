#!/usr/bin/env bash
# Build the pure-Rust Native Shell (NSH) Workstation.app bundle (zero WebView, zero QuickJS).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO="$(cd "$ROOT/../.." && pwd)"
PROFILE="${BUILD_PROFILE:-release}"
OUT=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --debug)
      PROFILE="debug"
      ;;
    --release)
      PROFILE="release"
      ;;
    -h|--help)
      echo "Usage: bash apps/desktop/scripts/build-app.sh [--debug|--release] [OUT_DIR]"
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

OUT="${OUT:-$REPO/dist/desktop}"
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
if not isinstance(version, str):
    sys.exit("FAIL: [package].version in Cargo.toml must be a string")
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

if otool -L "$BIN" | grep -E 'WebKit|JavaScriptCore'; then
  echo "FAIL: binary links WebKit or JavaScriptCore" >&2
  exit 1
fi
if grep -qiE 'quickjs|nsh-js' < <(cargo tree --locked --edges normal); then
  echo "FAIL: QuickJS found in normal dependency tree" >&2
  exit 1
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

codesign --force --sign - --timestamp=none "$APP_DIR"
codesign --verify --verbose=1 "$APP_DIR"

SIZE="$(du -h "$MACOS/Workstation" | awk '{print $1}')"
echo "APP_BUNDLE_BUILT $APP_DIR (binary: $SIZE, pure Rust NSH 0.11.1, zero WebView, zero QuickJS)"
