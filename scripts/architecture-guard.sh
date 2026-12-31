#!/usr/bin/env bash
# Compile-time crate graph + source boundary architecture guards for Clean / MVI separation.
# Runs offline in seconds and fails loudly on any dependency or boundary violation.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

NATIVE_MANIFEST="$REPO/native/Cargo.toml"
DESKTOP_MANIFEST="$REPO/apps/desktop/Cargo.toml"

echo "==> [guard 1/5] Cargo dependency tree purity (Domain / Protocol / Application / Desktop-Core / UI-Kit)"

python3 - "$REPO" "$NATIVE_MANIFEST" "$DESKTOP_MANIFEST" <<'PY'
import pathlib
import subprocess
import sys

repo = pathlib.Path(sys.argv[1])
native_manifest, desktop_manifest = sys.argv[2], sys.argv[3]

def tree_names(manifest, pkg):
    out = subprocess.run(
        ["cargo", "tree", "--offline", "--locked", "--manifest-path", manifest, "-p", pkg, "--edges", "normal", "--prefix", "none"],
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
    print(f"  OK: {pkg} normal deps clean ({len(names)} packages in tree)")

def direct_deps_from_manifest(manifest_path: pathlib.Path) -> set[str]:
    text = manifest_path.read_text(encoding="utf-8")
    try:
        import tomllib
        data = tomllib.loads(text)
        deps = set()
        for section in ("dependencies", "dev-dependencies", "build-dependencies"):
            deps.update(data.get(section, {}).keys())
        return deps
    except Exception:
        deps = set()
        in_deps = False
        for line in text.splitlines():
            s = line.strip()
            if s.startswith("["):
                in_deps = s in ("[dependencies]", "[dev-dependencies]", "[build-dependencies]")
                continue
            if in_deps and "=" in s and not s.startswith("#"):
                deps.add(s.split("=", 1)[0].strip())
        return deps

assert_pure(native_manifest, "workstation-domain", {"rusqlite", "reqwest", "hyper", "nsh-core", "nsh-base", "nsh-engine"}, ("tokio", "nsh-"))
assert_pure(native_manifest, "workstation-protocol", {"rusqlite", "reqwest", "hyper"}, ("tokio", "nsh-"))
assert_pure(native_manifest, "workstation-application", {"rusqlite", "reqwest", "hyper"}, ("tokio", "nsh-"))
assert_pure(native_manifest, "workstation-infrastructure", {"workstation-server", "nsh-core", "nsh-base", "nsh-engine"}, ("nsh-",))
assert_pure(desktop_manifest, "workstation-desktop-core", {"rusqlite", "reqwest", "hyper"}, ("tokio", "nsh-"))

ui_kit_banned_business = {
    "rusqlite",
    "reqwest",
    "hyper",
    "nsh-js",
    "quickjs",
    "workstation-domain",
    "workstation-protocol",
    "workstation-application",
    "workstation-infrastructure",
    "workstation-server",
    "workstation-desktop-core",
    "workstation-desktop",
}
ui_kit_manifest = repo / "apps/desktop/crates/workstation-ui-kit/Cargo.toml"
ui_kit_direct = direct_deps_from_manifest(ui_kit_manifest)
ui_kit_direct_bad = {
    d for d in ui_kit_direct
    if d in ui_kit_banned_business or d == "tokio" or d.startswith(("tokio-", "workstation-", "quickjs", "nsh-js"))
}
if ui_kit_direct_bad:
    raise SystemExit(
        f"ARCH_GUARD_FAIL: workstation-ui-kit Cargo.toml has forbidden direct dependencies: {sorted(ui_kit_direct_bad)}"
    )
assert_pure(desktop_manifest, "workstation-ui-kit", ui_kit_banned_business, ("nsh-js", "quickjs"))
print(f"  OK: workstation-ui-kit direct deps clean: {sorted(ui_kit_direct)}")
PY

echo "==> [guard 2/5] Pure core & UI-kit source files never import forbidden runtime/business layers"
python3 - "$REPO" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
checks = [
    (repo / "native/crates/workstation-domain/src", ("rusqlite", "tokio::", "use nsh_", "nsh_core", "std::process::Command")),
    (repo / "native/crates/workstation-application/src", ("rusqlite", "tokio::", "use nsh_", "nsh_core")),
    (repo / "apps/desktop/crates/workstation-desktop-core/src", ("rusqlite", "tokio::", "use nsh_", "nsh_core", "nsh_base")),
    (
        repo / "apps/desktop/crates/workstation-ui-kit/src",
        (
            "rusqlite",
            "reqwest",
            "tokio::",
            "use tokio",
            "Store",
            "rpc::",
            "mod rpc",
            "crate::rpc",
            "workstation_domain",
            "workstation_protocol",
            "workstation_application",
            "workstation_infrastructure",
            "workstation_server",
            "workstation_desktop_core",
            "workstation_desktop",
            "nsh_js",
            "quickjs",
            "web_view(",
        ),
    ),
]
for folder, needles in checks:
    assert folder.is_dir(), f"missing core folder {folder}"
    for f in sorted(folder.rglob("*.rs")):
        txt = f.read_text(encoding="utf-8")
        for n in needles:
            if n in txt:
                raise SystemExit(f"ARCH_GUARD_FAIL: {f.relative_to(repo)} contains forbidden token {n!r}")
print("  OK: domain/application/desktop-core/ui-kit source files satisfy purity boundaries")
PY

echo "==> [guard 3/5] Presentation layer purity: View does not mutate business Signals or run domain planners/diffs"
python3 - "$REPO" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
views = repo / "apps/desktop/src/views"

studio_view_dir = views / "workflow_studio"
assert studio_view_dir.is_dir(), f"missing workflow_studio views dir {studio_view_dir}"
studio_view_files = sorted(studio_view_dir.rglob("*.rs"))
assert studio_view_files, f"no .rs files found in {studio_view_dir}"
pure_view_files = studio_view_files + [views / "studio_modals.rs"]

for f in pure_view_files:
    rel = f.relative_to(views)
    txt = f.read_text(encoding="utf-8")
    for forbidden in (".set(", ".update(", "compute_local_diff", "local_validate", "rpc_silent(", "plan_graph_mutation", "plan_apply_spec"):
        if forbidden in txt:
            raise SystemExit(f"ARCH_GUARD_FAIL: views/{rel} contains forbidden '{forbidden}' (Views must dispatch Intent / read ViewModel only)")
    # Banner rendering must use typed banner_kind, never Chinese message substring matching
    if 'banner.get().contains(' in txt:
        raise SystemExit(f"ARCH_GUARD_FAIL: views/{rel} branches banner visibility on banner text contains()")

all_view_files = sorted(views.rglob("*.rs"))
all_view_forbidden = (
    "compute_local_diff",
    "local_validate",
    "plan_graph_mutation",
    "plan_apply_spec",
    "rpc_silent(",
    "rpc(",
    "banner.get().contains(",
    "rusqlite",
    "reqwest",
    "tokio::",
    "use tokio",
    "std::process::Command",
    "web_view(",
    "workstation_infrastructure",
    "workstation_server",
    "nsh_js",
    "quickjs",
)
business_signal_mutations = (
    "tasks.set(",
    "missions.set(",
    "gates.set(",
    "events.set(",
    "overview.set(",
    "workflow_nodes.set(",
    "tasks.update(",
    "missions.update(",
    "gates.update(",
    "events.update(",
    "overview.update(",
    "workflow_nodes.update(",
)
for f in all_view_files:
    rel = f.relative_to(views)
    txt = f.read_text(encoding="utf-8")
    for forbidden in all_view_forbidden:
        if forbidden in txt:
            raise SystemExit(f"ARCH_GUARD_FAIL: views/{rel} contains forbidden '{forbidden}' (Views must stay in the presentation layer)")
    for forbidden in business_signal_mutations:
        if forbidden in txt:
            raise SystemExit(f"ARCH_GUARD_FAIL: views/{rel} directly mutates business Signal '{forbidden}' (route through Store/Intent)")

print(
    f"  OK: workflow_studio/ ({len(studio_view_files)} files) & studio_modals.rs pure MVI; "
    f"all {len(all_view_files)} desktop views clean of RPC/IO/domain/business-Signal mutations"
)
PY

echo "==> [guard 4/5] Core transport thinness, unified task_done source, Reducer save/merge state machine wiring"
python3 - "$REPO" <<'PY'
import pathlib, re, sys
repo = pathlib.Path(sys.argv[1])
srv = repo / "native/crates/workstation-server/src"

def rs_files(path: pathlib.Path) -> list[pathlib.Path]:
    if path.is_dir():
        files = sorted(path.rglob("*.rs"))
        assert files, f"no .rs files found in {path}"
        return files
    assert path.is_file(), f"missing guarded source {path}"
    return [path]

for rel in ("server", "workflow.rs", "supervisor", "store"):
    for f in rs_files(srv / rel):
        txt = f.read_text(encoding="utf-8")
        if '"task_done"' in txt:
            raise SystemExit(
                f"ARCH_GUARD_FAIL: {f.relative_to(srv)} hardcodes literal \"task_done\"; all task_done events must use Store::append_task_done(TaskDonePayload)"
            )

server_files = rs_files(srv / "server")
for f in server_files:
    txt = f.read_text(encoding="utf-8")
    if "append_event(" in txt:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {f.relative_to(srv)} must not call append_event directly (route via Store/AppService domain helpers)"
        )
    if "rusqlite" in txt:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {f.relative_to(srv)} must not reference rusqlite directly (RPC transport must delegate to Store/AppService)"
        )

allowed_infra_files = {"app_runtime.rs", "db.rs", "store/mod.rs"}
for f in sorted(srv.rglob("*.rs")):
    rel = str(f.relative_to(srv))
    txt = f.read_text(encoding="utf-8")
    if "workstation_infrastructure" in txt and rel not in allowed_infra_files:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {rel} imports workstation_infrastructure directly (only {sorted(allowed_infra_files)} may wire infrastructure adapters)"
        )

def find_arm_body(files: list[pathlib.Path], name: str) -> tuple[pathlib.Path, str]:
    pattern = re.compile(rf'^(?P<indent>[ \t]*)"{re.escape(name)}"\s*=>\s*\{{\n', re.M)
    matches = []
    for f in files:
        txt = f.read_text(encoding="utf-8")
        for m in pattern.finditer(txt):
            indent = m.group("indent")
            start = m.start()
            end_marker = f"\n{indent}}}\n"
            end = txt.index(end_marker, m.end())
            matches.append((f, txt[start:end]))
    if len(matches) != 1:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: expected exactly 1 RPC arm for '{name}' under server/, found {len(matches)}"
        )
    return matches[0]

for arm in ("workflow.applySpec", "workflow.mutate", "workflow.diff", "workstation.launch"):
    arm_file, body = find_arm_body(server_files, arm)
    lines = [l for l in body.splitlines() if l.strip()]
    if len(lines) > 18:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {arm_file.relative_to(srv)} RPC arm '{arm}' grew back to {len(lines)} lines (limit 18)"
        )
    if "app_runtime" not in body and "state.supervisor." not in body and "handle_workstation_launch" not in body:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {arm_file.relative_to(srv)} RPC arm '{arm}' does not delegate to Supervisor/Application service"
        )

thin_rpc_arms = (
    # system.rs
    "workstation.overview",
    "workstation.mission",
    "workstation.resources",
    "events.subscribe",
    "pool.list",
    "device.list",
    "driver.list",
    "settings.get",
    "settings.set",
    # task.rs
    "task.get",
    "turn.interrupt",
    "task.cancel",
    "task.pause",
    "task.rewind",
    "task.archive",
    "task.delete",
    "prompt.submit",
    "gate.list",
    # workflow.rs
    "workflow.nodes",
    "workflow.getGraph",
    "workflow.history",
    "workflow.listTemplates",
    "workflow.getTemplate",
    "workflow.createTemplate",
    "workflow.duplicateTemplate",
    "workflow.archiveTemplate",
    # gitops.rs
    "repo.tree",
    "repo.file",
    "gitlab.listMrs",
    "gitlab.getConfig",
    "gitlab.testConnection",
    "gitlab.listProjects",
    "mr.list",
    # mobile.rs
    "mobile.devices",
    "mobile.runs",
    "mobile.boot",
    "mobile.shutdown",
)
for arm in thin_rpc_arms:
    arm_file, body = find_arm_body(server_files, arm)
    lines = [l for l in body.splitlines() if l.strip()]
    if len(lines) > 18:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {arm_file.relative_to(srv)} thin RPC arm '{arm}' grew to {len(lines)} lines (limit 18)"
        )

store_mod = srv / "store/mod.rs"
assert store_mod.is_file(), f"missing {store_mod}"
store_txt = store_mod.read_text(encoding="utf-8")
if "pub(crate) fn map_anyhow_err" not in store_txt:
    raise SystemExit("ARCH_GUARD_FAIL: map_anyhow_err unexpectedly moved from store/mod.rs")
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
ws_dir = repo / "apps/desktop/src/state/workflow_studio"
assert ws_dir.is_dir(), f"missing desktop workflow_studio state dir {ws_dir}"
ws_files = sorted(ws_dir.rglob("*.rs"))
assert ws_files, f"no .rs files found in {ws_dir}"
ws = "\n".join(f.read_text(encoding="utf-8") for f in ws_files)
for needle in ("StudioIntent::SaveDraft", "StudioIntent::Apply", "StudioEvent::Intent(StudioIntent::SaveLayout)"):
    if needle not in ws:
        raise SystemExit(f"ARCH_GUARD_FAIL: desktop Studio state not wired through Reducer intent {needle}")
core_reducer = (repo / "apps/desktop/crates/workstation-desktop-core/src/reducer.rs").read_text(encoding="utf-8")
if "merge3_specs_with_resolutions" not in core_reducer or "sent_local_rev" not in core_reducer:
    raise SystemExit("ARCH_GUARD_FAIL: workstation-desktop-core reducer must perform merge3 and sent_local_rev checks")

print(
    f"  OK: {4 + len(thin_rpc_arms)} thin RPC arms, zero rusqlite in server/, workstation_infrastructure isolated, "
    "zero literal task_done, DomainError downcast, retryable=false default, Reducer save/apply/merge wiring"
)
PY

echo "==> [guard 5/5] Cross-platform design tokens sync check & unit tests (design-system/tokens.json -> Rust + CSS)"
PYTHONDONTWRITEBYTECODE=1 python3 "$REPO/design-system/sync_tokens.py" --check
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s "$REPO/design-system" -p "test_*.py"

echo "ARCHITECTURE_GUARD_PASSED"
