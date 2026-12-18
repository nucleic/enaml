use enaml_parser::{FeatureKind, ParserOptions, parse, parse_document, parse_with_options};
use enaml_syntax::SyntaxKind;
use std::fs;
use std::path::PathBuf;

fn assert_round_trip(source: &str) {
    let parsed = parse(source);
    assert_eq!(parsed.text(), source, "{}", parsed.dump());
}

fn assert_node(source: &str, kind: SyntaxKind) {
    let parsed = parse(source);
    assert_eq!(parsed.text(), source, "{}", parsed.dump());
    assert!(
        parsed
            .syntax()
            .descendants()
            .any(|node| node.kind() == kind),
        "missing {kind:?}: {}",
        parsed.dump()
    );
}

#[test]
fn type_alias_parser_diagnostics() {
    for source in [
        "type TA1 = int\n",
        "type Generic[A] = dict[A, A]\n",
        "type T[X: (int, str)] = tuple[X, ...]\n",
        "type T[*Ts, **P] = tuple[*Ts]\n",
    ] {
        let parsed = parse(source);
        println!("{}{}", source, parsed.dump());
        assert_eq!(parsed.text(), source);
        assert!(!parsed.has_errors(), "{}", parsed.dump());
    }
}

#[test]
fn ordinary_starred_displays_do_not_trigger_comprehension_features() {
    for source in ["a = [*k]\n", "d = {**k}\n", "c = (*k)\n"] {
        let parsed = parse_with_options(
            source,
            ParserOptions {
                target_version: (3, 14),
            },
        );
        assert_eq!(parsed.text(), source);
        assert!(
            !parsed.feature_uses().iter().any(|feature| matches!(
                feature.kind,
                FeatureKind::StarredComprehensionUnpacking
                    | FeatureKind::DoubleStarredDictionaryComprehension
            )),
            "{source}: {:?}",
            parsed.feature_uses()
        );
    }
}

#[test]
fn simple_statements_round_trip() {
    for source in [
        "a = 1  # type: int\n",
        "x = 1\n",
        "x: int = 1\n",
        "x += 1\n",
        "pass\n",
        "break\n",
        "continue\n",
        "return 1\n",
        "raise ValueError(\"bad\")\n",
        "assert ok, \"message\"\n",
        "global x, y\n",
        "nonlocal x\n",
        "del value\n",
        "yield value\n",
        "type TA1 = int\n",
        "type Generic[A] = dict[A, A]\n",
        "type T[*Ts, **P] = tuple[*Ts]\n",
        "import os\n",
        "from pkg.mod import name\n",
        "lazy import pkg\n",
        "a = 1; b = 2\n",
    ] {
        assert_round_trip(source);
    }
}

#[test]
fn compound_statements_have_typed_nodes() {
    assert_node("if a:\n    pass\n", SyntaxKind::IfStmt);
    assert_node("while a:\n    break\n", SyntaxKind::WhileStmt);
    assert_node("for i in items:\n    pass\n", SyntaxKind::ForStmt);
    for source in [
        "for i in items:\n    pass\n",
        "for i, j in items:\n    pass\nelse:\n    pass\n",
    ] {
        let parsed = parse(source);
        println!("{source}\n{}", parsed.dump());
        assert_eq!(parsed.text(), source, "{}", parsed.dump());
        assert!(
            !parsed.has_errors(),
            "unexpected for-statement diagnostics: {}",
            parsed.dump()
        );
    }
    assert_node(
        "def f(a: int = 1) -> int:\n    return a\n",
        SyntaxKind::FunctionDef,
    );
    assert_node("class C(Base):\n    pass\n", SyntaxKind::ClassDef);
    assert_node("with context():\n    pass\n", SyntaxKind::WithStmt);
    assert_node(
        "try:\n    pass\nexcept Exception:\n    pass\nfinally:\n    pass\n",
        SyntaxKind::TryStmt,
    );
    assert_node(
        "match value:\n    case 1:\n        pass\n",
        SyntaxKind::MatchStmt,
    );
    assert_node(
        "async def f(a):\n    return a\n",
        SyntaxKind::AsyncFunctionDef,
    );
}

#[test]
fn declarative_annotated_fstring_round_trip() {
    let source = "enamldef Main(Window):\n    func result(value: int, label: str = \"x\") -> str:\n        return f\"{label}:{value}\"\n";
    let parsed = parse(source);
    assert_eq!(parsed.text(), source);
    assert!(!parsed.has_errors(), "{}", parsed.dump());

    let source = "enamldef Main(Window):\n    func result(value: int, label: str = \"x\") -> str:\n        return f\"{label}:{value}\"";
    let parsed = parse(source);
    assert_eq!(parsed.text(), source);
    assert!(!parsed.has_errors(), "{}", parsed.dump());
}

#[test]
fn suites_round_trip_without_synthetic_tokens() {
    let sources = [
        "if a:\n    b = 1\nelse:\n    b = 2\n",
        "for i in items:\n    if i:\n        pass\n",
        "def outer():\n    def inner():\n        pass\n",
        "try:\n    pass\nexcept:\n    pass\nelse:\n    pass\nfinally:\n    pass\n",
    ];
    for source in sources {
        let parsed = parse(source);
        assert_eq!(parsed.text(), source, "{}", parsed.dump());
        assert!(
            parsed
                .syntax()
                .descendants()
                .any(|node| node.kind() == SyntaxKind::Suite),
            "{}",
            parsed.dump()
        );
    }
}

#[test]
fn enaml_declarations_round_trip() {
    for source in [
        "enamldef Main(Window):\n    attr value: int = 1\n",
        "enamldef Main(Window): main:\n    attr model\n    main.a <<\n        print(\"update\")\n        return model.a == 1\n",
        "template LabelPanel(Content):\n    const panel_label = \"Apply\"\n    Container:\n        Content: content:\n            pass\n",
        "pragma key\n",
        "alias item: package.Item\n",
        "func update(self):\n    pass\n",
        "async func refresh():\n    await asyncio.sleep(0)\n    return value.upper()\n",
        "template LabelPanel(a: int, b = \"x\", *rest): pass\n",
        "LabelPanel(*test): panel:\n    pass\n",
    ] {
        let parsed = parse(source);
        assert_eq!(parsed.text(), source, "{}", parsed.dump());
    }
}

#[test]
fn enaml_operators_round_trip() {
    for source in [
        "enamldef Main(Window):\n    value = 1\n",
        "enamldef Main(Window):\n    value << source\n",
        "enamldef Main(Window):\n    value := source\n",
        "enamldef Main(Window):\n    main.a >> source\n",
        "enamldef Main(Window):\n    main.a <<\n        print(\"update\")\n",
    ] {
        let parsed = parse(source);
        assert_eq!(parsed.text(), source, "{}", parsed.dump());
    }
}

#[test]
fn match_patterns_have_typed_children_and_round_trip() {
    for (source, kinds) in [
        (
            "match value:\n    case 1:\n        pass\n",
            &[SyntaxKind::LiteralPattern][..],
        ),
        (
            "match value:\n    case [*rest, 1]:\n        pass\n",
            &[
                SyntaxKind::SequencePattern,
                SyntaxKind::PatternList,
                SyntaxKind::StarPattern,
            ][..],
        ),
        (
            "match value:\n    case {1: value, **rest}:\n        pass\n",
            &[
                SyntaxKind::MappingPattern,
                SyntaxKind::PatternList,
                SyntaxKind::KeyValuePattern,
                SyntaxKind::DoubleStarPattern,
            ][..],
        ),
        (
            "match value:\n    case Point(x, y=y):\n        pass\n",
            &[
                SyntaxKind::ClassPattern,
                SyntaxKind::PatternList,
                SyntaxKind::KeywordPattern,
            ][..],
        ),
        (
            "match value:\n    case 1 as value if ok:\n        pass\n",
            &[
                SyntaxKind::LiteralPattern,
                SyntaxKind::AsPattern,
                SyntaxKind::CapturePattern,
                SyntaxKind::Guard,
            ][..],
        ),
    ] {
        let parsed = parse(source);
        assert_eq!(parsed.text(), source, "{}", parsed.dump());
        assert!(!parsed.has_errors(), "{} {}", source, parsed.dump());
        for kind in kinds {
            assert!(
                parsed
                    .syntax()
                    .descendants()
                    .any(|node| node.kind() == *kind),
                "{source}: missing {kind:?}\n{}",
                parsed.dump()
            );
        }
    }
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn assert_fixture_set(directory: &str, extensions: &[&str]) {
    fn visit(root: &std::path::Path, extensions: &[&str], failures: &mut Vec<String>) {
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, extensions, failures);
                } else if path
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|ext| extensions.contains(&ext))
                    && let Ok(bytes) = fs::read(&path)
                    && let Ok(source) = enaml_lexer::decode_source_bytes(&bytes)
                {
                    let parsed = parse(&source.text);
                    if parsed.text() != source.text {
                        let first_difference = source
                            .text
                            .chars()
                            .zip(parsed.text().chars())
                            .position(|(left, right)| left != right)
                            .unwrap_or_else(|| source.text.len().min(parsed.text().len()));
                        failures.push(format!(
                                "round-trip: {} parsed_len={} source_len={} first_diff={} source={:?} parsed={:?}",
                                path.display(),
                                parsed.text().len(),
                                source.text.len(),
                                first_difference,
                                &source.text[first_difference.saturating_sub(10)..source.text.len().min(first_difference + 30)],
                                &parsed.text()[first_difference.saturating_sub(10)..parsed.text().len().min(first_difference + 30)]
                            ));
                    }
                }
            }
        }
    }

    let mut failures = Vec::new();
    visit(&repo().join(directory), extensions, &mut failures);
    assert!(
        failures.is_empty(),
        "fixture failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn existing_statement_and_enaml_fixtures_round_trip() {
    assert_fixture_set("tests/core/parser/valid/python/statements", &["py"]);
    assert_fixture_set("tests/core/parser/valid/python/function_def", &["py"]);
    assert_fixture_set("tests/core/parser/valid/enaml", &["enaml"]);
}

#[test]
fn all_existing_valid_fixture_files_round_trip() {
    assert_fixture_set("tests/core/parser/valid/python", &["py"]);
    assert_fixture_set("tests/core/parser/valid/enaml", &["enaml"]);
}

#[test]
fn trailing_comma_from_import_is_rejected() {
    let parsed = parse("from a import b,");
    assert!(parsed.has_errors(), "{}", parsed.dump());
    assert!(
        parsed.diagnostics().iter().any(|diagnostic| {
            diagnostic.message == "trailing comma not allowed without surrounding parentheses"
        }),
        "{:?}",
        parsed.diagnostics()
    );
}

#[test]
fn invalid_operator_adjacency_diagnostics_are_bounded() {
    for (source, message) in [
        (
            "enamldef Main(Window):\n    a : :\n        pass\n",
            "Did you mean '::'",
        ),
        (
            "enamldef Main(Window):\n    a = > ()\n",
            "Did you mean '=>'",
        ),
    ] {
        let parsed = parse(source);
        assert_eq!(parsed.text(), source, "{}", parsed.dump());
        assert!(parsed.has_errors(), "{}", parsed.dump());
        assert!(
            parsed
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.message.contains(message)),
            "{:?}",
            parsed.diagnostics()
        );
    }
}

#[test]
fn malformed_sources_are_bounded_and_preserve_text() {
    for source in [
        "def f(\n    pass\n",
        "if ok\n    pass\n",
        "enamldef Main(Window)\n    pass\n",
        "enamldef Main(Window):\npass\n",
        "enamldef Main(Window):\n    a : :\n        pass\n",
        "enamldef Main(Window):\n    a = > ()\n",
    ] {
        let parsed = parse(source);
        assert_eq!(parsed.text(), source, "{}", parsed.dump());
        assert!(parsed.has_errors(), "{}", parsed.dump());
        assert!(
            parsed
                .diagnostics()
                .iter()
                .all(|diagnostic| diagnostic.span.end.offset >= diagnostic.span.start.offset),
            "{:?}",
            parsed.diagnostics()
        );
    }
}

#[test]
fn invalid_fixture_sources_terminate_and_preserve_text() {
    fn visit(root: &std::path::Path, failures: &mut Vec<String>) {
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, failures);
                } else if path.extension().and_then(|value| value.to_str()) == Some("py")
                    && let Ok(text) = fs::read_to_string(&path)
                    && let Some(marker) = text.split_once("# --- source ---")
                {
                    let source = marker.1;
                    let parsed = parse(source);
                    if parsed.text() != source {
                        failures.push(format!("round-trip: {}", path.display()));
                    }
                }
            }
        }
    }

    let mut failures = Vec::new();
    visit(
        &repo().join("tests/core/parser/invalid/python"),
        &mut failures,
    );
    assert!(
        failures.is_empty(),
        "invalid fixture failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn target_feature_tracking_is_separate_from_syntax_shape() {
    let source = "lazy import package\nmatch value:\n    case 1:\n        pass\n";
    let current = parse_with_options(
        source,
        ParserOptions {
            target_version: (3, 15),
        },
    );
    let old = parse_with_options(
        source,
        ParserOptions {
            target_version: (3, 9),
        },
    );

    assert_eq!(current.text(), source);
    assert_eq!(old.text(), source);
    assert!(
        current
            .feature_uses()
            .iter()
            .any(|feature| feature.kind == FeatureKind::LazyImports)
    );
    assert!(
        old.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.kind == enaml_parser::ParserDiagnosticKind::TargetVersion)
    );
}

#[test]
fn assignment_target_fixture_round_trips() {
    let source = "(a) = 1\na.b = 1\na.b.c = 1\na.b.c.d = 1\na[b] = c\na[b][c] = 1\na.b[c] = 1\na[1:] = b\na[:1] = b\na[1:10:2] = b\n";
    let parsed = parse(source);
    assert_eq!(parsed.text(), source);
    assert!(!parsed.has_errors(), "{}", parsed.dump());
}

#[test]
fn target_features_track_lazy_import_and_comprehension_unpacking() {
    let sources = [
        ("lazy import package\n", FeatureKind::LazyImports),
        (
            "a = [*k for k in g]\n",
            FeatureKind::StarredComprehensionUnpacking,
        ),
        (
            "d = {**k for k in g}\n",
            FeatureKind::DoubleStarredDictionaryComprehension,
        ),
    ];

    for (source, feature_kind) in sources {
        let current = parse_with_options(
            source,
            ParserOptions {
                target_version: (3, 15),
            },
        );
        let old = parse_with_options(
            source,
            ParserOptions {
                target_version: (3, 14),
            },
        );

        assert_eq!(current.text(), source);
        assert_eq!(old.text(), source);
        assert!(
            current
                .feature_uses()
                .iter()
                .any(|feature| feature.kind == feature_kind),
            "{source}: {:?}",
            current.feature_uses()
        );
        assert!(
            old.diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind
                    == enaml_parser::ParserDiagnosticKind::TargetVersion),
            "{source}: {:?}",
            old.diagnostics()
        );
    }
}

#[test]
fn document_snapshots_reject_stale_versions() {
    let snapshot = parse_document("x = 1\n", 7);
    assert!(snapshot.is_current(7));
    assert!(!snapshot.is_current(8));
}
