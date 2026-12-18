use enaml_syntax::SyntaxKind;
use rowan::TextRange;
use std::collections::HashSet;
use std::sync::Arc;
use tower_lsp::lsp_types::FoldingRange;

use crate::database::{line_index, parse_document};
use crate::{LineIndex, snapshot::DocumentSnapshot};

fn is_foldable(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Suite
            | SyntaxKind::EnamlDef
            | SyntaxKind::EnamlDefBody
            | SyntaxKind::Template
            | SyntaxKind::TemplateBody
            | SyntaxKind::TemplateInst
            | SyntaxKind::TemplateInstBody
            | SyntaxKind::ChildDef
            | SyntaxKind::ChildDefBody
            | SyntaxKind::OperatorBlock
            | SyntaxKind::OperatorExpr
            | SyntaxKind::FunctionDef
            | SyntaxKind::AsyncFunctionDef
            | SyntaxKind::ClassDef
            | SyntaxKind::IfStmt
            | SyntaxKind::WhileStmt
            | SyntaxKind::ForStmt
            | SyntaxKind::AsyncForStmt
            | SyntaxKind::WithStmt
            | SyntaxKind::AsyncWithStmt
            | SyntaxKind::TryStmt
            | SyntaxKind::MatchStmt
    )
}

fn is_body_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Suite
            | SyntaxKind::EnamlDefBody
            | SyntaxKind::TemplateBody
            | SyntaxKind::TemplateInstBody
            | SyntaxKind::ChildDefBody
            | SyntaxKind::OperatorBlock
    )
}

fn last_content_line(index: &LineIndex, range: TextRange) -> u32 {
    let mut end = u32::from(range.end()) as usize;
    if end > u32::from(range.start()) as usize {
        end = end.saturating_sub(1);
    }
    index
        .offset_to_position(end)
        .map(|position| position.line)
        .unwrap_or(0)
}

fn last_meaningful_content_line(
    index: &LineIndex,
    node: &enaml_syntax::SyntaxNode,
    fallback: TextRange,
) -> u32 {
    let lower_bound = node.text_range().start();
    let mut token = node.last_token();
    while let Some(current) = token {
        if current.text_range().start() < lower_bound {
            break;
        }
        if !matches!(
            current.kind(),
            SyntaxKind::Whitespace
                | SyntaxKind::Newline
                | SyntaxKind::Nl
                | SyntaxKind::Indent
                | SyntaxKind::Dedent
                | SyntaxKind::Eof
        ) && !current.text().trim().is_empty()
        {
            let end = u32::from(current.text_range().end()) as usize;
            return index
                .offset_to_position(end.saturating_sub(1))
                .map(|position| position.line)
                .unwrap_or_else(|_| last_content_line(index, fallback));
        }
        token = current.prev_token();
    }
    last_content_line(index, fallback)
}

pub fn folding_ranges(snapshot: &DocumentSnapshot) -> Vec<FoldingRange> {
    snapshot
        .with_database(|db, text, target_version| cached_folding_ranges(db, text, target_version))
        .as_ref()
        .clone()
}

pub fn folding_ranges_for_snapshot(snapshot: &DocumentSnapshot) -> Vec<FoldingRange> {
    folding_ranges(snapshot)
}

fn build_folding_ranges(parse: &enaml_parser::Parse, index: &LineIndex) -> Vec<FoldingRange> {
    let root = parse.syntax();
    let mut ranges = Vec::new();
    let mut seen = HashSet::new();

    for node in root.descendants() {
        if !is_foldable(node.kind()) {
            continue;
        }

        if matches!(
            node.kind(),
            SyntaxKind::EnamlDef | SyntaxKind::Template | SyntaxKind::ChildDef
        ) {
            let has_meaningful_body = node.children().any(|child| {
                matches!(
                    child.kind(),
                    SyntaxKind::EnamlDefBody
                        | SyntaxKind::TemplateBody
                        | SyntaxKind::ChildDefBody
                        | SyntaxKind::Suite
                        | SyntaxKind::TemplateInstBody
                ) && child.children().any(|nested| {
                    matches!(
                        nested.kind(),
                        SyntaxKind::StorageExpr
                            | SyntaxKind::ConstExpr
                            | SyntaxKind::AliasExpr
                            | SyntaxKind::ChildDef
                            | SyntaxKind::DeclFunc
                            | SyntaxKind::FunctionDef
                            | SyntaxKind::AsyncFunctionDef
                            | SyntaxKind::Binding
                            | SyntaxKind::ExBinding
                            | SyntaxKind::PassStmt
                            | SyntaxKind::IfStmt
                            | SyntaxKind::WhileStmt
                            | SyntaxKind::ForStmt
                            | SyntaxKind::WithStmt
                            | SyntaxKind::TryStmt
                            | SyntaxKind::MatchStmt
                    )
                })
            });
            if !has_meaningful_body {
                continue;
            }
        }

        let range = if is_body_kind(node.kind()) {
            node.parent()
                .map(|parent| TextRange::new(parent.text_range().start(), node.text_range().end()))
                .unwrap_or_else(|| node.text_range())
        } else {
            node.text_range()
        };

        let start_offset = u32::from(range.start()) as usize;
        let end_offset = u32::from(range.end()) as usize;
        let Some(start) = index.offset_to_position(start_offset).ok() else {
            continue;
        };
        let end_line = last_meaningful_content_line(&index, &node, range);
        if end_offset <= start_offset || end_line <= start.line {
            continue;
        }

        let folding = FoldingRange {
            start_line: start.line,
            start_character: None,
            end_line,
            end_character: None,
            kind: None,
            collapsed_text: None,
        };
        let key = (folding.start_line, folding.end_line);
        if seen.insert(key) {
            ranges.push(folding);
        }
    }

    ranges.sort_by_key(|range| (range.start_line, range.end_line));
    ranges
}

#[salsa::tracked(returns(clone), no_eq)]
fn cached_folding_ranges(
    db: &dyn salsa::Database,
    text: Arc<String>,
    target_version: (u8, u8),
) -> Arc<Vec<FoldingRange>> {
    let parse = parse_document(db, Arc::clone(&text), target_version);
    let index = line_index(db, text, ());
    Arc::new(build_folding_ranges(&parse, &index))
}

#[cfg(test)]
mod tests {
    use super::{cached_folding_ranges, folding_ranges};
    use crate::document::DocumentStore;
    use crate::snapshot::DocumentSnapshot;

    #[test]
    fn folds_python_and_enaml_blocks() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"def outer():
    return 1

enamldef MainWindow(Window):
    attr title: str
    Label:
        text = "hello"
"#,
        );
        let ranges = folding_ranges(&snapshot);

        assert!(
            ranges
                .iter()
                .any(|range| { range.start_line == 0 && range.end_line >= 1 })
        );
        assert!(ranges.iter().any(|range| { range.start_line == 3 }));
        assert!(ranges.iter().any(|range| { range.start_line == 5 }));
    }

    #[test]
    fn missing_dedent_folds_to_end_of_file() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            r#"def outer():
    if True:
        pass
"#,
        );
        let ranges = folding_ranges(&snapshot);

        assert!(
            ranges
                .iter()
                .any(|range| { range.start_line == 0 && range.end_line == 2 })
        );
    }

    #[test]
    fn incomplete_enaml_body_still_folds_to_eof() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            3,
            "enamldef Main(Window):\n    Label:\n        text <<\n",
        );
        let ranges = folding_ranges(&snapshot);

        assert!(
            ranges
                .iter()
                .any(|range| { range.start_line == 0 && range.end_line >= 2 })
        );
        assert!(ranges.iter().any(|range| { range.start_line == 1 }));
    }

    #[test]
    fn folds_direct_named_anonymous_and_nested_children_exactly() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/ChildFolds.enaml",
            4,
            r#"enamldef Main(Window):
    Label: direct:
        pass
    HGroup:
        PushButton:
            pass
"#,
        );
        let ranges = folding_ranges(&snapshot);

        assert!(
            ranges
                .iter()
                .any(|range| range.start_line == 0 && range.end_line == 5)
        );
        assert!(
            ranges
                .iter()
                .any(|range| range.start_line == 1 && range.end_line == 2),
            "{ranges:?}"
        );
        assert!(
            ranges
                .iter()
                .any(|range| range.start_line == 3 && range.end_line == 5)
        );
        assert!(
            ranges
                .iter()
                .any(|range| range.start_line == 4 && range.end_line == 5)
        );
    }

    #[test]
    fn folding_query_reuses_equal_source() {
        let store = DocumentStore::new();
        let first = store.snapshot("file:///First.enaml", 1, "class Main:\n    pass\n");
        let second = store.snapshot("file:///Second.enaml", 1, "class Main:\n    pass\n");

        let first_result =
            first.with_database(|db, text, target| cached_folding_ranges(db, text, target));
        let second_result =
            second.with_database(|db, text, target| cached_folding_ranges(db, text, target));

        assert!(std::sync::Arc::ptr_eq(&first_result, &second_result));
    }
}
