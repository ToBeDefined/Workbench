#!/usr/bin/env python3
"""Offline verifier for the Workstation Tern Luau plugin (pure Python stdlib, zero Node).

Wraps Tern's native `tern plugin test` / `tern plugin types` and `luau-lsp analyze` in isolated temp dirs.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

PACKAGE_ROOT = Path(__file__).resolve().parent.parent
REPO_ROOT = PACKAGE_ROOT.parent.parent

EXPECTED_UI_MODULES = [
    "src/view-model.luau",
    "views/ui/ui-format.luau",
    "views/ui/ui-primitives.luau",
    "views/ui/ui-reconciler.luau",
    "views/ui/ui-contract.luau",
    "views/shared.luau",
    "views/launch.luau",
    "views/attention.luau",
    "views/pool.luau",
    "views/overview.luau",
    "views/detail.luau",
    "views/gates.luau",
    "views/evidence.luau",
    "mr/model-mr.luau",
    "mr/views-mr.luau",
    "mr/actions-mr.luau",
]

BAD_OUTPUT_MARKERS = ["plugin failed to load", "runtime error:", "WARN tern_plugins"]
EXCLUDED_COPY_NAMES = {"node_modules", "dist", ".git", "shots", "tern.d.luau", ".workstation-local"}


def resolve_tern_bin(explicit: str | None) -> Path:
    wanted = explicit or os.environ.get("WORKSTATION_TERN_BIN")
    if wanted:
        p = Path(wanted).resolve()
        if not p.exists():
            raise RuntimeError(f"Tern binary not found at '{wanted}'")
        return p
    app_default = Path("/Applications/Tern.app/Contents/MacOS/tern")
    if app_default.exists():
        return app_default
    on_path = shutil.which("tern")
    if on_path:
        return Path(on_path)
    raise RuntimeError(f"Tern binary not found (expected {app_default} or tern on PATH; set WORKSTATION_TERN_BIN).")


def find_luau_lsp(explicit: str | None) -> Path | None:
    wanted = explicit or os.environ.get("LUAU_LSP_PATH") or os.environ.get("LUAU_LSP")
    if wanted:
        p = Path(wanted).resolve()
        if not p.is_file():
            raise RuntimeError(f"luau-lsp specified not found: {p}")
        return p
    candidates = [
        REPO_ROOT / ".workstation-local/tools/luau-lsp/luau-lsp",
        REPO_ROOT / ".workstation-local/tools/luau-lsp/bin/luau-lsp",
        REPO_ROOT / ".workstation-local/tools/luau-lsp/current/luau-lsp",
        REPO_ROOT / ".workstation-local/bin/luau-lsp",
    ]
    for c in candidates:
        if c.is_file():
            return c
    on_path = shutil.which("luau-lsp")
    return Path(on_path) if on_path else None


def find_headless_luau_runtime(explicit_lune: str | None = None, explicit_luau: str | None = None) -> tuple[str, Path]:
    wanted_lune = explicit_lune or os.environ.get("LUNE_BIN") or os.environ.get("LUNE_PATH")
    if wanted_lune:
        p = Path(wanted_lune).resolve()
        if not p.is_file():
            raise RuntimeError(f"lune binary specified not found: {p}")
        return ("lune", p)

    wanted_luau = explicit_luau or os.environ.get("LUAU_BIN") or os.environ.get("LUAU_CLI")
    if wanted_luau:
        p = Path(wanted_luau).resolve()
        if not p.is_file():
            raise RuntimeError(f"luau binary specified not found: {p}")
        return ("luau", p)

    lune_candidates = [
        REPO_ROOT / ".workstation-local/tools/lune/lune",
        REPO_ROOT / ".workstation-local/tools/lune/bin/lune",
        REPO_ROOT / ".workstation-local/bin/lune",
    ]
    for c in lune_candidates:
        if c.is_file():
            return ("lune", c)
    on_path_lune = shutil.which("lune")
    if on_path_lune:
        return ("lune", Path(on_path_lune))

    luau_candidates = [
        REPO_ROOT / ".workstation-local/tools/luau/luau",
        REPO_ROOT / ".workstation-local/bin/luau",
    ]
    for c in luau_candidates:
        if c.is_file():
            return ("luau", c)
    for name in ("luau", "luau-cli"):
        on_path_luau = shutil.which(name)
        if on_path_luau:
            return ("luau", Path(on_path_luau))

    raise RuntimeError(
        "Headless Luau runtime not found (expected lune or luau on PATH, under "
        f"{REPO_ROOT}/.workstation-local/tools/lune/lune, or set LUNE_BIN / LUAU_BIN)."
    )


def make_tmp(prefix: str = "workstation-tern-verify-") -> Path:
    return Path(tempfile.mkdtemp(prefix=prefix)).resolve()


def isolated_env(tmp_root: Path) -> dict:
    env = dict(os.environ)
    cfg = tmp_root / "tern-config"
    home = tmp_root / "home"
    cfg.mkdir(mode=0o700, parents=True, exist_ok=True)
    home.mkdir(mode=0o700, parents=True, exist_ok=True)
    env["TERN_CONFIG_DIR"] = str(cfg)
    env["HOME"] = str(home)
    for k in ("TERN_PANE", "TERN_PANE_SOCKET", "TERN_WINDOW_KEY", "TERN_WINDOW_SOCKET", "TERN_DAEMON_SOCKET", "TMUX", "STENCIL_LOG"):
        env.pop(k, None)
    return env


def copy_plugin_package(src: Path, dst: Path) -> None:
    shutil.copytree(
        src, dst,
        ignore=shutil.ignore_patterns(*EXCLUDED_COPY_NAMES),
        dirs_exist_ok=True,
    )


def read_manifest_modules(pkg_dir: Path) -> list[str]:
    text = (pkg_dir / "plugin.toml").read_text(encoding="utf-8")
    try:
        import tomllib
        data = tomllib.loads(text)
        mods = data["ui"]["main"]["modules"]
        return list(mods)
    except (ImportError, KeyError, TypeError, ValueError) as err:
        m = re.search(r"\[ui\.main\][\s\S]*?^\s*modules\s*=\s*\[([\s\S]*?)\]", text, re.MULTILINE)
        if not m:
            raise RuntimeError("plugin.toml [ui.main] must declare a modules array") from err
        return re.findall(r'["\']([^"\']+\.luau)["\']', m.group(1))


def read_all_ui_files(pkg_dir: Path) -> list[str]:
    text = (pkg_dir / "plugin.toml").read_text(encoding="utf-8")
    files: list[str] = []
    seen: set[str] = set()
    try:
        import tomllib
        data = tomllib.loads(text)
        ui_table = data.get("ui", {})
        if isinstance(ui_table, dict):
            for cfg in ui_table.values():
                if not isinstance(cfg, dict):
                    continue
                entry = cfg.get("entry")
                if isinstance(entry, str) and entry not in seen:
                    seen.add(entry)
                    files.append(entry)
                for mod in cfg.get("modules", []) or []:
                    if isinstance(mod, str) and mod not in seen:
                        seen.add(mod)
                        files.append(mod)
    except (ImportError, KeyError, TypeError, ValueError):
        for rel in read_manifest_modules(pkg_dir):
            if rel not in seen:
                seen.add(rel)
                files.append(rel)
    return files


def strip_luau_line_comments(text: str) -> str:
    return "\n".join(re.sub(r"--.*$", "", line) for line in text.splitlines())


def check_boundaries(pkg_dir: Path) -> list[str]:
    errors: list[str] = []
    for rel in read_all_ui_files(pkg_dir):
        path = pkg_dir / rel
        if not path.is_file():
            continue
        content = path.read_text(encoding="utf-8")
        if re.search(r"\bcreateFakeUi\b", content):
            errors.append(f"production UI bundle file '{rel}' must not reference or export test-only 'createFakeUi'")

    window_dir = pkg_dir / "window"
    if window_dir.is_dir():
        for path in sorted(window_dir.glob("*.luau")):
            if path.name == "process-adapter.luau":
                continue
            code_only = strip_luau_line_comments(path.read_text(encoding="utf-8"))
            if re.search(r"\btern\s*\.\s*process\s*\.\s*run\b", code_only):
                rel_win = path.relative_to(pkg_dir).as_posix()
                errors.append(
                    f"window module '{rel_win}' must not invoke 'tern.process.run' directly; use window/process-adapter.luau"
                )
    return errors


def run_boundary(pkg_dir: Path) -> int:
    errors = check_boundaries(pkg_dir)
    if errors:
        print(f"boundary check FAILED for {pkg_dir}:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1
    print(f"boundary check OK for {pkg_dir}")
    return 0


def find_layout_files(out_dir: Path) -> list[Path]:
    if not out_dir.is_dir():
        return []
    return sorted(out_dir.rglob("*.layout.json"))


def evaluate_triple_check(rc: int, stdout: str, stderr: str, out_dir: Path) -> tuple[bool, list[str], list, list[Path]]:
    reasons = []
    if rc != 0:
        reasons.append(f"tern plugin test failed exitCode={rc}")
    combined = f"{stdout}\n{stderr}"
    bad = [m for m in BAD_OUTPUT_MARKERS if m in combined]
    if bad:
        reasons.append(f"stderr/stdout contains forbidden markers: {', '.join(bad)}")

    layout_files = find_layout_files(out_dir)
    parsed = []
    parse_errs = []
    for f in layout_files:
        try:
            parsed.append(json.loads(f.read_text(encoding="utf-8")))
        except (OSError, UnicodeDecodeError, json.JSONDecodeError) as e:
            parse_errs.append(f"{f}: {e}")
    if not layout_files:
        reasons.append(f"no *.layout.json found under {out_dir}")
    if parse_errs:
        reasons.append(f"unparseable layout JSON files: {'; '.join(parse_errs)}")
    return (len(reasons) == 0), reasons, parsed, layout_files


def cleanup_tmp(tmp_root: Path) -> None:
    if os.environ.get("WORKSTATION_PLUGIN_VERIFY_KEEP_TMP") == "1":
        print(f"[verify] keeping temp dir: {tmp_root}", file=sys.stderr)
    else:
        shutil.rmtree(tmp_root, ignore_errors=True)


def run_scenario_internal(tern_bin: Path, pkg_dir: Path, scenario_text: str, scenario_name: str):
    tmp_root = make_tmp()
    try:
        tmp_pkg = tmp_root / "pkg"
        copy_plugin_package(pkg_dir, tmp_pkg)
        sc_dir = tmp_root / "scenarios"
        sc_dir.mkdir(parents=True, exist_ok=True)
        sc_path = sc_dir / scenario_name
        sc_path.write_text(scenario_text.rstrip("\n") + "\n", encoding="utf-8")
        out_dir = tmp_root / "out"
        try:
            r = subprocess.run(
                [str(tern_bin), "plugin", "test", str(tmp_pkg), str(sc_path), "--out", str(out_dir)],
                check=False, env=isolated_env(tmp_root), capture_output=True, text=True, timeout=120,
            )
            rc, so, se = r.returncode, r.stdout or "", r.stderr or ""
        except subprocess.TimeoutExpired as e:
            rc, so, se = 124, e.stdout or "", (e.stderr or "") + "\nscenario timed out"
        ok, reasons, parsed, files = evaluate_triple_check(rc, so, se, out_dir)
        return ok, reasons, parsed, files, so, se
    finally:
        cleanup_tmp(tmp_root)


def run_smoke(args, pkg_dir: Path, tern_bin: Path) -> int:
    modules = read_manifest_modules(pkg_dir)
    reasons = []
    stems = set()
    for rel in modules:
        if not (pkg_dir / rel).exists():
            reasons.append(f"manifest module file does not exist: {rel}")
        stem = Path(rel).stem
        if stem in stems:
            reasons.append(f"duplicate module stem in manifest: {stem}")
        stems.add(stem)
    for req in EXPECTED_UI_MODULES:
        if req not in modules:
            reasons.append(f"manifest [ui.main].modules missing required module: {req}")
    reasons.extend(check_boundaries(pkg_dir))

    if args.scenario:
        scenario_text = Path(args.scenario).read_text(encoding="utf-8")
        default_sc = False
    else:
        scenario_text = (
            'palette "Workstation: Open Mission Control"\n'
            "wait 200\n"
            "key Enter\n"
            "wait 500\n"
            "shot smoke"
        )
        default_sc = True

    ok, r_reasons, parsed, files, so, se = run_scenario_internal(tern_bin, pkg_dir, scenario_text, "smoke.txt")
    reasons.extend(r_reasons)

    if default_sc and ok:
        has_root = False
        for doc in parsed:
            if not isinstance(doc, dict) or not isinstance(doc.get("elements"), list):
                continue
            for el in doc["elements"]:
                if not isinstance(el, dict):
                    continue
                p = el.get("path")
                rect = el.get("rect")
                if (isinstance(p, str) and "div.plugin-mount" in p and "workstation-mission-root" in p
                        and el.get("visible") is True and isinstance(rect, list) and len(rect) >= 3
                        and isinstance(rect[2], (int, float)) and rect[2] > 0):
                    has_root = True
                    break
        if not has_root:
            reasons.append("ui.luau bundle did not mount visibly (workstation-mission-root missing from layout.json) — a stem require may have failed")

    if reasons:
        print(f"smoke FAILED for {pkg_dir}:", file=sys.stderr)
        for r in reasons:
            print(f"  - {r}", file=sys.stderr)
        if se:
            print(f"--- tern stderr ---\n{se}", file=sys.stderr)
        if so:
            print(f"--- tern stdout tail ---\n{so[-2000:]}", file=sys.stderr)
        return 1
    print(f"smoke OK: {len(files)} layout files parsed; workstation-mission-root mounted; stderr clean")
    return 0


def build_unit_host_luau(stem: str) -> str:
    return "\n".join([
        "-- generated temporary unit-test host by verify.py (never written to source package)",
        f'local spec = require("./tests/{stem}")',
        'if type(spec) == "function" then',
        "\tspec()",
        "end",
        'tern.block.define("mission", {',
        "\tinit = function()",
        "\t\treturn { ok = true }",
        "\tend,",
        "\tmodel = function()",
        "\t\treturn { ok = true }",
        "\tend,",
        "})",
        "",
    ])


def run_unit(args, pkg_dir: Path, tern_bin: Path) -> int:
    spec_arg = args.unit or args.spec
    if not spec_arg:
        print("unit mode requires --unit <spec.luau> or --spec <spec.luau>", file=sys.stderr)
        return 2
    candidates = [Path(spec_arg).resolve(), (pkg_dir / spec_arg).resolve()]
    spec_abs = next((p for p in candidates if p.is_file()), None)
    if spec_abs is None:
        print(f"unit spec file not found: tried {', '.join(str(c) for c in candidates)}", file=sys.stderr)
        return 2

    tmp_root = make_tmp("workstation-tern-unit-")
    try:
        tmp_pkg = tmp_root / "pkg"
        copy_plugin_package(pkg_dir, tmp_pkg)
        base_name = spec_abs.name
        raw_stem = spec_abs.stem
        stem = raw_stem if re.fullmatch(r"[A-Za-z0-9_-]+", raw_stem) else "workstation_unit_spec"
        target_name = base_name if stem == raw_stem else f"{stem}.luau"
        tests_dir = tmp_pkg / "tests"
        tests_dir.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(spec_abs, tests_dir / target_name)
        (tmp_pkg / "host.luau").write_text(build_unit_host_luau(stem), encoding="utf-8")

        sc_dir = tmp_root / "scenarios"
        sc_dir.mkdir(parents=True, exist_ok=True)
        sc_path = sc_dir / "unit.txt"
        sc_path.write_text("shot unit\n", encoding="utf-8")
        out_dir = tmp_root / "out"
        try:
            r = subprocess.run(
                [str(tern_bin), "plugin", "test", str(tmp_pkg), str(sc_path), "--out", str(out_dir)],
                check=False, env=isolated_env(tmp_root), capture_output=True, text=True, timeout=120,
            )
            rc, so, se = r.returncode, r.stdout or "", r.stderr or ""
        except subprocess.TimeoutExpired as e:
            rc, so, se = 124, e.stdout or "", (e.stderr or "") + "\nunit timed out"
        ok, reasons, _, files = evaluate_triple_check(rc, so, se, out_dir)
        if not ok:
            print(f"unit FAILED for {spec_abs}:", file=sys.stderr)
            for reason in reasons:
                print(f"  - {reason}", file=sys.stderr)
            if se:
                print(se, file=sys.stderr, end="")
            if so:
                print(f"--- tern stdout tail ---\n{so[-2000:]}", file=sys.stderr)
            return 1
        print(f"unit OK: {base_name} ({len(files)} layout files)")
        return 0
    finally:
        cleanup_tmp(tmp_root)


def build_headless_runner_luau(stem: str, runtime_kind: str) -> str:
    if runtime_kind == "lune":
        return "\n".join([
            "-- generated temporary headless unit-test runner by verify.py (lune)",
            'local serde = require("@lune/serde")',
            'local process = require("@lune/process")',
            'local task = require("@lune/task")',
            "",
            "local kvStore = {}",
            "local ternShim = {",
            "\tgetenv = function(name)",
            "\t\treturn process.env[tostring(name)]",
            "\tend,",
            "\tnow = function()",
            "\t\treturn os.clock() * 1000",
            "\tend,",
            "\ttimer = function(delayMs, cb)",
            "\t\tlocal cancelled = false",
            "\t\tlocal delaySec = math.max(0, (tonumber(delayMs) or 0) / 1000)",
            "\t\tlocal thread = task.delay(delaySec, function()",
            "\t\t\tif not cancelled and type(cb) == 'function' then",
            "\t\t\t\tcb(nil)",
            "\t\t\tend",
            "\t\tend)",
            "\t\treturn {",
            "\t\t\tcancel = function(_self)",
            "\t\t\t\tcancelled = true",
            "\t\t\t\tpcall(task.cancel, thread)",
            "\t\t\tend,",
            "\t\t}",
            "\tend,",
            "\tjson = {",
            "\t\tencode = function(value)",
            '\t\t\treturn serde.encode("json", value)',
            "\t\tend,",
            "\t\tdecode = function(raw)",
            '\t\t\treturn serde.decode("json", raw)',
            "\t\tend,",
            "\t},",
            "\tlog = {",
            "\t\tdebug = function(...) end,",
            "\t\tinfo = function(...) end,",
            "\t\twarn = function(...) end,",
            "\t\terror = function(...) end,",
            "\t},",
            "\tkv = {",
            "\t\tget = function(k) return kvStore[k] end,",
            "\t\tset = function(k, v) kvStore[k] = v end,",
            "\t},",
            "\tprocess = {",
            "\t\trun = function(_argv, _opts, cb)",
            '\t\t\tif type(cb) == "function" then',
            '\t\t\t\tcb({ status = 1, stdout = "", stderr = "headless process.run stub" }, nil)',
            "\t\t\tend",
            "\t\tend,",
            "\t\tspawn = function(_argv, _opts)",
            '\t\t\terror("headless tern.process.spawn stub: inject processSpawn or process.spawn in tests")',
            "\t\tend,",
            "\t},",
            "\tblock = { define = function(_id, _def) end },",
            "\tui = {",
            "\t\tmount = function(_id, _spec) end,",
            "\t\tupdate = function(_id, _model) end,",
            "\t\tunmount = function(_id) end,",
            "\t},",
            "\ton = function(_eventName, _handler) end,",
            "\tcommand = function(_spec) end,",
            "\tbind = function(_chord, _commandId) end,",
            "\troute = { link = function(_handler) end },",
            "\tchrome = { widget = function(_id, _spec) end },",
            "\tgit = { line_item = function(_spec) end, file_item = function(_spec) end },",
            "\truntime = { os = process.os, arch = process.arch },",
            "}",
            "getfenv().tern = ternShim",
            "_G.tern = ternShim",
            "",
            f'local spec = require("./tests/{stem}")',
            'if type(spec) == "function" then',
            "\tspec()",
            "end",
            "process.exit(0)",
            "",
        ])

    # Fallback pure-Luau shim for luau-cli (provides JSON encode/decode, timer, clock, env, process, log)
    return "\n".join([
        "-- generated temporary headless unit-test runner by verify.py (luau-cli)",
        "local function jsonEncode(val)",
        "\tlocal t = type(val)",
        '\tif val == nil then return "null" end',
        '\tif t == "boolean" then return val and "true" or "false" end',
        '\tif t == "number" then return tostring(val) end',
        '\tif t == "string" then',
        '\t\tlocal s = val:gsub("\\\\", "\\\\\\\\"):gsub("\\"", "\\\\\\""):gsub("\\n", "\\\\n"):gsub("\\r", "\\\\r"):gsub("\\t", "\\\\t")',
        '\t\treturn "\\"" .. s .. "\\""',
        "\tend",
        '\tif t == "table" then',
        "\t\tlocal isArr = true",
        "\t\tlocal maxIdx = 0",
        "\t\tlocal count = 0",
        "\t\tfor k in pairs(val) do",
        '\t\t\tcount += 1',
        '\t\t\tif type(k) ~= "number" or k < 1 or math.floor(k) ~= k then isArr = false; break end',
        "\t\t\tif k > maxIdx then maxIdx = k end",
        "\t\tend",
        "\t\tif isArr and count == maxIdx then",
        "\t\t\tlocal out = {}",
        "\t\t\tfor i = 1, maxIdx do table.insert(out, jsonEncode(val[i])) end",
        '\t\t\treturn "[" .. table.concat(out, ",") .. "]"',
        "\t\tend",
        "\t\tlocal out = {}",
        "\t\tfor k, v in pairs(val) do",
        '\t\t\tif v ~= nil then table.insert(out, jsonEncode(tostring(k)) .. ":" .. jsonEncode(v)) end',
        "\t\tend",
        '\t\treturn "{" .. table.concat(out, ",") .. "}"',
        "\tend",
        '\treturn "null"',
        "end",
        "local function jsonDecode(str)",
        "\tlocal i = 1",
        "\tlocal n = #str",
        "\tlocal function skip() while i <= n and str:sub(i, i):match('%s') do i += 1 end end",
        "\tlocal parseVal",
        "\tlocal function parseStr()",
        "\t\ti += 1",
        "\t\tlocal out = {}",
        "\t\twhile i <= n do",
        "\t\t\tlocal c = str:sub(i, i)",
        '\t\t\tif c == "\\"" then i += 1; return table.concat(out) end',
        '\t\t\tif c == "\\\\" then',
        "\t\t\t\ti += 1",
        "\t\t\t\tlocal esc = str:sub(i, i)",
        '\t\t\t\tif esc == "n" then table.insert(out, "\\n")',
        '\t\t\t\telseif esc == "r" then table.insert(out, "\\r")',
        '\t\t\t\telseif esc == "t" then table.insert(out, "\\t")',
        "\t\t\t\telse table.insert(out, esc) end",
        "\t\t\telse table.insert(out, c) end",
        "\t\t\ti += 1",
        "\t\tend",
        '\t\terror("unterminated JSON string")',
        "\tend",
        "\tparseVal = function()",
        "\t\tskip()",
        "\t\tlocal c = str:sub(i, i)",
        '\t\tif c == "\\"" then return parseStr() end',
        '\t\tif c == "{" then',
        "\t\t\ti += 1; skip()",
        "\t\t\tlocal obj = {}",
        '\t\t\tif str:sub(i, i) == "}" then i += 1; return obj end',
        "\t\t\twhile i <= n do",
        "\t\t\t\tskip(); local k = parseStr(); skip()",
        '\t\t\t\tif str:sub(i, i) ~= ":" then error("expected :") end',
        "\t\t\t\ti += 1; obj[k] = parseVal(); skip()",
        '\t\t\t\tlocal sep = str:sub(i, i)',
        '\t\t\t\tif sep == "}" then i += 1; return obj end',
        '\t\t\t\tif sep ~= "," then error("expected , or }") end',
        "\t\t\t\ti += 1",
        "\t\t\tend",
        "\t\t\treturn obj",
        '\t\telseif c == "[" then',
        "\t\t\ti += 1; skip()",
        "\t\t\tlocal arr = {}",
        '\t\t\tif str:sub(i, i) == "]" then i += 1; return arr end',
        "\t\t\twhile i <= n do",
        "\t\t\t\ttable.insert(arr, parseVal()); skip()",
        '\t\t\t\tlocal sep = str:sub(i, i)',
        '\t\t\t\tif sep == "]" then i += 1; return arr end',
        '\t\t\t\tif sep ~= "," then error("expected , or ]") end',
        "\t\t\t\ti += 1",
        "\t\t\tend",
        "\t\t\treturn arr",
        '\t\telseif str:sub(i, i + 3) == "true" then i += 4; return true',
        '\t\telseif str:sub(i, i + 4) == "false" then i += 5; return false',
        '\t\telseif str:sub(i, i + 3) == "null" then i += 4; return nil',
        "\t\telse",
        '\t\t\tlocal numStr = str:match("^-?%d+%.?%d*[eE]?[+-]?%d*", i)',
        '\t\t\tif not numStr then error("invalid JSON token at " .. tostring(i)) end',
        "\t\t\ti += #numStr",
        "\t\t\treturn tonumber(numStr)",
        "\t\tend",
        "\tend",
        "\treturn parseVal()",
        "end",
        "local kvStore = {}",
        "local ternShim = {",
        "\tgetenv = function(_name) return nil end,",
        "\tnow = function() return os.clock() * 1000 end,",
        "\ttimer = function(_delayMs, _cb) return { cancel = function(_self) end } end,",
        "\tjson = { encode = jsonEncode, decode = jsonDecode },",
        "\tlog = { debug = function(...) end, info = function(...) end, warn = function(...) end, error = function(...) end },",
        "\tkv = { get = function(k) return kvStore[k] end, set = function(k, v) kvStore[k] = v end },",
        "\tprocess = {",
        "\t\trun = function(_argv, _opts, cb)",
        '\t\t\tif type(cb) == "function" then cb({ status = 1, stdout = "", stderr = "headless process.run stub" }, nil) end',
        "\t\tend,",
        '\t\tspawn = function(_argv, _opts) error("headless tern.process.spawn stub") end,',
        "\t},",
        "\tblock = { define = function(_id, _def) end },",
        "\tui = { mount = function() end, update = function() end, unmount = function() end },",
        "\ton = function() end,",
        "\tcommand = function() end,",
        "\tbind = function() end,",
        "\troute = { link = function() end },",
        "\tchrome = { widget = function() end },",
        "\tgit = { line_item = function() end, file_item = function() end },",
        '\truntime = { os = "linux" },',
        "}",
        "getfenv().tern = ternShim",
        "_G.tern = ternShim",
        f'local spec = require("./tests/{stem}")',
        'if type(spec) == "function" then',
        "\tspec()",
        "end",
        "",
    ])


def run_unit_headless(args, pkg_dir: Path) -> int:
    spec_arg = args.unit_headless or args.spec
    if not spec_arg:
        print("unit-headless mode requires --unit-headless <spec.luau> or --spec <spec.luau>", file=sys.stderr)
        return 2
    candidates = [Path(spec_arg).resolve(), (pkg_dir / spec_arg).resolve()]
    spec_abs = next((p for p in candidates if p.is_file()), None)
    if spec_abs is None:
        print(f"unit spec file not found: tried {', '.join(str(c) for c in candidates)}", file=sys.stderr)
        return 2

    runtime_kind, runtime_bin = find_headless_luau_runtime(args.lune, args.luau)
    tmp_root = make_tmp("workstation-tern-unit-headless-")
    try:
        tmp_pkg = tmp_root / "pkg"
        copy_plugin_package(pkg_dir, tmp_pkg)
        base_name = spec_abs.name
        raw_stem = spec_abs.stem
        stem = raw_stem if re.fullmatch(r"[A-Za-z0-9_-]+", raw_stem) else "workstation_unit_spec"
        target_name = base_name if stem == raw_stem else f"{stem}.luau"
        tests_dir = tmp_pkg / "tests"
        tests_dir.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(spec_abs, tests_dir / target_name)

        runner_path = tmp_pkg / "_headless_unit_runner.luau"
        runner_path.write_text(build_headless_runner_luau(stem, runtime_kind), encoding="utf-8")

        cmd = [str(runtime_bin), "run", str(runner_path)] if runtime_kind == "lune" else [str(runtime_bin), str(runner_path)]
        try:
            r = subprocess.run(
                cmd,
                check=False,
                cwd=str(tmp_pkg),
                env=isolated_env(tmp_root),
                capture_output=True,
                text=True,
                timeout=120,
            )
            rc, so, se = r.returncode, r.stdout or "", r.stderr or ""
        except subprocess.TimeoutExpired as e:
            rc, so, se = 124, e.stdout or "", (e.stderr or "") + "\nheadless unit timed out"

        if rc != 0:
            print(f"unit FAILED (headless:{runtime_kind}) for {spec_abs} (exit={rc}):", file=sys.stderr)
            if se:
                print(se, file=sys.stderr, end="")
            if so:
                print(f"--- stdout ---\n{so[-2000:]}", file=sys.stderr)
            return 1
        print(f"unit OK: {base_name} (headless:{runtime_kind})")
        return 0
    finally:
        cleanup_tmp(tmp_root)


def run_typecheck(args, pkg_dir: Path) -> int:
    boundary_errors = check_boundaries(pkg_dir)
    if boundary_errors:
        print(f"boundary check FAILED for {pkg_dir}:", file=sys.stderr)
        for err in boundary_errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    try:
        lsp_bin = find_luau_lsp(args.luau_lsp)
    except (RuntimeError, OSError) as e:
        print(str(e), file=sys.stderr)
        return 2
    if not lsp_bin:
        print(f"luau-lsp not found; typecheck cannot run. Place at {REPO_ROOT}/.workstation-local/tools/luau-lsp/luau-lsp, on PATH, or set LUAU_LSP_PATH.", file=sys.stderr)
        return 2

    tern_bin: Path | None = None
    try:
        tern_bin = resolve_tern_bin(args.tern)
    except (RuntimeError, OSError):
        tern_bin = None

    checked_in_defs = pkg_dir / "types" / "tern.d.luau"
    tmp_root = make_tmp("workstation-tern-typecheck-")
    try:
        defs_source = ""
        if tern_bin is not None:
            types_dir = tmp_root / "types"
            types_dir.mkdir(parents=True, exist_ok=True)
            try:
                t_res = subprocess.run([str(tern_bin), "plugin", "types", str(types_dir)],
                                       check=False, env=isolated_env(tmp_root), capture_output=True, text=True, timeout=30)
            except subprocess.TimeoutExpired:
                print("tern plugin types timed out", file=sys.stderr)
                return 1
            tern_d = types_dir / "tern.d.luau"
            if t_res.returncode != 0 or not tern_d.is_file() or tern_d.stat().st_size == 0:
                print(f"tern plugin types failed (exit={t_res.returncode}):\n{t_res.stdout}\n{t_res.stderr}", file=sys.stderr)
                return 1
            defs_source = "tern plugin types"
        elif checked_in_defs.is_file() and checked_in_defs.stat().st_size > 0:
            tern_d = checked_in_defs
            defs_source = "types/tern.d.luau"
        else:
            print(
                f"Tern binary not found and checked-in definitions missing at {checked_in_defs}",
                file=sys.stderr,
            )
            return 2

        mirror_dir = tmp_root / "mirror"
        copy_plugin_package(pkg_dir, mirror_dir)
        (mirror_dir / ".luaurc").write_text('{"languageMode":"nonstrict"}\n', encoding="utf-8")

        real_files = sorted(
            p for p in mirror_dir.rglob("*.luau")
            if "node_modules" not in p.parts
            and ".git" not in p.parts
            and not p.is_symlink()
            and not p.name.endswith(".d.luau")
        )
        rel_files = sorted(str(p.relative_to(mirror_dir)) for p in real_files)
        if not rel_files:
            print(f"no .luau source files found under {pkg_dir}", file=sys.stderr)
            return 1

        modules = read_manifest_modules(mirror_dir)
        module_targets: dict[str, Path] = {}
        for rel in modules:
            target = mirror_dir / rel
            if not target.is_file():
                print(f"manifest module missing on disk: {rel}", file=sys.stderr)
                return 1
            module_targets[target.stem] = target

        dirs_for_links = {mirror_dir}
        for f in real_files:
            cur = f.parent
            while str(cur).startswith(str(mirror_dir)):
                dirs_for_links.add(cur)
                if cur == mirror_dir:
                    break
                cur = cur.parent

        for d in sorted(dirs_for_links):
            for stem, target in module_targets.items():
                link = d / f"{stem}.luau"
                if link.resolve() == target.resolve():
                    continue
                if os.path.lexists(link):
                    continue
                link.symlink_to(target)

        cmd = [str(lsp_bin), "analyze", "--platform=standard", f"--definitions={tern_d}"] + rel_files
        try:
            r = subprocess.run(cmd, check=False, cwd=str(mirror_dir), env=isolated_env(tmp_root),
                               capture_output=True, text=True, timeout=120)
            rc, so, se = r.returncode, r.stdout or "", r.stderr or ""
        except subprocess.TimeoutExpired as e:
            rc, so, se = 124, e.stdout or "", (e.stderr or "") + "\nluau-lsp timed out"

        combined = f"{so}\n{se}"
        if rc != 0 or "TypeError:" in combined or "SyntaxError:" in combined:
            print(f"luau-lsp typecheck FAILED (exit={rc}):", file=sys.stderr)
            if se:
                print(se, file=sys.stderr, end="")
            if so:
                print(so, file=sys.stderr, end="")
            return 1
        print(f"typecheck OK: {len(rel_files)} Luau files checked ({lsp_bin.name}, defs={defs_source})")
        return 0
    finally:
        cleanup_tmp(tmp_root)


def run_custom_scenario(args, pkg_dir: Path, tern_bin: Path) -> int:
    if not args.scenario or not Path(args.scenario).is_file():
        print(f"scenario file not found: {args.scenario}", file=sys.stderr)
        return 2
    p = Path(args.scenario)
    ok, reasons, _, files, so, se = run_scenario_internal(tern_bin, pkg_dir, p.read_text(encoding="utf-8"), p.name)
    if not ok:
        print("scenario FAILED:", file=sys.stderr)
        for r in reasons:
            print(f"  - {r}", file=sys.stderr)
        print(se, file=sys.stderr, end="")
        print(so[-2000:], file=sys.stderr, end="")
        return 1
    print(f"scenario OK: {len(files)} layout files")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="Verify Workstation Tern Luau plugin (zero Node)")
    ap.add_argument("--mode", choices=["smoke", "typecheck", "unit", "unit-headless", "scenario", "boundary"])
    ap.add_argument("--unit")
    ap.add_argument("--unit-headless")
    ap.add_argument("--spec")
    ap.add_argument("--scenario")
    ap.add_argument("--package", default=str(PACKAGE_ROOT))
    ap.add_argument("--tern")
    ap.add_argument("--luau-lsp")
    ap.add_argument("--lune")
    ap.add_argument("--luau")
    args = ap.parse_args()

    pkg_dir = Path(args.package).resolve()
    if args.unit_headless:
        mode = "unit-headless"
    elif args.unit or (args.spec and args.mode != "unit-headless"):
        mode = "unit"
    else:
        mode = args.mode

    try:
        if mode == "unit":
            return run_unit(args, pkg_dir, resolve_tern_bin(args.tern))
        if mode == "unit-headless":
            return run_unit_headless(args, pkg_dir)
        if mode == "smoke":
            return run_smoke(args, pkg_dir, resolve_tern_bin(args.tern))
        if mode == "typecheck":
            return run_typecheck(args, pkg_dir)
        if mode == "boundary":
            return run_boundary(pkg_dir)
        if mode == "scenario":
            return run_custom_scenario(args, pkg_dir, resolve_tern_bin(args.tern))
        ap.error("--mode is required (or pass --unit / --unit-headless)")
        return 2
    except (RuntimeError, OSError, ValueError) as e:
        print(f"verify.py error: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
