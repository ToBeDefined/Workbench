#!/usr/bin/env bash
# Launch the NSH native Workstation.app against a fresh isolated demo workstation-server
# (deterministic fake-omp harness: self-heal loop + open permission gate + Swift/Kotlin diffs).
# Never touches ~/.workstation tasks and never calls a paid model.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
APP="$REPO/dist/desktop/Workstation.app"
DEMO_DIR="/tmp/workstation-desktop-demo"

if [ "${1:-}" = "--stop" ]; then
  pkill -f "$APP/Contents/MacOS/Workstation" 2>/dev/null || true
  python3 "$REPO/apps/desktop/scripts/demo_fixture.py" stop --dir "$DEMO_DIR"
  rm -rf "$DEMO_DIR"
  echo "Demo app and demo server stopped."
  exit 0
fi

if [ ! -x "$APP/Contents/MacOS/Workstation" ]; then
  bash "$REPO/apps/desktop/scripts/build-app.sh" "$REPO/dist/desktop"
fi

python3 "$REPO/apps/desktop/scripts/demo_fixture.py" setup --dir "$DEMO_DIR" --fresh > /tmp/workstation-desktop-demo-manifest.json
SOCKET="$(python3 -c "import json; print(json.load(open('$DEMO_DIR/demo.json'))['socketPath'])")"

echo "Launching Workstation.app (pure Rust NSH) on demo socket: $SOCKET"
open -n "$APP" --args --server-socket "$SOCKET"
echo "Stop demo with: $REPO/scripts/run-demo.sh --stop"
