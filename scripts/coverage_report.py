#!/usr/bin/env python3
"""Aggregate cargo-llvm-cov JSON summaries by crate, render Markdown, and enforce line floors."""

from __future__ import annotations

import argparse
import json
import os
import sys
from collections import defaultdict
from pathlib import Path

# Baseline-ratcheted line-coverage floors (%).
# Initial 5 crates recorded from clean `main` (b3b3f91) using cargo-llvm-cov 0.9.4:
#   workstation-domain:         77.55% ( 1641 /  2116)
#   workstation-protocol:       89.16% (  181 /   203)
#   workstation-application:    79.43% (  336 /   423)
#   workstation-desktop-core:   79.22% ( 1601 /  2021)
#   workstation-server:         72.88% (17066 / 23417)
# Remaining 6 Linux-compatible crates recorded on Linux (`c9d93a85`) using cargo-llvm-cov 0.9.4
# (after PR #157 extracted workstation-git-cmd / split utility crate modules and PR #161
# moved policy/mobile adapters into workstation-infrastructure):
#   workstation-infrastructure: 88.27% ( 5816 /  6589)
#   workstation-tree-hash:      86.99% (  896 /  1030)
#   workstation-log-digest:     81.10% (  648 /   799)
#   workstation-cmd-guard:      80.32% (  849 /  1057)
#   workstation-git-cmd:        91.86% (  282 /   307)
#   workstation-ui-kit:         42.91% (  880 /  2051)
# Floors are set ~2-3 percentage points below the recorded baseline to allow minor
# compiler/LLVM instrumentation drift while blocking coverage regressions.
DEFAULT_LINE_FLOORS: dict[str, float] = {
    "workstation-domain": 75.0,
    "workstation-protocol": 87.0,
    "workstation-application": 77.0,
    "workstation-desktop-core": 77.0,
    "workstation-server": 70.0,
    "workstation-infrastructure": 86.0,
    "workstation-tree-hash": 84.0,
    "workstation-log-digest": 78.0,
    "workstation-cmd-guard": 78.0,
    "workstation-git-cmd": 89.0,
    "workstation-ui-kit": 40.0,
}

# Directory name -> Cargo package name overrides for native/crates/*.
CRATE_DIR_ALIASES: dict[str, str] = {
    "cmd-guard": "workstation-cmd-guard",
    "git-cmd": "workstation-git-cmd",
    "log-digest": "workstation-log-digest",
    "tree-hash": "workstation-tree-hash",
}


def classify_crate(filename: str, repo_root: str) -> str | None:
    """Map an instrumented source file path to its Cargo crate name."""
    norm_file = os.path.normpath(filename).replace("\\", "/")
    norm_root = os.path.normpath(repo_root).replace("\\", "/").rstrip("/")

    rel: str | None = None
    if norm_file.startswith(norm_root + "/"):
        rel = norm_file[len(norm_root) + 1 :]
    else:
        for marker in ("/native/crates/", "/apps/desktop/crates/"):
            idx = norm_file.find(marker)
            if idx != -1:
                rel = norm_file[idx + 1 :]
                break

    if rel is None:
        return None

    parts = rel.split("/")
    if len(parts) >= 3 and parts[0] == "native" and parts[1] == "crates":
        return CRATE_DIR_ALIASES.get(parts[2], parts[2])
    if (
        len(parts) >= 4
        and parts[0] == "apps"
        and parts[1] == "desktop"
        and parts[2] == "crates"
    ):
        return parts[3]
    return None


def collect_crate_lines(json_paths: list[Path], repo_root: str) -> dict[str, tuple[int, int]]:
    """Return {crate_name: (covered_lines, total_lines)} across llvm-cov JSON reports."""
    totals: dict[str, list[int]] = defaultdict(lambda: [0, 0])
    for json_path in json_paths:
        with json_path.open("r", encoding="utf-8") as fh:
            payload = json.load(fh)
        for entry in payload.get("data", []):
            for file_entry in entry.get("files", []):
                filename = file_entry.get("filename", "")
                crate = classify_crate(filename, repo_root)
                if crate is None:
                    continue
                lines = file_entry.get("summary", {}).get("lines", {})
                totals[crate][0] += int(lines.get("covered", 0))
                totals[crate][1] += int(lines.get("count", 0))
    return {crate: (vals[0], vals[1]) for crate, vals in totals.items()}


def parse_floor_overrides(raw_overrides: list[str]) -> dict[str, float]:
    overrides: dict[str, float] = {}
    for item in raw_overrides:
        if "=" not in item:
            raise ValueError(f"Invalid --floor-override '{item}' (expected CRATE=PCT)")
        crate, pct_str = item.split("=", 1)
        overrides[crate.strip()] = float(pct_str.strip())
    return overrides


def build_report(
    crate_stats: dict[str, tuple[int, int]],
    floors: dict[str, float],
) -> tuple[str, list[str]]:
    """Build Markdown summary table and return (markdown, failure_messages)."""
    ordered_crates = list(floors.keys()) + sorted(
        crate for crate in crate_stats if crate not in floors
    )

    lines = [
        "## Rust Line Coverage Summary",
        "",
        "| Crate | Covered / Total Lines | Line Coverage | Floor | Status |",
        "| --- | ---: | ---: | ---: | :---: |",
    ]

    failures: list[str] = []
    grand_covered = 0
    grand_total = 0

    for crate in ordered_crates:
        floor = floors.get(crate)
        if crate not in crate_stats:
            covered, total = 0, 0
            pct = 0.0
            floor_str = f"{floor:.1f}%" if floor is not None else "—"
            status = "FAIL (missing)"
            failures.append(f"{crate}: missing from coverage report (floor {floor:.1f}%)")
        else:
            covered, total = crate_stats[crate]
            grand_covered += covered
            grand_total += total
            pct = (covered / total * 100.0) if total > 0 else 0.0
            if floor is None:
                floor_str = "—"
                status = "FAIL (ungated)"
                failures.append(
                    f"{crate}: {pct:.2f}% ({covered}/{total}) has no configured floor in "
                    "DEFAULT_LINE_FLOORS; add a baseline-ratcheted floor in "
                    "scripts/coverage_report.py"
                )
            elif pct + 1e-9 < floor:
                floor_str = f"{floor:.1f}%"
                status = "FAIL"
                failures.append(
                    f"{crate}: {pct:.2f}% ({covered}/{total}) is below floor {floor:.1f}%"
                )
            else:
                floor_str = f"{floor:.1f}%"
                status = "PASS"

        lines.append(
            f"| `{crate}` | {covered:,} / {total:,} | {pct:.2f}% | {floor_str} | {status} |"
        )

    grand_pct = (grand_covered / grand_total * 100.0) if grand_total > 0 else 0.0
    overall_status = "PASS" if not failures else "FAIL"
    lines.append(
        f"| **Total** | **{grand_covered:,} / {grand_total:,}** | **{grand_pct:.2f}%** | — | **{overall_status}** |"
    )
    lines.append("")

    if failures:
        lines.append("### Coverage Gate Failures")
        lines.append("")
        for msg in failures:
            lines.append(f"- {msg}")
        lines.append("")

    return "\n".join(lines), failures


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", required=True, help="Repository root directory")
    parser.add_argument(
        "--json",
        dest="json_files",
        action="append",
        required=True,
        help="Path to a cargo-llvm-cov --json --summary-only output file (repeatable)",
    )
    parser.add_argument(
        "--markdown-out",
        required=True,
        help="Output path for the generated Markdown summary",
    )
    parser.add_argument(
        "--enforce",
        action="store_true",
        help="Exit non-zero if any gated crate falls below its line-coverage floor",
    )
    parser.add_argument(
        "--floor-override",
        action="append",
        default=[],
        help="Override a crate floor as CRATE=PCT (for testing or local experiments)",
    )
    args = parser.parse_args(argv)

    floors = dict(DEFAULT_LINE_FLOORS)
    floors.update(parse_floor_overrides(args.floor_override))

    json_paths = [Path(p) for p in args.json_files]
    crate_stats = collect_crate_lines(json_paths, os.path.realpath(args.repo_root))
    markdown, failures = build_report(crate_stats, floors)

    out_path = Path(args.markdown_out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(markdown + "\n", encoding="utf-8")

    print(markdown)

    if args.enforce and failures:
        print("ERROR: Line coverage gate failed:", file=sys.stderr)
        for msg in failures:
            print(f"  - {msg}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
