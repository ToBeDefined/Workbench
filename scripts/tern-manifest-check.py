#!/usr/bin/env python3
"""Validate a Tern plugin package manifest (plugin.toml).

Checks that plugin.toml parses cleanly, all referenced host, window, UI entry,
style, and module files exist, at least one [ui.*] section is declared, and
module filename stems are unique within each UI target.
"""

from __future__ import annotations

import argparse
import pathlib
import re
import sys
import tomllib

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
DEFAULT_PACKAGE_DIR = REPO_ROOT / "clients" / "tern-plugin"

SEMVER_RE = re.compile(
    r"^[0-9]+\.[0-9]+\.[0-9]+"
    r"(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?"
    r"(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$"
)


class ManifestError(Exception):
    """Raised when a Tern plugin manifest fails validation."""


def validate_manifest(pkg: pathlib.Path) -> tuple[pathlib.Path, int, int]:
    manifest_path = pkg / "plugin.toml"
    if not manifest_path.is_file():
        raise ManifestError(f"missing {manifest_path}")

    try:
        data = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise ManifestError(f"failed to parse {manifest_path}: {exc}") from exc

    version = data.get("version")
    if not isinstance(version, str) or not SEMVER_RE.fullmatch(version):
        raise ManifestError(
            f"plugin.toml version must be a valid semantic version string, got {version!r}"
        )

    for key in ("host", "window"):
        rel = data.get(key)
        if rel:
            if not isinstance(rel, str):
                raise ManifestError(f"plugin.toml {key} must be a string")
            if not (pkg / rel).is_file():
                raise ManifestError(f"plugin.toml {key} file missing: {rel}")

    ui = data.get("ui", {})
    if not isinstance(ui, dict) or not ui:
        raise ManifestError("plugin.toml must declare at least one [ui.*] section")

    checked_modules = 0
    for target, cfg in ui.items():
        if not isinstance(cfg, dict):
            continue

        entry = cfg.get("entry")
        if entry:
            if not isinstance(entry, str):
                raise ManifestError(f"plugin.toml [ui.{target}].entry must be a string")
            if not (pkg / entry).is_file():
                raise ManifestError(f"plugin.toml [ui.{target}].entry missing: {entry}")

        styles = cfg.get("styles", [])
        if not isinstance(styles, list):
            raise ManifestError(f"plugin.toml [ui.{target}].styles must be a list")
        for style in styles:
            if not isinstance(style, str):
                raise ManifestError(f"plugin.toml [ui.{target}].styles entries must be strings")
            if not (pkg / style).is_file():
                raise ManifestError(f"plugin.toml [ui.{target}].styles missing: {style}")

        modules = cfg.get("modules", [])
        if not isinstance(modules, list):
            raise ManifestError(f"plugin.toml [ui.{target}].modules must be a list")
        stems: set[str] = set()
        for mod in modules:
            if not isinstance(mod, str):
                raise ManifestError(f"plugin.toml [ui.{target}].modules entries must be strings")
            mod_path = pkg / mod
            if not mod_path.is_file():
                raise ManifestError(f"plugin.toml [ui.{target}].modules missing: {mod}")
            stem = mod_path.stem
            if stem in stems:
                raise ManifestError(f"duplicate module stem '{stem}' in [ui.{target}].modules")
            stems.add(stem)
            checked_modules += 1

    return manifest_path, len(ui), checked_modules


def format_display_path(path: pathlib.Path) -> str:
    try:
        return path.resolve().relative_to(REPO_ROOT).as_posix()
    except ValueError:
        return str(path)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Validate a Tern plugin package manifest (plugin.toml)."
    )
    parser.add_argument(
        "package_dir",
        nargs="?",
        default=None,
        help="Path to Tern plugin package directory (default: clients/tern-plugin)",
    )
    args = parser.parse_args(argv)
    pkg = pathlib.Path(args.package_dir) if args.package_dir else DEFAULT_PACKAGE_DIR

    try:
        manifest_path, ui_count, checked_modules = validate_manifest(pkg)
    except ManifestError as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1

    display_path = format_display_path(manifest_path)
    print(f"  OK: {display_path} valid ({ui_count} UI targets, {checked_modules} modules verified)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
