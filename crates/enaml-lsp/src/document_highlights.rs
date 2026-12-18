use enaml_syntax::{SyntaxKind, SyntaxToken};
use rowan::{NodeOrToken, TextRange};
use tower_lsp::lsp_types::{
    DocumentHighlight, DocumentHighlightKind, Position as LspPosition, Range as LspRange,
};

use crate::{LineIndex, queries::query_rowan, snapshot::DocumentSnapshot};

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

fn lexical_scope_range(token: &SyntaxToken) -> Option<TextRange> {
    let mut node = token.parent();
    while let Some(current) = node {
        if matches!(
            current.kind(),
            SyntaxKind::EnamlDef
                | SyntaxKind::Template
                | SyntaxKind::ChildDef
                | SyntaxKind::DeclFunc
                | SyntaxKind::FunctionDef
                | SyntaxKind::AsyncFunctionDef
                | SyntaxKind::ClassDef
        ) {
            return Some(current.text_range());
        }
        node = current.parent();
    }
    None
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

    let scope_nodes = root
        .descendants()
        .filter(|node| {
            matches!(
                node.kind(),
                SyntaxKind::EnamlDef
                    | SyntaxKind::Template
                    | SyntaxKind::ChildDef
                    | SyntaxKind::DeclFunc
                    | SyntaxKind::FunctionDef
                    | SyntaxKind::AsyncFunctionDef
                    | SyntaxKind::ClassDef
            )
        })
        .collect::<Vec<_>>();
    let scope_for_range = |range: TextRange| {
        scope_nodes
            .iter()
            .filter(|node| node.text_range().contains_range(range))
            .min_by_key(|node| {
                u32::from(node.text_range().end()) - u32::from(node.text_range().start())
            })
            .map(|node| node.text_range())
    };

    let queries = query_rowan(snapshot.parse());
    let mut declaration_candidates = Vec::new();
    for declaration in queries.declarations {
        if let Some(range) = declaration.name_range
            && declaration.name.as_deref() == Some(name.as_str())
        {
            declaration_candidates.push((range, scope_for_range(range)));
        }
    }
    for parameter in queries.template_parameters {
        if let Some(range) = parameter.name_range
            && parameter.name.as_deref() == Some(name.as_str())
        {
            declaration_candidates.push((range, scope_for_range(range)));
        }
    }
    for binding in queries.bindings {
        if let Some(range) = binding.lhs_range
            && binding.lhs.as_deref() == Some(name.as_str())
        {
            declaration_candidates.push((range, scope_for_range(range)));
        }
    }

    let exact_candidate = declaration_candidates
        .iter()
        .find(|(range, _)| *range == cursor_range)
        .cloned();
    let (identity_range, identity_scope) = if let Some((range, scope)) = exact_candidate {
        (Some(range), scope)
    } else {
        let mut resolved = None;
        let mut ancestor = root
            .descendants()
            .filter(|node| node.text_range().contains_range(cursor_range))
            .min_by_key(|node| {
                u32::from(node.text_range().end()) - u32::from(node.text_range().start())
            });
        while let Some(node) = ancestor {
            if matches!(
                node.kind(),
                SyntaxKind::EnamlDef
                    | SyntaxKind::Template
                    | SyntaxKind::ChildDef
                    | SyntaxKind::DeclFunc
                    | SyntaxKind::FunctionDef
                    | SyntaxKind::AsyncFunctionDef
                    | SyntaxKind::ClassDef
            ) {
                let scope = node.text_range();
                let candidates = declaration_candidates
                    .iter()
                    .filter(|(_, candidate_scope)| *candidate_scope == Some(scope))
                    .map(|(range, _)| *range)
                    .collect::<Vec<_>>();
                if candidates.len() == 1 {
                    resolved = Some((None, Some(scope)));
                    break;
                }
                if candidates.len() > 1 {
                    return Vec::new();
                }
            }
            ancestor = node.parent();
        }
        resolved.unwrap_or((None, None))
    };

    let identity_scope = match identity_scope {
        Some(scope) => scope,
        None => return Vec::new(),
    };
    let identity_write = identity_range;
    let candidate_writes = declaration_candidates
        .iter()
        .filter(|(_, scope)| *scope == Some(identity_scope))
        .map(|(range, _)| *range)
        .collect::<Vec<_>>();
    let write_ranges = if let Some(identity_write) = identity_write {
        vec![identity_write]
    } else if candidate_writes.len() == 1 {
        candidate_writes
    } else {
        return Vec::new();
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
        let token_scope = lexical_scope_range(&token);
        if write_ranges.contains(&range) {
            if let Some(lsp_range) = lsp_range(&index, range) {
                highlights.push(DocumentHighlight {
                    range: lsp_range,
                    kind: Some(DocumentHighlightKind::WRITE),
                });
            }
            continue;
        }
        if declaration_candidates
            .iter()
            .any(|(candidate, _)| *candidate == range)
        {
            continue;
        }
        if token_scope != Some(identity_scope) {
            continue;
        }
        if let Some(lsp_range) = lsp_range(&index, range) {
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
        assert!(highlights.is_empty());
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
}
