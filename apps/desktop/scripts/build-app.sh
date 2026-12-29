#!/usr/bin/env bash
# Build the pure-native MyGo Workbench desktop .app bundle (zero WebView) and ad-hoc sign it locally.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO="$(cd "$ROOT/../.." && pwd)"
OUT="${1:-$REPO/dist/mygo-desktop}"
APP_DIR="$OUT/Workbench.app"
CONTENTS="$APP_DIR/Contents"
MACOS="$CONTENTS/MacOS"

rm -rf "$APP_DIR"
mkdir -p "$MACOS" "$CONTENTS/Resources"

cd "$ROOT"
CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o "$MACOS/Workbench" ./cmd/desktop

cat > "$CONTENTS/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Workbench</string>
  <key>CFBundleDisplayName</key><string>Workbench</string>
  <key>CFBundleIdentifier</key><string>dev.workbench.superagent</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleShortVersionString</key><string>1.0.0</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>Workbench</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>Workbench Deep Links</string>
      <key>CFBundleURLSchemes</key>
      <array><string>workbench</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST

codesign --force --sign - --timestamp=none "$APP_DIR" 2>/dev/null || true
codesign --verify --verbose=1 "$APP_DIR" 2>/dev/null || true

echo "APP_BUNDLE_BUILT $APP_DIR"
