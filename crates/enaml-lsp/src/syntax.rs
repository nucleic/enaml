use enaml_parser::Parse;
use enaml_syntax::{SyntaxKind, SyntaxNode};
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

pub fn direct_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    if matches!(
        node.kind(),
        SyntaxKind::StorageExpr | SyntaxKind::ConstExpr | SyntaxKind::AliasExpr
    ) {
        let mut saw_keyword = false;
        for element in node.children_with_tokens() {
            if let NodeOrToken::Token(token) = &element {
                if saw_keyword && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
                    return Some((token.text().to_string(), token.text_range()));
                }
                if matches!(token.text(), "attr" | "event" | "const" | "alias") {
                    saw_keyword = true;
                }
            }
        }
    }
    let mut saw_keyword = false;
    for element in node.children_with_tokens() {
        if let NodeOrToken::Token(token) = &element
            && matches!(
                token.text(),
                "enamldef"
                    | "template"
                    | "def"
                    | "async"
                    | "class"
                    | "attr"
                    | "event"
                    | "const"
                    | "alias"
                    | "func"
            )
        {
            saw_keyword = true;
            continue;
        }
        if let NodeOrToken::Token(token) = &element
            && saw_keyword
            && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
        {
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
        SyntaxKind::Param | SyntaxKind::VarargParam | SyntaxKind::KwargParam
    ) {
        candidates.push(node.clone());
    }
    candidates.extend(node.descendants().filter(|descendant| {
        matches!(
            descendant.kind(),
            SyntaxKind::Param | SyntaxKind::VarargParam | SyntaxKind::KwargParam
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
    let identifiers = node
        .children_with_tokens()
        .filter_map(|element| {
            if let NodeOrToken::Token(token) = element
                && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
            {
                Some((token.text().to_string(), token.text_range()))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    identifiers.first().cloned()
}

pub fn explicit_child_id(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let identifiers = node
        .children_with_tokens()
        .filter_map(|element| {
            if let NodeOrToken::Token(token) = element
                && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
            {
                Some((token.text().to_string(), token.text_range()))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    identifiers.get(1).cloned()
}

pub fn enaml_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let mut saw_keyword = false;
    for element in node.children_with_tokens() {
        if let NodeOrToken::Token(token) = element {
            if token.text() == "enamldef" {
                saw_keyword = true;
            } else if saw_keyword && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
            {
                return Some((token.text().to_string(), token.text_range()));
            }
        }
    }
    None
}

pub fn binding_lhs(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let mut name = String::new();
    let mut start = None;
    let mut end = None;
    for element in node.children_with_tokens() {
        match element {
            NodeOrToken::Token(token)
                if matches!(
                    token.kind(),
                    SyntaxKind::Ident | SyntaxKind::Keyword | SyntaxKind::Dot
                ) =>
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
        .map(|(start, end)| TextRange::new(start, end))?;
    (!name.is_empty()).then_some((name, range))
}

pub fn storage_kind(node: &SyntaxNode) -> Option<&'static str> {
    node.children_with_tokens().find_map(|element| {
        if let NodeOrToken::Token(token) = element {
            match token.text() {
                "attr" => Some("attr"),
                "event" => Some("event"),
                "const" => Some("const"),
                "alias" => Some("alias"),
                _ => None,
            }
        } else {
            None
        }
    })
}

pub fn explicit_self_member_ranges(root: &SyntaxNode) -> HashSet<TextRange> {
    let mut ranges = HashSet::new();
    for node in root
        .descendants()
        .filter(|node| node.kind() == SyntaxKind::AttrExpr)
    {
        let mut saw_self = false;
        for element in node.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element {
                if token.text() == "self" {
                    saw_self = true;
                } else if saw_self
                    && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                {
                    ranges.insert(token.text_range());
                }
            }
        }
    }
    ranges
}

pub fn source_fingerprint(uri: &str, text: &str, generation: i64) -> u64 {
    let mut hasher = DefaultHasher::new();
    uri.hash(&mut hasher);
    generation.hash(&mut hasher);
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
        source_fingerprint: source_fingerprint(snapshot.uri(), snapshot.text(), snapshot.version()),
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

pub fn records(parse: &Parse) -> Vec<OwnedSyntaxRecord> {
    let root = parse.syntax();
    let mut records = Vec::new();
    for node in root.descendants() {
        let kind = owned_kind(node.kind());
        if kind == OwnedSyntaxKind::Unknown {
            continue;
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
        let parent_range = node.parent().map(|parent| parent.text_range());
        records.push(OwnedSyntaxRecord {
            kind,
            name,
            range: node.text_range(),
            name_range,
            parent_range,
        });
    }
    records
}

pub fn resolve_pointer(
    snapshot: &DocumentSnapshot,
    pointer: &OwnedSyntaxPointer,
) -> Option<OwnedSyntaxRecord> {
    if pointer.uri != snapshot.uri()
        || pointer.generation != snapshot.version()
        || pointer.source_fingerprint
            != source_fingerprint(snapshot.uri(), snapshot.text(), snapshot.version())
    {
        return None;
    }
    records(snapshot.parse())
        .into_iter()
        .find(|record| record.range == pointer.range && record.kind == pointer.kind)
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
}
