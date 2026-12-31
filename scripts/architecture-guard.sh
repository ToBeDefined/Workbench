#!/usr/bin/env bash
# Compile-time crate graph + source boundary architecture guards for Clean / MVI separation.
# Runs offline in seconds and fails loudly on any dependency or boundary violation.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

NATIVE_MANIFEST="$REPO/native/Cargo.toml"
DESKTOP_MANIFEST="$REPO/apps/desktop/Cargo.toml"

echo "==> [guard 1/4] Cargo dependency tree purity (Domain / Protocol / Application / Desktop-Core)"

python3 - "$NATIVE_MANIFEST" "$DESKTOP_MANIFEST" <<'PY'
import subprocess
import sys

native_manifest, desktop_manifest = sys.argv[1], sys.argv[2]

def tree_names(manifest, pkg):
    out = subprocess.run(
        ["cargo", "tree", "--offline", "--manifest-path", manifest, "-p", pkg, "--edges", "normal", "--prefix", "none"],
        check=True, capture_output=True, text=True,
    ).stdout
    names = set()
    for line in out.splitlines():
        line = line.strip()
        if not line:
            continue
        if " v" not in line:
            continue
        # strip unicode tree drawing prefixes if any
        parts = line.split()
        for p in parts:
            if p.endswith("v0.1.0") or (p and p[0].isdigit() is False and p[0] != 'v' and '_' not in p and '-' not in p and len(p) <= 2):
                continue
        # canonical format: `<crate_name> v<version> ...`
        if " v" in line:
            names.add(line.split(" v", 1)[0].split()[-1])
    return names

def assert_pure(manifest, pkg, banned_exact, banned_prefixes=()):
    names = tree_names(manifest, pkg)
    assert pkg in names, f"expected {pkg} in its own cargo tree, got {sorted(names)}"
    bad = set()
    for n in names:
        if n in banned_exact or any(n.startswith(p) for p in banned_prefixes):
            bad.add(n)
    if bad:
        raise SystemExit(f"ARCH_GUARD_FAIL: {pkg} has forbidden normal dependencies: {sorted(bad)}")
    print(f"  OK: {pkg} normal deps clean ({len(names)} packages in tree): {sorted(names)}")

assert_pure(native_manifest, "workstation-domain", {"rusqlite", "reqwest", "hyper", "nsh-core", "nsh-base", "nsh-engine"}, ("tokio", "nsh-"))
assert_pure(native_manifest, "workstation-protocol", {"rusqlite", "reqwest", "hyper"}, ("tokio", "nsh-"))
assert_pure(native_manifest, "workstation-application", {"rusqlite", "reqwest", "hyper"}, ("tokio", "nsh-"))
assert_pure(desktop_manifest, "workstation-desktop-core", {"rusqlite", "reqwest", "hyper"}, ("tokio", "nsh-"))
PY

echo "==> [guard 2/4] Pure core source files never import NSH / SQLite / async runtime IO"
python3 - "$REPO" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
checks = [
    (repo / "native/crates/workstation-domain/src", ("rusqlite", "tokio::", "use nsh_", "nsh_core", "std::process::Command")),
    (repo / "native/crates/workstation-application/src", ("rusqlite", "tokio::", "use nsh_", "nsh_core")),
    (repo / "apps/desktop/crates/workstation-desktop-core/src", ("rusqlite", "tokio::", "use nsh_", "nsh_core", "nsh_base")),
]
for folder, needles in checks:
    assert folder.is_dir(), f"missing core folder {folder}"
    for f in sorted(folder.rglob("*.rs")):
        txt = f.read_text(encoding="utf-8")
        for n in needles:
            if n in txt:
                raise SystemExit(f"ARCH_GUARD_FAIL: {f.relative_to(repo)} contains forbidden token {n!r}")
print("  OK: domain/application/desktop-core pure Rust source files have zero NSH/SQLite/tokio imports")
PY

echo "==> [guard 3/4] Presentation layer purity: View does not mutate business Signals or run domain planners/diffs"
python3 - "$REPO" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
views = repo / "apps/desktop/src/views"

for name in ("workflow_studio.rs", "studio_modals.rs"):
    f = views / name
    txt = f.read_text(encoding="utf-8")
    for forbidden in (".set(", ".update(", "compute_local_diff", "local_validate", "rpc_silent(", "plan_graph_mutation", "plan_apply_spec"):
        if forbidden in txt:
            raise SystemExit(f"ARCH_GUARD_FAIL: views/{name} contains forbidden '{forbidden}' (Views must dispatch Intent / read ViewModel only)")
    # Banner rendering must use typed banner_kind, never Chinese message substring matching
    if 'banner.get().contains(' in txt:
        raise SystemExit(f"ARCH_GUARD_FAIL: views/{name} branches banner visibility on banner text contains()")

for f in sorted(views.glob("*.rs")):
    txt = f.read_text(encoding="utf-8")
    for forbidden in ("compute_local_diff", "local_validate", "plan_graph_mutation", "plan_apply_spec"):
        if forbidden in txt:
            raise SystemExit(f"ARCH_GUARD_FAIL: views/{f.name} runs domain function {forbidden} directly")

print("  OK: workflow_studio.rs & studio_modals.rs have zero Signal .set()/.update() and zero domain diff/planner calls")
PY

echo "==> [guard 4/4] Core transport thinness, unified task_done source, Reducer save/merge state machine wiring"
python3 - "$REPO" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
srv = repo / "native/crates/workstation-server/src"

for rel in ("server.rs", "workflow.rs", "supervisor.rs", "store.rs"):
    txt = (srv / rel).read_text(encoding="utf-8")
    if '"task_done"' in txt:
        raise SystemExit(f"ARCH_GUARD_FAIL: {rel} hardcodes literal \"task_done\"; all task_done events must use Store::append_task_done(TaskDonePayload)")

server_txt = (srv / "server.rs").read_text(encoding="utf-8")
if "append_event(" in server_txt:
    raise SystemExit("ARCH_GUARD_FAIL: server.rs must not call append_event directly (route via Store/AppService domain helpers)")

def arm_body(txt, name):
    start = txt.index(f'        "{name}" => {{\n')
    end = txt.index("\n        }\n", start)
    return txt[start:end]

for arm in ("workflow.applySpec", "workflow.mutate", "workflow.diff", "workstation.launch"):
    body = arm_body(server_txt, arm)
    lines = [l for l in body.splitlines() if l.strip()]
    if len(lines) > 18:
        raise SystemExit(f"ARCH_GUARD_FAIL: server.rs RPC arm '{arm}' grew back to {len(lines)} lines (limit 18)")
    if "app_runtime" not in body and "state.supervisor." not in body and "handle_workstation_launch" not in body:
        raise SystemExit(f"ARCH_GUARD_FAIL: server.rs RPC arm '{arm}' does not delegate to Supervisor/Application service")

store_txt = (srv / "store.rs").read_text(encoding="utf-8")
if "pub(crate) fn map_anyhow_err" not in store_txt:
    raise SystemExit("ARCH_GUARD_FAIL: map_anyhow_err unexpectedly moved")
if "downcast_ref::<workstation_domain::DomainError>()" not in store_txt:
    raise SystemExit("ARCH_GUARD_FAIL: map_anyhow_err must downcast typed DomainError before legacy string fallback")

types_txt = (srv / "types.rs").read_text(encoding="utf-8")
if "retryable = true;" not in types_txt or "pub fn internal(" not in types_txt:
    raise SystemExit("ARCH_GUARD_FAIL: RpcError::transient explicit retryable constructor missing")
internal_pos = types_txt.index("pub fn internal(")
internal_body = types_txt[internal_pos:types_txt.index("}", internal_pos)]
if "retryable = true" in internal_body:
    raise SystemExit("ARCH_GUARD_FAIL: RpcError::internal must default retryable=false")

# Desktop Reducer state machine wiring
ws = (repo / "apps/desktop/src/state/workflow_studio.rs").read_text(encoding="utf-8")
for needle in ("StudioIntent::SaveDraft", "StudioIntent::Apply", "StudioEvent::Intent(StudioIntent::SaveLayout)"):
    if needle not in ws:
        raise SystemExit(f"ARCH_GUARD_FAIL: desktop Studio state not wired through Reducer intent {needle}")
core_reducer = (repo / "apps/desktop/crates/workstation-desktop-core/src/reducer.rs").read_text(encoding="utf-8")
if "merge3_specs_with_resolutions" not in core_reducer or "sent_local_rev" not in core_reducer:
    raise SystemExit("ARCH_GUARD_FAIL: workstation-desktop-core reducer must perform merge3 and sent_local_rev checks")

print("  OK: thin RPC arms, zero literal task_done in engine/store/router, DomainError downcast, retryable=false default, Reducer save/apply/merge wiring")
PY

echo "ARCHITECTURE_GUARD_PASSED"
