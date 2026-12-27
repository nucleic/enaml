use enaml_parser::ParserDiagnosticKind;
use tower_lsp::lsp_types::{
    Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, Location, NumberOrString,
    Position as LspPosition, Range as LspRange,
};

use crate::parent_matching::{ParentMatchStatus, aggregate_parent_requirements};
use crate::snapshot::DocumentSnapshot;
use crate::{NameResolutionKind, parent_scope::is_ancestor_requirement};
use enaml_syntax::SyntaxKind;
use rowan::NodeOrToken;
use std::str::FromStr;

pub fn diagnostics_for_snapshot(snapshot: &DocumentSnapshot) -> Vec<Diagnostic> {
    let index = snapshot.line_index();

    snapshot
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            let range = index
                .range_from_offsets(diagnostic.span.start.offset, diagnostic.span.end.offset)
                .ok()
                .map(|range| LspRange {
                    start: LspPosition::new(range.start.line, range.start.character),
                    end: LspPosition::new(range.end.line, range.end.character),
                })
                .unwrap_or_else(|| LspRange {
                    start: LspPosition::new(0, 0),
                    end: LspPosition::new(0, 0),
                });

            let severity = if diagnostic.kind == ParserDiagnosticKind::TargetVersion {
                DiagnosticSeverity::WARNING
            } else {
                DiagnosticSeverity::ERROR
            };

            let code = format!("{:?}", diagnostic.kind);
            Diagnostic::new(
                range,
                Some(severity),
                Some(NumberOrString::String(code)),
                Some("enaml".to_string()),
                diagnostic.message.clone(),
                None,
                None,
            )
        })
        .collect()
}

pub fn instantiation_diagnostics_for_snapshot(snapshot: &DocumentSnapshot) -> Vec<Diagnostic> {
    let index = snapshot.line_index();
    let uri = match tower_lsp::lsp_types::Url::from_str(snapshot.uri()) {
        Ok(uri) => uri,
        Err(_) => return Vec::new(),
    };

    let mut diagnostics = Vec::new();
    for aggregate in aggregate_parent_requirements(snapshot) {
        for outcome in &aggregate.outcomes {
            if !matches!(
                outcome.status,
                ParentMatchStatus::UnsatisfiedRoot
                    | ParentMatchStatus::UnsatisfiedIntermediate
                    | ParentMatchStatus::Ambiguous
            ) {
                continue;
            }
            let Ok(range) = index.range_from_offsets(
                u32::from(outcome.child_use.start()) as usize,
                u32::from(outcome.child_use.end()) as usize,
            ) else {
                continue;
            };
            let related_information = aggregate
                .use_ranges
                .iter()
                .filter_map(|related| {
                    let range = index
                        .range_from_offsets(
                            u32::from(related.start()) as usize,
                            u32::from(related.end()) as usize,
                        )
                        .ok()?;
                    Some(DiagnosticRelatedInformation {
                        location: Location {
                            uri: uri.clone(),
                            range: LspRange {
                                start: LspPosition::new(range.start.line, range.start.character),
                                end: LspPosition::new(range.end.line, range.end.character),
                            },
                        },
                        message: format!("`{}` is required from an ancestor scope", aggregate.name),
                    })
                })
                .collect::<Vec<_>>();
            let ambiguous = outcome.status == ParentMatchStatus::Ambiguous;
            diagnostics.push(Diagnostic::new(
                LspRange {
                    start: LspPosition::new(range.start.line, range.start.character),
                    end: LspPosition::new(range.end.line, range.end.character),
                },
                Some(DiagnosticSeverity::ERROR),
                Some(NumberOrString::String(if ambiguous {
                    "AmbiguousParentRequirement".to_string()
                } else {
                    "MissingParentRequirement".to_string()
                })),
                Some("enaml".to_string()),
                if ambiguous {
                    format!(
                        "Required parent name `{}` is ambiguous across concrete roots",
                        aggregate.name
                    )
                } else {
                    format!(
                        "Required parent name `{}` is not provided by this instantiation",
                        aggregate.name
                    )
                },
                if related_information.is_empty() {
                    None
                } else {
                    Some(related_information)
                },
                None,
            ));
        }
    }
    diagnostics
}

pub fn dynamic_diagnostics_for_snapshot(
    snapshot: &DocumentSnapshot,
    strict: bool,
) -> Vec<Diagnostic> {
    if !strict {
        return Vec::new();
    }

    let table = snapshot.analysis().symbol_table();
    let index = snapshot.line_index();
    let root = snapshot.parse().syntax();
    let contracts = snapshot.analysis().parent_scope_contracts();
    let mut diagnostics = Vec::new();

    for node in root.descendants() {
        if node.kind() != enaml_syntax::SyntaxKind::NameExpr {
            continue;
        }
        for element in node.children_with_tokens() {
            let token = match element {
                NodeOrToken::Token(token) => token,
                NodeOrToken::Node(_) => continue,
            };
            if !matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
                continue;
            }
            let offset = u32::from(token.text_range().start()) as usize;
            let resolution = table.resolve_name(token.text(), offset);
            let offset_size = u32::try_from(offset).ok();
            let in_enaml_scope = offset_size.is_some_and(|offset| {
                contracts.iter().any(|contract| {
                    u32::from(contract.owner.start()) <= offset
                        && offset <= u32::from(contract.owner.end())
                })
            });
            if !in_enaml_scope
                || !matches!(
                    resolution.kind,
                    NameResolutionKind::UnknownDynamic | NameResolutionKind::Unresolved
                )
            {
                continue;
            }
            if is_ancestor_requirement(snapshot, token.text(), offset) {
                continue;
            }
            let Some(range) = index
                .range_from_offsets(
                    u32::from(token.text_range().start()) as usize,
                    u32::from(token.text_range().end()) as usize,
                )
                .ok()
            else {
                continue;
            };
            diagnostics.push(Diagnostic::new(
                LspRange {
                    start: LspPosition::new(range.start.line, range.start.character),
                    end: LspPosition::new(range.end.line, range.end.character),
                },
                Some(DiagnosticSeverity::HINT),
                Some(NumberOrString::String("DynamicName".to_string())),
                Some("enaml".to_string()),
                format!("Name `{}` cannot be proven statically", token.text()),
                None,
                None,
            ));
        }
    }

    diagnostics
}

#[cfg(test)]
mod tests {
    use super::{
        diagnostics_for_snapshot, dynamic_diagnostics_for_snapshot,
        instantiation_diagnostics_for_snapshot,
    };
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::DiagnosticSeverity;

    #[test]
    fn advanced_template_example_has_no_dynamic_diagnostic_for_autoform() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/advanced.enaml",
            1,
            include_str!("../../../examples/templates/advanced.enaml"),
        );
        let mut diagnostics = super::diagnostics_for_snapshot(&snapshot);
        diagnostics.extend(super::dynamic_diagnostics_for_snapshot(&snapshot, true));
        diagnostics.extend(super::instantiation_diagnostics_for_snapshot(&snapshot));
        assert!(
            !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("AutoForm")),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn valid_document_has_no_diagnostics() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            "enamldef Main(Window):\n    pass\n",
        );
        assert!(diagnostics_for_snapshot(&snapshot).is_empty());
    }

    #[test]
    fn malformed_document_has_error_severity_and_utf16_range() {
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 2, "enamldef Broken(\n");
        let diagnostics = diagnostics_for_snapshot(&snapshot);

        assert!(!diagnostics.is_empty());
        assert_eq!(diagnostics[0].severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(diagnostics[0].source.as_deref(), Some("enaml"));
        assert_eq!(diagnostics[0].range.start.line, 1);
    }

    #[test]
    fn target_version_diagnostic_has_warning_severity() {
        let snapshot = DocumentSnapshot::new_with_target_version(
            "file:///tmp/Main.enaml",
            3,
            "lazy import package\n",
            (3, 14),
        );
        let diagnostics = diagnostics_for_snapshot(&snapshot);

        assert!(!diagnostics.is_empty());
        assert_eq!(diagnostics[0].severity, Some(DiagnosticSeverity::WARNING));
    }

    #[test]
    fn repairing_document_clears_diagnostics() {
        let malformed = DocumentSnapshot::new("file:///tmp/Main.enaml", 4, "enamldef Broken(\n");
        let repaired = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            5,
            "enamldef Main(Window):\n    pass\n",
        );

        assert!(!diagnostics_for_snapshot(&malformed).is_empty());
        assert!(diagnostics_for_snapshot(&repaired).is_empty());
    }

    #[test]
    fn unsatisfied_root_instantiation_has_related_requirement_range() {
        let source = r#"enamldef ChildView(Label):
    text << model.title

enamldef MainView(Window):
    ChildView:
        pass
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 6, source);
        let diagnostics = instantiation_diagnostics_for_snapshot(&snapshot);

        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].code,
            Some(tower_lsp::lsp_types::NumberOrString::String(
                "MissingParentRequirement".to_string()
            ))
        );
        assert!(
            diagnostics[0]
                .related_information
                .as_ref()
                .is_some_and(|related| !related.is_empty())
        );
        assert_eq!(diagnostics[0].range.start.line, 4);
    }

    #[test]
    fn satisfied_parent_instantiation_has_no_missing_requirement_diagnostic() {
        let source = r#"enamldef ChildView(Label):
    text << model.title

enamldef MainView(Window):
    attr model: Person
    ChildView:
        pass
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 7, source);
        let diagnostics = instantiation_diagnostics_for_snapshot(&snapshot);

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn two_unsatisfied_roots_emit_two_concrete_diagnostics() {
        let source = r#"enamldef ChildView(Label):
    text << model.title

enamldef MainA(Window):
    ChildView:
        pass

enamldef MainB(Window):
    ChildView:
        pass
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/TwoUnsatisfied.enaml", 8, source);
        let diagnostics = instantiation_diagnostics_for_snapshot(&snapshot);

        assert_eq!(diagnostics.len(), 2);
        assert_eq!(diagnostics[0].range.start.line, 4);
        assert_eq!(diagnostics[0].range.start.character, 4);
        assert_eq!(diagnostics[1].range.start.line, 8);
        assert_eq!(diagnostics[1].range.start.character, 4);
    }

    #[test]
    fn dynamic_diagnostic_mode_is_normal_by_default_and_optional_in_strict_mode() {
        let source = r#"enamldef MainView(Window):
    text << model.title
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 8, source);

        assert!(dynamic_diagnostics_for_snapshot(&snapshot, false).is_empty());
        let strict = dynamic_diagnostics_for_snapshot(&snapshot, true);
        assert_eq!(strict.len(), 1);
        assert_eq!(strict[0].severity, Some(DiagnosticSeverity::HINT));
        assert_eq!(
            strict[0].code,
            Some(tower_lsp::lsp_types::NumberOrString::String(
                "DynamicName".to_string()
            ))
        );
    }
}
