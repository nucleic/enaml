use enaml_parser::Parse;
use enaml_syntax::{
    AliasExpr, AstNode, AsyncFunctionDef, Binding, ChildDef, ClassDef, ConstExpr, DeclFunc,
    EnamlDef, FunctionDef, StorageExpr, SyntaxKind, SyntaxNode, Template,
};
use rowan::{NodeOrToken, TextRange};
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::snapshot::DocumentSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OwnedSyntaxKind {
    EnamlDef,
    Template,
    Storage,
    Function,
    Class,
    Child,
    Parameter,
    Name,
    Target,
    Binding,
    Import,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedSyntaxPointer {
    pub uri: String,
    pub generation: i64,
    pub source_fingerprint: u64,
    pub kind: OwnedSyntaxKind,
    pub range: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedSyntaxRecord {
    pub kind: OwnedSyntaxKind,
    pub name: Option<String>,
    pub range: TextRange,
    pub name_range: Option<TextRange>,
    pub parent_range: Option<TextRange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentSyntaxRecord {
    pub kind: SyntaxKind,
    pub name: String,
    pub range: TextRange,
    pub name_range: Option<TextRange>,
    pub parent_range: Option<TextRange>,
    pub is_event: bool,
}

pub fn direct_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    if let Some(typed) = EnamlDef::cast(node.clone()) {
        if let Some(token) = typed.name() {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    if let Some(typed) = Template::cast(node.clone()) {
        if let Some(token) = typed.name() {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    if let Some(typed) = StorageExpr::cast(node.clone()) {
        if let Some(token) = typed.name() {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    if let Some(typed) = ConstExpr::cast(node.clone()) {
        if let Some(token) = typed.name() {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    if let Some(typed) = AliasExpr::cast(node.clone()) {
        if let Some(token) = typed.name() {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    if let Some(typed) = DeclFunc::cast(node.clone()) {
        if let Some(token) = typed.name() {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    if let Some(typed) = FunctionDef::cast(node.clone()) {
        if let Some(token) = typed.name() {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    if let Some(typed) = AsyncFunctionDef::cast(node.clone()) {
        if let Some(token) = typed.name() {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    if let Some(typed) = ClassDef::cast(node.clone()) {
        if let Some(token) = typed.name() {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    node.children_with_tokens().find_map(|element| {
        if let NodeOrToken::Token(token) = element
            && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
        {
            Some((token.text().to_string(), token.text_range()))
        } else {
            None
        }
    })
}

pub fn direct_parameter_names(node: &SyntaxNode) -> Vec<(String, TextRange)> {
    let mut names = Vec::new();
    let mut candidates = Vec::new();
    if matches!(
        node.kind(),
        SyntaxKind::Param
            | SyntaxKind::VarargParam
            | SyntaxKind::KwargParam
            | SyntaxKind::TemplateParam
    ) {
        candidates.push(node.clone());
    }
    candidates.extend(node.descendants().filter(|descendant| {
        matches!(
            descendant.kind(),
            SyntaxKind::Param
                | SyntaxKind::VarargParam
                | SyntaxKind::KwargParam
                | SyntaxKind::TemplateParam
        )
    }));
    for descendant in candidates {
        for element in descendant.children_with_tokens() {
            if let NodeOrToken::Token(token) = element
                && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                && !names.iter().any(|(_, range)| *range == token.text_range())
            {
                names.push((token.text().to_string(), token.text_range()));
            }
        }
    }
    names
}

pub fn bound_target_names(node: &SyntaxNode) -> Vec<(String, TextRange)> {
    let mut result = Vec::new();
    for name_node in node.descendants() {
        if name_node.kind() != SyntaxKind::NameExpr {
            continue;
        }
        if name_node.ancestors().skip(1).any(|ancestor| {
            matches!(
                ancestor.kind(),
                SyntaxKind::AttrExpr
                    | SyntaxKind::IndexExpr
                    | SyntaxKind::CallExpr
                    | SyntaxKind::SliceExpr
            )
        }) {
            continue;
        }
        if let Some((name, range)) = name_node.children_with_tokens().find_map(|element| {
            if let NodeOrToken::Token(token) = element
                && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
            {
                Some((token.text().to_string(), token.text_range()))
            } else {
                None
            }
        }) && !result.iter().any(|(_, existing)| *existing == range)
        {
            result.push((name, range));
        }
    }
    if result.is_empty() {
        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    if !result.iter().any(|(_, range)| *range == token.text_range()) {
                        result.push((token.text().to_string(), token.text_range()));
                    }
                }
                NodeOrToken::Node(child) if child.kind() == SyntaxKind::OperatorExpr => break,
                _ => {}
            }
        }
    }
    result
}

pub fn child_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let typed = ChildDef::cast(node.clone())?;
    typed
        .child_type()
        .map(|token| (token.text().to_string(), token.text_range()))
}

pub fn child_type_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    child_name(node)
}

pub fn explicit_child_id(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let typed = ChildDef::cast(node.clone())?;
    typed
        .child_id()
        .map(|token| (token.text().to_string(), token.text_range()))
}

pub fn enaml_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    EnamlDef::cast(node.clone())?
        .name()
        .map(|token| (token.text().to_string(), token.text_range()))
}

pub fn attached_enaml_id(node: &SyntaxNode) -> Option<(String, TextRange)> {
    EnamlDef::cast(node.clone())?
        .attached_id()
        .map(|token| (token.text().to_string(), token.text_range()))
}

pub fn enaml_base_name_ranges(node: &SyntaxNode) -> Vec<(String, TextRange)> {
    let Some(typed) = EnamlDef::cast(node.clone()) else {
        return Vec::new();
    };
    typed
        .bases()
        .into_iter()
        .map(|token| (token.text().to_string(), token.text_range()))
        .collect()
}

pub fn binding_lhs(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let typed = Binding::cast(node.clone())?;
    typed
        .target()
        .zip(typed.target_range())
        .map(|(target, range)| (target, range))
}

pub fn is_document_symbol_node(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::EnamlDef
            | SyntaxKind::Template
            | SyntaxKind::ClassDef
            | SyntaxKind::FunctionDef
            | SyntaxKind::AsyncFunctionDef
            | SyntaxKind::StorageExpr
            | SyntaxKind::ConstExpr
            | SyntaxKind::AliasExpr
            | SyntaxKind::ChildDef
            | SyntaxKind::DeclFunc
            | SyntaxKind::Binding
            | SyntaxKind::ExBinding
    )
}

pub fn document_record_for_node(node: &SyntaxNode) -> Option<DocumentSyntaxRecord> {
    if !is_document_symbol_node(node.kind()) {
        return None;
    }
    let fallback = match node.kind() {
        SyntaxKind::EnamlDef => "<enamldef>",
        SyntaxKind::Template => "<template>",
        SyntaxKind::ClassDef => "<class>",
        SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef => "<function>",
        SyntaxKind::StorageExpr => {
            if storage_kind(node) == Some("event") {
                "<event>"
            } else {
                "<attr>"
            }
        }
        SyntaxKind::ConstExpr => "<const>",
        SyntaxKind::AliasExpr => "<alias>",
        SyntaxKind::ChildDef => "<child>",
        SyntaxKind::DeclFunc => "<func>",
        SyntaxKind::Binding | SyntaxKind::ExBinding => "<binding>",
        _ => return None,
    };
    let name = match node.kind() {
        SyntaxKind::ChildDef => explicit_child_id(node).or_else(|| child_name(node)),
        SyntaxKind::Binding | SyntaxKind::ExBinding => binding_lhs(node),
        _ => direct_name(node),
    };
    let parent_range = node
        .ancestors()
        .skip(1)
        .find(|ancestor| {
            is_document_symbol_node(ancestor.kind()) || ancestor.kind() == SyntaxKind::TemplateInst
        })
        .map(|ancestor| ancestor.text_range());
    Some(DocumentSyntaxRecord {
        kind: node.kind(),
        name: name
            .as_ref()
            .map(|(name, _)| name.clone())
            .unwrap_or_else(|| fallback.to_string()),
        range: node.text_range(),
        name_range: name.map(|(_, range)| range),
        parent_range,
        is_event: node.kind() == SyntaxKind::StorageExpr && storage_kind(node) == Some("event"),
    })
}

pub fn storage_kind(node: &SyntaxNode) -> Option<&'static str> {
    StorageExpr::cast(node.clone()).and_then(|typed| typed.kind())
}

pub fn collect_explicit_self_member_ranges(node: &SyntaxNode, ranges: &mut HashSet<TextRange>) {
    if node.kind() != SyntaxKind::AttrExpr {
        return;
    }
    let mut saw_self = false;
    for element in node.descendants_with_tokens() {
        if let NodeOrToken::Token(token) = element {
            if token.text() == "self" {
                saw_self = true;
            } else if saw_self && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
                ranges.insert(token.text_range());
            }
        }
    }
}

pub fn is_plain_name_outside_attribute(node: &SyntaxNode) -> bool {
    if node.kind() != SyntaxKind::NameExpr {
        return false;
    }
    let mut ancestor = node.parent();
    while let Some(parent) = ancestor {
        if matches!(
            parent.kind(),
            SyntaxKind::StorageExpr
                | SyntaxKind::ConstExpr
                | SyntaxKind::AliasExpr
                | SyntaxKind::TemplateParam
                | SyntaxKind::TemplateParamList
                | SyntaxKind::Param
                | SyntaxKind::ParamList
                | SyntaxKind::Annotation
                | SyntaxKind::AnnAssignStmt
                | SyntaxKind::ClassDef
                | SyntaxKind::FunctionDef
                | SyntaxKind::AsyncFunctionDef
        ) {
            return false;
        }
        ancestor = parent.parent();
    }

    match node.parent() {
        Some(parent) if parent.kind() == SyntaxKind::AttrExpr => {
            let first_name = parent.descendants_with_tokens().find_map(|element| {
                if let NodeOrToken::Token(token) = element
                    && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                {
                    Some(token.text_range())
                } else {
                    None
                }
            });
            first_name == Some(node.text_range())
        }
        _ => true,
    }
}

pub fn source_fingerprint(uri: &str, text: &str, generation: i64, target_version: (u8, u8)) -> u64 {
    let mut hasher = DefaultHasher::new();
    uri.hash(&mut hasher);
    generation.hash(&mut hasher);
    target_version.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

pub fn make_pointer(
    snapshot: &DocumentSnapshot,
    kind: OwnedSyntaxKind,
    range: TextRange,
) -> OwnedSyntaxPointer {
    OwnedSyntaxPointer {
        uri: snapshot.uri().to_string(),
        generation: snapshot.version(),
        source_fingerprint: source_fingerprint(
            snapshot.uri(),
            snapshot.text(),
            snapshot.version(),
            snapshot.target_version(),
        ),
        kind,
        range,
    }
}

fn owned_kind(kind: SyntaxKind) -> OwnedSyntaxKind {
    match kind {
        SyntaxKind::EnamlDef => OwnedSyntaxKind::EnamlDef,
        SyntaxKind::Template => OwnedSyntaxKind::Template,
        SyntaxKind::StorageExpr | SyntaxKind::ConstExpr | SyntaxKind::AliasExpr => {
            OwnedSyntaxKind::Storage
        }
        SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef | SyntaxKind::DeclFunc => {
            OwnedSyntaxKind::Function
        }
        SyntaxKind::ClassDef => OwnedSyntaxKind::Class,
        SyntaxKind::ChildDef => OwnedSyntaxKind::Child,
        SyntaxKind::Param
        | SyntaxKind::VarargParam
        | SyntaxKind::KwargParam
        | SyntaxKind::TemplateParam => OwnedSyntaxKind::Parameter,
        SyntaxKind::NameExpr => OwnedSyntaxKind::Name,
        SyntaxKind::Target
        | SyntaxKind::ForStmt
        | SyntaxKind::AsyncForStmt
        | SyntaxKind::WithStmt
        | SyntaxKind::AsyncWithStmt
        | SyntaxKind::ExceptClause
        | SyntaxKind::ListComp
        | SyntaxKind::SetComp
        | SyntaxKind::DictComp
        | SyntaxKind::GeneratorExpr => OwnedSyntaxKind::Target,
        SyntaxKind::Binding | SyntaxKind::ExBinding | SyntaxKind::TemplateInstBinding => {
            OwnedSyntaxKind::Binding
        }
        SyntaxKind::ImportStmt => OwnedSyntaxKind::Import,
        _ => OwnedSyntaxKind::Unknown,
    }
}

pub fn record_for_node(node: &SyntaxNode) -> Option<OwnedSyntaxRecord> {
    let kind = owned_kind(node.kind());
    if kind == OwnedSyntaxKind::Unknown {
        return None;
    }
    let mut name = None;
    let mut name_range = None;
    for element in node.children_with_tokens() {
        if let NodeOrToken::Token(token) = element
            && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
        {
            if matches!(
                token.text(),
                "enamldef"
                    | "template"
                    | "attr"
                    | "event"
                    | "const"
                    | "alias"
                    | "func"
                    | "def"
                    | "class"
                    | "async"
                    | "for"
                    | "with"
                    | "as"
                    | "except"
                    | "import"
                    | "from"
            ) {
                continue;
            }
            name = Some(token.text().to_string());
            name_range = Some(token.text_range());
            break;
        }
    }
    Some(OwnedSyntaxRecord {
        kind,
        name,
        range: node.text_range(),
        name_range,
        parent_range: node.parent().map(|parent| parent.text_range()),
    })
}

pub fn records_from_root(root: &SyntaxNode) -> Vec<OwnedSyntaxRecord> {
    let mut records = Vec::new();
    for node in root.descendants() {
        if let Some(record) = record_for_node(&node) {
            records.push(record);
        }
    }
    records
}

pub fn records(parse: &Parse) -> Vec<OwnedSyntaxRecord> {
    records_from_root(&parse.syntax())
}

pub fn resolve_pointer(
    snapshot: &DocumentSnapshot,
    pointer: &OwnedSyntaxPointer,
) -> Option<OwnedSyntaxRecord> {
    if pointer.uri != snapshot.uri()
        || pointer.generation != snapshot.version()
        || pointer.source_fingerprint
            != source_fingerprint(
                snapshot.uri(),
                snapshot.text(),
                snapshot.version(),
                snapshot.target_version(),
            )
    {
        return None;
    }
    snapshot
        .analysis()
        .syntax_records()
        .iter()
        .find(|record| record.range == pointer.range && record.kind == pointer.kind)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::{OwnedSyntaxKind, make_pointer, records, resolve_pointer};
    use crate::DocumentSnapshot;
    use enaml_parser::parse;
    use enaml_syntax::SyntaxKind;

    #[test]
    fn direct_name_extracts_keyword_named_storage() {
        let parsed = parse("enamldef Main(Window):\n    attr event: str\n");
        let storage = parsed
            .syntax()
            .descendants()
            .find(|node| node.kind() == SyntaxKind::StorageExpr)
            .unwrap();
        let name = super::direct_name(&storage).unwrap();
        assert_eq!(name.0, "event");
    }

    #[test]
    fn facade_returns_owned_records_without_live_nodes() {
        let source = r#"enamldef Main(Window):
    attr title: str
    text << title
"#;
        let parsed = parse(source);
        let records = records(&parsed);
        assert!(
            records
                .iter()
                .any(|record| record.name.as_deref() == Some("Main"))
        );
        assert!(
            records
                .iter()
                .any(|record| record.name.as_deref() == Some("title"))
        );
        assert!(
            records
                .iter()
                .all(|record| record.range.start() <= record.range.end())
        );
    }

    #[test]
    fn stale_pointer_generation_is_rejected() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Stale.enaml",
            1,
            "enamldef Main(Window):\n    pass\n",
        );
        let record = records(snapshot.parse()).into_iter().next().unwrap();
        let pointer = make_pointer(&snapshot, OwnedSyntaxKind::EnamlDef, record.range);
        assert!(resolve_pointer(&snapshot, &pointer).is_some());

        let replacement = DocumentSnapshot::new(
            "file:///tmp/Stale.enaml",
            2,
            "enamldef Main(Window):\n    pass\n",
        );
        assert!(resolve_pointer(&replacement, &pointer).is_none());
    }

    #[test]
    fn replacement_parse_same_range_cannot_reuse_previous_pointer() {
        let old = DocumentSnapshot::new(
            "file:///tmp/Replacement.enaml",
            7,
            "enamldef Main(Window):\n    pass\n",
        );
        let old_record = records(old.parse()).into_iter().next().unwrap();
        let pointer = make_pointer(&old, OwnedSyntaxKind::EnamlDef, old_record.range);

        let replacement = DocumentSnapshot::new(
            "file:///tmp/Replacement.enaml",
            8,
            "enamldef Main(Window):\n    pass\n",
        );
        assert_eq!(pointer.range, records(replacement.parse())[0].range);
        assert!(resolve_pointer(&replacement, &pointer).is_none());
    }

    #[test]
    fn parser_retargeting_invalidates_otherwise_identical_pointer() {
        let original = DocumentSnapshot::new_with_target_version(
            "file:///tmp/RetargetPointer.enaml",
            4,
            "enamldef Main(Window):\n    pass\n",
            (3, 14),
        );
        let record = records(original.parse()).into_iter().next().unwrap();
        let pointer = make_pointer(&original, OwnedSyntaxKind::EnamlDef, record.range);

        let retargeted = DocumentSnapshot::new_with_target_version(
            "file:///tmp/RetargetPointer.enaml",
            4,
            "enamldef Main(Window):\n    pass\n",
            (3, 15),
        );
        assert_eq!(record.range, records(retargeted.parse())[0].range);
        assert!(resolve_pointer(&retargeted, &pointer).is_none());
    }

    #[test]
    fn malformed_and_duplicate_names_are_conservative() {
        let parsed = parse("enamldef Broken(\n");
        let records = records(&parsed);
        assert!(
            records
                .iter()
                .all(|record| record.name.is_some() || record.range.start() <= record.range.end())
        );

        let parsed = parse("enamldef Main(Window):\n    attr title: str\n    attr title: str\n");
        let title_records = super::records(&parsed)
            .into_iter()
            .filter(|record| record.name.as_deref() == Some("title"))
            .collect::<Vec<_>>();
        assert_eq!(title_records.len(), 2);
    }

    #[test]
    fn production_uses_one_typed_extractor_and_pointer_definition() {
        let parent_scope = include_str!("parent_scope.rs");
        let queries = include_str!("queries.rs");
        let symbols = include_str!("symbols.rs");
        let parent_matching = include_str!("parent_matching.rs");
        for source in [parent_scope, queries, symbols, parent_matching] {
            assert!(!source.contains("fn direct_name("));
            assert!(!source.contains("pub struct OwnedSyntaxPointer"));
        }
        let production_syntax = include_str!("syntax.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or_default();
        assert_eq!(
            production_syntax
                .matches("pub struct OwnedSyntaxPointer")
                .count(),
            1
        );
    }
}
