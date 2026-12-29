# sim-use 0.16.1 CLI verified facts (read-only `--help` on this machine)

Binary: `/opt/homebrew/bin/sim-use`, `sim-use --version` -> `0.16.1`.

Verified differences from generic skill cheatsheet docs on this exact binary:
- `ui` is an alias of `describe-ui` (`describe-ui, ui`); both accept `--device <id>` (recommended over deprecated `--udid`) and `--json --no-raw`.
- `sim-use` 0.16.1 has NO top-level `wait`, `launch`, `terminate`, `install` subcommands (subcommands include `tap`, `type`, `paste`, `swipe`, `button`, `screenshot`, `record-video`, `app-state`, `ui`).
  - `wait` action therefore polls bounded `sim-use ui --device <id>` via our session/clock budget (returns `not_settled` on timeout, never a blind fixed sleep).
  - App lifecycle uses simulator/platform CLI on the leased nativeId (`xcrun simctl launch|terminate|install` on iOS Simulator, `adb -s <serial>` on Android) and then `sim-use app-state --reset --device <id>` to re-baseline sim-use crash detection per official crash-awareness docs.
- `sim-use tap --help` in 0.16.1 has `--wait-timeout <seconds>` and does NOT list `--expect`/`--expect-gone`; adapter emits `--expect`/`--expect-gone` ONLY when caller explicitly requests them via `action.expect`/`action.expectGone` (kept as separate single argv elements per frozen interface).
- `sim-use button <button-type> --device <id>` takes positional button (`home`, `back`, `lock`, `recents`, ...).
- `sim-use swipe --from x,y --to x,y --device <id>` for gestures; `sim-use android scroll --direction <dir> --device <serial>` exists for Android.
- `sim-use type <text> --device <id>` vs `sim-use paste <text> --device <id>`: Android uses `type` (Unicode supported); iOS non-ASCII uses `paste`.
- Crash banners (from `crash-awareness.md`): `================ PROCESS DISAPPEARED ================` and `=============== CRASH DIALOG DETECTED ===============`. Adapter stops immediately on either, never relaunches or taps crash dialog.
- `record-video` supports `--output <path>` and `--device <id>`; `video_stop` sends only SIGTERM to the recording child and waits for file finalization (never SIGKILL).
