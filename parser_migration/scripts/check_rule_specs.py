#!/usr/bin/env python3
from __future__ import annotations

import argparse
import re
import sys
from functools import lru_cache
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

from validate_rule import (
    cached_validate_selected_fixture,
    fixture_python_version,
    legacy_method_covered,
    rust_parser_validation,
    rust_rowan_validation,
    source_for_invalid_fixture,
    trace_source,
)

RUST_DIAGNOSTIC_KINDS = {
    "Lexer",
    "MissingToken",
    "UnexpectedToken",
    "Unterminated",
    "TargetVersion",
}


@lru_cache(maxsize=1)
def grammar_rule_names() -> set[str]:
    _grammar_text, rules = parse_grammar()
    return {rule.name for rule in rules}


@lru_cache(maxsize=1)
def grammar_references() -> dict[str, set[str]]:
    grammar_text, rules = parse_grammar()
    names = {rule.name for rule in rules}
    return {
        rule.name: set(
            spec_for_rule(grammar_text, rule, names)["evidence"]["references"]
        )
        for rule in rules
    }


@lru_cache(maxsize=1)
def grammar_syntax_version_gates() -> dict[str, set[str]]:
    _grammar_text, rules = parse_grammar()
    names = {rule.name for rule in rules}
    refs = {
        rule.name: set(
            spec_for_rule(_grammar_text, rule, names)["evidence"]["references"]
        )
        for rule in rules
    }
    bodies = {rule.name: rule.body for rule in rules}
    gates: dict[str, set[str]] = {}
    pattern = re.compile(r"\(\s*3\s*,\s*(\d+)\s*\)")
    for rule in rules:
        selected = set()
        check_version_pattern = re.compile(
            r"check_version\s*\(\s*\(\s*3\s*,\s*(\d+)\s*\)"
        )
        selected.update(
            f"3.{match}" for match in check_version_pattern.findall(rule.body)
        )
        selected = {
            gate
            for gate in selected
            if tuple(int(part) for part in gate.split("."))[1] >= 11
        }
        if rule.name.startswith("invalid_"):
            selected.update(
                f"3.{match}"
                for match in pattern.findall(rule.body)
                if "py_version" in rule.body
            )
        for reference in refs[rule.name]:
            if not reference.startswith("invalid_"):
                continue
            for match in pattern.findall(bodies[reference]):
                gate = f"3.{match}"
                if (
                    "py_version" in bodies[reference]
                    and gate in {
                        f"3.{version}"
                        for version in pattern.findall(rule.body)
                    }
                ):
                    selected.add(gate)
        gates[rule.name] = selected
    return gates


def reference_closure(rule_name: str) -> set[str]:
    references = grammar_references()
    closure = set()
    pending = list(references.get(rule_name, ()))
    while pending:
        reference = pending.pop()
        if reference in closure:
            continue
        closure.add(reference)
        pending.extend(references.get(reference, ()))
    return closure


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
    for field in ("valid_fixtures", "invalid_fixtures"):
        if not isinstance(tests.get(field, []), list):
            errors.append(f"{prefix}: tests.{field} must be a list")
    for field in ("first_tokens", "follow_tokens", "nodes"):
        if not isinstance(syntax.get(field, []), list):
            errors.append(f"{prefix}: syntax.{field} must be a list")

    valid_fixture_refs = tests.get("valid_fixtures", [])
    if not isinstance(valid_fixture_refs, list):
        valid_fixture_refs = []
    invalid_fixture_refs = tests.get("invalid_fixtures", [])
    if not isinstance(invalid_fixture_refs, list):
        invalid_fixture_refs = []
    fixtures = valid_fixture_refs + invalid_fixture_refs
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
        supported_gates = [
            gate
            for gate in evidence["version_gates"]
            if isinstance(gate, str)
            and gate.startswith("3.")
            and int(gate.split(".", 1)[1]) >= 11
        ]
        if supported_gates and tests.get("version_gate") is not True:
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
    parser_entry = migration["parser"].get("entry")
    evidence = spec["evidence"]

    for kind in ("valid_evidence", "invalid_evidence"):
        if kind not in tests:
            errors.append(f"{prefix}: implemented rule requires tests.{kind}")
            continue
        evidence_spec = tests[kind]
        if not isinstance(evidence_spec, dict):
            errors.append(f"{prefix}: tests.{kind} must be a mapping")
            continue
        if "mode" not in evidence_spec:
            errors.append(f"{prefix}: tests.{kind}.mode is required")
            continue
        mode = evidence_spec["mode"]
        if not isinstance(mode, str):
            errors.append(f"{prefix}: tests.{kind}.mode must be a string")
            continue
        allowed_modes = (
            {"direct", "owner", "rust-owner", "legacy-coverage"}
            if kind == "valid_evidence"
            else {"direct", "owner", "rust-owner"}
        )
        if mode not in allowed_modes:
            errors.append(
                f"{prefix}: tests.{kind}.mode must be one of "
                f"{', '.join(sorted(allowed_modes))}"
            )
            continue
        common_fields = {"mode"}
        allowed_fields = common_fields
        if mode == "direct":
            allowed_fields |= {"fixtures"}
        elif mode == "owner":
            allowed_fields |= {
                "enclosing_rule",
                "owner_rule",
                "fixtures",
            }
        elif mode == "rust-owner":
            allowed_fields |= {
                "rust_owner",
                "owner_rule",
                "fixtures",
                "diagnostics",
            }
        elif mode == "legacy-coverage":
            allowed_fields |= {"rule"}
        unknown_fields = set(evidence_spec) - allowed_fields
        if unknown_fields:
            errors.append(
                f"{prefix}: tests.{kind} has unknown fields: "
                f"{', '.join(sorted(unknown_fields))}"
            )
        if mode == "owner":
            for required in ("owner_rule", "fixtures"):
                if not evidence_spec.get(required):
                    errors.append(
                        f"{prefix}: owner {kind} requires {required}"
                    )
            owner_rule = evidence_spec.get("owner_rule")
            if owner_rule is not None and not isinstance(owner_rule, str):
                errors.append(
                    f"{prefix}: owner {kind} owner_rule must be a string"
                )
            if (
                owner_rule
                and owner_rule not in grammar_rule_names()
            ):
                errors.append(
                    f"{prefix}: unknown owner rule {owner_rule}"
                )
            enclosing_rule = evidence_spec.get("enclosing_rule", rule_name)
            if not isinstance(enclosing_rule, str):
                errors.append(
                    f"{prefix}: owner {kind} enclosing_rule must be a string"
                )
                enclosing_rule = ""
            if (
                isinstance(enclosing_rule, str)
                and enclosing_rule not in grammar_rule_names()
            ):
                errors.append(
                    f"{prefix}: unknown enclosing rule {enclosing_rule}"
                )
            elif (
                isinstance(owner_rule, str)
                and enclosing_rule != owner_rule
                and owner_rule not in reference_closure(enclosing_rule)
            ):
                errors.append(
                    f"{prefix}: owner rule {owner_rule} is not reachable from "
                    f"enclosing rule {enclosing_rule}"
                )
            elif (
                isinstance(enclosing_rule, str)
                and enclosing_rule != rule_name
                and rule_name not in reference_closure(enclosing_rule)
            ):
                errors.append(
                    f"{prefix}: enclosing rule {enclosing_rule} does not "
                    f"contain {rule_name}"
                )
        elif mode == "rust-owner":
            for required in ("rust_owner", "owner_rule", "fixtures"):
                if not evidence_spec.get(required):
                    errors.append(
                        f"{prefix}: rust-owner {kind} requires {required}"
                    )
            rust_owner = evidence_spec.get("rust_owner")
            if not isinstance(rust_owner, str):
                errors.append(
                    f"{prefix}: rust-owner {kind} rust_owner must be a string"
                )
            if rust_owner != parser_entry:
                errors.append(
                    f"{prefix}: rust-owner must match parser.entry "
                    f"{parser_entry}"
                )
            if kind == "invalid_evidence" and not evidence_spec.get(
                "diagnostics"
            ):
                errors.append(
                    f"{prefix}: rust-owner invalid evidence requires "
                    "diagnostics"
                )
            diagnostics = evidence_spec.get("diagnostics")
            if kind == "invalid_evidence" and not isinstance(
                diagnostics, list
            ):
                errors.append(
                    f"{prefix}: rust-owner invalid diagnostics must be a list"
                )
            elif kind == "invalid_evidence":
                if not all(isinstance(item, str) for item in diagnostics):
                    errors.append(
                        f"{prefix}: rust-owner invalid diagnostics must "
                        "contain strings"
                    )
                    diagnostics = []
                unknown_diagnostics = set(diagnostics) - RUST_DIAGNOSTIC_KINDS
                if unknown_diagnostics:
                    errors.append(
                        f"{prefix}: unknown Rust diagnostic kinds: "
                        f"{', '.join(sorted(map(str, unknown_diagnostics)))}"
                    )
            owner_rule = evidence_spec.get("owner_rule")
            if owner_rule is not None and not isinstance(owner_rule, str):
                errors.append(
                    f"{prefix}: rust-owner {kind} owner_rule must be a string"
                )
            if (
                kind == "invalid_evidence"
                and isinstance(owner_rule, str)
                and owner_rule not in grammar_rule_names()
            ):
                errors.append(
                    f"{prefix}: unknown Rust evidence owner rule {owner_rule}"
                )
            if (
                kind == "invalid_evidence"
                and isinstance(owner_rule, str)
                and rule_name != owner_rule
                and rule_name not in reference_closure(owner_rule)
            ):
                errors.append(
                    f"{prefix}: Rust evidence owner {owner_rule} does not "
                    f"enclose {rule_name}"
                )
            if (
                kind == "valid_evidence"
                and owner_rule != rule_name
            ):
                errors.append(
                    f"{prefix}: rust-owner valid evidence must observe "
                    f"{rule_name} directly"
                )
        elif mode == "legacy-coverage":
            coverage_rule = evidence_spec.get("rule")
            if not isinstance(coverage_rule, str) or not coverage_rule:
                errors.append(
                    f"{prefix}: legacy-coverage {kind} requires string rule"
                )
        fixtures = evidence_spec.get(
            "fixtures",
            tests.get(
                "valid_fixtures"
                if kind == "valid_evidence"
                else "invalid_fixtures",
                [],
            ),
        )
        if not isinstance(fixtures, list):
            errors.append(f"{prefix}: tests.{kind} fixtures must be a list")
            continue
        selected = set(
            tests.get(
                "valid_fixtures"
                if kind == "valid_evidence"
                else "invalid_fixtures",
                [],
            )
        )
        for fixture in fixtures:
            if not isinstance(fixture, str):
                errors.append(
                    f"{prefix}: tests.{kind}.fixtures must contain strings"
                )
            elif fixture not in selected:
                errors.append(
                    f"{prefix}: tests.{kind} fixture is not selected: "
                    f"{fixture}"
                )

    configured_valid_fixtures = tests.get("valid_fixtures", [])
    if not isinstance(configured_valid_fixtures, list):
        configured_valid_fixtures = []
    valid_fixtures = [
        fixture
        for fixture in configured_valid_fixtures
        if fixture != "tests/core/parser/test_valid_files.py"
    ]
    valid_evidence = tests.get("valid_evidence", {})
    if isinstance(valid_evidence, dict) and "mode" in valid_evidence:
        mode = valid_evidence["mode"]
        evidence_fixtures = valid_evidence.get("fixtures", valid_fixtures)
        if not isinstance(evidence_fixtures, list):
            evidence_fixtures = []
        observed: list[bool] = []
        if mode == "direct":
            for fixture in evidence_fixtures:
                fixture_path = REPOSITORY_ROOT / fixture
                if not fixture_path.is_file() or fixture_path.suffix not in {
                    ".py",
                    ".enaml",
                }:
                    observed.append(False)
                    continue
                trace = trace_source(
                    rule_name,
                    fixture_path.read_bytes(),
                    str(fixture_path),
                )
                observed.append(trace.completed)
        elif mode == "owner":
            owner_rule = valid_evidence.get("owner_rule")
            if not isinstance(owner_rule, str):
                owner_rule = ""
            for fixture in evidence_fixtures:
                fixture_path = REPOSITORY_ROOT / fixture
                if not fixture_path.is_file():
                    observed.append(False)
                    continue
                trace = trace_source(
                    owner_rule,
                    fixture_path.read_bytes(),
                    str(fixture_path),
                )
                migrated_trace = trace_source(
                    rule_name,
                    fixture_path.read_bytes(),
                    str(fixture_path),
                )
                owner_class = migration["classification"].get("confirmed")
                migrated_observed = (
                    migrated_trace.attempted
                    if owner_class in {"recovery", "not-in-cst"}
                    else migrated_trace.completed
                )
                observed.append(
                    migrated_observed and trace.completed
                )
        elif mode == "legacy-coverage":
            coverage_rule = valid_evidence.get("rule", rule_name)
            observed.append(legacy_method_covered(coverage_rule))
        elif mode == "rust-owner":
            owner_rule = valid_evidence.get("owner_rule")
            if not isinstance(owner_rule, str):
                owner_rule = ""
            for fixture in evidence_fixtures:
                fixture_path = REPOSITORY_ROOT / fixture
                if not fixture_path.is_file():
                    observed.append(False)
                    continue
                trace = trace_source(
                    owner_rule,
                    fixture_path.read_bytes(),
                    str(fixture_path),
                )
                validation = rust_parser_validation(fixture_path)
                observed.append(
                    trace.completed
                    and not validation.errors
                    and not validation.diagnostics
                )
        if not observed or not all(observed):
            errors.append(
                f"{prefix}: valid evidence mode {mode} was not observed"
            )

    invalid_fixtures = tests.get("invalid_fixtures", [])
    if not isinstance(invalid_fixtures, list):
        invalid_fixtures = []
    evidence_mode = tests.get("invalid_evidence", {})
    if isinstance(evidence_mode, dict) and "mode" in evidence_mode:
        mode = evidence_mode["mode"]
        evidence_fixtures = evidence_mode.get(
            "fixtures",
            invalid_fixtures,
        )
        if not isinstance(evidence_fixtures, list):
            evidence_fixtures = []
        observed = []
        if mode == "direct":
            for fixture in evidence_fixtures:
                fixture_path = REPOSITORY_ROOT / fixture
                if not fixture_path.is_file():
                    observed.append(False)
                    continue
                trace = trace_source(
                    rule_name,
                    source_for_invalid_fixture(fixture_path),
                    str(fixture_path),
                    fixture_python_version(fixture_path),
                )
                observed.append(trace.raised_diagnostic)
        elif mode == "owner":
            owner_rule = evidence_mode.get("owner_rule")
            if not isinstance(owner_rule, str):
                owner_rule = ""
            owner_refs = reference_closure(owner_rule)
            owner_refs.add(owner_rule)
            for fixture in evidence_fixtures:
                fixture_path = REPOSITORY_ROOT / fixture
                if not fixture_path.is_file():
                    observed.append(False)
                    continue
                trace = trace_source(
                    owner_rule,
                    source_for_invalid_fixture(fixture_path),
                    str(fixture_path),
                    fixture_python_version(fixture_path),
                )
                migrated_trace = trace_source(
                    rule_name,
                    source_for_invalid_fixture(fixture_path),
                    str(fixture_path),
                    fixture_python_version(fixture_path),
                )
                observed.append(
                    migrated_trace.attempted
                    and trace.attempted
                    and trace.diagnostic_rule in owner_refs
                )
        elif mode == "rust-owner":
            declared_diagnostics = evidence_mode.get("diagnostics", [])
            expected_diagnostics = (
                set(declared_diagnostics)
                if isinstance(declared_diagnostics, list)
                and all(
                    isinstance(item, str) for item in declared_diagnostics
                )
                else set()
            )
            owner_rule = evidence_mode.get("owner_rule")
            if not isinstance(owner_rule, str):
                owner_rule = ""
            owner_refs = reference_closure(owner_rule)
            owner_refs.add(owner_rule)
            for fixture in evidence_fixtures:
                fixture_path = REPOSITORY_ROOT / fixture
                if not fixture_path.is_file():
                    observed.append(False)
                    continue
                py_version = fixture_python_version(fixture_path)
                trace = trace_source(
                    owner_rule,
                    source_for_invalid_fixture(fixture_path),
                    str(fixture_path),
                    py_version,
                )
                migrated_trace = trace_source(
                    rule_name,
                    source_for_invalid_fixture(fixture_path),
                    str(fixture_path),
                    py_version,
                )
                validation = rust_parser_validation(
                    fixture_path,
                    py_version,
                )
                observed.append(
                    migrated_trace.attempted
                    and trace.attempted
                    and trace.diagnostic_rule in owner_refs
                    and not validation.errors
                    and expected_diagnostics.issubset(validation.diagnostics)
                )
        if not observed or not all(observed):
            errors.append(
                f"{prefix}: invalid evidence mode {mode} was not observed"
            )

    selected_fixtures = valid_fixtures + invalid_fixtures
    for fixture in selected_fixtures:
        fixture_path = REPOSITORY_ROOT / fixture
        if not fixture_path.is_file():
            continue
        semantic_errors = cached_validate_selected_fixture(str(fixture_path))
        errors.extend(f"{prefix}: {error}" for error in semantic_errors)

    for gate in grammar_syntax_version_gates().get(rule_name, set()):
        try:
            target = tuple(int(part) for part in gate.split("."))
            if len(target) != 2 or target[0] != 3:
                raise ValueError
        except (AttributeError, ValueError):
            errors.append(f"{prefix}: invalid version gate {gate!r}")
            continue
        evidence_invalid_fixtures = (
            evidence_mode.get("fixtures", invalid_fixtures)
            if isinstance(evidence_mode, dict)
            else []
        )
        if not isinstance(evidence_invalid_fixtures, list):
            evidence_invalid_fixtures = []
        if target > sys.version_info[:2]:
            errors.append(
                f"{prefix}: version gate {gate} exceeds validation "
                f"Python {sys.version_info[0]}.{sys.version_info[1]}"
            )
        below = [
            fixture
            for fixture in evidence_invalid_fixtures
            if (
                (version := fixture_python_version(REPOSITORY_ROOT / fixture))
                is not None
                and version < target
            )
        ]
        if len(below) == 0:
            errors.append(
                f"{prefix}: version gate {gate} has no selected "
                "below-bound invalid fixture"
            )

    nodes = migration["syntax"].get("nodes", [])
    if nodes and rust_rowan_validation is not None:
        names: set[str] = set()
        for fixture in valid_fixtures:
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
    parser.add_argument(
        "--require-implemented",
        action="store_true",
        help="fail unless every reviewed rule is marked implemented",
    )
    parser.add_argument("--rule", help="validate only the named PEG rule")
    args = parser.parse_args()
    if args.require_implemented:
        args.strict = True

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
        if (
            args.require_implemented
            and spec["migration"].get("status") != "implemented"
        ):
            errors.append(
                f"{path.relative_to(REPOSITORY_ROOT)}: completion gate "
                "requires status implemented"
            )
        if args.strict and (
            args.rule
            or spec["migration"].get("status") == "implemented"
        ):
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
            implemented = 0
            for rule in rules:
                path = RULES_PATH / rule_filename(rule.name)
                if path.exists() and load_yaml(path)["migration"].get("status") == "implemented":
                    implemented += 1
            if summary.get("inventory", {}).get("implemented") != implemented:
                errors.append(
                    "parser_migration/grammar.yaml: implemented count is stale"
                )
            if summary.get("inventory", {}).get("reviewed") != len(rules):
                errors.append(
                    "parser_migration/grammar.yaml: reviewed count is stale"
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
