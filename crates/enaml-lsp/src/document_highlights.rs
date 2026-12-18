use enaml_syntax::SyntaxKind;
use tower_lsp::lsp_types::{
    DocumentHighlight, DocumentHighlightKind, Position as LspPosition,
    Range as LspRange,
};
use rowan::{NodeOrToken, TextRange};

use crate::{
    LineIndex,
    queries::query_rowan,
    snapshot::DocumentSnapshot,
};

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

    let mut scope: Option<TextRange> = None;
    for node in root.descendants() {
        if !matches!(node.kind(), SyntaxKind::EnamlDef | SyntaxKind::Template) {
            continue;
        }
        let range = node.text_range();
        let start = u32::from(range.start()) as usize;
        let end = u32::from(range.end()) as usize;
        if u32::from(cursor_range.start()) as usize >= start
            && u32::from(cursor_range.end()) as usize <= end
            && scope
                .map(|current| {
                    u32::from(range.end()) - u32::from(range.start())
                        < u32::from(current.end()) - u32::from(current.start())
                })
                .unwrap_or(true)
        {
            scope = Some(range);
        }
    }

    let scope_range = match scope {
        Some(range) => range,
        None => return Vec::new(),
    };
    let scope_start = u32::from(scope_range.start()) as usize;
    let scope_end = u32::from(scope_range.end()) as usize;

    let queries = query_rowan(snapshot.parse());
    let mut declaration_ranges = Vec::new();

    for declaration in queries.declarations {
        if let Some(range) = declaration.name_range
            && declaration.name.as_deref() == Some(name.as_str())
        {
            let start = u32::from(range.start()) as usize;
            let end = u32::from(range.end()) as usize;
            if start >= scope_start && end <= scope_end {
                declaration_ranges.push(range);
            }
        }
    }
    for parameter in queries.template_parameters {
        if let Some(range) = parameter.name_range
            && parameter.name.as_deref() == Some(name.as_str())
        {
            let start = u32::from(range.start()) as usize;
            let end = u32::from(range.end()) as usize;
            if start >= scope_start && end <= scope_end {
                declaration_ranges.push(range);
            }
        }
    }
    for binding in queries.bindings {
        if let Some(range) = binding.lhs_range
            && binding.lhs.as_deref() == Some(name.as_str())
        {
            let start = u32::from(range.start()) as usize;
            let end = u32::from(range.end()) as usize;
            if start >= scope_start && end <= scope_end {
                declaration_ranges.push(range);
            }
        }
    }

    if declaration_ranges.is_empty() {
        return Vec::new();
    }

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
        let start = u32::from(range.start()) as usize;
        let end = u32::from(range.end()) as usize;
        if start < scope_start || end > scope_end {
            continue;
        }
        if let Some(lsp_range) = lsp_range(&index, range) {
            let kind = if declaration_ranges.contains(&range) {
                DocumentHighlightKind::WRITE
            } else {
                DocumentHighlightKind::READ
            };
            highlights.push(DocumentHighlight {
                range: lsp_range,
                kind: Some(kind),
            });
        }
    }

    highlights.sort_by_key(|highlight| {
        (
            highlight.range.start.line,
            highlight.range.start.character,
        )
    });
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
        let highlights = document_highlights(
            &snapshot,
            Position::new(2, 12),
        );

        assert_eq!(highlights.len(), 2);
        assert!(highlights.iter().any(|highlight| {
            highlight.kind == Some(DocumentHighlightKind::WRITE)
        }));
        assert!(highlights.iter().any(|highlight| {
            highlight.kind == Some(DocumentHighlightKind::READ)
        }));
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
        let highlights = document_highlights(
            &snapshot,
            Position::new(2, 16),
        );
        assert!(!highlights.is_empty());
    }

    #[test]
    fn python_expression_outside_enaml_is_not_highlighted() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            3,
            "def title():\n    return title\n",
        );
        let highlights = document_highlights(
            &snapshot,
            Position::new(1, 11),
        );
        assert!(highlights.is_empty());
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
        let highlights = document_highlights(
            &snapshot,
            Position::new(1, 9),
        );
        assert_eq!(
            highlights
                .iter()
                .filter(|highlight| highlight.kind == Some(DocumentHighlightKind::WRITE))
                .count(),
            2
        );
    }
}
