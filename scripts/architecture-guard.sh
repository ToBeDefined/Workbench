#!/usr/bin/env bash
# Compile-time crate graph + source boundary architecture guards for Clean / MVI separation.
# Runs offline in seconds and fails loudly on any dependency or boundary violation.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

NATIVE_MANIFEST="$REPO/native/Cargo.toml"
DESKTOP_MANIFEST="$REPO/apps/desktop/Cargo.toml"

echo "==> [guard 1/6] Cargo dependency tree purity (Domain / Protocol / Application / Utilities / Desktop-Core / UI-Kit)"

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

git_cmd_manifest = repo / "native/crates/git-cmd/Cargo.toml"
git_cmd_direct = direct_deps_from_manifest(git_cmd_manifest)
if git_cmd_direct:
    raise SystemExit(
        f"ARCH_GUARD_FAIL: workstation-git-cmd must be std-only with zero dependencies, got {sorted(git_cmd_direct)}"
    )
git_cmd_tree = tree_names(native_manifest, "workstation-git-cmd")
if git_cmd_tree != {"workstation-git-cmd"}:
    raise SystemExit(
        f"ARCH_GUARD_FAIL: workstation-git-cmd must have no transitive normal dependencies, got {sorted(git_cmd_tree)}"
    )
print("  OK: workstation-git-cmd is std-only (zero dependencies)")

utility_banned_runtime = {
    "rusqlite",
    "reqwest",
    "hyper",
    "workstation-domain",
    "workstation-protocol",
    "workstation-application",
    "workstation-infrastructure",
    "workstation-server",
    "nsh-core",
    "nsh-base",
    "nsh-engine",
}
assert_pure(
    native_manifest,
    "workstation-tree-hash",
    utility_banned_runtime | {"workstation-cmd-guard", "workstation-log-digest"},
    ("tokio", "nsh-"),
)
assert_pure(
    native_manifest,
    "workstation-cmd-guard",
    utility_banned_runtime | {"workstation-git-cmd", "workstation-tree-hash", "workstation-log-digest"},
    ("tokio", "nsh-"),
)
assert_pure(
    native_manifest,
    "workstation-log-digest",
    utility_banned_runtime | {"workstation-git-cmd", "workstation-tree-hash", "workstation-cmd-guard"},
    ("tokio", "nsh-"),
)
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

echo "==> [guard 2/6] Pure core, utility crates & UI-kit source files never import forbidden runtime/business layers"
python3 - "$REPO" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
checks = [
    (repo / "native/crates/workstation-domain/src", ("rusqlite", "tokio::", "use nsh_", "nsh_core", "std::process::Command")),
    (repo / "native/crates/workstation-application/src", ("rusqlite", "tokio::", "use nsh_", "nsh_core")),
    (
        repo / "native/crates/git-cmd/src",
        (
            "rusqlite",
            "reqwest",
            "tokio::",
            "use tokio",
            "serde",
            "workstation_domain",
            "workstation_protocol",
            "workstation_application",
            "workstation_infrastructure",
            "workstation_server",
            "use nsh_",
            "nsh_core",
        ),
    ),
    (
        repo / "native/crates/tree-hash/src",
        (
            "rusqlite",
            "reqwest",
            "tokio::",
            "use tokio",
            "workstation_infrastructure",
            "workstation_server",
            "use nsh_",
            "nsh_core",
            "GitCommandProfile::commit",
            "GitCommandProfile::push",
        ),
    ),
    (
        repo / "native/crates/cmd-guard/src",
        (
            "rusqlite",
            "reqwest",
            "tokio::",
            "use tokio",
            "workstation_infrastructure",
            "workstation_server",
            "workstation_git_cmd",
            "use nsh_",
            "nsh_core",
            "std::process::Command",
        ),
    ),
    (
        repo / "native/crates/log-digest/src",
        (
            "rusqlite",
            "reqwest",
            "tokio::",
            "use tokio",
            "workstation_infrastructure",
            "workstation_server",
            "workstation_git_cmd",
            "use nsh_",
            "nsh_core",
            "std::process::Command",
        ),
    ),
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

legacy_git_cmd = repo / "native/crates/tree-hash/src/git_cmd.rs"
if legacy_git_cmd.exists():
    raise SystemExit(
        "ARCH_GUARD_FAIL: native/crates/tree-hash/src/git_cmd.rs must not exist (Git hardening lives in workstation-git-cmd)"
    )

for pure_log_file in (
    repo / "native/crates/log-digest/src/patterns.rs",
    repo / "native/crates/log-digest/src/accumulator.rs",
):
    assert pure_log_file.is_file(), f"missing expected log-digest pure module {pure_log_file}"
    txt = pure_log_file.read_text(encoding="utf-8")
    if "std::fs::File" in txt:
        raise SystemExit(
            f"ARCH_GUARD_FAIL: {pure_log_file.relative_to(repo)} contains forbidden token 'std::fs::File' (file I/O must stay in io.rs)"
        )

print("  OK: domain/application/utilities/desktop-core/ui-kit source files satisfy purity boundaries")
PY

echo "==> [guard 3/6] Presentation layer purity: View does not mutate business Signals or run domain planners/diffs"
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

echo "==> [guard 4/6] Core transport thinness, unified task_done source, Reducer save/merge state machine wiring"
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

for arm in ("workflow.applySpec", "workflow.mutate", "workflow.diff", "workflow.saveLayout", "workflow.getVersion", "workstation.launch"):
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

# Enforce <= 18 non-empty lines across ALL RPC dispatch arms in capability modules
capability_files = [
    srv / "server/system.rs",
    srv / "server/task.rs",
    srv / "server/workflow.rs",
    srv / "server/gitops.rs",
    srv / "server/mobile.rs",
]
arm_header_re = re.compile(r'^(?P<indent>[ \t]+)"[^"]+"(?:\s*\|\s*"[^"]+")*\s*=>\s*(?P<rest>.*)$')
checked_arms = 0
for cf in capability_files:
    raw_lines = cf.read_text(encoding="utf-8").splitlines()
    match_idx = next(
        (i for i, l in enumerate(raw_lines) if l.strip() == "match method {"),
        None,
    )
    if match_idx is None:
        raise SystemExit(f"ARCH_GUARD_FAIL: missing 'match method {{' in {cf.relative_to(srv)}")
    match_indent = len(raw_lines[match_idx]) - len(raw_lines[match_idx].lstrip())
    arm_indent = " " * (match_indent + 4)
    i = match_idx + 1
    while i < len(raw_lines):
        line = raw_lines[i]
        if line == (" " * match_indent) + "}":
            break
        if line.startswith(arm_indent) and not line.startswith(arm_indent + " "):
            m = arm_header_re.match(line)
            if m:
                checked_arms += 1
                start = i
                rest = m.group("rest").strip()
                if rest.endswith("{"):
                    end_marker = f"{arm_indent}}}"
                    j = i + 1
                    while j < len(raw_lines) and raw_lines[j] != end_marker:
                        j += 1
                    arm_lines = [l for l in raw_lines[start:j] if l.strip()]
                    i = j + 1
                else:
                    j = i + 1
                    while j < len(raw_lines) and not raw_lines[j - 1].rstrip().endswith(","):
                        j += 1
                    arm_lines = [l for l in raw_lines[start:j] if l.strip()]
                    i = j
                if len(arm_lines) > 18:
                    header_preview = raw_lines[start].strip()
                    raise SystemExit(
                        f"ARCH_GUARD_FAIL: {cf.relative_to(srv)} RPC arm `{header_preview}` has {len(arm_lines)} lines (limit 18)"
                    )
                continue
        i += 1
if checked_arms < 60:
    raise SystemExit(f"ARCH_GUARD_FAIL: expected at least 60 RPC arms across capability modules, found {checked_arms}")

# Offloaded orchestration & store modules must not re-introduce direct rusqlite usage
for pure_rel in ("supervisor", "workflow.rs", "store/events.rs", "store/checkpoints.rs", "store/policy_rules.rs"):
    for pure_file in rs_files(srv / pure_rel):
        if "rusqlite" in pure_file.read_text(encoding="utf-8"):
            raise SystemExit(
                f"ARCH_GUARD_FAIL: {pure_file.relative_to(srv)} must not reference rusqlite directly (SQL offloaded to workstation-infrastructure / Store)"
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
    f"  OK: {checked_arms} thin RPC arms (<=18 lines), zero rusqlite in server/, supervisor/, workflow.rs & offloaded store modules, workstation_infrastructure isolated, "
    "zero literal task_done, DomainError downcast, retryable=false default, Reducer save/apply/merge wiring"
)
PY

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
