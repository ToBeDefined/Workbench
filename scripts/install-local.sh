#!/usr/bin/env bash
# Install Workstation Rust Server + NSH native App + Tern plugin bridge for daily use.
# Usage: bash scripts/install-local.sh
# Sandbox/testing overrides (all optional):
#   WORKSTATION_REAL_HOME          override HOME used for install paths (default: $HOME)
#   WORKSTATION_DATA_HOME          override data dir (default: $REAL_HOME/.workstation)
#   WORKSTATION_TERN_DIR           override Tern config dir
#   WORKSTATION_SKIP_LAUNCHCTL=1   write plist and build artifacts without calling launchctl
#   WORKSTATION_SKIP_TERN=1        skip touching Tern config dir
#   WORKSTATION_SKIP_TERN_JSON=1   skip rewriting Tern JSON files while still linking plugin
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
REAL_HOME="${WORKSTATION_REAL_HOME:-$HOME}"
WORKSTATION_HOME_DIR="${WORKSTATION_DATA_HOME:-$REAL_HOME/.workstation}"
BIN_DIR="$WORKSTATION_HOME_DIR/bin"
SOCK="$WORKSTATION_HOME_DIR/workstation.sock"
BACKUP_DIR="$WORKSTATION_HOME_DIR/backups"
APP_PARENT="$REAL_HOME/Applications"
LAUNCHAGENTS_DIR="$REAL_HOME/Library/LaunchAgents"
PLIST="$LAUNCHAGENTS_DIR/dev.workstation.server.plist"
TERN_DIR="${WORKSTATION_TERN_DIR:-${TERN_CONFIG_DIR:-$REAL_HOME/Library/Application Support/Tern}}"
ANDROID_SDK="${ANDROID_HOME:-$REAL_HOME/Library/Android/sdk}"

# ---------- Migration from legacy Workbench identifiers (dev.workbench.server / ~/.workbench / wb-omp / Workbench.app) ----------
LEGACY_HOME_DIR="$REAL_HOME/.workbench"
LEGACY_LABEL="dev.workbench.server"
LEGACY_PLIST="$LAUNCHAGENTS_DIR/$LEGACY_LABEL.plist"

mkdir -p "$BACKUP_DIR"
if [ "${WORKSTATION_SKIP_LAUNCHCTL:-0}" != "1" ]; then
  UID_NUM="$(id -u)"
  launchctl bootout "gui/$UID_NUM/$LEGACY_LABEL" 2>/dev/null || true
  launchctl unload "$LEGACY_PLIST" 2>/dev/null || true
  if [ -n "$REAL_HOME" ] && [ "$REAL_HOME" != "/" ]; then
    pkill -f "$LEGACY_HOME_DIR/bin/wb-server" 2>/dev/null || true
  fi
fi
if [ -f "$LEGACY_PLIST" ]; then
  cp -p "$LEGACY_PLIST" "$BACKUP_DIR/dev.workbench.server.plist.legacy.bak" 2>/dev/null || true
  rm -f "$LEGACY_PLIST"
fi

LEGACY_HOME_DIR="$LEGACY_HOME_DIR" WORKSTATION_HOME_DIR="$WORKSTATION_HOME_DIR" python3 - <<'PYMIG'
import os, shutil, stat
from pathlib import Path

legacy = Path(os.environ["LEGACY_HOME_DIR"])
new_home = Path(os.environ["WORKSTATION_HOME_DIR"])
OLD_BINS = ("wb-server", "wb", "wb-stdio-bridge", "ws-server", "ws", "ws-stdio-bridge")

def merge_move(src: Path, dst: Path):
    if src.is_symlink() or src.is_file():
        if not os.path.lexists(dst):
            shutil.move(str(src), str(dst))
        return
    if src.is_dir():
        dst.mkdir(parents=True, exist_ok=True)
        for child in sorted(src.iterdir(), key=lambda p: p.name):
            merge_move(child, dst / child.name)
        try:
            src.rmdir()
        except OSError:
            pass

def remove_old_bins(bin_dir: Path):
    if not bin_dir.is_dir():
        return
    for name in OLD_BINS:
        f = bin_dir / name
        if f.is_file() or f.is_symlink():
            try:
                f.unlink()
            except OSError:
                pass

if legacy.is_dir() and legacy.resolve() != new_home.resolve():
    new_home.mkdir(parents=True, exist_ok=True)
    for item in sorted(legacy.iterdir(), key=lambda p: p.name):
        if item.name in ("app-build", "bin"):
            continue
        if item.name.endswith(".sock"):
            continue
        merge_move(item, new_home / item.name)
    remove_old_bins(legacy / "bin")
    for stale in legacy.glob("*.sock"):
        try:
            stale.unlink()
        except OSError:
            pass
    # app-build is only managed build staging cache; remove it after data merged, then rmdir only if empty.
    # Any unmerged user files (from name collisions) keep legacy.rmdir() from removing the directory.
    shutil.rmtree(legacy / "app-build", ignore_errors=True)
    try:
        legacy.rmdir()
    except OSError:
        pass

# Remove stale socket files and legacy binaries in target bin before fresh install
remove_old_bins(new_home / "bin")
for sock_name in ("wb.sock", "ws.sock"):
    sp = new_home / sock_name
    if sp.exists() or sp.is_symlink():
        try:
            if stat.S_ISSOCK(os.lstat(sp).st_mode) or sp.is_symlink():
                sp.unlink()
        except OSError:
            pass
PYMIG

mkdir -p "$BIN_DIR" "$WORKSTATION_HOME_DIR/sessions" "$WORKSTATION_HOME_DIR/overlays" "$BACKUP_DIR" "$APP_PARENT" "$LAUNCHAGENTS_DIR"
chmod 700 "$WORKSTATION_HOME_DIR" "$BACKUP_DIR"

echo "==> [1/5] Building release Rust binaries (workstation-server, workstation, workstation-stdio-bridge)"
cargo build --release --locked --manifest-path "$REPO/native/Cargo.toml" -p workstation-server
install -m 755 "$REPO/native/target/release/workstation-server" "$BIN_DIR/workstation-server"
install -m 755 "$REPO/native/target/release/workstation" "$BIN_DIR/workstation"
install -m 755 "$REPO/native/target/release/workstation-stdio-bridge" "$BIN_DIR/workstation-stdio-bridge"

echo "==> [2/5] Building pure-native NSH desktop App (zero WebView, zero QuickJS) -> $APP_PARENT/Workstation.app"
APP_STAGE="$WORKSTATION_HOME_DIR/app-build"
bash "$REPO/apps/desktop/scripts/build-app.sh" "$APP_STAGE"
rm -rf "$APP_PARENT/Workbench.app"
rm -rf "$APP_PARENT/Workstation.app"
cp -R "$APP_STAGE/Workstation.app" "$APP_PARENT/Workstation.app"
codesign --force --sign - --timestamp=none "$APP_PARENT/Workstation.app" >/dev/null 2>&1 || true
codesign --verify "$APP_PARENT/Workstation.app"

if [ "${WORKSTATION_SKIP_TERN:-0}" != "1" ]; then
  echo "==> [3/5] Configuring Tern localBridge and workstation-omp agent (with timestamped backups)"
  TERN_DIR="$TERN_DIR" BIN_DIR="$BIN_DIR" SOCK="$SOCK" BACKUP_DIR="$BACKUP_DIR" WORKSTATION_TERN_ENABLE="${WORKSTATION_SKIP_TERN_JSON:-0}" python3 - <<'PY'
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

old_pd = tern_dir / "plugin-data" / "workbench"
new_pd = tern_dir / "plugin-data" / "workstation"
if old_pd.is_dir():
    new_pd.mkdir(parents=True, exist_ok=True)
    for item in sorted(old_pd.iterdir(), key=lambda p: p.name):
        dst = new_pd / item.name
        if not dst.exists():
            shutil.move(str(item), str(dst))
    try:
        old_pd.rmdir()
    except OSError:
        pass

kv_p = tern_dir / "plugin-data" / "workstation" / "kv.json"
kv = load_json(kv_p)
lb = kv.get("localBridge") if isinstance(kv.get("localBridge"), dict) else {}
lb.update({"socketPath": sock, "bridgeBinary": f"{bin_dir}/workstation-stdio-bridge"})
kv["localBridge"] = lb
skip_json = os.environ.get("WORKSTATION_TERN_ENABLE") == "1"
if not skip_json:
    write_json(kv_p, kv)
    print("  updated", kv_p)

st_p = tern_dir / "settings.json"
st = load_json(st_p)

OLD_AGENT_IDS = ("wb-omp", "ws-omp")
NEW_AGENT_ID = "workstation-omp"
ALL_KNOWN_AGENT_IDS = (NEW_AGENT_ID,) + OLD_AGENT_IDS

def remap_agent_refs(v):
    if isinstance(v, str):
        return NEW_AGENT_ID if v in OLD_AGENT_IDS else v
    if isinstance(v, list):
        return [remap_agent_refs(x) for x in v]
    if isinstance(v, dict):
        return {(NEW_AGENT_ID if k in OLD_AGENT_IDS else k): remap_agent_refs(val) for k, val in v.items()}
    return v

st = remap_agent_refs(st)
agents = st.get("agents")
if not isinstance(agents, dict):
    agents = {}
st["agents"] = agents
custom = agents.get("custom")
if not isinstance(custom, list):
    custom = []
existing_new = next((c for c in custom if isinstance(c, dict) and c.get("id") == NEW_AGENT_ID), None)
insert_at = next(
    (i for i, c in enumerate(custom) if isinstance(c, dict) and c.get("id") in ALL_KNOWN_AGENT_IDS),
    len(custom),
)
custom = [c for c in custom if not (isinstance(c, dict) and c.get("id") in ALL_KNOWN_AGENT_IDS)]
entry = {
    "id": NEW_AGENT_ID,
    "name": "Workstation (Rust Server native bridge)",
    "command": f"{bin_dir}/workstation-server",
    "args": ["acp-stdio", "--socket", sock],
    "env": {},
}
if isinstance(existing_new, dict):
    merged = dict(existing_new)
    merged.update(entry)
    entry = merged
custom.insert(min(insert_at, len(custom)), entry)
agents["custom"] = custom
if not skip_json:
    write_json(st_p, st)
    print(f"  updated {st_p} {NEW_AGENT_ID} (custom total={len(custom)})")
PY
else
  echo "==> [3/5] Skipping Tern configuration (WORKSTATION_SKIP_TERN=1)"
fi

echo "==> [4/5] Writing launchd plist with full toolchain PATH / JAVA_HOME / ANDROID_HOME"
PLIST="$PLIST" BIN_DIR="$BIN_DIR" REAL_HOME="$REAL_HOME" WORKSTATION_HOME_DIR="$WORKSTATION_HOME_DIR" SOCK="$SOCK" ANDROID_SDK="$ANDROID_SDK" python3 - <<'PY'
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
    "WORKSTATION_CORE_SOCKET": sock,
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
    "Label": "dev.workstation.server",
    "ProgramArguments": [
        f"{bin_dir}/workstation-server", "serve",
        "--home", os.environ["WORKSTATION_HOME_DIR"],
        "--socket", sock,
    ],
    "RunAtLoad": True,
    "KeepAlive": True,
    "ThrottleInterval": 5,
    "StandardOutPath": f"{os.environ['WORKSTATION_HOME_DIR']}/server.stdout.log",
    "StandardErrorPath": f"{os.environ['WORKSTATION_HOME_DIR']}/server.log",
    "EnvironmentVariables": env,
}
plist.parent.mkdir(parents=True, exist_ok=True)
with open(plist, "wb") as f:
    plistlib.dump(d, f)
print("  wrote", plist)
print("  PATH entries:", len(path_parts), "| JAVA_HOME:", env.get("JAVA_HOME", "(none)"), "| ANDROID_HOME:", env.get("ANDROID_HOME", "(none)"))
PY

if [ "${WORKSTATION_SKIP_LAUNCHCTL:-0}" != "1" ]; then
  echo "==> Starting / restarting launchd service dev.workstation.server"
  UID_NUM="$(id -u)"
  launchctl bootout "gui/$UID_NUM/dev.workstation.server" 2>/dev/null || true
  sleep 0.5
  if ! launchctl bootstrap "gui/$UID_NUM" "$PLIST" 2>/dev/null; then
    launchctl load "$PLIST"
  fi
  READY=0
  for _ in $(seq 1 60); do
    if [ -S "$SOCK" ]; then
      if "$BIN_DIR/workstation" --json --socket "$SOCK" doctor 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); sys.exit(0 if d.get('checks') else 1)" 2>/dev/null; then
        READY=1
        break
      fi
    fi
    sleep 0.25
  done
  if [ "$READY" != "1" ]; then
    echo "ERROR: workstation-server did not become ready on $SOCK; recent server.log:" >&2
    tail -40 "$WORKSTATION_HOME_DIR/server.log" >&2 || true
    exit 1
  fi
  echo "  background server is READY on $SOCK"
  "$BIN_DIR/workstation" --socket "$SOCK" doctor
else
  echo "==> Skipping launchctl (WORKSTATION_SKIP_LAUNCHCTL=1)"
fi

TERN_SUMMARY="插件跳过（WORKSTATION_SKIP_TERN 或 WORKSTATION_SKIP_TERN_RELOAD 已设置）；原生 ACP 聊天可用 'tern acp workstation-omp'（agent id: workstation-omp）"
if [ "${WORKSTATION_SKIP_TERN:-0}" != "1" ] && [ "${WORKSTATION_SKIP_TERN_RELOAD:-0}" != "1" ]; then
  TERN_BIN="$(command -v tern || true)"
  if [ -z "$TERN_BIN" ] && [ -x "/Applications/Tern.app/Contents/MacOS/tern" ]; then
    TERN_BIN="/Applications/Tern.app/Contents/MacOS/tern"
  fi
  if [ -n "$TERN_BIN" ]; then
    echo "==> Linking & reloading Tern workstation plugin (unlinking legacy workbench id)"
    RELOAD_LOG="$(mktemp -t workstation-tern-reload.XXXXXX)"
    "$TERN_BIN" plugin unlink workbench >>"$RELOAD_LOG" 2>&1 || true
    if "$TERN_BIN" plugin link "$REPO/clients/tern-plugin" >>"$RELOAD_LOG" 2>&1; then
      if "$TERN_BIN" plugin reload workstation >>"$RELOAD_LOG" 2>&1; then
        TERN_SUMMARY="插件已 link 指向本仓库并热重载；原生 ACP 聊天可用 'tern acp workstation-omp'（agent id: workstation-omp）"
      else
        cat "$RELOAD_LOG"
        TERN_SUMMARY="插件已 link 指向本仓库，但热重载返回非零状态（请查看上方日志）；原生 ACP 聊天可用 'tern acp workstation-omp'（agent id: workstation-omp）"
      fi
    else
      cat "$RELOAD_LOG"
      TERN_SUMMARY="插件 link 失败（未指向本仓库，请查看上方日志）；原生 ACP 聊天可用 'tern acp workstation-omp'（agent id: workstation-omp）"
    fi
    rm -f "$RELOAD_LOG"
    "$TERN_BIN" plugin list --json 2>/dev/null | python3 -c '
import sys, json
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(0)
for p in d.get("plugins", []):
    if p.get("id") == "workstation":
        print("  Tern plugin workstation status:", p.get("status"), "| problems:", p.get("problems") or p.get("problem") or [])
        break
' || true
  else
    echo "==> Skipping Tern plugin link & reload (tern CLI not found)"
    TERN_SUMMARY="未检测到 tern CLI，已跳过插件 link 与热重载（安装 Tern 后可执行 tern plugin link \"$REPO/clients/tern-plugin\"）"
  fi
fi

cat <<DONE

Workstation 安装完成：
- 后台常驻 Rust Server: $BIN_DIR/workstation-server (launchd label dev.workstation.server, socket $SOCK)
- NSH 原生桌面 App (零 WebView / 零 QuickJS): $APP_PARENT/Workstation.app （双击打开）
- Rust CLI: $BIN_DIR/workstation --socket $SOCK doctor
- Tern: $TERN_SUMMARY
DONE
