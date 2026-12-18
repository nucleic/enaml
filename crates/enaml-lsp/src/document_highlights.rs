use enaml_syntax::SyntaxKind;
use rowan::TextRange;
use tower_lsp::lsp_types::{
    DocumentHighlight, DocumentHighlightKind, Position as LspPosition, Range as LspRange,
};

use crate::{LineIndex, snapshot::DocumentSnapshot};

fn lsp_range(index: &LineIndex, range: TextRange) -> Option<LspRange> {
    let start = u32::from(range.start()) as usize;
    let end = u32::from(range.end()) as usize;
    let start = index.offset_to_position(start).ok()?;
    let end = index.offset_to_position(end).ok()?;
    Some(LspRange {
        start: LspPosition::new(start.line, start.character),
        end: LspPosition::new(end.line, end.character),
    })
}

pub fn document_highlights(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
) -> Vec<DocumentHighlight> {
    document_highlights_for_position(snapshot, position)
}

pub fn document_highlights_for_position(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
) -> Vec<DocumentHighlight> {
    let index = LineIndex::new(snapshot.text());
    let offset = match index.position_to_offset(crate::Position {
        line: position.line,
        character: position.character,
    }) {
        Ok(offset) => offset,
        Err(_) => return Vec::new(),
    };
    let root = snapshot.parse().syntax();

    let Some(cursor_token) = root
        .token_at_offset(rowan::TextSize::from(
            u32::try_from(offset).unwrap_or(u32::MAX),
        ))
        .right_biased()
    else {
        return Vec::new();
    };
    let cursor_range = cursor_token.text_range();
    let name = cursor_token.text().to_string();
    if !matches!(cursor_token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
        return Vec::new();
    }

    let resolver = snapshot.analysis().resolver();
    let cursor_scope = snapshot
        .analysis()
        .scope_for_range(cursor_range)
        .unwrap_or_else(|| root.text_range());
    let identity = match resolver.resolve_name(cursor_range, &name, cursor_scope) {
        Some(identity) => identity,
        None => return Vec::new(),
    };

    let mut highlights = Vec::new();
    for token in snapshot.analysis().tokens() {
        if !matches!(token.kind, SyntaxKind::Ident | SyntaxKind::Keyword) {
            continue;
        }
        if token.text != name {
            continue;
        }
        let range = token.range;
        if resolver
            .identity_for_range(range)
            .is_some_and(|declaration| *declaration == identity)
        {
            if let Some(lsp_range) = lsp_range(&index, range) {
                highlights.push(DocumentHighlight {
                    range: lsp_range,
                    kind: Some(DocumentHighlightKind::WRITE),
                });
            }
            continue;
        }
        if resolver
            .identity_for_range(range)
            .is_some_and(|declaration| {
                declaration.kind == identity.kind && declaration.scope_range == identity.scope_range
            })
        {
            if let Some(lsp_range) = lsp_range(&index, range) {
                highlights.push(DocumentHighlight {
                    range: lsp_range,
                    kind: Some(DocumentHighlightKind::WRITE),
                });
            }
            continue;
        }
        if resolver
            .resolve_name(
                range,
                &token.text,
                snapshot
                    .analysis()
                    .scope_for_range(range)
                    .unwrap_or_else(|| root.text_range()),
            )
            .is_some_and(|resolved| resolved == identity)
            && let Some(lsp_range) = lsp_range(&index, range)
        {
            highlights.push(DocumentHighlight {
                range: lsp_range,
                kind: Some(DocumentHighlightKind::READ),
            });
        }
    }

    highlights
        .sort_by_key(|highlight| (highlight.range.start.line, highlight.range.start.character));
    highlights.dedup();
    highlights
}

#[cfg(test)]
mod tests {
    use super::document_highlights;
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::{DocumentHighlightKind, Position};

    #[test]
    fn highlights_attribute_declaration_and_binding_reference() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef MainWindow(Window):
    attr title: str
    text << title
"#,
        );
        let highlights = document_highlights(&snapshot, Position::new(2, 12));

        assert_eq!(highlights.len(), 2);
        assert!(
            highlights
                .iter()
                .any(|highlight| { highlight.kind == Some(DocumentHighlightKind::WRITE) })
        );
        assert!(
            highlights
                .iter()
                .any(|highlight| { highlight.kind == Some(DocumentHighlightKind::READ) })
        );
    }

    #[test]
    fn child_id_attribute_and_binding_names_are_local() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            r#"enamldef MainWindow(Window):
    Label: title:
        text << title
"#,
        );
        let highlights = document_highlights(&snapshot, Position::new(2, 16));
        assert!(!highlights.is_empty());
    }

    #[test]
    fn python_expression_outside_enaml_is_not_highlighted() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            3,
            "def title():\n    return title\n",
        );
        let highlights = document_highlights(&snapshot, Position::new(1, 11));
        assert_eq!(highlights.len(), 2);
        assert!(
            highlights
                .iter()
                .any(|highlight| highlight.kind == Some(DocumentHighlightKind::WRITE))
        );
        assert!(
            highlights
                .iter()
                .any(|highlight| highlight.kind == Some(DocumentHighlightKind::READ))
        );
    }

    #[test]
    fn same_named_children_do_not_cross_sibling_bodies() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            r#"enamldef MainWindow(Window):
    Label: title:
        text << title
    HGroup: title:
        text << title
"#,
        );
        let highlights = document_highlights(&snapshot, Position::new(2, 16));

        assert!(highlights.iter().any(|highlight| {
            highlight.range.start.line == 1 && highlight.kind == Some(DocumentHighlightKind::WRITE)
        }));
        assert!(highlights.iter().any(|highlight| {
            highlight.range.start.line == 2 && highlight.kind == Some(DocumentHighlightKind::READ)
        }));
        assert!(
            !highlights
                .iter()
                .any(|highlight| highlight.range.start.line >= 3)
        );
    }

    #[test]
    fn child_shadowing_excludes_an_outer_attribute() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            5,
            r#"enamldef MainWindow(Window):
    attr title: str
    Label: title:
        text << title
"#,
        );
        let highlights = document_highlights(&snapshot, Position::new(3, 16));

        assert!(highlights.iter().any(|highlight| {
            highlight.range.start.line == 2 && highlight.kind == Some(DocumentHighlightKind::WRITE)
        }));
        assert!(highlights.iter().any(|highlight| {
            highlight.range.start.line == 3 && highlight.kind == Some(DocumentHighlightKind::READ)
        }));
        assert!(
            !highlights
                .iter()
                .any(|highlight| highlight.range.start.line == 1)
        );
    }

    #[test]
    fn chained_assignment_targets_have_independent_write_and_read_highlights() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Chained.enaml",
            5,
            "a = b = value\nprint(a)\nprint(b)\n",
        );

        let a = document_highlights(&snapshot, Position::new(0, 0));
        assert!(a.iter().any(|highlight| {
            highlight.kind == Some(DocumentHighlightKind::WRITE)
                && highlight.range.start.character == 0
        }));
        assert!(a.iter().any(|highlight| highlight.range.start.line == 1));

        let b = document_highlights(&snapshot, Position::new(0, 4));
        assert!(b.iter().any(|highlight| {
            highlight.kind == Some(DocumentHighlightKind::WRITE)
                && highlight.range.start.character == 4
        }));
        assert!(b.iter().any(|highlight| highlight.range.start.line == 2));
    }

    #[test]
    fn duplicate_declarations_keep_each_write_range() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            r#"enamldef MainWindow(Window):
    attr title: str
    attr title: str
"#,
        );
        let highlights = document_highlights(&snapshot, Position::new(1, 9));
        assert_eq!(
            highlights
                .iter()
                .filter(|highlight| highlight.kind == Some(DocumentHighlightKind::WRITE))
                .count(),
            2
        );
    }

    #[test]
    fn function_arguments_and_python_locals_have_distinct_identity() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            6,
            r#"def outer(title):
    local_value = title
    return local_value
"#,
        );

        let parameter = document_highlights(&snapshot, Position::new(0, 10));
        assert!(
            parameter
                .iter()
                .any(|highlight| highlight.kind == Some(DocumentHighlightKind::WRITE))
        );
        assert!(
            parameter
                .iter()
                .any(|highlight| highlight.range.start.line == 1)
        );

        let local = document_highlights(&snapshot, Position::new(1, 4));
        assert!(
            local
                .iter()
                .any(|highlight| highlight.range.start.line == 2)
        );
    }

    #[test]
    fn forward_python_local_assignment_resolves_back_to_one_identity() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            8,
            r#"def f():
    print(x)
    x = 1
"#,
        );
        let highlights = document_highlights(&snapshot, Position::new(1, 10));
        assert!(
            highlights
                .iter()
                .any(|highlight| highlight.range.start.line == 1)
        );
        assert!(
            highlights
                .iter()
                .any(|highlight| highlight.range.start.line == 2
                    && highlight.kind == Some(DocumentHighlightKind::WRITE))
        );
    }

    #[test]
    fn parameter_assignment_and_use_share_one_identity() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            11,
            "def f(x):\n    x = 2\n    print(x)\n",
        );
        let parameter = document_highlights(&snapshot, Position::new(0, 6));
        let assignment = document_highlights(&snapshot, Position::new(1, 4));
        let use_result = document_highlights(&snapshot, Position::new(2, 10));

        assert_eq!(parameter.len(), 3);
        assert_eq!(assignment.len(), 3);
        assert_eq!(use_result.len(), 3);
        assert!(parameter.iter().any(|highlight| {
            highlight.range.start.line == 0 && highlight.kind == Some(DocumentHighlightKind::WRITE)
        }));
        assert!(assignment.iter().any(|highlight| {
            highlight.range.start.line == 1 && highlight.kind == Some(DocumentHighlightKind::WRITE)
        }));
        assert!(use_result.iter().any(|highlight| {
            highlight.range.start.line == 2 && highlight.kind == Some(DocumentHighlightKind::READ)
        }));
    }

    #[test]
    fn duplicate_python_assignments_share_the_first_lexical_identity() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            10,
            r#"def f():
    x = 1
    x = 2
    return x
"#,
        );
        let highlights = document_highlights(&snapshot, Position::new(1, 4));
        assert_eq!(
            highlights
                .iter()
                .filter(|highlight| highlight.kind == Some(DocumentHighlightKind::WRITE))
                .count(),
            2
        );
        assert!(
            highlights
                .iter()
                .any(|highlight| highlight.range.start.line == 3
                    && highlight.kind == Some(DocumentHighlightKind::READ))
        );
    }

    #[test]
    fn keyword_named_attribute_and_anonymous_child_type_are_distinct() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            9,
            r#"enamldef Main(Window):
    attr event: str
    Label:
        text << event
"#,
        );
        let use_highlights = document_highlights(&snapshot, Position::new(3, 16));
        assert!(
            use_highlights
                .iter()
                .any(|highlight| highlight.range.start.line == 1
                    && highlight.kind == Some(DocumentHighlightKind::WRITE))
        );
        assert!(
            use_highlights
                .iter()
                .any(|highlight| highlight.range.start.line == 3
                    && highlight.kind == Some(DocumentHighlightKind::READ))
        );

        let label_highlights = document_highlights(&snapshot, Position::new(2, 5));
        assert!(label_highlights.is_empty());
    }

    #[test]
    fn binding_expression_uses_resolve_to_the_declaration() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            7,
            r#"enamldef MainWindow(Window):
    attr title: str
    text << title
"#,
        );
        let highlights = document_highlights(&snapshot, Position::new(2, 12));
        assert_eq!(highlights.len(), 2);
        assert!(
            highlights
                .iter()
                .any(|highlight| highlight.kind == Some(DocumentHighlightKind::READ))
        );
    }
}
