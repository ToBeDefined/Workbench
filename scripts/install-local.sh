#!/usr/bin/env bash
# Local user-run installer for Workbench Rust Server + MyGo native App + Tern plugin bridge.
# This script touches user-level config (~/.workbench, Tern plugin kv.json, optional wb-omp agent);
# run it explicitly when YOU want to install on your desktop.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
WB_HOME="$HOME/.workbench"
BIN_DIR="$WB_HOME/bin"
SOCK="$WB_HOME/wb.sock"
mkdir -p "$BIN_DIR" "$WB_HOME/sessions" "$WB_HOME/overlays"
chmod 700 "$WB_HOME"

echo "==> Building release Rust binaries (wb-server, wb, wb-stdio-bridge)"
cargo build --release --manifest-path "$REPO/native/Cargo.toml" -p wb-server
install -m 755 "$REPO/native/target/release/wb-server" "$BIN_DIR/wb-server"
install -m 755 "$REPO/native/target/release/wb" "$BIN_DIR/wb"
install -m 755 "$REPO/native/target/release/wb-stdio-bridge" "$BIN_DIR/wb-stdio-bridge"

echo "==> Building pure-native MyGo desktop App (zero WebView)"
APP_PARENT="$HOME/Applications"
mkdir -p "$APP_PARENT"
bash "$REPO/apps/desktop/scripts/build-app.sh" "$WB_HOME/app-build"
rm -rf "$APP_PARENT/Workbench.app"
cp -R "$WB_HOME/app-build/Workbench.app" "$APP_PARENT/Workbench.app"
codesign --force --sign - --timestamp=none "$APP_PARENT/Workbench.app" 2>/dev/null || true

echo "==> Configuring Tern plugin bridge & wb-omp ACP agent (backup first)"
KVDIR="$HOME/Library/Application Support/Tern/plugin-data/workbench"
KVFILE="$KVDIR/kv.json"
mkdir -p "$KVDIR"
KVFILE="$KVFILE" BIN_DIR="$BIN_DIR" SOCK="$SOCK" node -e '
const fs = require("fs");
const p = process.env.KVFILE;
let cur = {};
if (fs.existsSync(p)) { try { cur = JSON.parse(fs.readFileSync(p, "utf8")); } catch {} }
cur.localBridge = {
  socketPath: process.env.SOCK,
  bridgeBinary: process.env.BIN_DIR + "/wb-stdio-bridge",
};
fs.writeFileSync(p, JSON.stringify(cur, null, 2), { mode: 0o600 });
console.log("  wrote localBridge in", p);
'

if command -v tern >/dev/null 2>&1 || [ -x "/Applications/Tern.app/Contents/MacOS/tern" ]; then
  TERN_BIN="$(command -v tern || echo /Applications/Tern.app/Contents/MacOS/tern)"
  SETTINGS="$HOME/Library/Application Support/Tern/settings.json"
  mkdir -p "$WB_HOME/backups"
  if [ -f "$SETTINGS" ]; then cp "$SETTINGS" "$WB_HOME/backups/tern-settings-$(date +%s).json"; fi
  if [ -f "$SETTINGS" ]; then
    SETTINGS="$SETTINGS" BIN_DIR="$BIN_DIR" SOCK="$SOCK" node -e '
const fs = require("fs");
const p = process.env.SETTINGS;
const j = JSON.parse(fs.readFileSync(p, "utf8"));
if (!j.agents || typeof j.agents !== "object") j.agents = {};
if (!Array.isArray(j.agents.custom)) j.agents.custom = [];
const entry = {
  id: "wb-omp",
  name: "Workbench (Rust Server native bridge)",
  command: process.env.BIN_DIR + "/wb-server",
  args: ["acp-stdio", "--socket", process.env.SOCK],
};
const idx = j.agents.custom.findIndex((c) => c && c.id === "wb-omp");
if (idx >= 0) j.agents.custom[idx] = entry; else j.agents.custom.push(entry);
fs.writeFileSync(p, JSON.stringify(j, null, 2) + "\n");
console.log("  updated Tern custom agent wb-omp -> wb-server acp-stdio");
'
  fi
  "$TERN_BIN" plugin reload workbench >/dev/null 2>&1 || true
fi

# Start background Server now (LaunchAgent plist written for persistence across reboots)
mkdir -p "$HOME/Library/LaunchAgents"
PLIST="$HOME/Library/LaunchAgents/dev.workbench.server.plist"
cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>dev.workbench.server</string>
  <key>ProgramArguments</key>
  <array>
    <string>$BIN_DIR/wb-server</string>
    <string>serve</string>
    <string>--home</string>
    <string>$WB_HOME</string>
    <string>--socket</string>
    <string>$SOCK</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardErrorPath</key><string>$WB_HOME/server.log</string>
</dict>
</plist>
EOF

launchctl bootout "gui/$(id -u)/dev.workbench.server" 2>/dev/null || true
launchctl bootstrap "gui/$(id -u)" "$PLIST" 2>/dev/null || launchctl load "$PLIST" 2>/dev/null || true

for i in $(seq 1 30); do
  [ -S "$SOCK" ] && break
  sleep 0.2
done

cat <<DONE

Workbench 本地安装完成：
- Rust Server 常驻后台 (launchd): $BIN_DIR/wb-server (socket: $SOCK)
- MyGo 原生桌面 App (零 WebView): $APP_PARENT/Workbench.app
- Rust CLI: $BIN_DIR/wb --socket $SOCK doctor
- Tern 插件已连接同一 Server；在 Tern 里按 ⌘K 输入 "Workbench: Open Mission Control"，或运行 $TERN_BIN acp wb-omp 打开原生 ACP 聊天。
DONE
