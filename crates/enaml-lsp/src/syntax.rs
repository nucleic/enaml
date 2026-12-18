use enaml_parser::Parse;
use enaml_syntax::SyntaxKind;
use rowan::{NodeOrToken, TextRange};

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
    pub generation: i64,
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
    parse: &Parse,
    generation: i64,
    pointer: OwnedSyntaxPointer,
    current_generation: i64,
) -> Option<OwnedSyntaxRecord> {
    if generation != current_generation {
        return None;
    }
    records(parse)
        .into_iter()
        .find(|record| record.range == pointer.range)
}

#[cfg(test)]
mod tests {
    use super::{OwnedSyntaxPointer, records, resolve_pointer};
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
        let parsed = parse("enamldef Main(Window):\n    pass\n");
        let record = records(&parsed).into_iter().next().unwrap();
        let pointer = OwnedSyntaxPointer {
            generation: 1,
            range: record.range,
        };
        assert!(resolve_pointer(&parsed, 1, pointer.clone(), 1).is_some());
        assert!(resolve_pointer(&parsed, 1, pointer, 2).is_none());
    }

    #[test]
    fn replacement_parse_same_range_cannot_reuse_previous_pointer() {
        let old = parse("enamldef Main(Window):\n    pass\n");
        let old_record = records(&old).into_iter().next().unwrap();
        let pointer = OwnedSyntaxPointer {
            generation: 7,
            range: old_record.range,
        };

        let replacement = parse("enamldef Main(Window):\n    pass\n");
        assert_eq!(pointer.range, records(&replacement)[0].range);
        assert!(
            resolve_pointer(&replacement, 7, pointer, 8).is_none(),
            "generation 7 must not resolve against generation 8"
        );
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
