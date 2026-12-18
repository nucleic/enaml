from __future__ import annotations

from copy import deepcopy
import subprocess
import sys
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[3]
RULES = ROOT / "parser_migration" / "rules"


def test_structural_migration_validation_passes() -> None:
    result = subprocess.run(
        [
            sys.executable,
            "parser_migration/scripts/check_rule_specs.py",
        ],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=False,
    )
    assert result.returncode == 0, result.stdout


def test_representative_strict_rule_validation_passes() -> None:
    if sys.version_info[:2] != (3, 15):
        pytest.skip("migration evidence validation is certified on Python 3.15")
    result = subprocess.run(
        [
            sys.executable,
            "parser_migration/scripts/check_rule_specs.py",
            "--strict",
            "--rule",
            "sum",
        ],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=False,
    )
    assert result.returncode == 0, result.stdout


def test_weak_helper_evidence_is_explicit() -> None:
    for name in (
        "child_def_item",
        "invalid_kvpair",
        "py_expr",
        "template_id_termination",
        "template_item",
    ):
        text = (RULES / f"{name}.yaml").read_text(encoding="utf-8")
        assert "invalid_evidence:" in text


def test_coverage_path_is_repository_local() -> None:
    text = (
        ROOT
        / "parser_migration"
        / "scripts"
        / "validate_rule.py"
    ).read_text(encoding="utf-8")
    assert "copilot" not in text.lower()
    assert "parser_migration" in text


def test_pratt_gap_notes_are_removed() -> None:
    for name in ("attr", "dec_primary", "dotted_name", "t_primary"):
        text = (RULES / f"{name}.yaml").read_text(encoding="utf-8")
        assert "Strict evidence gap" not in text


def test_implemented_rules_have_non_speculative_evidence_modes() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    for path in RULES.glob("*.yaml"):
        spec = load_yaml(path)
        if spec["migration"]["status"] != "implemented":
            continue
        tests = spec["migration"]["tests"]
        assert tests.get("valid_evidence", {}).get("mode", "direct") != (
            "unverified"
        )
        assert tests.get("invalid_evidence", {}).get("mode", "direct") != (
            "unverified"
        )


def test_explicit_evidence_mappings_are_required() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "sum.yaml"
    spec = deepcopy(load_yaml(path))
    del spec["migration"]["tests"]["valid_evidence"]
    errors = strict_evidence_errors(path, spec)
    assert any("requires tests.valid_evidence" in error for error in errors)


def test_source_normalization_inventory_is_available() -> None:
    script = (
        ROOT
        / "parser_migration"
        / "scripts"
        / "audit_source_normalization.py"
    )
    result = subprocess.run(
        [sys.executable, str(script)],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=False,
    )
    assert result.returncode == 0, result.stdout
    assert "total exact-source probes:" in result.stdout


def test_speculative_rule_attempt_is_not_diagnostic_evidence() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from validate_rule import source_for_invalid_fixture, trace_source
    finally:
        sys.path.pop(0)

    fixture = (
        ROOT
        / "tests"
        / "core"
        / "parser"
        / "invalid"
        / "python"
        / "pattern_matching"
        / "regressions"
        / "positional_pattern_after_keyword_pattern.py"
    )
    trace = trace_source(
        "attr",
        source_for_invalid_fixture(fixture),
        str(fixture),
    )
    assert trace.attempted
    assert not trace.raised_diagnostic
    assert not trace.diagnostic


def test_diagnostic_is_attributed_to_the_rule_that_raised() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from validate_rule import source_for_invalid_fixture, trace_source
    finally:
        sys.path.pop(0)

    fixture = (
        ROOT
        / "tests"
        / "core"
        / "parser"
        / "invalid"
        / "python"
        / "expressions"
        / "starred_group"
        / "bare_star_in_annotated_rhs.py"
    )
    source = source_for_invalid_fixture(fixture)

    outer = trace_source("star_expressions", source, str(fixture))
    assert outer.attempted
    assert outer.diagnostic_rule == "starred_expression"
    assert not outer.raised_diagnostic

    owner = trace_source("starred_expression", source, str(fixture))
    assert owner.diagnostic_rule == "starred_expression"
    assert owner.raised_diagnostic


def test_rust_validation_exposes_diagnostic_kinds() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from validate_rule import rust_parser_validation
    finally:
        sys.path.pop(0)

    fixture = (
        ROOT
        / "tests"
        / "core"
        / "parser"
        / "invalid"
        / "python"
        / "expressions"
        / "starred_group"
        / "bare_star_in_annotated_rhs.py"
    )
    validation = rust_parser_validation(fixture)
    assert not validation.errors
    assert "MissingToken" in validation.diagnostics


def test_shared_rust_owner_evidence_contract() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "bitwise_or.yaml"
    spec = deepcopy(load_yaml(path))
    tests = spec["migration"]["tests"]
    tests["valid_fixtures"] = [
        "tests/core/parser/valid/python/expressions/binary_operators.py"
    ]
    tests["valid_evidence"] = {
        "mode": "rust-owner",
        "rust_owner": "parse_expression",
        "owner_rule": "bitwise_or",
        "fixtures": tests["valid_fixtures"],
    }
    tests["invalid_fixtures"] = [
        "tests/core/parser/invalid/python/expressions/"
        "starred_group/bare_star_in_annotated_rhs.py"
    ]
    tests["invalid_evidence"] = {
        "mode": "rust-owner",
        "rust_owner": "parse_expression",
        "owner_rule": "starred_expression",
        "fixtures": tests["invalid_fixtures"],
        "diagnostics": ["MissingToken"],
    }

    assert strict_evidence_errors(path, spec) == []


def test_recovery_rule_without_valid_evidence_is_rejected() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "invalid_arguments.yaml"
    errors = strict_evidence_errors(path, load_yaml(path))
    assert any("requires tests.valid_evidence" in error for error in errors)


def test_false_legacy_coverage_is_rejected() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "invalid_class_def_raw.yaml"
    errors = strict_evidence_errors(path, load_yaml(path))
    assert any("valid evidence mode legacy-coverage" in error for error in errors)


def test_every_direct_evidence_fixture_must_observe_the_rule() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "assignment_expression.yaml"
    errors = strict_evidence_errors(path, load_yaml(path))
    assert any("invalid evidence mode direct" in error for error in errors)


def test_rowan_nodes_require_valid_fixture_evidence() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "template_simple_item.yaml"
    errors = strict_evidence_errors(path, load_yaml(path))
    assert any("Rowan node PASS_STMT" in error for error in errors)


def test_version_gate_requires_below_bound_fixture() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "await_primary.yaml"
    errors = strict_evidence_errors(path, load_yaml(path))
    assert any("version gate 3.5" in error for error in errors)


def test_rust_diagnostics_use_fixture_target_version() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from validate_rule import fixture_python_version, rust_parser_validation
    finally:
        sys.path.pop(0)

    fixture = (
        ROOT
        / "tests"
        / "core"
        / "parser"
        / "invalid"
        / "python"
        / "version_gates"
        / "python_315"
        / "lazy_imports"
        / "lazy_from_import_before_python_315.py"
    )
    validation = rust_parser_validation(
        fixture,
        fixture_python_version(fixture),
    )
    assert "TargetVersion" in validation.diagnostics


def test_evidence_schema_rejects_unknown_diagnostics_and_bad_lists() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "bitwise_or.yaml"
    spec = deepcopy(load_yaml(path))
    spec["migration"]["tests"]["valid_fixtures"] = "not-a-list"
    evidence = spec["migration"]["tests"]["invalid_evidence"]
    if evidence.get("mode") == "rust-owner":
        evidence["diagnostics"] = ["InventedDiagnostic"]

    errors = strict_evidence_errors(path, spec)
    assert any("fixtures must be a list" in error for error in errors)
    assert any("unknown Rust diagnostic kinds" in error for error in errors)


def test_shared_owner_fixture_must_attempt_the_migrated_rule() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "assert_stmt.yaml"
    errors = strict_evidence_errors(path, load_yaml(path))
    assert any("invalid evidence mode rust-owner" in error for error in errors)


def test_valid_owner_fixture_must_attempt_the_migrated_rule() -> None:
    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        from check_rule_specs import strict_evidence_errors
        from peg_rules import load_yaml
    finally:
        sys.path.pop(0)

    path = RULES / "invalid_replacement_field.yaml"
    errors = strict_evidence_errors(path, load_yaml(path))
    assert any("valid evidence mode owner" in error for error in errors)


def test_stale_legacy_coverage_is_rejected(tmp_path, monkeypatch) -> None:
    import json

    scripts = ROOT / "parser_migration" / "scripts"
    sys.path.insert(0, str(scripts))
    try:
        import validate_rule
    finally:
        sys.path.pop(0)

    report = {
        "files": {},
        "migration": {"inputs_sha256": {"parser": "stale"}},
    }
    path = tmp_path / "legacy-coverage.json"
    path.write_text(json.dumps(report), encoding="utf-8")
    monkeypatch.setattr(validate_rule, "LEGACY_COVERAGE_PATH", path)
    assert not validate_rule.legacy_method_covered("sum")
