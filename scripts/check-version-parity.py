#!/usr/bin/env python3
"""Validate release version parity across all Workstation manifests.

Checks:
  1. Semver format and exact parity across:
     - native/Cargo.toml ([workspace.package].version)
     - apps/desktop/Cargo.toml ([workspace.package].version)
     - clients/tern-plugin/plugin.toml (version)
  2. Workspace version inheritance (version.workspace = true) across:
     - native/crates/*/Cargo.toml
     - apps/desktop/Cargo.toml
     - apps/desktop/crates/*/Cargo.toml
  3. Optional release tag comparison (--check-tag) when GITHUB_REF starts with
     refs/tags/v, and optional GITHUB_OUTPUT emission (--write-github-output).
"""

from __future__ import annotations

import argparse
import os
import pathlib
import re
import sys
import tomllib

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent

SEMVER_RE = re.compile(
    r"^[0-9]+\.[0-9]+\.[0-9]+"
    r"(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?"
    r"(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$"
)


class VersionParityError(Exception):
    """Raised when manifest versions or workspace inheritance fail validation."""


def load_toml(path: pathlib.Path, repo_root: pathlib.Path) -> dict:
    rel = path.relative_to(repo_root).as_posix()
    if not path.is_file():
        raise VersionParityError(f"missing manifest: {rel}")
    try:
        return tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise VersionParityError(f"failed to parse {rel}: {exc}") from exc


def require_semver(raw: object, label: str) -> str:
    if not isinstance(raw, str) or not SEMVER_RE.fullmatch(raw):
        raise VersionParityError(f"invalid semver in {label}: {raw!r}")
    return raw


def require_workspace_version(path: pathlib.Path, repo_root: pathlib.Path) -> None:
    rel = path.relative_to(repo_root).as_posix()
    data = load_toml(path, repo_root)
    version = data.get("package", {}).get("version")
    if version != {"workspace": True}:
        raise VersionParityError(
            f"{rel} must inherit version.workspace = true, got {version!r}"
        )


def validate_repo_versions(repo_root: pathlib.Path) -> tuple[str, int, int]:
    native_root = load_toml(repo_root / "native/Cargo.toml", repo_root)
    desktop_root = load_toml(repo_root / "apps/desktop/Cargo.toml", repo_root)
    tern_manifest = load_toml(repo_root / "clients/tern-plugin/plugin.toml", repo_root)

    native_version = require_semver(
        native_root.get("workspace", {}).get("package", {}).get("version"),
        "native/Cargo.toml [workspace.package].version",
    )
    desktop_version = require_semver(
        desktop_root.get("workspace", {}).get("package", {}).get("version"),
        "apps/desktop/Cargo.toml [workspace.package].version",
    )
    tern_version = require_semver(
        tern_manifest.get("version"),
        "clients/tern-plugin/plugin.toml version",
    )

    versions = {
        "native/Cargo.toml": native_version,
        "apps/desktop/Cargo.toml": desktop_version,
        "clients/tern-plugin/plugin.toml": tern_version,
    }
    if len(set(versions.values())) != 1:
        details = ", ".join(f"{name}={ver}" for name, ver in versions.items())
        raise VersionParityError(f"release manifest version mismatch: {details}")

    native_crates = sorted((repo_root / "native/crates").glob("*/Cargo.toml"))
    if not native_crates:
        raise VersionParityError("no member crates found under native/crates/")
    for crate_manifest in native_crates:
        require_workspace_version(crate_manifest, repo_root)

    require_workspace_version(repo_root / "apps/desktop/Cargo.toml", repo_root)

    desktop_crates = sorted((repo_root / "apps/desktop/crates").glob("*/Cargo.toml"))
    if not desktop_crates:
        raise VersionParityError("no member crates found under apps/desktop/crates/")
    for crate_manifest in desktop_crates:
        require_workspace_version(crate_manifest, repo_root)

    return native_version, len(native_crates), len(desktop_crates)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Validate release version parity across all Workstation manifests."
    )
    parser.add_argument(
        "--repo-root",
        default=None,
        help="Path to Workstation repository root (default: auto-detected)",
    )
    parser.add_argument(
        "--check-tag",
        action="store_true",
        help="Validate RELEASE_TAG against manifests when GITHUB_REF starts with refs/tags/v",
    )
    parser.add_argument(
        "--write-github-output",
        action="store_true",
        help="Write version=<semver> to GITHUB_OUTPUT when set",
    )
    args = parser.parse_args(argv)
    repo_root = pathlib.Path(args.repo_root).resolve() if args.repo_root else REPO_ROOT

    try:
        version, native_count, desktop_count = validate_repo_versions(repo_root)
    except VersionParityError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    if args.check_tag:
        github_ref = os.environ.get("GITHUB_REF", "")
        release_tag = os.environ.get("RELEASE_TAG", "")
        event_name = os.environ.get("GITHUB_EVENT_NAME", "")

        if github_ref.startswith("refs/tags/v"):
            stripped_tag = release_tag.removeprefix("v")
            if not SEMVER_RE.fullmatch(stripped_tag):
                print(
                    f"ERROR: release tag {release_tag!r} is not a valid v-prefixed semver tag",
                    file=sys.stderr,
                )
                return 1
            if stripped_tag != version:
                print(
                    f"ERROR: release tag {release_tag!r} (version {stripped_tag}) "
                    f"does not match release manifests ({version})",
                    file=sys.stderr,
                )
                return 1
            print(
                f"OK: release tag {release_tag} matches native/Cargo.toml, "
                f"apps/desktop/Cargo.toml ({desktop_count} sub-crates), "
                f"native/crates/* ({native_count} crates), and "
                f"clients/tern-plugin/plugin.toml ({version})"
            )
        else:
            print(
                f"OK: manifest versions match ({version}) across native ({native_count} crates), "
                f"desktop ({desktop_count} sub-crates), and clients/tern-plugin/plugin.toml; "
                f"skipping tag comparison for event={event_name!r}, ref={github_ref!r}"
            )
    else:
        print(
            f"  OK: release manifest version = {version} enforced across native/Cargo.toml "
            f"({native_count} crates), apps/desktop/Cargo.toml ({desktop_count} sub-crates), "
            f"and clients/tern-plugin/plugin.toml"
        )

    if args.write_github_output:
        github_output = os.environ.get("GITHUB_OUTPUT")
        if github_output:
            with open(github_output, "a", encoding="utf-8") as fh:
                fh.write(f"version={version}\n")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
