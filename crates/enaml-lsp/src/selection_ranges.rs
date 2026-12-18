use enaml_syntax::SyntaxKind;
use rowan::{NodeOrToken, TextRange};
use tower_lsp::lsp_types::{Position as LspPosition, Range as LspRange, SelectionRange};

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

fn is_meaningful_node(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::NameExpr
            | SyntaxKind::LiteralExpr
            | SyntaxKind::StringExpr
            | SyntaxKind::BinaryExpr
            | SyntaxKind::UnaryExpr
            | SyntaxKind::CallExpr
            | SyntaxKind::AttrExpr
            | SyntaxKind::IndexExpr
            | SyntaxKind::ListExpr
            | SyntaxKind::TupleExpr
            | SyntaxKind::DictExpr
            | SyntaxKind::SetExpr
            | SyntaxKind::CondExpr
            | SyntaxKind::LambdaExpr
            | SyntaxKind::Binding
            | SyntaxKind::ExBinding
            | SyntaxKind::OperatorExpr
            | SyntaxKind::StorageExpr
            | SyntaxKind::ConstExpr
            | SyntaxKind::AliasExpr
            | SyntaxKind::DeclFunc
            | SyntaxKind::ChildDef
            | SyntaxKind::ChildDefBody
            | SyntaxKind::EnamlDef
            | SyntaxKind::EnamlDefBody
            | SyntaxKind::Template
            | SyntaxKind::TemplateBody
            | SyntaxKind::TemplateParam
            | SyntaxKind::TemplateInst
            | SyntaxKind::Suite
    )
}

fn offset_for_position(index: &LineIndex, position: LspPosition) -> Option<usize> {
    index
        .position_to_offset(crate::Position {
            line: position.line,
            character: position.character,
        })
        .ok()
}

pub fn selection_ranges(
    snapshot: &DocumentSnapshot,
    positions: &[LspPosition],
) -> Vec<SelectionRange> {
    let index = LineIndex::new(snapshot.text());
    if positions.iter().any(|position| {
        index
            .position_to_offset(crate::Position {
                line: position.line,
                character: position.character,
            })
            .is_err()
    }) {
        return Vec::new();
    }
    selection_ranges_for_positions(&index, snapshot, positions)
}

pub fn selection_ranges_for_positions(
    index: &LineIndex,
    snapshot: &DocumentSnapshot,
    positions: &[LspPosition],
) -> Vec<SelectionRange> {
    positions
        .iter()
        .map(|position| {
            let offset = offset_for_position(index, *position).unwrap_or(0);
            let root = snapshot.parse().syntax();

            let mut innermost_range: Option<TextRange> = None;
            let mut innermost_node = None;

            for element in root.descendants_with_tokens() {
                let range = match &element {
                    NodeOrToken::Token(token) => token.text_range(),
                    NodeOrToken::Node(node) if is_meaningful_node(node.kind()) => node.text_range(),
                    NodeOrToken::Node(_) => continue,
                };
                let start = u32::from(range.start()) as usize;
                let end = u32::from(range.end()) as usize;
                if offset >= start
                    && offset <= end
                    && innermost_range
                        .map(|current| {
                            u32::from(range.end()) - u32::from(range.start())
                                < u32::from(current.end()) - u32::from(current.start())
                        })
                        .unwrap_or(true)
                {
                    innermost_range = Some(range);
                    innermost_node = match element {
                        NodeOrToken::Token(token) => token.parent(),
                        NodeOrToken::Node(node) => Some(node),
                    };
                }
            }

            let mut inner_to_outer = Vec::new();
            if let Some(range) = innermost_range
                && let Some(lsp_range) = lsp_range(index, range)
            {
                inner_to_outer.push(lsp_range);
            }

            if let Some(mut node) = innermost_node {
                loop {
                    if is_meaningful_node(node.kind())
                        && let Some(range) = lsp_range(index, node.text_range())
                        && !inner_to_outer.contains(&range)
                    {
                        inner_to_outer.push(range);
                    }
                    let Some(parent) = node.parent() else {
                        break;
                    };
                    node = parent;
                }
            }

            if inner_to_outer.is_empty() {
                return SelectionRange {
                    range: LspRange {
                        start: *position,
                        end: *position,
                    },
                    parent: None,
                };
            }

            let mut chain = None;
            for range in inner_to_outer.iter().rev() {
                chain = Some(SelectionRange {
                    range: *range,
                    parent: chain.map(Box::new),
                });
            }
            chain.unwrap()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::selection_ranges;
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::Position;

    #[test]
    fn identifier_has_expression_binding_and_definition_chain() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef MainWindow(Window):
    text << title
"#,
        );
        let ranges = selection_ranges(&snapshot, &[Position::new(1, 12)]);

        let range = &ranges[0];
        assert!(range.range.start.character <= 12);
        assert!(range.range.end.character >= 12);
        let mut parent = range.parent.as_deref();
        let mut found_binding = false;
        let mut found_definition = false;
        while let Some(selection) = parent {
            if selection.range.start.line == 1 {
                found_binding = true;
            }
            if selection.range.start.line == 0 {
                found_definition = true;
            }
            parent = selection.parent.as_deref();
        }
        assert!(found_binding);
        assert!(found_definition);
    }

    #[test]
    fn operator_cursor_expands_to_operator_expression() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            "enamldef Main(Window):\n    text << title\n",
        );
        let ranges = selection_ranges(&snapshot, &[Position::new(1, 9)]);
        assert!(ranges[0].parent.is_some());
        assert!(ranges[0].range.start.character <= 9);
    }

    #[test]
    fn indentation_cursor_and_malformed_document_remain_valid() {
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 3, "enamldef Main(\n");
        let ranges = selection_ranges(&snapshot, &[Position::new(0, 2), Position::new(1, 0)]);
        assert_eq!(ranges.len(), 2);
        assert!(ranges[0].range.start.character <= 2);
    }

    #[test]
    fn out_of_range_positions_return_empty() {
        let snapshot =
            DocumentSnapshot::new("file:///tmp/Main.enaml", 4, "enamldef Main(Window):\n");
        assert!(selection_ranges(&snapshot, &[Position::new(99, 99)]).is_empty());
        assert!(selection_ranges(&snapshot, &[Position::new(0, 999)]).is_empty());
    }
}
