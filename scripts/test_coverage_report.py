#!/usr/bin/env python3
"""Unit tests for scripts/coverage_report.py (Python 3 stdlib only)."""

from __future__ import annotations

import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import coverage_report  # noqa: E402


def _write_summary(path: Path, files: list[tuple[str, int, int]]) -> None:
    payload = {
        "data": [
            {
                "files": [
                    {
                        "filename": filename,
                        "summary": {"lines": {"covered": covered, "count": total}},
                    }
                    for filename, covered, total in files
                ]
            }
        ]
    }
    path.write_text(json.dumps(payload), encoding="utf-8")


def _all_eleven_crate_files(repo_root: str) -> list[tuple[str, int, int]]:
    return [
        (f"{repo_root}/native/crates/workstation-domain/src/lib.rs", 90, 100),
        (f"{repo_root}/native/crates/workstation-protocol/src/lib.rs", 95, 100),
        (f"{repo_root}/native/crates/workstation-application/src/lib.rs", 90, 100),
        (f"{repo_root}/native/crates/workstation-infrastructure/src/lib.rs", 90, 100),
        (f"{repo_root}/native/crates/workstation-server/src/lib.rs", 85, 100),
        (f"{repo_root}/native/crates/cmd-guard/src/lib.rs", 85, 100),
        (f"{repo_root}/native/crates/git-cmd/src/lib.rs", 92, 100),
        (f"{repo_root}/native/crates/tree-hash/src/lib.rs", 90, 100),
        (f"{repo_root}/native/crates/log-digest/src/lib.rs", 85, 100),
        (f"{repo_root}/apps/desktop/crates/workstation-desktop-core/src/lib.rs", 90, 100),
        (f"{repo_root}/apps/desktop/crates/workstation-ui-kit/src/lib.rs", 42, 100),
    ]


class CoverageReportTests(unittest.TestCase):
    def test_classify_crate_maps_desktop_ui_kit_and_native_aliases(self) -> None:
        repo_root = "/repo/Workstation"
        self.assertEqual(
            coverage_report.classify_crate(
                f"{repo_root}/apps/desktop/crates/workstation-ui-kit/src/primitives/button.rs",
                repo_root,
            ),
            "workstation-ui-kit",
        )
        self.assertEqual(
            coverage_report.classify_crate(
                f"{repo_root}/apps/desktop/crates/workstation-desktop-core/src/lib.rs",
                repo_root,
            ),
            "workstation-desktop-core",
        )
        self.assertEqual(
            coverage_report.classify_crate(
                f"{repo_root}/native/crates/cmd-guard/src/lib.rs",
                repo_root,
            ),
            "workstation-cmd-guard",
        )
        self.assertEqual(
            coverage_report.classify_crate(
                f"{repo_root}/native/crates/git-cmd/src/lib.rs",
                repo_root,
            ),
            "workstation-git-cmd",
        )
        self.assertEqual(
            coverage_report.classify_crate(
                f"{repo_root}/native/crates/tree-hash/src/lib.rs",
                repo_root,
            ),
            "workstation-tree-hash",
        )
        self.assertEqual(
            coverage_report.classify_crate(
                f"{repo_root}/native/crates/log-digest/src/lib.rs",
                repo_root,
            ),
            "workstation-log-digest",
        )
        self.assertEqual(
            coverage_report.classify_crate(
                f"{repo_root}/native/crates/git-cmd/src/lib.rs",
                repo_root,
            ),
            "workstation-git-cmd",
        )
        self.assertEqual(
            coverage_report.classify_crate(
                f"{repo_root}/native/crates/workstation-infrastructure/src/lib.rs",
                repo_root,
            ),
            "workstation-infrastructure",
        )
        self.assertIsNone(
            coverage_report.classify_crate(
                f"{repo_root}/apps/desktop/src/main.rs",
                repo_root,
            )
        )

    def test_default_line_floors_cover_all_eleven_linux_compatible_crates(self) -> None:
        expected_crates = {
            "workstation-domain",
            "workstation-protocol",
            "workstation-application",
            "workstation-desktop-core",
            "workstation-server",
            "workstation-infrastructure",
            "workstation-tree-hash",
            "workstation-log-digest",
            "workstation-cmd-guard",
            "workstation-git-cmd",
            "workstation-ui-kit",
        }
        self.assertEqual(set(coverage_report.DEFAULT_LINE_FLOORS.keys()), expected_crates)

    def test_enforce_passes_when_all_eleven_crates_meet_floors(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            repo_root = str(tmp_dir.resolve())
            summary_json = tmp_dir / "summary.json"
            markdown_out = tmp_dir / "summary.md"
            _write_summary(summary_json, _all_eleven_crate_files(repo_root))

            out = io.StringIO()
            err = io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                rc = coverage_report.main(
                    [
                        "--repo-root",
                        repo_root,
                        "--json",
                        str(summary_json),
                        "--markdown-out",
                        str(markdown_out),
                        "--enforce",
                    ]
                )

            self.assertEqual(rc, 0)
            self.assertEqual(err.getvalue(), "")
            md = markdown_out.read_text(encoding="utf-8")
            self.assertNotIn("| INFO |", md)
            self.assertNotIn("FAIL", md)
            self.assertIn("`workstation-ui-kit`", md)

    def test_enforce_fails_closed_on_ungated_crate(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            repo_root = str(tmp_dir.resolve())
            summary_json = tmp_dir / "summary.json"
            markdown_out = tmp_dir / "summary.md"
            files = _all_eleven_crate_files(repo_root)
            files.append((f"{repo_root}/native/crates/workstation-new-crate/src/lib.rs", 99, 100))
            _write_summary(summary_json, files)

            out = io.StringIO()
            err = io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                rc = coverage_report.main(
                    [
                        "--repo-root",
                        repo_root,
                        "--json",
                        str(summary_json),
                        "--markdown-out",
                        str(markdown_out),
                        "--enforce",
                    ]
                )

            self.assertEqual(rc, 1)
            md = markdown_out.read_text(encoding="utf-8")
            self.assertIn("FAIL (ungated)", md)
            self.assertNotIn("| INFO |", md)
            self.assertIn("workstation-new-crate", err.getvalue())
            self.assertIn("DEFAULT_LINE_FLOORS", err.getvalue())

            # Without --enforce, report is still written and command exits 0.
            out_no_enforce = io.StringIO()
            err_no_enforce = io.StringIO()
            with redirect_stdout(out_no_enforce), redirect_stderr(err_no_enforce):
                rc_no_enforce = coverage_report.main(
                    [
                        "--repo-root",
                        repo_root,
                        "--json",
                        str(summary_json),
                        "--markdown-out",
                        str(markdown_out),
                    ]
                )
            self.assertEqual(rc_no_enforce, 0)

    def test_enforce_fails_on_missing_crate(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            repo_root = str(tmp_dir.resolve())
            summary_json = tmp_dir / "summary.json"
            markdown_out = tmp_dir / "summary.md"
            files = [
                item
                for item in _all_eleven_crate_files(repo_root)
                if "workstation-ui-kit" not in item[0]
            ]
            _write_summary(summary_json, files)

            out = io.StringIO()
            err = io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                rc = coverage_report.main(
                    [
                        "--repo-root",
                        repo_root,
                        "--json",
                        str(summary_json),
                        "--markdown-out",
                        str(markdown_out),
                        "--enforce",
                    ]
                )

            self.assertEqual(rc, 1)
            md = markdown_out.read_text(encoding="utf-8")
            self.assertIn("FAIL (missing)", md)
            self.assertIn("workstation-ui-kit: missing from coverage report", err.getvalue())

    def test_floor_override_fails_each_newly_gated_crate_above_measured_coverage(self) -> None:
        newly_gated = [
            "workstation-ui-kit",
            "workstation-cmd-guard",
            "workstation-git-cmd",
            "workstation-infrastructure",
            "workstation-tree-hash",
            "workstation-log-digest",
        ]
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            repo_root = str(tmp_dir.resolve())
            summary_json = tmp_dir / "summary.json"
            markdown_out = tmp_dir / "summary.md"
            _write_summary(summary_json, _all_eleven_crate_files(repo_root))

            for crate in newly_gated:
                out = io.StringIO()
                err = io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    rc = coverage_report.main(
                        [
                            "--repo-root",
                            repo_root,
                            "--json",
                            str(summary_json),
                            "--markdown-out",
                            str(markdown_out),
                            "--enforce",
                            "--floor-override",
                            f"{crate}=99.9",
                        ]
                    )
                self.assertEqual(rc, 1, f"expected --floor-override failure for {crate}")
                self.assertIn(f"{crate}:", err.getvalue())
                self.assertIn("below floor 99.9%", err.getvalue())


if __name__ == "__main__":
    unittest.main()
