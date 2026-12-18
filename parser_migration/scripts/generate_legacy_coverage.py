#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

from validate_rule import legacy_coverage_input_hashes


REPOSITORY_ROOT = Path(__file__).resolve().parents[2]
OUTPUT_PATH = REPOSITORY_ROOT / "parser_migration" / "coverage" / "legacy-coverage.json"


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Generate reproducible legacy PEG parser coverage evidence."
    )
    parser.add_argument(
        "--python",
        default=sys.executable,
        help="Python executable to run the parser fixture suites.",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=OUTPUT_PATH,
        help="Coverage JSON output path.",
    )
    args = parser.parse_args()

    output = args.output if args.output.is_absolute() else REPOSITORY_ROOT / args.output
    output.parent.mkdir(parents=True, exist_ok=True)
    data_path = output.with_suffix(".data")

    erase = subprocess.run(
        [args.python, "-m", "coverage", "erase"],
        cwd=REPOSITORY_ROOT,
        check=False,
        text=True,
    )
    if erase.returncode != 0:
        print("failed to erase coverage data", file=sys.stderr)
        return erase.returncode

    env = dict()
    env.update(
        LEGACY_COVERAGE_DATA=str(data_path),
        ENAML_LEGACY_PARSER="1",
        ENAML_RUST_PARSER="0",
    )
    run_env = os.environ.copy()
    run_env.update(env)
    run = subprocess.run(
        [
            args.python,
            "-m",
            "coverage",
            "run",
            "--branch",
            "--data-file",
            str(data_path),
            "-m",
            "pytest",
            "tests/core/parser/test_valid_files.py",
            "tests/core/parser/test_invalid_files.py",
            "--legacy-parser",
            "-q",
        ],
        cwd=REPOSITORY_ROOT,
        env=run_env,
        check=False,
        text=True,
    )
    if run.returncode != 0:
        print("legacy parser fixture coverage run failed", file=sys.stderr)
        return run.returncode

    report = subprocess.run(
        [
            args.python,
            "-m",
            "coverage",
            "json",
            "--data-file",
            str(data_path),
            "-o",
            str(output),
        ],
        cwd=REPOSITORY_ROOT,
        check=False,
        text=True,
    )
    if report.returncode != 0:
        print("failed to write coverage JSON", file=sys.stderr)
        return report.returncode

    try:
        data = json.loads(output.read_text(encoding="utf-8"))
        interpreter = subprocess.run(
            [args.python, "-c", "import sys; print(sys.version)"],
            cwd=REPOSITORY_ROOT,
            text=True,
            stdout=subprocess.PIPE,
            check=True,
        ).stdout.strip()
        files = {}
        for name, value in data.get("files", {}).items():
            normalized = name.replace("\\", "/")
            if normalized in {
                "enaml/core/parser/enaml_parser.py",
                "enaml/core/parser/base_python_parser.py",
                "enaml/core/parser/base_enaml_parser.py",
            }:
                files[name] = {
                    "summary": value.get("summary", {}),
                    "functions": {
                        function_name: {
                            "summary": function.get("summary", {}),
                        }
                        for function_name, function in value.get(
                            "functions", {}
                        ).items()
                    },
                }
        data["files"] = files
        data["migration"] = {
            "python": interpreter,
            "command": "tests/core/parser/test_valid_files.py + test_invalid_files.py",
            "parser": "legacy",
            "inputs_sha256": legacy_coverage_input_hashes(),
        }
        output.write_text(json.dumps(data, sort_keys=True), encoding="utf-8")
    except (OSError, json.JSONDecodeError) as exc:
        print(f"failed to annotate coverage report: {exc}", file=sys.stderr)
        return 1

    data_path.unlink(missing_ok=True)
    print(output.relative_to(REPOSITORY_ROOT).as_posix())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
