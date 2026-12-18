use enaml_syntax::SyntaxKind;
use enaml_syntax::SyntaxNode;
use rowan::{NodeOrToken, TextRange};
use tower_lsp::lsp_types::{
    DocumentSymbol, Position as LspPosition, Range as LspRange, SymbolKind,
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

fn first_direct_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let mut saw_keyword = false;
    for element in node.children_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
        if matches!(
            token.text(),
            "enamldef"
                | "template"
                | "def"
                | "class"
                | "async"
                | "attr"
                | "event"
                | "const"
                | "alias"
                | "func"
        ) {
            saw_keyword = true;
            continue;
        }
        if saw_keyword && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
            return Some((token.text().to_string(), token.text_range()));
        }
    }

    node.children_with_tokens()
        .find_map(|element| match element {
            NodeOrToken::Token(token)
                if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
            {
                Some((token.text().to_string(), token.text_range()))
            }
            _ => None,
        })
}

fn binding_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let mut name = String::new();
    let mut start = None;
    let mut end = None;
    for element in node.children_with_tokens() {
        match element {
            NodeOrToken::Token(token)
                if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Dot) =>
            {
                if start.is_none() {
                    start = Some(token.text_range().start());
                }
                end = Some(token.text_range().end());
                name.push_str(token.text());
            }
            NodeOrToken::Node(child) if child.kind() == SyntaxKind::OperatorExpr => break,
            _ => {}
        }
    }
    let range = start
        .zip(end)
        .map(|(start, end)| TextRange::new(start, end));
    let range = range?;
    if name.is_empty() {
        None
    } else {
        Some((name, range))
    }
}

fn child_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let identifiers = node
        .children_with_tokens()
        .filter_map(|element| match element {
            NodeOrToken::Token(token)
                if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
            {
                Some((token.text().to_string(), token.text_range()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    identifiers
        .get(1)
        .cloned()
        .or_else(|| identifiers.first().cloned())
}

fn direct_storage_keyword(node: &SyntaxNode) -> Option<&str> {
    for element in node.children_with_tokens() {
        if let NodeOrToken::Token(token) = element {
            match token.text() {
                "attr" => return Some("attr"),
                "event" => return Some("event"),
                _ => {}
            }
        }
    }
    None
}

#[allow(deprecated)]
fn symbol(
    index: &LineIndex,
    name: String,
    kind: SymbolKind,
    node_range: TextRange,
    name_range: Option<TextRange>,
    children: Option<Vec<DocumentSymbol>>,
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
        children,
    })
}

pub fn top_level_document_symbols(snapshot: &DocumentSnapshot) -> Vec<DocumentSymbol> {
    document_symbols(snapshot)
}

fn nested_children(index: &LineIndex, node: &SyntaxNode) -> Option<Vec<DocumentSymbol>> {
    let body = node.children().find(|child| {
        matches!(
            child.kind(),
            SyntaxKind::EnamlDefBody
                | SyntaxKind::TemplateBody
                | SyntaxKind::ChildDefBody
                | SyntaxKind::TemplateInstBody
                | SyntaxKind::Suite
        )
    })?;

    let mut result = Vec::new();
    for child in body.children() {
        let (name, kind, name_range, fallback) = match child.kind() {
            SyntaxKind::StorageExpr => {
                let kind = if direct_storage_keyword(&child) == Some("event") {
                    SymbolKind::EVENT
                } else {
                    SymbolKind::PROPERTY
                };
                let fallback = if kind == SymbolKind::EVENT {
                    "<event>"
                } else {
                    "<attr>"
                };
                let name = first_direct_name(&child);
                (
                    name.as_ref().map(|(name, _)| name.clone()),
                    kind,
                    name.as_ref().map(|(_, range)| *range),
                    fallback,
                )
            }
            SyntaxKind::ConstExpr => {
                let name = first_direct_name(&child);
                (
                    name.as_ref().map(|(name, _)| name.clone()),
                    SymbolKind::CONSTANT,
                    name.as_ref().map(|(_, range)| *range),
                    "<const>",
                )
            }
            SyntaxKind::AliasExpr => {
                let name = first_direct_name(&child);
                (
                    name.as_ref().map(|(name, _)| name.clone()),
                    SymbolKind::VARIABLE,
                    name.as_ref().map(|(_, range)| *range),
                    "<alias>",
                )
            }
            SyntaxKind::Binding | SyntaxKind::ExBinding => {
                let name = binding_name(&child);
                (
                    name.as_ref().map(|(name, _)| name.clone()),
                    SymbolKind::PROPERTY,
                    name.as_ref().map(|(_, range)| *range),
                    "<binding>",
                )
            }
            SyntaxKind::ChildDef => {
                let name = child_name(&child);
                (
                    name.as_ref().map(|(name, _)| name.clone()),
                    SymbolKind::CLASS,
                    name.as_ref().map(|(_, range)| *range),
                    "<child>",
                )
            }
            SyntaxKind::DeclFunc => {
                let name = first_direct_name(&child);
                (
                    name.as_ref().map(|(name, _)| name.clone()),
                    SymbolKind::FUNCTION,
                    name.as_ref().map(|(_, range)| *range),
                    "<func>",
                )
            }
            SyntaxKind::Template => {
                let name = first_direct_name(&child);
                (
                    name.as_ref().map(|(name, _)| name.clone()),
                    SymbolKind::FUNCTION,
                    name.as_ref().map(|(_, range)| *range),
                    "<template>",
                )
            }
            SyntaxKind::EnamlDef => {
                let name = first_direct_name(&child);
                (
                    name.as_ref().map(|(name, _)| name.clone()),
                    SymbolKind::CLASS,
                    name.as_ref().map(|(_, range)| *range),
                    "<enamldef>",
                )
            }
            _ => continue,
        };
        let name = name.unwrap_or_else(|| fallback.to_string());
        let children = nested_children(index, &child);
        if let Some(symbol) = symbol(index, name, kind, child.text_range(), name_range, children) {
            result.push(symbol);
        }
    }

    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

pub fn document_symbols(snapshot: &DocumentSnapshot) -> Vec<DocumentSymbol> {
    let index = LineIndex::new(snapshot.text());
    let root = snapshot.parse().syntax();
    let table = snapshot.analysis().symbol_table();
    let mut table_result = Vec::new();
    for table_symbol in &table.symbols {
        if table_symbol.scope != 0 {
            continue;
        }
        let (kind, node_kind) = match table_symbol.kind {
            crate::PythonSymbolKind::EnamlComponent => {
                (SymbolKind::CLASS, Some(SyntaxKind::EnamlDef))
            }
            crate::PythonSymbolKind::EnamlTemplate => {
                (SymbolKind::FUNCTION, Some(SyntaxKind::Template))
            }
            crate::PythonSymbolKind::Class => (SymbolKind::CLASS, Some(SyntaxKind::ClassDef)),
            crate::PythonSymbolKind::Function => {
                (SymbolKind::FUNCTION, Some(SyntaxKind::FunctionDef))
            }
            _ => continue,
        };
        let node_range = table
            .top_level_ranges
            .get(&table_symbol.declaration)
            .copied();
        let children = if let (Some(node_kind), Some(node_range)) = (node_kind, node_range)
            && table.nested_top_level_ranges.contains(&node_range)
        {
            root.descendants()
                .find(|node| node.text_range() == node_range)
                .and_then(|node| match node_kind {
                    SyntaxKind::EnamlDef | SyntaxKind::Template => nested_children(&index, &node),
                    _ => None,
                })
        } else {
            None
        };
        if let Some(document_symbol) = symbol(
            &index,
            table_symbol.name.clone(),
            kind,
            node_range.unwrap_or(TextRange::new(
                table_symbol.declaration.start(),
                table_symbol.declaration.end(),
            )),
            Some(table_symbol.declaration),
            children,
        ) {
            table_result.push(document_symbol);
        }
    }
    if !table_result.is_empty() {
        return table_result;
    }
    let module_item_list = root
        .children()
        .find(|node| node.kind() == SyntaxKind::ModuleItemList)
        .or_else(|| root.children().find(|node| node.kind() == SyntaxKind::Root));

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
            match node.kind() {
                SyntaxKind::EnamlDef | SyntaxKind::Template
                    if node.children().any(|child| {
                        matches!(
                            child.kind(),
                            SyntaxKind::EnamlDefBody
                                | SyntaxKind::TemplateBody
                                | SyntaxKind::ChildDefBody
                                | SyntaxKind::TemplateInstBody
                                | SyntaxKind::Suite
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
                                    | SyntaxKind::Template
                                    | SyntaxKind::TemplateInst
                                    | SyntaxKind::Binding
                                    | SyntaxKind::ExBinding
                            )
                        })
                    }) =>
                {
                    nested_children(&index, &node)
                }
                SyntaxKind::EnamlDef | SyntaxKind::Template => None,
                _ => None,
            },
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
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 1, source);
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

    #[test]
    fn enaml_bodies_create_nested_symbol_hierarchy() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            r#"enamldef MainWindow(Window):
    attr title: str
    event changed
    const suffix = "!"
    alias root: Label
    func update(self):
        pass
    Label: label_id:
        text << title
"#,
        );
        let symbols = document_symbols(&snapshot);

        assert_eq!(symbols.len(), 1);
        let children = symbols[0].children.as_ref().unwrap();
        assert_eq!(children.len(), 6);
        assert_eq!(children[0].name, "title");
        assert_eq!(children[0].kind, SymbolKind::PROPERTY);
        assert_eq!(children[1].name, "changed");
        assert_eq!(children[1].kind, SymbolKind::EVENT);
        assert_eq!(children[2].name, "suffix");
        assert_eq!(children[2].kind, SymbolKind::CONSTANT);
        assert_eq!(children[3].name, "root");
        assert_eq!(children[4].name, "update");
        assert_eq!(children[5].name, "label_id");
        assert_eq!(children[5].kind, SymbolKind::CLASS);
        let child_children = children[5].children.as_ref().unwrap();
        assert_eq!(child_children.len(), 1);
        assert_eq!(child_children[0].name, "text");
    }

    #[test]
    fn anonymous_child_uses_type_name_as_fallback() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            5,
            "enamldef MainWindow(Window):\n    Label:\n        pass\n",
        );
        let symbols = document_symbols(&snapshot);

        let children = symbols[0].children.as_ref().unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].name, "Label");
    }
}
