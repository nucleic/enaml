#!/usr/bin/env python3
from __future__ import annotations

import argparse
import ast
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import tokenize
import tomllib
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path

from pegen.tokenizer import Tokenizer

from enaml.core.enaml_compiler import EnamlCompiler
from enaml.core.parser import parse_bytes
from enaml.core.parser.enaml_parser import EnamlParser

from peg_rules import (
    REPOSITORY_ROOT,
    RULES_PATH,
    load_yaml,
    parse_grammar,
    rule_filename,
    spec_for_rule,
)


@dataclass
class RuleTrace:
    attempted: bool = False
    completed: bool = False
    diagnostic: bool = False
    raised_diagnostic: bool = False
    diagnostic_message: str | None = None
    diagnostic_rule: str | None = None


@dataclass(frozen=True)
class RustValidation:
    errors: tuple[str, ...]
    dump: str
    diagnostics: tuple[str, ...]


class TracingEnamlParser(EnamlParser):
    def __init__(
        self,
        tokenizer: Tokenizer,
        *,
        rule_name: str,
        filename: str = "<unknown>",
        py_version: tuple[int, int] | None = None,
    ) -> None:
        object.__setattr__(self, "_trace_rule_name", rule_name)
        object.__setattr__(self, "_rule_trace", RuleTrace())
        super().__init__(
            tokenizer,
            verbose=False,
            filename=filename,
            py_version=py_version,
        )

    def __getattribute__(self, name: str):
        rule_name = object.__getattribute__(self, "_trace_rule_name")
        if name != rule_name:
            return super().__getattribute__(name)

        method = super().__getattribute__(name)

        def traced(*args, **kwargs):
            trace = object.__getattribute__(self, "_rule_trace")
            trace.attempted = True
            try:
                result = method(*args, **kwargs)
            except SyntaxError as exc:
                diagnostic_rule = getattr(
                    exc, "_enaml_trace_diagnostic_rule", None
                )
                if diagnostic_rule is None:
                    traceback = exc.__traceback__
                    while traceback is not None:
                        frame_name = traceback.tb_frame.f_code.co_name
                        if frame_name in EnamlParser.__dict__:
                            diagnostic_rule = frame_name
                        traceback = traceback.tb_next
                    if diagnostic_rule is None:
                        diagnostic_rule = rule_name
                    setattr(
                        exc, "_enaml_trace_diagnostic_rule", diagnostic_rule
                    )
                trace.diagnostic_rule = diagnostic_rule
                if diagnostic_rule == rule_name:
                    trace.diagnostic = True
                    trace.raised_diagnostic = True
                    trace.diagnostic_message = str(exc)
                raise
            if result is not None:
                trace.completed = True
            return result

        return traced


def utf8_token_stream(readline):
    lines = {}

    def cached_readline():
        line = readline()
        if line:
            lines[len(lines) + 1] = line
        return line

    def utf8_column(line_number: int, column: int) -> int:
        line = lines.get(line_number, "")
        return len(line[:column].encode("utf-8"))

    for token in tokenize.generate_tokens(cached_readline):
        start_line, start_column = token.start
        end_line, end_column = token.end
        yield tokenize.TokenInfo(
            token.type,
            token.string,
            (start_line, utf8_column(start_line, start_column)),
            (end_line, utf8_column(end_line, end_column)),
            token.line,
        )


def trace_source(
    rule_name: str,
    source: bytes,
    filename: str,
    py_version: tuple[int, int] | None = None,
) -> RuleTrace:
    encoding, _ = tokenize.detect_encoding(io.BytesIO(source).readline)
    text = source.decode(encoding).replace("\r\n", "\n")
    tokenizer = Tokenizer(
        utf8_token_stream(io.StringIO(text).readline),
        verbose=False,
        path=filename if os.path.isfile(filename) else "",
    )
    parser = TracingEnamlParser(
        tokenizer,
        rule_name=rule_name,
        filename=filename,
        py_version=py_version,
    )
    try:
        parser.parse("start")
    except SyntaxError:
        pass
    trace = parser._rule_trace
    if not trace.attempted and rule_name in {
        "fstring_replacement_field",
        "tstring_replacement_field",
    }:
        brace_start = text.find("{")
        brace_end = text.rfind("}")
        if brace_start >= 0 and brace_end > brace_start:
            helper_text = text[brace_start : brace_end + 1]
            helper_tokenizer = Tokenizer(
                utf8_token_stream(io.StringIO(helper_text).readline),
                verbose=False,
                path=filename if os.path.isfile(filename) else "",
            )
            helper_parser = TracingEnamlParser(
                helper_tokenizer,
                rule_name=rule_name,
                filename=filename,
                py_version=py_version,
            )
            helper_parser.call_invalid_rules = True
            helper_trace = helper_parser._rule_trace
            try:
                helper_result = getattr(helper_parser, rule_name)()
            except SyntaxError as exc:
                if helper_trace.attempted:
                    diagnostic_rule = getattr(
                        exc, "_enaml_trace_diagnostic_rule", None
                    )
                    if diagnostic_rule is None:
                        traceback = exc.__traceback__
                        while traceback is not None:
                            frame_name = traceback.tb_frame.f_code.co_name
                            if frame_name in EnamlParser.__dict__:
                                diagnostic_rule = frame_name
                            traceback = traceback.tb_next
                        if diagnostic_rule is None:
                            diagnostic_rule = rule_name
                        setattr(
                            exc,
                            "_enaml_trace_diagnostic_rule",
                            diagnostic_rule,
                        )
                    helper_trace.diagnostic_rule = diagnostic_rule
                    if diagnostic_rule == rule_name:
                        helper_trace.diagnostic = True
                        helper_trace.raised_diagnostic = True
                        helper_trace.diagnostic_message = str(exc)
            except AttributeError as exc:
                helper_trace.diagnostic_message = str(exc)
            except Exception as exc:
                helper_trace.diagnostic_message = str(exc)
            else:
                if helper_result is not None:
                    helper_trace.completed = True
            return helper_trace
    return parser._rule_trace


LEGACY_COVERAGE_PATH = Path(
    REPOSITORY_ROOT
    / "parser_migration"
    / "coverage"
    / "legacy-coverage.json"
)


LEGACY_COVERAGE_INPUTS = (
    "enaml/core/parser/base_enaml_parser.py",
    "enaml/core/parser/base_python_parser.py",
    "enaml/core/parser/enaml_parser.py",
    "tests/core/parser/test_valid_files.py",
    "tests/core/parser/test_invalid_files.py",
    "tests/core/parser/conftest.py",
    "tests/core/parser/valid",
    "tests/core/parser/invalid",
)


def legacy_coverage_input_hashes() -> dict[str, str]:
    hashes = {}
    for relative in LEGACY_COVERAGE_INPUTS:
        path = REPOSITORY_ROOT / relative
        digest = hashlib.sha256()
        paths = [path] if path.is_file() else sorted(
            item for item in path.rglob("*") if item.is_file()
        )
        for item in paths:
            digest.update(
                item.relative_to(REPOSITORY_ROOT).as_posix().encode("utf-8")
            )
            digest.update(item.read_bytes())
        hashes[relative] = digest.hexdigest()
    return hashes


def load_legacy_coverage() -> dict | None:
    if not LEGACY_COVERAGE_PATH.is_file():
        return None
    try:
        coverage = json.loads(
            LEGACY_COVERAGE_PATH.read_text(encoding="utf-8")
        )
    except (json.JSONDecodeError, OSError):
        return None
    migration = coverage.get("migration")
    if not isinstance(migration, dict):
        return None
    if migration.get("inputs_sha256") != legacy_coverage_input_hashes():
        return None
    return coverage


def legacy_method_covered(rule_name: str) -> bool:
    coverage = load_legacy_coverage()
    if coverage is None:
        return False
    key = next(
        (
            key
            for key in coverage["files"]
            if key.replace("\\", "/").endswith(
                "/enaml/core/parser/enaml_parser.py"
            )
            or key.replace("\\", "/")
            == "enaml/core/parser/enaml_parser.py"
        ),
        None,
    )
    if key is None:
        return False
    function = coverage["files"][key]["functions"].get(
        f"EnamlParser.{rule_name}"
    )
    if function is None:
        return False
    summary = function["summary"]
    return (
        summary["covered_lines"] > 0
        and summary["missing_lines"] == 0
        and summary["missing_branches"] == 0
    )


def legacy_method_executed(rule_name: str) -> bool:
    coverage = load_legacy_coverage()
    if coverage is None:
        return False
    key = next(
        (
            key
            for key in coverage["files"]
            if key.replace("\\", "/").endswith(
                "/enaml/core/parser/enaml_parser.py"
            )
            or key.replace("\\", "/")
            == "enaml/core/parser/enaml_parser.py"
        ),
        None,
    )
    if key is None:
        return False
    function = coverage["files"][key]["functions"].get(
        f"EnamlParser.{rule_name}"
    )
    if function is None:
        return False
    return function["summary"]["covered_lines"] > 0


def source_for_invalid_fixture(path: Path) -> bytes:
    text = path.read_text(encoding="utf-8")
    marker = "# --- source ---"
    if marker in text:
        source = text.split(marker, 1)[1].lstrip("\r\n")
        return source.encode("utf-8")
    return text.encode("utf-8")


def fixture_python_version(path: Path) -> tuple[int, int] | None:
    text = path.read_text(encoding="utf-8")
    marker = "# --- source ---"
    if marker not in text:
        return None
    header = "\n".join(
        line[2:] if line.startswith("# ") else line[1:]
        for line in text.split(marker, 1)[0].splitlines()
        if line.startswith("#")
    )
    try:
        document = tomllib.loads(header)
    except tomllib.TOMLDecodeError:
        return None
    value = document.get("parser_version")
    if (
        isinstance(value, list)
        and len(value) == 2
        and all(isinstance(item, int) for item in value)
    ):
        return value[0], value[1]
    value = document.get("maximum_python")
    if (
        isinstance(value, list)
        and len(value) == 2
        and all(isinstance(item, int) for item in value)
    ):
        return value[0], value[1]
    return None


def valid_fixture_paths() -> list[Path]:
    root = REPOSITORY_ROOT / "tests" / "core" / "parser" / "valid"
    paths = list((root / "python").rglob("*.py"))
    paths.extend((root / "enaml").rglob("*.enaml"))
    return sorted(
        paths,
        key=lambda path: (len(path.read_bytes()), path.relative_to(REPOSITORY_ROOT).as_posix()),
    )


def invalid_fixture_paths() -> list[Path]:
    root = REPOSITORY_ROOT / "tests" / "core" / "parser" / "invalid"
    paths = list((root / "python").rglob("*.py"))
    paths.extend((root / "enaml").rglob("*"))
    return sorted(
        {path for path in paths if path.is_file()},
        key=lambda path: (
            len(path.read_bytes()),
            path.relative_to(REPOSITORY_ROOT).as_posix(),
        ),
    )


def concrete_valid_candidates(rule_name: str) -> list[tuple[Path, RuleTrace]]:
    candidates = []
    for path in valid_fixture_paths():
        trace = trace_source(rule_name, path.read_bytes(), str(path))
        if trace.completed:
            candidates.append((path, trace))
    return candidates


def invalid_candidates(rule_name: str) -> list[tuple[Path, RuleTrace]]:
    candidates = []
    for path in invalid_fixture_paths():
        source = source_for_invalid_fixture(path)
        trace = trace_source(
            rule_name,
            source,
            str(path),
            fixture_python_version(path),
        )
        if trace.raised_diagnostic:
            candidates.append((path, trace))
    return candidates


def run_generator_check() -> list[str]:
    result = subprocess.run(
        [sys.executable, "parser_migration/scripts/generate_rule_specs.py", "--check"],
        cwd=REPOSITORY_ROOT,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    if result.stdout:
        print(result.stdout.rstrip())
    return [] if result.returncode == 0 else [result.stdout.rstrip()]


def rust_parser_validation(
    path: Path,
    py_version: tuple[int, int] | None = None,
) -> RustValidation:
    command = [
        "cargo",
        "run",
        "--quiet",
        "-p",
        "enaml-parser",
        "--bin",
        "validate_rule",
        "--",
        str(path),
    ]
    if py_version is not None:
        command.extend(
            ["--target-version", str(py_version[0]), str(py_version[1])]
        )
    result = subprocess.run(
        command,
        cwd=REPOSITORY_ROOT,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    if result.returncode != 0:
        return RustValidation(
            (f"Rust Rowan validation failed: {result.stdout.strip()}",),
            "",
            (),
        )
    if "TEXT_MATCH false" in result.stdout:
        return RustValidation(
            (f"Rust Rowan parse did not round-trip fixture: {path}",),
            "",
            (),
        )
    marker = "DUMP_BEGIN\n"
    if marker not in result.stdout:
        return RustValidation(
            (
                "Rust Rowan validator returned malformed output: "
                f"{result.stdout.strip()}"
            ),
            "",
            (),
        )
    dump = result.stdout.split(marker, 1)[1].split("DUMP_END", 1)[0]
    diagnostics = tuple(
        line.removeprefix("DIAGNOSTIC_KIND ")
        for line in result.stdout.splitlines()
        if line.startswith("DIAGNOSTIC_KIND ")
    )
    match = re.search(r"(?m)^DIAGNOSTICS (\d+)$", result.stdout)
    if match is None or int(match.group(1)) != len(diagnostics):
        return RustValidation(
            ("Rust Rowan validator returned inconsistent diagnostics",),
            dump,
            diagnostics,
        )
    return RustValidation((), dump, diagnostics)


def rust_rowan_validation(
    path: Path,
    py_version: tuple[int, int] | None = None,
) -> tuple[list[str], str]:
    validation = rust_parser_validation(path, py_version)
    return list(validation.errors), validation.dump


def normalized_rowan_name(name: str) -> str:
    special = {
        "EnamlDef": "ENAMLDEF",
        "EnamlDefBody": "ENAMLDEF_BODY",
    }
    if name in special:
        return special[name]
    name = name.replace("Kw", "KW")
    name = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", name)
    return name.upper()


def rowan_dump_names(dump: str) -> set[str]:
    names = set()
    for line in dump.splitlines():
        match = re.match(r"\s*([A-Za-z][A-Za-z0-9]*)", line)
        if match:
            names.add(normalized_rowan_name(match.group(1)))
    return names


def unwrap_python_ast(node):
    if isinstance(node, ast.AST):
        return node
    if isinstance(node, list):
        if len(node) == 1:
            return unwrap_python_ast(node[0])
        if all(isinstance(item, ast.AST) for item in node):
            return ast.Module(body=node, type_ignores=[])
    body = getattr(node, "body", None)
    if isinstance(body, list):
        if all(isinstance(item, ast.AST) for item in body):
            return ast.Module(body=body, type_ignores=[])
        for item in body:
            if hasattr(item, "ast") and getattr(item, "ast") is not None:
                return unwrap_python_ast(item.ast)
    if hasattr(node, "ast") and getattr(node, "ast") is not None:
        return unwrap_python_ast(node.ast)
    return node


def validate_selected_fixture(path: Path) -> list[str]:
    errors = []
    source = path.read_bytes()
    is_enaml = path.suffix == ".enaml"
    is_invalid = "/invalid/" in path.as_posix().replace("\\", "/")
    py_version = fixture_python_version(path) if is_invalid else None
    legacy_ast = None

    old_legacy = os.environ.get("ENAML_LEGACY_PARSER")
    old_rust = os.environ.get("ENAML_RUST_PARSER")
    try:
        os.environ["ENAML_LEGACY_PARSER"] = "1"
        os.environ["ENAML_RUST_PARSER"] = "0"
        if is_invalid:
            try:
                parse_bytes(
                    source_for_invalid_fixture(path),
                    str(path),
                    py_version,
                )
            except SyntaxError:
                pass
            else:
                errors.append(f"legacy PEG parser did not reject invalid fixture: {path}")
        else:
            try:
                legacy = parse_bytes(source, str(path))
                if is_enaml:
                    EnamlCompiler.compile(legacy, str(path))
                else:
                    legacy_ast = unwrap_python_ast(legacy)
            except SyntaxError as exc:
                errors.append(
                    f"legacy PEG parser rejected valid fixture {path}: {exc}"
                )

        os.environ["ENAML_LEGACY_PARSER"] = "0"
        os.environ["ENAML_RUST_PARSER"] = "1"
        try:
            if is_invalid:
                try:
                    parse_bytes(
                        source_for_invalid_fixture(path),
                        str(path),
                        py_version,
                    )
                except SyntaxError:
                    pass
                else:
                    errors.append(f"Rust parser did not reject invalid fixture: {path}")
            else:
                try:
                    rust = parse_bytes(source, str(path))
                    if is_enaml:
                        EnamlCompiler.compile(rust, str(path))
                    else:
                        rust_ast = unwrap_python_ast(rust)
                        if legacy_ast is not None and ast.dump(
                            legacy_ast, include_attributes=True
                        ) != ast.dump(rust_ast, include_attributes=True):
                            errors.append(
                                "legacy/Rust Python AST mismatch for "
                                f"selected fixture: {path}"
                            )
                except SyntaxError as exc:
                    errors.append(
                        f"Rust parser rejected valid fixture {path}: {exc}"
                    )
        except ImportError as exc:
            errors.append(
                f"Rust-to-Python parser unavailable for selected fixture {path}: {exc}"
            )
    finally:
        if old_legacy is None:
            os.environ.pop("ENAML_LEGACY_PARSER", None)
        else:
            os.environ["ENAML_LEGACY_PARSER"] = old_legacy
        if old_rust is None:
            os.environ.pop("ENAML_RUST_PARSER", None)
        else:
            os.environ["ENAML_RUST_PARSER"] = old_rust

    rust_errors, _dump = rust_rowan_validation(path, py_version)
    errors.extend(rust_errors)
    return errors


@lru_cache(maxsize=None)
def cached_validate_selected_fixture(path: str) -> tuple[str, ...]:
    return tuple(validate_selected_fixture(Path(path)))


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Validate one PEG rule migration specification."
    )
    parser.add_argument("rule", nargs="?", help="PEG rule name")
    parser.add_argument(
        "--all",
        action="store_true",
        help="validate every PEG rule migration specification",
    )
    parser.add_argument(
        "--require-implemented",
        action="store_true",
        help="fail unless every rule is marked implemented",
    )
    args = parser.parse_args()

    if args.all:
        grammar_text, rules = parse_grammar()
        command = [
            sys.executable,
            "parser_migration/scripts/check_rule_specs.py",
            "--strict",
        ]
        if args.require_implemented:
            command.append("--require-implemented")
        result = subprocess.run(
            command,
            cwd=REPOSITORY_ROOT,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
        )
        if result.stdout:
            print(result.stdout.rstrip())
        if result.returncode != 0:
            return result.returncode
        implemented = sum(
            load_yaml(RULES_PATH / rule_filename(rule.name))["migration"][
                "status"
            ]
            == "implemented"
            for rule in rules
        )
        print(
            f"validated structure for {len(rules)} PEG rules; "
            f"deep evidence for {implemented} implemented rules; "
            f"{len(rules) - implemented} rules remain confirmed"
        )
        return 0
    if args.rule is None:
        parser.error("rule is required unless --all is used")

    errors = run_generator_check()
    grammar_text, rules = parse_grammar()
    names = {rule.name for rule in rules}
    rule = next((item for item in rules if item.name == args.rule), None)
    if rule is None:
        print(f"unknown PEG rule: {args.rule}")
        return 1

    path = RULES_PATH / rule_filename(args.rule)
    if not path.exists():
        print(f"missing specification: {path.relative_to(REPOSITORY_ROOT)}")
        return 1
    spec = load_yaml(path)
    expected = spec_for_rule(grammar_text, rule, names)
    for section in ("peg", "evidence", "grammar"):
        actual = dict(spec.get(section, {}))
        wanted = dict(expected.get(section, {}))
        if section == "peg" and isinstance(actual, dict):
            wanted["previous_body_sha256"] = actual.get("previous_body_sha256")
        if actual != wanted:
            errors.append(f"{path.relative_to(REPOSITORY_ROOT)}: generated {section} data is stale")

    migration = spec["migration"]
    if migration["status"] == "needs-rereview":
        old_hash = spec["peg"].get("previous_body_sha256")
        print(
            f"{args.rule}: needs-rereview; previous body hash={old_hash}; "
            f"current body hash={spec['peg']['body_sha256']}"
        )

    valid = concrete_valid_candidates(args.rule)
    invalid = []
    if migration["tests"]["invalid_fixtures"]:
        for fixture in migration["tests"]["invalid_fixtures"]:
            fixture_path = REPOSITORY_ROOT / fixture
            if not fixture_path.is_file():
                continue
            trace = trace_source(
                args.rule,
                source_for_invalid_fixture(fixture_path),
                str(fixture_path),
                fixture_python_version(fixture_path),
            )
            if trace.raised_diagnostic:
                invalid.append((fixture_path, trace))
    else:
        invalid = invalid_candidates(args.rule)
    preferred_valid = []
    for fixture in migration["tests"].get("valid_fixtures", []):
        if fixture == "tests/core/parser/test_valid_files.py":
            continue
        fixture_path = REPOSITORY_ROOT / fixture
        if fixture_path.is_file():
            trace = trace_source(
                args.rule,
                fixture_path.read_bytes(),
                str(fixture_path),
            )
            if trace.completed:
                preferred_valid.append((fixture_path, trace))
    preferred_invalid = []
    for fixture in migration["tests"].get("invalid_fixtures", []):
        fixture_path = REPOSITORY_ROOT / fixture
        if fixture_path.is_file():
            trace = trace_source(
                args.rule,
                source_for_invalid_fixture(fixture_path),
                str(fixture_path),
                fixture_python_version(fixture_path),
            )
            if trace.raised_diagnostic:
                preferred_invalid.append((fixture_path, trace))
    preferred_valid.sort(
        key=lambda item: (
            len(item[0].read_bytes()),
            item[0].relative_to(REPOSITORY_ROOT).as_posix(),
        )
    )
    preferred_invalid.sort(
        key=lambda item: (
            len(item[0].read_bytes()),
            item[0].relative_to(REPOSITORY_ROOT).as_posix(),
        )
    )
    selected_valid = (
        preferred_valid[0][0]
        if preferred_valid
        else (
            valid[0][0]
            if valid
            and migration["tests"].get("valid_evidence", {}).get(
                "mode", "direct"
            )
            == "direct"
            else None
        )
    )
    selected_invalid = (
        preferred_invalid[0][0]
        if preferred_invalid
        else invalid[0][0] if invalid else None
    )
    print(f"{args.rule}: {len(valid)} valid trace candidate(s), "
          f"{len(invalid)} invalid trace candidate(s)")
    if selected_valid:
        print(f"{args.rule}: smallest valid fixture: "
              f"{selected_valid.relative_to(REPOSITORY_ROOT).as_posix()}")
        print("  shared execution harness: "
              "tests/core/parser/test_valid_files.py")
    if selected_invalid:
        print(f"{args.rule}: smallest invalid fixture: "
              f"{selected_invalid.relative_to(REPOSITORY_ROOT).as_posix()}")

    if selected_valid:
        errors.extend(validate_selected_fixture(selected_valid))
    if selected_invalid:
        errors.extend(validate_selected_fixture(selected_invalid))
    selected_paths = []
    for fixture in (
        migration["tests"].get("valid_fixtures", [])
        + migration["tests"].get("invalid_fixtures", [])
    ):
        if fixture == "tests/core/parser/test_valid_files.py":
            continue
        fixture_path = REPOSITORY_ROOT / fixture
        if fixture_path.is_file():
            selected_paths.append(fixture_path)
    rowan_names: set[str] = set()
    for selected_path in selected_paths:
        rust_errors, dump = rust_rowan_validation(selected_path)
        if rust_errors:
            errors.extend(rust_errors)
        if dump:
            rowan_names.update(rowan_dump_names(dump))
    for node in migration["syntax"].get("nodes", []):
        if node not in rowan_names:
            errors.append(
                f"{args.rule}: Rowan node {node} absent from selected fixture union"
            )

    result = subprocess.run(
        [
            sys.executable,
            "parser_migration/scripts/check_rule_specs.py",
            "--strict",
            "--rule",
            args.rule,
        ],
        cwd=REPOSITORY_ROOT,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    if result.stdout:
        print(result.stdout.rstrip())
    if result.returncode != 0:
        errors.append(f"{args.rule}: strict rule checker failed")

    if errors:
        print("\n".join(dict.fromkeys(error for error in errors if error)))
        return 1
    print(f"{args.rule}: validation passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
