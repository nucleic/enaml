use enaml_parser::Parse;
use enaml_syntax::SyntaxKind;
use rowan::{NodeOrToken, TextRange};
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
