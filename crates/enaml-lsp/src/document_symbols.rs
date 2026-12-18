use enaml_syntax::SyntaxKind;
use rowan::TextRange;
use std::sync::Arc;
use tower_lsp::lsp_types::{
    DocumentSymbol, Position as LspPosition, Range as LspRange, SymbolKind,
};

use crate::database::{line_index, syntax_index};
use crate::{LineIndex, snapshot::DocumentSnapshot, syntax::DocumentSyntaxRecord};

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

fn document_symbol_kind(record: &DocumentSyntaxRecord) -> Option<SymbolKind> {
    match record.kind {
        SyntaxKind::EnamlDef | SyntaxKind::ClassDef | SyntaxKind::ChildDef => {
            Some(SymbolKind::CLASS)
        }
        SyntaxKind::Template
        | SyntaxKind::FunctionDef
        | SyntaxKind::AsyncFunctionDef
        | SyntaxKind::DeclFunc => Some(SymbolKind::FUNCTION),
        SyntaxKind::StorageExpr if record.is_event => Some(SymbolKind::EVENT),
        SyntaxKind::StorageExpr | SyntaxKind::Binding | SyntaxKind::ExBinding => {
            Some(SymbolKind::PROPERTY)
        }
        SyntaxKind::ConstExpr => Some(SymbolKind::CONSTANT),
        SyntaxKind::AliasExpr => Some(SymbolKind::VARIABLE),
        _ => None,
    }
}

fn document_symbol_from_record(
    index: &LineIndex,
    record: &DocumentSyntaxRecord,
    children_by_parent: &std::collections::HashMap<TextRange, Vec<&DocumentSyntaxRecord>>,
    include_children: bool,
) -> Option<DocumentSymbol> {
    let kind = document_symbol_kind(record)?;
    let children = if include_children {
        children_by_parent
            .get(&record.range)
            .map(|children| {
                children
                    .iter()
                    .filter_map(|child| {
                        document_symbol_from_record(index, child, children_by_parent, true)
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|children| !children.is_empty())
    } else {
        None
    };
    symbol(
        index,
        record.name.clone(),
        kind,
        record.range,
        record.name_range,
        children,
    )
}

fn build_document_symbols(
    index: &LineIndex,
    records: &[DocumentSyntaxRecord],
) -> Vec<DocumentSymbol> {
    let mut children_by_parent =
        std::collections::HashMap::<TextRange, Vec<&DocumentSyntaxRecord>>::new();
    for record in records {
        if let Some(parent) = record.parent_range {
            children_by_parent.entry(parent).or_default().push(record);
        }
    }
    records
        .iter()
        .filter(|record| {
            record.parent_range.is_none()
                && matches!(
                    record.kind,
                    SyntaxKind::EnamlDef
                        | SyntaxKind::Template
                        | SyntaxKind::ClassDef
                        | SyntaxKind::FunctionDef
                        | SyntaxKind::AsyncFunctionDef
                )
        })
        .filter_map(|record| {
            let include_children =
                matches!(record.kind, SyntaxKind::EnamlDef | SyntaxKind::Template);
            document_symbol_from_record(index, record, &children_by_parent, include_children)
        })
        .collect()
}

#[salsa::tracked(returns(clone), no_eq)]
fn cached_document_symbols(
    db: &dyn salsa::Database,
    text: Arc<String>,
    target_version: (u8, u8),
) -> Arc<Vec<DocumentSymbol>> {
    let index = line_index(db, Arc::clone(&text), ());
    let analysis = syntax_index(db, text, target_version);
    Arc::new(build_document_symbols(
        &index,
        &analysis.symbol_table().document_symbols,
    ))
}

pub fn document_symbols(snapshot: &DocumentSnapshot) -> Vec<DocumentSymbol> {
    snapshot
        .with_database(|db, text, target_version| cached_document_symbols(db, text, target_version))
        .as_ref()
        .clone()
}

#[cfg(test)]
mod tests {
    use super::{cached_document_symbols, document_symbols};
    use crate::document::DocumentStore;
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

    #[test]
    fn attached_definition_id_and_direct_child_outline_are_present() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Outline.enaml",
            6,
            r#"enamldef Main(Window): main:
    attr title: str
    Label: direct:
        pass
    HGroup:
        PushButton: nested:
            pass
"#,
        );
        let symbols = document_symbols(&snapshot);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "Main");
        let children = symbols[0].children.as_ref().unwrap();
        assert!(children.iter().any(|symbol| symbol.name == "direct"));
        assert!(children.iter().any(|symbol| symbol.name == "HGroup"));
        let hgroup = children
            .iter()
            .find(|symbol| symbol.name == "HGroup")
            .unwrap();
        assert!(
            hgroup
                .children
                .as_ref()
                .is_some_and(|nested| nested.iter().any(|symbol| symbol.name == "nested"))
        );
    }

    #[test]
    fn document_symbol_query_reuses_equal_source() {
        let store = DocumentStore::new();
        let first = store.snapshot("file:///First.enaml", 1, "class Main: pass\n");
        let second = store.snapshot("file:///Second.enaml", 1, "class Main: pass\n");

        let first_result =
            first.with_database(|db, text, target| cached_document_symbols(db, text, target));
        let second_result =
            second.with_database(|db, text, target| cached_document_symbols(db, text, target));

        assert!(std::sync::Arc::ptr_eq(&first_result, &second_result));
    }
}
