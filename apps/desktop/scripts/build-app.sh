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

OTOOL_OUT="$(otool -L "$BIN")"
grep_status=0
grep -E 'WebKit|JavaScriptCore' <<< "$OTOOL_OUT" || grep_status=$?
if [ "$grep_status" -eq 0 ]; then
  echo "FAIL: binary links WebKit or JavaScriptCore" >&2
  exit 1
elif [ "$grep_status" -ne 1 ]; then
  echo "FAIL: grep failed while checking binary linkage (exit $grep_status)" >&2
  exit "$grep_status"
fi
CARGO_TREE_OUT="$(cargo tree --locked --edges normal)"
grep_status=0
grep -qiE 'quickjs|nsh-js' <<< "$CARGO_TREE_OUT" || grep_status=$?
if [ "$grep_status" -eq 0 ]; then
  echo "FAIL: QuickJS found in normal dependency tree" >&2
  exit 1
elif [ "$grep_status" -ne 1 ]; then
  echo "FAIL: grep failed while checking normal dependency tree (exit $grep_status)" >&2
  exit "$grep_status"
fi

rm -rf "$APP_DIR"
if [ "$APP_DIR" != "$OUT/Workstation.app" ]; then rm -rf "$OUT/Workstation.app"; fi
mkdir -p "$MACOS" "$CONTENTS/Resources"
cp "$BIN" "$MACOS/Workstation"
chmod 755 "$MACOS/Workstation"
cp "$ROOT/assets/AppIcon.icns" "$CONTENTS/Resources/AppIcon.icns"
cp "$ROOT/assets/AppIcon.png" "$CONTENTS/Resources/AppIcon.png"

cat > "$CONTENTS/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Workstation</string>
  <key>CFBundleDisplayName</key><string>Workstation</string>
  <key>CFBundleIdentifier</key><string>dev.workstation.superagent</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleShortVersionString</key><string>1.0.0</string>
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

codesign --force --sign - --timestamp=none "$APP_DIR"
codesign --verify --verbose=1 "$APP_DIR"

SIZE="$(du -h "$MACOS/Workstation" | awk '{print $1}')"
echo "APP_BUNDLE_BUILT $APP_DIR (binary: $SIZE, pure Rust NSH 0.11.1, zero WebView, zero QuickJS)"
