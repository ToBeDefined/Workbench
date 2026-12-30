#!/usr/bin/env bash
# Install Workbench Rust Server + NSH native App + Tern plugin bridge for daily use.
# Usage: bash scripts/install-local.sh
# Sandbox/testing overrides (all optional):
#   WB_REAL_HOME          override HOME used for install paths (default: $HOME)
#   WB_SKIP_LAUNCHCTL=1   write plist and build artifacts without calling launchctl
#   WB_SKIP_TERN=1        skip touching Tern config dir
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
REAL_HOME="${WB_REAL_HOME:-$HOME}"
WB_HOME_DIR="${WB_DATA_HOME:-$REAL_HOME/.workbench}"
BIN_DIR="$WB_HOME_DIR/bin"
SOCK="$WB_HOME_DIR/wb.sock"
BACKUP_DIR="$WB_HOME_DIR/backups"
APP_PARENT="$REAL_HOME/Applications"
LAUNCHAGENTS_DIR="$REAL_HOME/Library/LaunchAgents"
PLIST="$LAUNCHAGENTS_DIR/dev.workbench.server.plist"
TERN_DIR="${WB_TERN_DIR:-${TERN_CONFIG_DIR:-$REAL_HOME/Library/Application Support/Tern}}"
ANDROID_SDK="${ANDROID_HOME:-$REAL_HOME/Library/Android/sdk}"

mkdir -p "$BIN_DIR" "$WB_HOME_DIR/sessions" "$WB_HOME_DIR/overlays" "$BACKUP_DIR" "$APP_PARENT" "$LAUNCHAGENTS_DIR"
chmod 700 "$WB_HOME_DIR" "$BACKUP_DIR"

echo "==> [1/5] Building release Rust binaries (wb-server, wb, wb-stdio-bridge)"
cargo build --release --manifest-path "$REPO/native/Cargo.toml" -p wb-server
install -m 755 "$REPO/native/target/release/wb-server" "$BIN_DIR/wb-server"
install -m 755 "$REPO/native/target/release/wb" "$BIN_DIR/wb"
install -m 755 "$REPO/native/target/release/wb-stdio-bridge" "$BIN_DIR/wb-stdio-bridge"

echo "==> [2/5] Building pure-native NSH desktop App (zero WebView, zero QuickJS) -> $APP_PARENT/Workbench.app"
APP_STAGE="$WB_HOME_DIR/app-build"
bash "$REPO/apps/desktop/scripts/build-app.sh" "$APP_STAGE"
rm -rf "$APP_PARENT/Workbench.app"
cp -R "$APP_STAGE/Workbench.app" "$APP_PARENT/Workbench.app"
codesign --force --sign - --timestamp=none "$APP_PARENT/Workbench.app" >/dev/null 2>&1 || true
codesign --verify "$APP_PARENT/Workbench.app"

if [ "${WB_SKIP_TERN:-0}" != "1" ]; then
  echo "==> [3/5] Configuring Tern localBridge and wb-omp agent (with timestamped backups)"
  TERN_DIR="$TERN_DIR" BIN_DIR="$BIN_DIR" SOCK="$SOCK" BACKUP_DIR="$BACKUP_DIR" WB_TERN_ENABLE="${WB_SKIP_TERN_JSON:-0}" python3 - <<'PY'
import json, os, shutil, time
from pathlib import Path

tern_dir = Path(os.environ["TERN_DIR"])
bin_dir = os.environ["BIN_DIR"]
sock = os.environ["SOCK"]
backups = Path(os.environ["BACKUP_DIR"])
stamp = time.strftime("%Y%m%d-%H%M%S")
tsuffix = f"{stamp}-{int(time.time()*1000)%100000}"

def load_json(p: Path):
    if not p.is_file():
        return {}
    shutil.copy2(p, backups / f"{p.name}.{tsuffix}.bak")
    try:
        v = json.loads(p.read_text(encoding="utf-8"))
        return v if isinstance(v, dict) else {}
    except Exception as e:
        print(f"  WARN: {p} invalid JSON ({e}); starting from empty dict (backup kept)")
        return {}

def write_json(p: Path, obj):
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(p.suffix + f".tmp.{os.getpid()}")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    os.chmod(tmp, 0o600)
    os.replace(tmp, p)

kv_p = tern_dir / "plugin-data" / "workbench" / "kv.json"
kv = load_json(kv_p)
lb = kv.get("localBridge") if isinstance(kv.get("localBridge"), dict) else {}
lb.update({"socketPath": sock, "bridgeBinary": f"{bin_dir}/wb-stdio-bridge"})
kv["localBridge"] = lb
write_json(kv_p, kv)
print("  updated", kv_p)

st_p = tern_dir / "settings.json"
st = load_json(st_p)
agents = st.get("agents")
if not isinstance(agents, dict):
    agents = {}
st["agents"] = agents
custom = agents.get("custom")
if not isinstance(custom, list):
    custom = []
agents["custom"] = custom
entry = {
    "id": "wb-omp",
    "name": "Workbench (Rust Server native bridge)",
    "command": f"{bin_dir}/wb-server",
    "args": ["acp-stdio", "--socket", sock],
    "env": {},
}
replaced = False
for i, c in enumerate(custom):
    if isinstance(c, dict) and c.get("id") == "wb-omp":
        merged = dict(c)
        merged.update(entry)
        custom[i] = merged
        replaced = True
        break
if not replaced:
    custom.append(entry)
write_json(st_p, st)
print(f"  updated {st_p} wb-omp (replaced={replaced}, custom total={len(custom)})")
PY
else
  echo "==> [3/5] Skipping Tern configuration (WB_SKIP_TERN=1)"
fi

echo "==> [4/5] Writing launchd plist with full toolchain PATH / JAVA_HOME / ANDROID_HOME"
PLIST="$PLIST" BIN_DIR="$BIN_DIR" REAL_HOME="$REAL_HOME" WB_HOME_DIR="$WB_HOME_DIR" SOCK="$SOCK" ANDROID_SDK="$ANDROID_SDK" python3 - <<'PY'
import os, plistlib, subprocess
from pathlib import Path

plist = Path(os.environ["PLIST"])
bin_dir = os.environ["BIN_DIR"]
home = os.environ["REAL_HOME"]
sock = os.environ["SOCK"]
android = os.environ["ANDROID_SDK"]

extra = ["/opt/homebrew/bin", "/usr/local/bin", f"{home}/.local/bin", f"{home}/.cargo/bin"]
cur_path = os.environ.get("PATH", "")
path_parts = []
for p in extra + cur_path.split(":") + [f"{android}/platform-tools", f"{android}/emulator"]:
    if p and p not in path_parts:
        path_parts.append(p)

env = {
    "HOME": home,
    "PATH": ":".join(path_parts),
    "WORKBENCH_CORE_SOCKET": sock,
}
if os.path.isdir(android):
    env["ANDROID_HOME"] = android
    env["ANDROID_SDK_ROOT"] = android
java_home = os.environ.get("JAVA_HOME", "").strip()
if not java_home and os.path.exists("/usr/libexec/java_home"):
    try:
        java_home = subprocess.check_output(["/usr/libexec/java_home"], text=True, stderr=subprocess.DEVNULL).strip()
    except Exception:
        java_home = ""
if java_home:
    env["JAVA_HOME"] = java_home
    env["PATH"] = f"{java_home}/bin:" + env["PATH"]

d = {
    "Label": "dev.workbench.server",
    "ProgramArguments": [
        f"{bin_dir}/wb-server", "serve",
        "--home", os.environ["WB_HOME_DIR"],
        "--socket", sock,
    ],
    "RunAtLoad": True,
    "KeepAlive": True,
    "ThrottleInterval": 5,
    "StandardOutPath": f"{os.environ['WB_HOME_DIR']}/server.stdout.log",
    "StandardErrorPath": f"{os.environ['WB_HOME_DIR']}/server.log",
    "EnvironmentVariables": env,
}
plist.parent.mkdir(parents=True, exist_ok=True)
with open(plist, "wb") as f:
    plistlib.dump(d, f)
print("  wrote", plist)
print("  PATH entries:", len(path_parts), "| JAVA_HOME:", env.get("JAVA_HOME", "(none)"), "| ANDROID_HOME:", env.get("ANDROID_HOME", "(none)"))
PY

if [ "${WB_SKIP_LAUNCHCTL:-0}" != "1" ]; then
  echo "==> Starting / restarting launchd service dev.workbench.server"
  UID_NUM="$(id -u)"
  launchctl bootout "gui/$UID_NUM/dev.workbench.server" 2>/dev/null || true
  sleep 0.5
  if ! launchctl bootstrap "gui/$UID_NUM" "$PLIST" 2>/dev/null; then
    launchctl load "$PLIST"
  fi
  READY=0
  for _ in $(seq 1 60); do
    if [ -S "$SOCK" ]; then
      if "$BIN_DIR/wb" --socket "$SOCK" doctor 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); sys.exit(0 if d.get('checks') else 1)" 2>/dev/null; then
        READY=1
        break
      fi
    fi
    sleep 0.25
  done
  if [ "$READY" != "1" ]; then
    echo "ERROR: wb-server did not become ready on $SOCK; recent server.log:" >&2
    tail -40 "$WB_HOME_DIR/server.log" >&2 || true
    exit 1
  fi
  echo "  background server is READY on $SOCK"
  "$BIN_DIR/wb" --socket "$SOCK" doctor
else
  echo "==> Skipping launchctl (WB_SKIP_LAUNCHCTL=1)"
fi

if [ "${WB_SKIP_TERN:-0}" != "1" ] && [ "${WB_SKIP_TERN_RELOAD:-0}" != "1" ]; then
  TERN_BIN="$(command -v tern || true)"
  if [ -z "$TERN_BIN" ] && [ -x "/Applications/Tern.app/Contents/MacOS/tern" ]; then
    TERN_BIN="/Applications/Tern.app/Contents/MacOS/tern"
  fi
  if [ -n "$TERN_BIN" ]; then
    echo "==> Reloading Tern workbench plugin and checking load status"
    RELOAD_LOG="$(mktemp -t wb-tern-reload)"
    if ! "$TERN_BIN" plugin reload workbench >"$RELOAD_LOG" 2>&1; then cat "$RELOAD_LOG"; fi
    rm -f "$RELOAD_LOG"
    "$TERN_BIN" plugin list --json 2>/dev/null | python3 -c '
import sys, json
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(0)
for p in d.get("plugins", []):
    if p.get("id") == "workbench":
        print("  Tern plugin workbench status:", p.get("status"), "| problems:", p.get("problems") or p.get("problem") or [])
        break
' || true
  fi
fi

cat <<DONE

Workbench 安装完成：
- 后台常驻 Rust Server: $BIN_DIR/wb-server (launchd label dev.workbench.server, socket $SOCK)
- NSH 原生桌面 App (零 WebView / 零 QuickJS): $APP_PARENT/Workbench.app （双击打开）
- Rust CLI: $BIN_DIR/wb --socket $SOCK doctor
- Tern: 插件已 link 指向本仓库并热重载；原生 ACP 聊天可用 'tern acp wb-omp'（agent id: wb-omp）
DONE
