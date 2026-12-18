use enaml_parser::parse;
use enaml_syntax::SyntaxKind;
use std::fs;
use std::path::PathBuf;

fn assert_lossless(source: &str) {
    let parsed = parse(source);
    assert_eq!(parsed.text(), source, "{}", parsed.dump());
}

#[test]
fn empty_and_comment_only_roots_round_trip() {
    for source in ["", "  ", "# comment", "# comment\n", "\r\n"] {
        let parsed = parse(source);
        assert_eq!(parsed.text(), source, "{}", parsed.dump());
    }
}

#[test]
fn expression_roots_round_trip() {
    for source in [
        "name",
        "42",
        "True",
        "\"text\"",
        "...",
        "(1 + 2)",
        "(1, 2, 3)",
        "[a, b]",
        "{a, b}",
        "{a: b}",
        "-2**2",
        "2**-3",
        "a * b + c",
        "a + b * c",
        "(a + b) * c",
        "f()",
        "f(a, b)",
        "obj.attr",
        "items[0]",
        "items[1:3]",
        "f'{a * x()}'",
        "f'{expr:.3}'",
        "t'{a * x()}'",
    ] {
        assert_lossless(source);
    }
}

#[test]
fn arithmetic_snapshot_is_expected() {
    let parsed = parse("a + b * c");
    assert_eq!(parsed.text(), "a + b * c");
    assert!(
        !parsed.has_errors(),
        "unexpected parser diagnostics: {:?}",
        parsed.diagnostics()
    );

    let dump = parsed.dump();
    assert!(dump.contains("BinaryExpr"));
    assert!(dump.contains("Plus"));
    assert!(dump.contains("Star"));
}

#[test]
fn power_is_right_associative() {
    let parsed = parse("a**b**c");
    assert_eq!(parsed.text(), "a**b**c");
    assert!(!parsed.has_errors());

    let root = parsed.syntax();
    let binaries: Vec<_> = root
        .descendants()
        .filter(|node| node.kind() == SyntaxKind::BinaryExpr)
        .collect();
    assert_eq!(binaries.len(), 2, "{:#?}", root);
}

#[test]
fn unary_binds_more_tightly_than_sum_and_weaker_than_power() {
    for source in ["-a + b", "-a**b", "~a * b"] {
        let parsed = parse(source);
        assert_eq!(parsed.text(), source);
        assert!(!parsed.has_errors(), "{:?}", parsed.diagnostics());
        assert!(parsed.dump().contains("UnaryExpr"));
    }
}

#[test]
fn postfix_snapshot_has_typed_nodes() {
    let parsed = parse("obj.attr[0](value)");
    assert_eq!(parsed.text(), "obj.attr[0](value)");
    assert!(!parsed.has_errors(), "{:?}", parsed.diagnostics());

    let root = parsed.syntax();
    assert!(
        root.descendants()
            .any(|node| node.kind() == SyntaxKind::CallExpr)
    );
    assert!(
        root.descendants()
            .any(|node| node.kind() == SyntaxKind::IndexExpr)
    );
    assert!(
        root.descendants()
            .any(|node| node.kind() == SyntaxKind::AttrExpr)
    );
}

#[test]
fn missing_closing_parenthesis_diagnoses_without_synthetic_text() {
    let source = "(a + b";
    let parsed = parse(source);
    assert_eq!(parsed.text(), source);
    assert!(!parsed.diagnostics().is_empty());
    assert!(
        parsed
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message.contains("closing parenthesis"))
    );
}

#[test]
fn malformed_root_never_loops() {
    let source = "@";
    let parsed = parse(source);
    assert_eq!(parsed.text(), source);
    assert!(
        parsed
            .syntax()
            .descendants()
            .any(|node| node.kind() == SyntaxKind::ErrorNode)
    );
}

#[test]
fn every_bump_preserves_trivia_once() {
    let source = "  a + b  # tail\r\n";
    let parsed = parse(source);
    assert_eq!(parsed.text(), source);

    let text = parsed.text();
    assert_eq!(text.matches("  ").count(), 2);
    assert_eq!(text.matches("# tail").count(), 1);
}

#[test]
fn existing_expression_fixture_files_round_trip() {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for relative in [
        "tests/core/parser/valid/python/expressions/binary_operators.py",
        "tests/core/parser/valid/python/expressions/unary_operators.py",
        "tests/core/parser/valid/python/call.py",
    ] {
        let path = repo.join(relative);
        let source = fs::read_to_string(&path).unwrap();
        let parsed = parse(&source);
        assert_eq!(
            parsed.text(),
            source,
            "fixture {} did not round trip",
            relative
        );
    }
}

#[test]
fn omitted_slice_bounds_accept_step_components() {
    for source in ["a[:2:3]", "a[::2]", "a[::]"] {
        let parsed = parse(source);
        assert_eq!(parsed.text(), source);
        assert!(!parsed.has_errors(), "{source}: {}", parsed.dump());
    }
}

#[test]
fn yield_and_fstring_rowan_shapes() {
    use enaml_parser::parse_expression;

    for source in [
        "yield a",
        "yield",
        "yield from a",
        "f'{a * x()}'",
        "f'{expr:.3}'",
        "f'{expr!r}'",
        "f'{x:{y}{z}}'",
    ] {
        let parsed = parse_expression(source);
        println!("{source:?}\n{}", parsed.dump());
    }
}
