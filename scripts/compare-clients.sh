#!/usr/bin/env bash
# Launch MyGo Workbench and NSH Workbench side by side for comparison.
#
# Modes:
#   scripts/compare-clients.sh                 # both connect to default ~/.workbench/wb.sock (or --server-socket PATH)
#   scripts/compare-clients.sh --demo          # start isolated fake-omp demo server with rich tasks & a pending Gate, open both on it
#   scripts/compare-clients.sh --stop-demo     # stop the demo server started by --demo
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
MYGO_APP="$REPO/dist/mygo-desktop/Workbench.app"
NSH_APP="$REPO/dist/nsh-desktop/Workbench-NSH.app"
DEMO_DIR="/tmp/wb-compare-demo"
MODE="live"
SOCKET=""

while [ $# -gt 0 ]; do
  case "$1" in
    --demo) MODE="demo"; shift ;;
    --stop-demo) MODE="stop-demo"; shift ;;
    --server-socket) SOCKET="${2:-}"; shift 2 ;;
    *) echo "unknown arg: $1" >&2; exit 1 ;;
  esac
done

if [ "$MODE" = "stop-demo" ]; then
  python3 "$REPO/apps/desktop-nsh/scripts/demo_fixture.py" stop --dir "$DEMO_DIR"
  echo "Demo comparison server stopped."
  exit 0
fi

if [ ! -x "$MYGO_APP/Contents/MacOS/Workbench" ]; then
  echo "Building MyGo Workbench.app..."
  bash "$REPO/apps/desktop/scripts/build-app.sh" "$REPO/dist/mygo-desktop"
fi

if [ ! -x "$NSH_APP/Contents/MacOS/WorkbenchNSH" ]; then
  echo "Building NSH Workbench-NSH.app..."
  bash "$REPO/apps/desktop-nsh/scripts/build-app.sh" "$REPO/dist/nsh-desktop"
fi

if [ "$MODE" = "demo" ]; then
  python3 "$REPO/apps/desktop-nsh/scripts/demo_fixture.py" setup --dir "$DEMO_DIR" --fresh > /tmp/wb-compare-demo-manifest.json
  SOCKET="$(python3 -c "import json; print(json.load(open('$DEMO_DIR/demo.json'))['socketPath'])")"
  echo "Demo wb-server ready on $SOCKET (self-heal task, open permission gate, Swift/Kotlin diffs)."
else
  if [ -z "$SOCKET" ]; then
    SOCKET="$HOME/.workbench/wb.sock"
  fi
  echo "Both clients will connect to live socket: $SOCKET"
fi

echo "Launching MyGo client: $MYGO_APP"
open -n "$MYGO_APP" --args --server-socket "$SOCKET"

echo "Launching NSH client:  $NSH_APP"
open -n "$NSH_APP" --args --server-socket "$SOCKET"

echo ""
echo "Two independent apps are now running against the same tasks:"
echo "  - Workbench       (MyGo 1.0 GPU self-drawn UI)"
echo "  - Workbench NSH   (Native Shell 0.11.1 pure Rust native AppKit UI, zero QuickJS)"
echo "Each supports Gate approval (Approvals sync across clients in real time), Diff, launch, steer and settings."
if [ "$MODE" = "demo" ]; then
  echo "When finished with the demo server, run: $REPO/scripts/compare-clients.sh --stop-demo"
fi
