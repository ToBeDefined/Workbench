#!/usr/bin/env bash
# Build the pure-Rust Native Shell (NSH) Workstation.app bundle (zero WebView, zero QuickJS).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO="$(cd "$ROOT/../.." && pwd)"
OUT="${1:-$REPO/dist/desktop}"
APP_DIR="$OUT/Workstation.app"
CONTENTS="$APP_DIR/Contents"
MACOS="$CONTENTS/MacOS"

cd "$ROOT"

if [ "${NSH_SKIP_BUILD:-0}" != "1" ]; then
  cargo build --release --locked
fi

BIN="$ROOT/target/release/workstation-desktop"
test -x "$BIN"

if otool -L "$BIN" | grep -E 'WebKit|JavaScriptCore'; then
  echo "FAIL: binary links WebKit or JavaScriptCore" >&2
  exit 1
fi
if cargo tree --locked --edges normal | grep -qiE 'quickjs|nsh-js'; then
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
