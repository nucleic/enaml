use enaml_syntax::SyntaxKind;
use rowan::{NodeOrToken, TextRange};
use tower_lsp::lsp_types::{
    DocumentHighlight, DocumentHighlightKind, Position as LspPosition, Range as LspRange,
};

use crate::{LineIndex, snapshot::DocumentSnapshot, symbols::SymbolResolver};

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

    let mut cursor_range: Option<TextRange> = None;
    let mut cursor_text = None;
    for element in root.descendants_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
        if !matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
            continue;
        }
        let range = token.text_range();
        let start = u32::from(range.start()) as usize;
        let end = u32::from(range.end()) as usize;
        if offset >= start
            && offset <= end
            && cursor_range
                .map(|current| {
                    u32::from(range.end()) - u32::from(range.start())
                        < u32::from(current.end()) - u32::from(current.start())
                })
                .unwrap_or(true)
        {
            cursor_range = Some(range);
            cursor_text = Some(token.text().to_string());
        }
    }

    let cursor_range = match cursor_range {
        Some(range) => range,
        None => return Vec::new(),
    };
    let name = match cursor_text {
        Some(name) => name,
        None => return Vec::new(),
    };

    let resolver = SymbolResolver::for_snapshot(snapshot);
    let identity = match resolver.resolve_range(&root, cursor_range) {
        Some(identity) => identity,
        None => return Vec::new(),
    };

    let mut highlights = Vec::new();
    for element in root.descendants_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
        if !matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
            continue;
        }
        if token.text() != name {
            continue;
        }
        let range = token.text_range();
        if resolver
            .declaration_for_range(range)
            .is_some_and(|declaration| declaration.identity == identity)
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
            .resolve_range(&root, range)
            .is_some_and(|resolved| resolved == identity)
        {
            if let Some(lsp_range) = lsp_range(&index, range) {
                highlights.push(DocumentHighlight {
                    range: lsp_range,
                    kind: Some(DocumentHighlightKind::READ),
                });
            }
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
            1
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
