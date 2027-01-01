#!/usr/bin/env bash
# Compile-time crate graph + source boundary architecture guards for Clean / MVI separation.
# Runs offline in seconds and fails loudly on any dependency or boundary violation.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

BASELINE_FILE="$REPO/scripts/architecture-guard-baseline.json"

echo "==> [guard 1/6] Cargo dependency tree purity (all 12 workspace crates)"
PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/scripts/architecture_guard.py" \
  --repo "$REPO" \
  --baseline "$BASELINE_FILE" \
  --guard 1

echo "==> [guard 2/6] Pure core, protocol, utility crates & UI-kit source files never import forbidden runtime/business/side-effect layers"
PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/scripts/architecture_guard.py" \
  --repo "$REPO" \
  --baseline "$BASELINE_FILE" \
  --guard 2

echo "==> [guard 3/6] Presentation layer purity & non-studio Signal mutation ratchet (all desktop views)"
PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/scripts/architecture_guard.py" \
  --repo "$REPO" \
  --baseline "$BASELINE_FILE" \
  --guard 3

echo "==> [guard 4/6] Server RPC arm thinness, append_event ratchet, unified task_done & Reducer wiring"
PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/scripts/architecture_guard.py" \
  --repo "$REPO" \
  --baseline "$BASELINE_FILE" \
  --guard 4
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -b -s "$REPO/scripts" -p "test_architecture_guard.py"

echo "==> [guard 5/6] Cross-platform design tokens sync check & unit tests (design-system/tokens.json -> Rust + CSS)"
PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/design-system/sync_tokens.py" --check
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s "$REPO/design-system" -p "test_*.py"

echo "==> [guard 6/6] Rust toolchain pinning, Cargo MSRV consistency & release manifest version parity"
PYTHONDONTWRITEBYTECODE=1 python3 - "$REPO" <<'PY'
import pathlib, re, sys, tomllib

repo = pathlib.Path(sys.argv[1])
exact_semver_re = re.compile(r"^([0-9]+)\.([0-9]+)\.([0-9]+)$")
msrv_re = re.compile(r"^([0-9]+)\.([0-9]+)(?:\.([0-9]+))?$")

def parse_version_tuple(raw: str, pattern: re.Pattern[str], label: str) -> tuple[int, int, int]:
    if not isinstance(raw, str):
        raise SystemExit(f"ARCH_GUARD_FAIL: {label} must be a string, got {raw!r}")
    m = pattern.match(raw)
    if not m:
        raise SystemExit(f"ARCH_GUARD_FAIL: {label} has invalid/floating version {raw!r}")
    major, minor = int(m.group(1)), int(m.group(2))
    patch = int(m.group(3)) if m.lastindex and m.lastindex >= 3 and m.group(3) is not None else 0
    return (major, minor, patch)

toolchain_files = (
    repo / "rust-toolchain.toml",
    repo / "native/rust-toolchain.toml",
    repo / "apps/desktop/rust-toolchain.toml",
)

pinned_config = None
pinned_channel = None
pinned_tuple = None

for path in toolchain_files:
    rel = path.relative_to(repo)
    if not path.is_file():
        raise SystemExit(f"ARCH_GUARD_FAIL: missing toolchain file {rel}")
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    tc = data.get("toolchain")
    if not isinstance(tc, dict):
        raise SystemExit(f"ARCH_GUARD_FAIL: {rel} missing [toolchain] table")
    channel = tc.get("channel")
    ver_tuple = parse_version_tuple(channel, exact_semver_re, f"{rel} toolchain.channel")
    profile = tc.get("profile")
    components = tc.get("components")
    if profile != "minimal":
        raise SystemExit(f"ARCH_GUARD_FAIL: {rel} must set profile = 'minimal', got {profile!r}")
    if components != ["rustfmt", "clippy"]:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {rel} must set components = ['rustfmt', 'clippy'], got {components!r}"
        )
    if pinned_config is None:
        pinned_config = (channel, profile, tuple(components))
        pinned_channel = channel
        pinned_tuple = ver_tuple
    elif (channel, profile, tuple(components)) != pinned_config:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {rel} toolchain config {(channel, profile, components)!r} "
            f"disagrees with rust-toolchain.toml {pinned_config!r}"
        )

native_root = tomllib.loads((repo / "native/Cargo.toml").read_text(encoding="utf-8"))
native_msrv = native_root.get("workspace", {}).get("package", {}).get("rust-version")
native_msrv_tuple = parse_version_tuple(native_msrv, msrv_re, "native/Cargo.toml [workspace.package].rust-version")
if native_msrv_tuple > pinned_tuple:
    raise SystemExit(
        f"ARCH_GUARD_FAIL: native/Cargo.toml rust-version {native_msrv!r} exceeds pinned toolchain {pinned_channel!r}"
    )

native_crates = sorted((repo / "native/crates").glob("*/Cargo.toml"))
if not native_crates:
    raise SystemExit("ARCH_GUARD_FAIL: no member crates found under native/crates/")
for crate_manifest in native_crates:
    rel = crate_manifest.relative_to(repo)
    crate_data = tomllib.loads(crate_manifest.read_text(encoding="utf-8"))
    rv = crate_data.get("package", {}).get("rust-version")
    if rv != {"workspace": True}:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {rel} must inherit rust-version.workspace = true, got {rv!r}"
        )

desktop_manifests = (
    repo / "apps/desktop/Cargo.toml",
    repo / "apps/desktop/crates/workstation-desktop-core/Cargo.toml",
    repo / "apps/desktop/crates/workstation-ui-kit/Cargo.toml",
)
for manifest in desktop_manifests:
    rel = manifest.relative_to(repo)
    data = tomllib.loads(manifest.read_text(encoding="utf-8"))
    rv = data.get("package", {}).get("rust-version")
    rv_tuple = parse_version_tuple(rv, msrv_re, f"{rel} [package].rust-version")
    if rv != native_msrv:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {rel} rust-version {rv!r} does not match native/Cargo.toml {native_msrv!r}"
        )
    if rv_tuple < (1, 97, 0):
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {rel} rust-version {rv!r} is below NSH 0.11.1 floor 1.97"
        )

print(
    f"  OK: all 3 rust-toolchain.toml files pinned to {pinned_channel} "
    f"(minimal, rustfmt+clippy); MSRV rust-version = {native_msrv} enforced across "
    f"{len(native_crates)} native crates and {len(desktop_manifests)} desktop manifests"
)
PY

PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/scripts/check-version-parity.py"

echo "ARCHITECTURE_GUARD_PASSED"
