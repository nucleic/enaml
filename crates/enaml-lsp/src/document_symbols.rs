use enaml_syntax::SyntaxKind;
use tower_lsp::lsp_types::{
    DocumentSymbol, Position as LspPosition, Range as LspRange, SymbolKind,
};
use rowan::{NodeOrToken, TextRange};
use enaml_syntax::SyntaxNode;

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

fn first_direct_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let mut saw_keyword = false;
    for element in node.children_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
        if matches!(
            token.text(),
            "enamldef" | "template" | "def" | "class" | "async"
        ) {
            saw_keyword = true;
            continue;
        }
        if saw_keyword
            && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
        {
            return Some((token.text().to_string(), token.text_range()));
        }
    }

    node.children_with_tokens().find_map(|element| match element {
        NodeOrToken::Token(token)
            if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
        {
            Some((token.text().to_string(), token.text_range()))
        }
        _ => None,
    })
}

#[allow(deprecated)]
fn symbol(
    index: &LineIndex,
    name: String,
    kind: SymbolKind,
    node_range: TextRange,
    name_range: Option<TextRange>,
) -> Option<DocumentSymbol> {
    let range = lsp_range(index, node_range)?;
    let selection_range = name_range
        .and_then(|range| lsp_range(index, range))
        .unwrap_or(range);
    Some(DocumentSymbol {
        name,
        detail: None,
        kind,
        tags: None,
        deprecated: None,
        range,
        selection_range,
        children: None,
    })
}

pub fn top_level_document_symbols(
    snapshot: &DocumentSnapshot,
) -> Vec<DocumentSymbol> {
    document_symbols(snapshot)
}

pub fn document_symbols(snapshot: &DocumentSnapshot) -> Vec<DocumentSymbol> {
    let index = LineIndex::new(snapshot.text());
    let root = snapshot.parse().syntax();
    let module_item_list = root
        .children()
        .find(|node| node.kind() == SyntaxKind::ModuleItemList)
        .or_else(|| {
            root.children()
                .find(|node| node.kind() == SyntaxKind::Root)
        });

    let mut result = Vec::new();
    let items = module_item_list
        .as_ref()
        .map(|node| node.children().collect::<Vec<_>>())
        .unwrap_or_else(|| root.children().collect());

    for node in items {
        let (kind, name_range) = match node.kind() {
            SyntaxKind::EnamlDef => (SymbolKind::CLASS, first_direct_name(&node)),
            SyntaxKind::Template => (SymbolKind::FUNCTION, first_direct_name(&node)),
            SyntaxKind::ClassDef => (SymbolKind::CLASS, first_direct_name(&node)),
            SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef => {
                (SymbolKind::FUNCTION, first_direct_name(&node))
            }
            _ => continue,
        };
        let fallback_name = format!(
            "<{}>",
            match node.kind() {
                SyntaxKind::EnamlDef => "enamldef",
                SyntaxKind::Template => "template",
                SyntaxKind::ClassDef => "class",
                _ => "function",
            }
        );
        let name = name_range
            .as_ref()
            .map(|(name, _)| name.clone())
            .unwrap_or(fallback_name);
        if let Some(symbol) = symbol(
            &index,
            name,
            kind,
            node.text_range(),
            name_range.as_ref().map(|(_, range)| *range),
        ) {
            result.push(symbol);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::document_symbols;
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::SymbolKind;

    #[test]
    fn returns_top_level_enaml_and_python_symbols_with_selection_ranges() {
        let source = r#"from atom.api import Atom

def make_value():
    return 1

class Model(Atom):
    pass

enamldef MainWindow(Window):
    attr title: str

template Panel(item):
    pass
"#;
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            source,
        );
        let symbols = document_symbols(&snapshot);

        assert_eq!(symbols.len(), 4);
        assert_eq!(symbols[0].name, "make_value");
        assert_eq!(symbols[0].kind, SymbolKind::FUNCTION);
        assert_eq!(symbols[0].selection_range.start.line, 2);
        assert_eq!(symbols[1].name, "Model");
        assert_eq!(symbols[1].kind, SymbolKind::CLASS);
        assert_eq!(symbols[2].name, "MainWindow");
        assert_eq!(symbols[2].kind, SymbolKind::CLASS);
        assert_eq!(symbols[3].name, "Panel");
        assert_eq!(symbols[3].kind, SymbolKind::FUNCTION);
    }

    #[test]
    fn duplicate_names_and_incomplete_declarations_are_preserved() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            "enamldef Main(Window):\n    pass\nenamldef Main(Window):\n",
        );
        let symbols = document_symbols(&snapshot);

        assert_eq!(symbols.len(), 2);
        assert_eq!(symbols[0].name, "Main");
        assert_eq!(symbols[1].name, "Main");
        assert_eq!(symbols[0].selection_range.start.line, 0);
        assert_eq!(symbols[1].selection_range.start.line, 2);
    }

    #[test]
    fn nested_definitions_are_not_top_level_symbols() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            3,
            "def outer():\n    def inner():\n        pass\n",
        );
        let symbols = document_symbols(&snapshot);

        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "outer");
    }
}
