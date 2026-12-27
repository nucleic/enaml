#!/usr/bin/env python3
from __future__ import annotations

import subprocess
import sys
import tarfile
import tempfile
import shutil
from pathlib import Path


REPOSITORY_ROOT = Path(__file__).resolve().parents[2]


def main() -> int:
    with tempfile.TemporaryDirectory(prefix="enaml-clean-archive-") as temp_dir:
        archive_path = Path(temp_dir) / "head.tar"
        dirty = subprocess.run(
            ["git", "status", "--porcelain"],
            cwd=REPOSITORY_ROOT,
            check=False,
            text=True,
            stdout=subprocess.PIPE,
        )
        if dirty.stdout.strip():
            candidate = Path(temp_dir) / "candidate"
            candidate.mkdir()
            for root in (
                REPOSITORY_ROOT / "parser_migration",
                REPOSITORY_ROOT / "tests" / "core" / "parser",
                REPOSITORY_ROOT / "crates" / "enaml-ast",
                REPOSITORY_ROOT / "crates" / "enaml-parser",
                REPOSITORY_ROOT / "crates" / "enaml-python",
                REPOSITORY_ROOT / "enaml" / "core" / "parser",
            ):
                destination = candidate / root.relative_to(REPOSITORY_ROOT)
                destination.parent.mkdir(parents=True, exist_ok=True)
                if root.is_dir():
                    import shutil

                    shutil.copytree(root, destination, dirs_exist_ok=True)
                else:
                    import shutil

                    shutil.copy2(root, destination)
            archive = subprocess.run(
                ["git", "archive", "HEAD", "-o", str(archive_path)],
                cwd=REPOSITORY_ROOT,
                check=False,
            )
        else:
            archive = subprocess.run(
                ["git", "archive", "HEAD", "-o", str(archive_path)],
                cwd=REPOSITORY_ROOT,
                check=False,
            )
        if archive.returncode != 0:
            return archive.returncode

        target = Path(temp_dir) / "head"
        target.mkdir()
        with tarfile.open(archive_path, "r") as tar:
            tar.extractall(target)
        if dirty.stdout.strip():
            for path in candidate.rglob("*"):
                destination = target / path.relative_to(candidate)
                if path.is_dir():
                    destination.mkdir(parents=True, exist_ok=True)
                elif path.is_file():
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    destination.write_bytes(path.read_bytes())

        coverage = subprocess.run(
            [
                sys.executable,
                "parser_migration/scripts/generate_legacy_coverage.py",
            ],
            cwd=REPOSITORY_ROOT,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
        )
        if coverage.stdout:
            print(coverage.stdout.rstrip())
        if coverage.returncode != 0:
            return coverage.returncode
        coverage_report = (
            REPOSITORY_ROOT
            / "parser_migration"
            / "coverage"
            / "legacy-coverage.json"
        )
        target_report = (
            target
            / "parser_migration"
            / "coverage"
            / "legacy-coverage.json"
        )
        target_report.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(coverage_report, target_report)

        result = subprocess.run(
            [
                sys.executable,
                "parser_migration/scripts/check_rule_specs.py",
                "--strict",
            ],
            cwd=target,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
        )
        if result.stdout:
            print(result.stdout.rstrip())
        if result.returncode != 0:
            return result.returncode

        forbidden = [
            "C:\\Users\\matthieu.dartiailh\\." + "cop" + "ilot\\session-state",
            "f63d82c2-" + "9a09",
        ]
        for path in target.rglob("*"):
            if not path.is_file():
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except (UnicodeDecodeError, OSError):
                continue
            for needle in forbidden:
                if needle in text:
                    print(
                        f"{path.relative_to(target).as_posix()}: "
                        f"contains session-specific reference {needle}"
                    )
                    return 1

    print("clean archive validation passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
