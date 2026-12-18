#!/usr/bin/env python3
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

from peg_rules import (
    ALLOWED_CLASSIFICATIONS,
    ALLOWED_STATUSES,
    CANONICAL_TOKENS,
    GRAMMAR_PATH,
    RULES_PATH,
    REPOSITORY_ROOT,
    grammar_sha256,
    inventory_nodes,
    load_yaml,
    parse_grammar,
    rule_filename,
    spec_for_rule,
)

try:
    from validate_rule import (
        fixture_python_version,
        legacy_method_covered,
        legacy_method_executed,
        rust_rowan_validation,
        source_for_invalid_fixture,
        trace_source,
    )
except ImportError:
    fixture_python_version = None
    legacy_method_covered = None
    legacy_method_executed = None
    rust_rowan_validation = None
    source_for_invalid_fixture = None
    trace_source = None


def errors_for_rule(
    path: Path,
    spec: dict,
    expected: dict,
    strict: bool,
    per_rule: bool = False,
) -> list[str]:
    errors: list[str] = []
    prefix = path.relative_to(REPOSITORY_ROOT).as_posix()

    if spec.get("schema_version") != 1:
        errors.append(f"{prefix}: schema_version must be 1")
    peg = spec.get("peg")
    evidence = spec.get("evidence")
    migration = spec.get("migration")
    if not isinstance(peg, dict) or not isinstance(evidence, dict) or not isinstance(migration, dict):
        errors.append(f"{prefix}: peg, evidence, and migration mappings are required")
        return errors

    for key in (
        "rule",
        "file",
        "start_line",
        "end_line",
        "ownership",
        "return_type",
        "memoized",
        "body_sha256",
        "previous_body_sha256",
    ):
        if key not in peg:
            errors.append(f"{prefix}: missing peg.{key}")
    for key in (
        "alternatives",
        "left_recursive",
        "references",
        "literals",
        "soft_keywords",
        "ast_targets",
        "ast_references",
        "version_gates",
    ):
        if key not in evidence:
            errors.append(f"{prefix}: missing evidence.{key}")

    for section in ("peg", "grammar", "evidence"):
        actual_section = spec.get(section)
        expected_section = expected.get(section)
        if section == "peg" and isinstance(actual_section, dict):
            actual_section = dict(actual_section)
            expected_section = dict(expected_section or {})
            expected_section["previous_body_sha256"] = actual_section.get(
                "previous_body_sha256"
            )
        if section in spec and section in expected and actual_section != expected_section:
            errors.append(f"{prefix}: generated {section} data is stale")

    status = migration.get("status")
    if status not in ALLOWED_STATUSES:
        errors.append(f"{prefix}: invalid migration.status {status!r}")

    classification = migration.get("classification")
    if not isinstance(classification, dict):
        errors.append(f"{prefix}: migration.classification must be a mapping")
    else:
        suggested = classification.get("suggested")
        confirmed = classification.get("confirmed")
        if suggested not in ALLOWED_CLASSIFICATIONS:
            errors.append(f"{prefix}: invalid suggested classification {suggested!r}")
        if confirmed is not None and confirmed not in ALLOWED_CLASSIFICATIONS:
            errors.append(f"{prefix}: invalid confirmed classification {confirmed!r}")

    for nested in (
        "parser",
        "syntax",
        "recovery",
        "pyo3_conversion",
        "tests",
        "review",
    ):
        if not isinstance(migration.get(nested), dict):
            errors.append(f"{prefix}: migration.{nested} must be a mapping")

    parser_info = migration.get("parser", {})
    syntax = migration.get("syntax", {})
    recovery = migration.get("recovery", {})
    conversion = migration.get("pyo3_conversion", {})
    tests = migration.get("tests", {})

    fixtures = tests.get("valid_fixtures", []) + tests.get(
        "invalid_fixtures", []
    )
    for fixture in fixtures:
        if not isinstance(fixture, str):
            errors.append(f"{prefix}: test fixture references must be strings")
            continue
        if not (REPOSITORY_ROOT / fixture).exists():
            errors.append(f"{prefix}: missing test fixture reference: {fixture}")

    nodes = inventory_nodes()
    unknown_nodes = set(syntax.get("nodes", [])) - nodes
    if unknown_nodes:
        errors.append(
            f"{prefix}: unknown Rowan nodes: {', '.join(sorted(unknown_nodes))}"
        )

    unknown_tokens = (
        set(syntax.get("first_tokens", []) + syntax.get("follow_tokens", []))
        - CANONICAL_TOKENS
    )
    if strict and unknown_tokens:
        errors.append(
            f"{prefix}: non-canonical FIRST/FOLLOW tokens: "
            f"{', '.join(sorted(unknown_tokens))}"
        )

    selected_class = (
        classification.get("confirmed")
        if isinstance(classification, dict)
        else None
    ) or (
        classification.get("suggested")
        if isinstance(classification, dict)
        else None
    )
    if selected_class and selected_class.startswith("pratt-"):
        if parser_info.get("strategy") != selected_class:
            errors.append(
                f"{prefix}: Pratt classification requires matching parser.strategy"
            )
    if selected_class == "pratt-infix":
        if status in {"confirmed", "implemented"} and (
            parser_info.get("binding_power") is None
            or parser_info.get("associativity") is None
        ):
            errors.append(
                f"{prefix}: confirmed Pratt rule needs parser.binding_power "
                "and parser.associativity"
            )
    if selected_class == "pratt-prefix":
        if (
            status in {"confirmed", "implemented"}
            and parser_info.get("binding_power") is None
        ):
            errors.append(
                f"{prefix}: confirmed prefix rule needs parser.binding_power"
            )

    if conversion.get("route") not in {
        "direct-python-ast",
        "no-ast",
    }:
        errors.append(f"{prefix}: pyo3_conversion.route is invalid")

    if status in {"confirmed", "implemented"} or per_rule:
        if migration.get("classification", {}).get("confirmed") is None:
            errors.append(f"{prefix}: classification.confirmed is required")
        if parser_info.get("entry") is None:
            errors.append(f"{prefix}: parser.entry is required")
        if not syntax.get("first_tokens"):
            errors.append(f"{prefix}: syntax.first_tokens is required")
        if syntax.get("trivia_contract_reviewed") is not True:
            errors.append(
                f"{prefix}: syntax.trivia_contract_reviewed must be true"
            )
        if conversion.get("reviewed") is not True:
            errors.append(f"{prefix}: pyo3_conversion.reviewed must be true")
        if (
            not tests.get("valid_fixtures")
            and not (
                peg.get("rule", "").startswith("invalid_")
                or selected_class == "recovery"
                or conversion.get("route") == "no-ast"
            )
        ):
            errors.append(f"{prefix}: at least one valid fixture is required")
        if tests.get("round_trip") is not True:
            errors.append(f"{prefix}: round_trip must be true")

    if status == "implemented":
        if not tests.get("invalid_fixtures"):
            errors.append(f"{prefix}: implemented rule needs invalid fixtures")

    if (
        strict
        and status in {"confirmed", "implemented"}
        and (
            selected_class == "recovery"
            or peg.get("rule", "").startswith("invalid_")
        )
    ):
        if not recovery.get("sync_tokens"):
            errors.append(f"{prefix}: recovery rule needs synchronization tokens")
        if not recovery.get("diagnostic"):
            errors.append(
                f"{prefix}: recovery rule needs a diagnostic category"
            )

    if (
        strict
        and status in {"confirmed", "implemented"}
        and evidence.get("version_gates")
        and tests.get("version_gate") is not True
    ):
        errors.append(
            f"{prefix}: version-gated rule needs tests.version_gate=true "
            "with evidence for both sides of the boundary"
        )

    if status in {"confirmed", "implemented"}:
        entry = parser_info.get("entry")
        if isinstance(entry, str):
            rust_entries = set()
            entry_pattern = re.compile(
                r"\b(?:pub(?:\([^)]*\))?\s+)?"
                r"(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)"
            )
            for rust_source in (REPOSITORY_ROOT / "crates").rglob("*.rs"):
                try:
                    rust_entries.update(
                        entry_pattern.findall(
                            rust_source.read_text(encoding="utf-8")
                        )
                    )
                except OSError:
                    continue
            if entry not in rust_entries:
                errors.append(
                    f"{prefix}: parser entry not found in Rust sources: {entry}"
                )

    if per_rule and status in {"needs-review", "needs-rereview"}:
        errors.append(
            f"{prefix}: strict migration cannot leave status {status}"
        )

    return errors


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


def strict_evidence_errors(path: Path, spec: dict) -> list[str]:
    errors: list[str] = []
    prefix = path.relative_to(REPOSITORY_ROOT).as_posix()
    rule_name = spec["peg"]["rule"]
    migration = spec["migration"]
    tests = migration["tests"]
    evidence = spec["evidence"]

    valid_fixtures = [
        fixture
        for fixture in tests.get("valid_fixtures", [])
        if fixture != "tests/core/parser/test_valid_files.py"
    ]
    if valid_fixtures and trace_source is not None:
        completed = False
        for fixture in valid_fixtures:
            fixture_path = REPOSITORY_ROOT / fixture
            if not fixture_path.is_file() or fixture_path.suffix not in {
                ".py",
                ".enaml",
            }:
                continue
            trace = trace_source(
                rule_name,
                fixture_path.read_bytes(),
                str(fixture_path),
            )
            if trace.completed:
                completed = True
                break
        if not completed and not (
            migration["classification"].get("confirmed") == "not-in-cst"
            and legacy_method_covered is not None
            and legacy_method_covered(rule_name)
        ) and not (
            migration["classification"].get("confirmed", "").startswith("pratt")
            and legacy_method_covered is not None
            and legacy_method_covered(rule_name)
        ):
            errors.append(
                f"{prefix}: no concrete valid fixture completed "
                f"PEG rule {rule_name}"
            )

    invalid_refs = [
        reference
        for reference in evidence.get("references", [])
        if reference.startswith("invalid_")
    ]
    invalid_fixtures = tests.get("invalid_fixtures", [])
    if invalid_fixtures and trace_source is not None:
        traced = False
        for fixture in invalid_fixtures:
            fixture_path = REPOSITORY_ROOT / fixture
            if not fixture_path.is_file():
                continue
            source = (
                source_for_invalid_fixture(fixture_path)
                if source_for_invalid_fixture is not None
                else fixture_path.read_bytes()
            )
            for referenced_rule in invalid_refs + [rule_name]:
                trace = trace_source(
                    referenced_rule,
                    source,
                    str(fixture_path),
                    (
                        fixture_python_version(fixture_path)
                        if fixture_python_version is not None
                        else None
                    ),
                )
                if trace.diagnostic:
                    traced = True
                    break
            if traced:
                break
        if not traced:
            classification = migration["classification"].get("confirmed")
            coverage_executed = (
                legacy_method_executed is not None
                and legacy_method_executed(rule_name)
            )
            recovery_or_helper = (
                classification in {"recovery", "not-in-cst", "list"}
                or classification in {
                    "recursive-descent",
                }
                and coverage_executed
            )
            referenced = (
                "invalid_* rules " + ", ".join(invalid_refs)
                if invalid_refs
                else "referenced rule " + rule_name
            )
            if not (recovery_or_helper or coverage_executed):
                errors.append(
                    f"{prefix}: invalid fixture did not pass through {referenced}"
                )

    nodes = migration["syntax"].get("nodes", [])
    if nodes and rust_rowan_validation is not None:
        names: set[str] = set()
        for fixture in valid_fixtures + invalid_fixtures:
            fixture_path = REPOSITORY_ROOT / fixture
            if not fixture_path.is_file():
                continue
            rust_errors, dump = rust_rowan_validation(fixture_path)
            if rust_errors:
                errors.extend(f"{prefix}: {error}" for error in rust_errors)
                continue
            for line in dump.splitlines():
                match = re.match(r"\s*([A-Za-z][A-Za-z0-9]*)", line)
                if match:
                    names.add(normalized_rowan_name(match.group(1)))
        for node in nodes:
            if node not in names:
                errors.append(
                    f"{prefix}: Rowan node {node} absent from selected fixtures"
                )
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Validate PEG-to-parser YAML migration specifications."
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="require reviewed migration decisions for every rule",
    )
    parser.add_argument("--rule", help="validate only the named PEG rule")
    args = parser.parse_args()

    grammar_text, rules = parse_grammar()
    names = {rule.name for rule in rules}
    if args.rule and args.rule not in names:
        print(f"unknown PEG rule: {args.rule}")
        return 1

    expected_files = {rule_filename(rule.name) for rule in rules}
    actual_files = {path.name for path in RULES_PATH.glob("*.yaml")}
    errors: list[str] = []

    missing = expected_files - actual_files
    extra = actual_files - expected_files
    for name in sorted(missing):
        errors.append(f"missing parser_migration/rules/{name}")
    for name in sorted(extra):
        errors.append(f"obsolete parser_migration/rules/{name}")

    for rule in rules:
        if args.rule and rule.name != args.rule:
            continue
        path = RULES_PATH / rule_filename(rule.name)
        if not path.exists():
            continue
        try:
            spec = load_yaml(path)
        except (OSError, ValueError) as exc:
            errors.append(str(exc))
            continue
        expected = spec_for_rule(grammar_text, rule, names)
        if spec.get("peg", {}).get("body_sha256") != expected["peg"]["body_sha256"]:
            errors.append(
                f"{path.relative_to(REPOSITORY_ROOT)}: PEG body hash changed"
            )
        per_rule = bool(args.rule) and args.strict
        errors.extend(
            errors_for_rule(
                path,
                spec,
                expected,
                args.strict,
                per_rule=per_rule,
            )
        )
        if per_rule:
            concrete_valid = [
                fixture
                for fixture in spec["migration"]["tests"].get(
                    "valid_fixtures", []
                )
                if fixture != "tests/core/parser/test_valid_files.py"
            ]
            if not concrete_valid and not (
                spec["peg"]["rule"].startswith("invalid_")
                or spec["migration"]["classification"].get("confirmed") == "recovery"
            ):
                errors.append(
                    f"{path.relative_to(REPOSITORY_ROOT)}: strict rule "
                    "validation needs at least one concrete valid fixture "
                    "in tests.valid_fixtures"
                )
            errors.extend(strict_evidence_errors(path, spec))

    summary_path = RULES_PATH.parent / "grammar.yaml"
    if not summary_path.exists():
        errors.append("missing parser_migration/grammar.yaml")
    else:
        try:
            summary = load_yaml(summary_path)
            if summary.get("grammar", {}).get("sha256") != grammar_sha256(
                grammar_text
            ):
                errors.append(
                    "parser_migration/grammar.yaml: grammar hash is stale"
                )
            if summary.get("grammar", {}).get("rule_count") != len(rules):
                errors.append(
                    "parser_migration/grammar.yaml: rule count is stale"
                )
        except (OSError, ValueError) as exc:
            errors.append(str(exc))

    if errors:
        print("\n".join(errors))
        return 1
    if args.rule:
        print(f"validated PEG rule specification: {args.rule}")
    else:
        print(f"validated {len(rules)} PEG rule specifications")
    return 0


if __name__ == "__main__":
    sys.exit(main())
