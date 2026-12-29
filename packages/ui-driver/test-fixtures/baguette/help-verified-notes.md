# baguette 0.6.0 CLI / wire flags verified locally (read-only --help, docs/research/mobile-sim-spike.md)

Verified binary: `/opt/homebrew/bin/baguette` (`baguette --version` -> `0.6.0`).

- `describe-ui`: `baguette describe-ui --udid <udid> [--short]` — JSON on stdout. `--short` returns `affordances`, `text`, `values` (and `screen` in `then-describe-ui` answers); full dump has root `role`/`label`/`frame`/`screen`/`children`.
- `tap`: `baguette tap --udid <udid> [--label <name-or-identifier> | --x --y --width --height] [--touch] [--then-describe-ui]`.
  - `--label` presses via accessibility by default; `--touch` asks for a real finger.
  - Wire on `baguette input --udid <udid>`: `{"type":"tap","label":...,"touch":true?,"then_describe_ui":true}` or coordinate `{"type":"tap","x":..,"y":..,"width":..,"height":..}` where `width`/`height` come from outer `screen` device points.
- `launch`: `baguette launch --udid <udid> --bundle-id <id> [--relaunch] [--then-describe-ui]`.
- `terminate`: baguette 0.6.0 has no `terminate` subcommand; simulator semantics use `xcrun simctl terminate <udid> <bundleId>` (`launch --relaunch` quits then launches).
- `install`: `baguette install --udid <udid> <path>` (positional `.app`/`.ipa` path).
- Text: `type --udid <udid> --text <ascii>` (US-ASCII HID); `paste --udid <udid> --text <utf8>` for non-ASCII; `fill --udid <udid> --label <field> --text <text>` focuses+clears+types+reads back.
- `defaults`: `baguette defaults write --udid <udid> --bundle-id <id> --key <k> --type <bool|int|float|string> --value <v>` (`defaults` subcommands: `read`, `write`, `delete`, `export`, `import`).
- `screenshot`: `baguette screenshot --udid <udid> --output <file> --format png`; idle sim may fail with `Failure.timeout` — one small nudge then one retry, never infinite retry.
- Conditions: `network set --udid <udid> --profile <p>|--offline`, `location set --udid <udid> <lat>,<lng>`, `interface appearance --udid <udid> dark|light`, `privacy grant|revoke|reset --udid <udid> --bundle-id <id> --service <s>`, `motion start --udid <udid> --activity <a>` (motion/network/camera require relaunch after first arm).
- Hard safety: BaguetteDriver never invokes `baguette` SpringBoard-restart repair (`heal`) on any path.
