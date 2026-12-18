use enaml_parser::Parse;
use enaml_syntax::SyntaxKind;
use rowan::{NodeOrToken, TextRange};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeclarationKind {
    EnamlDef,
    Template,
    Attr,
    Event,
    Const,
    Alias,
    Child,
    DeclarativeFunction,
    TemplateParameter,
    PythonParameter,
    Import,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclarationQuery {
    pub kind: DeclarationKind,
    pub name: Option<String>,
    pub name_range: Option<TextRange>,
    pub node_range: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateParamQuery {
    pub name: Option<String>,
    pub name_range: Option<TextRange>,
    pub variadic: bool,
    pub node_range: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingQuery {
    pub lhs: Option<String>,
    pub lhs_range: Option<TextRange>,
    pub operator: Option<String>,
    pub operator_range: Option<TextRange>,
    pub rhs_range: Option<TextRange>,
    pub node_range: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowanQueries {
    pub declarations: Vec<DeclarationQuery>,
    pub bindings: Vec<BindingQuery>,
    pub template_parameters: Vec<TemplateParamQuery>,
}

fn direct_name(
    node: &rowan::SyntaxNode<enaml_syntax::EnamlLanguage>,
) -> Option<(String, TextRange)> {
    let mut saw_header_keyword = false;
    for element in node.children_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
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
        ) {
            saw_header_keyword = true;
            continue;
        }
        if saw_header_keyword && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    None
}

fn direct_parameter_name(
    node: &rowan::SyntaxNode<enaml_syntax::EnamlLanguage>,
) -> Option<(String, TextRange)> {
    for element in node.children_with_tokens() {
        match element {
            NodeOrToken::Token(token)
                if matches!(token.kind(), SyntaxKind::Colon | SyntaxKind::Equal) =>
            {
                break;
            }
            NodeOrToken::Node(_) => continue,
            NodeOrToken::Token(token)
                if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                    && !matches!(token.text(), "def" | "func" | "async") =>
            {
                return Some((token.text().to_string(), token.text_range()));
            }
            _ => {}
        }
    }
    None
}

fn direct_keyword(node: &rowan::SyntaxNode<enaml_syntax::EnamlLanguage>) -> Option<String> {
    node.children_with_tokens()
        .find_map(|element| match element {
            NodeOrToken::Token(token) => match token.text() {
                "attr" | "event" | "const" | "alias" => Some(token.text().to_string()),
                _ => None,
            },
            _ => None,
        })
}

fn import_names(node: &rowan::SyntaxNode<enaml_syntax::EnamlLanguage>) -> Vec<(String, TextRange)> {
    let tokens = node
        .descendants_with_tokens()
        .filter_map(|element| match element {
            NodeOrToken::Token(token) => Some((token.text().to_string(), token.text_range())),
            _ => None,
        })
        .collect::<Vec<_>>();
    if tokens.is_empty() {
        return Vec::new();
    }

    let import_index = match tokens.iter().position(|(name, _)| name == "import") {
        Some(index) => index,
        None => return Vec::new(),
    };
    let start = import_index + 1;
    let mut result = Vec::new();
    let mut segment: Vec<(String, TextRange)> = Vec::new();
    let mut segments = Vec::new();
    for token in tokens.iter().skip(start) {
        if token.0 == "," {
            segments.push(segment);
            segment = Vec::new();
        } else {
            segment.push(token.clone());
        }
    }
    segments.push(segment);

    for segment in segments {
        if let Some(as_index) = segment.iter().position(|(name, _)| name == "as")
            && let Some((name, range)) = segment.iter().skip(as_index + 1).find(|(name, _)| {
                name.chars()
                    .next()
                    .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
            })
        {
            result.push((name.clone(), *range));
            continue;
        }
        if let Some((name, range)) = segment.iter().find(|(name, _)| {
            name.chars()
                .next()
                .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
                && !matches!(name.as_str(), "lazy" | "from" | "import" | "as")
        }) {
            result.push((name.clone(), *range));
        }
    }
    result
}

fn binding_parts(node: &rowan::SyntaxNode<enaml_syntax::EnamlLanguage>) -> BindingQuery {
    let mut lhs = String::new();
    let mut lhs_start = None;
    let mut lhs_end = None;

    for element in node.children_with_tokens() {
        match element {
            NodeOrToken::Token(token)
                if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Dot) =>
            {
                if lhs_start.is_none() {
                    lhs_start = Some(token.text_range().start());
                }
                lhs_end = Some(token.text_range().end());
                lhs.push_str(token.text());
            }
            NodeOrToken::Node(child) if child.kind() == SyntaxKind::OperatorExpr => {
                break;
            }
            _ => {}
        }
    }

    let lhs_range = lhs_start
        .zip(lhs_end)
        .map(|(start, end)| TextRange::new(start, end));

    let mut operator = None;
    let mut operator_range = None;
    let mut rhs_range = None;
    for child in node.children() {
        if child.kind() != SyntaxKind::OperatorExpr {
            continue;
        }
        for element in child.children_with_tokens() {
            match element {
                NodeOrToken::Token(token)
                    if matches!(
                        token.kind(),
                        SyntaxKind::Equal
                            | SyntaxKind::LShift
                            | SyntaxKind::RShift
                            | SyntaxKind::Walrus
                            | SyntaxKind::ColonColon
                            | SyntaxKind::FatArrow
                    ) =>
                {
                    operator = Some(token.text().to_string());
                    operator_range = Some(token.text_range());
                }
                NodeOrToken::Node(expression)
                    if operator_range.is_some() && rhs_range.is_none() =>
                {
                    rhs_range = Some(expression.text_range());
                }
                _ => {}
            }
        }
        if rhs_range.is_none() {
            rhs_range = Some(child.text_range());
        }
    }

    BindingQuery {
        lhs: if lhs.is_empty() { None } else { Some(lhs) },
        lhs_range,
        operator,
        operator_range,
        rhs_range,
        node_range: node.text_range(),
    }
}

pub fn query_rowan(parse: &Parse) -> RowanQueries {
    let mut declarations = Vec::new();
    let mut bindings = Vec::new();
    let mut template_parameters = Vec::new();

    for node in parse.syntax().descendants() {
        match node.kind() {
            SyntaxKind::EnamlDef => {
                let name = direct_name(&node);
                declarations.push(DeclarationQuery {
                    kind: DeclarationKind::EnamlDef,
                    name: name.as_ref().map(|(name, _)| name.clone()),
                    name_range: name.as_ref().map(|(_, range)| *range),
                    node_range: node.text_range(),
                });
            }
            SyntaxKind::Template => {
                let name = direct_name(&node);
                declarations.push(DeclarationQuery {
                    kind: DeclarationKind::Template,
                    name: name.as_ref().map(|(name, _)| name.clone()),
                    name_range: name.as_ref().map(|(_, range)| *range),
                    node_range: node.text_range(),
                });
                for child in node.descendants() {
                    if child.kind() == SyntaxKind::TemplateParam {
                        let name = direct_parameter_name(&child);
                        let variadic = child.descendants_with_tokens().any(|element| {
                            matches!(
                                element,
                                NodeOrToken::Token(token)
                                    if token.kind() == SyntaxKind::Star
                            )
                        });
                        template_parameters.push(TemplateParamQuery {
                            name: name.as_ref().map(|(name, _)| name.clone()),
                            name_range: name.as_ref().map(|(_, range)| *range),
                            variadic,
                            node_range: child.text_range(),
                        });
                    }
                }
            }
            SyntaxKind::StorageExpr => {
                let name = direct_name(&node).or_else(|| {
                    let identifiers = node
                        .children_with_tokens()
                        .filter_map(|element| match element {
                            NodeOrToken::Token(token)
                                if matches!(
                                    token.kind(),
                                    SyntaxKind::Ident | SyntaxKind::Keyword
                                ) =>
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
                });
                declarations.push(DeclarationQuery {
                    kind: match direct_keyword(&node).as_deref() {
                        Some("event") => DeclarationKind::Event,
                        _ => DeclarationKind::Attr,
                    },
                    name: name.as_ref().map(|(name, _)| name.clone()),
                    name_range: name.as_ref().map(|(_, range)| *range),
                    node_range: node.text_range(),
                });
            }
            SyntaxKind::ConstExpr => {
                let name = direct_name(&node);
                declarations.push(DeclarationQuery {
                    kind: DeclarationKind::Const,
                    name: name.as_ref().map(|(name, _)| name.clone()),
                    name_range: name.as_ref().map(|(_, range)| *range),
                    node_range: node.text_range(),
                });
            }
            SyntaxKind::AliasExpr => {
                let name = direct_name(&node);
                declarations.push(DeclarationQuery {
                    kind: DeclarationKind::Alias,
                    name: name.as_ref().map(|(name, _)| name.clone()),
                    name_range: name.as_ref().map(|(_, range)| *range),
                    node_range: node.text_range(),
                });
            }
            SyntaxKind::ChildDef => {
                let mut identifiers =
                    node.children_with_tokens()
                        .filter_map(|element| match element {
                            NodeOrToken::Token(token)
                                if matches!(
                                    token.kind(),
                                    SyntaxKind::Ident | SyntaxKind::Keyword
                                ) =>
                            {
                                Some((token.text().to_string(), token.text_range()))
                            }
                            _ => None,
                        });
                let child_type = identifiers.next();
                let child_id = identifiers.next();
                if let Some(name) = child_id {
                    declarations.push(DeclarationQuery {
                        kind: DeclarationKind::Child,
                        name: Some(name.0),
                        name_range: Some(name.1),
                        node_range: node.text_range(),
                    });
                }
                let _ = child_type;
            }
            SyntaxKind::DeclFunc => {
                let name = direct_name(&node);
                declarations.push(DeclarationQuery {
                    kind: DeclarationKind::DeclarativeFunction,
                    name: name.as_ref().map(|(name, _)| name.clone()),
                    name_range: name.as_ref().map(|(_, range)| *range),
                    node_range: node.text_range(),
                });
            }
            SyntaxKind::Param | SyntaxKind::VarargParam | SyntaxKind::KwargParam => {
                if let Some((name, range)) = direct_parameter_name(&node) {
                    declarations.push(DeclarationQuery {
                        kind: DeclarationKind::PythonParameter,
                        name: Some(name),
                        name_range: Some(range),
                        node_range: node.text_range(),
                    });
                }
            }
            SyntaxKind::ImportStmt => {
                for (name, range) in import_names(&node) {
                    declarations.push(DeclarationQuery {
                        kind: DeclarationKind::Import,
                        name: Some(name),
                        name_range: Some(range),
                        node_range: node.text_range(),
                    });
                }
            }
            SyntaxKind::Binding | SyntaxKind::ExBinding | SyntaxKind::TemplateInstBinding => {
                bindings.push(binding_parts(&node));
            }
            _ => {}
        }
    }

    RowanQueries {
        declarations,
        bindings,
        template_parameters,
    }
}

#[cfg(test)]
mod tests {
    use super::{DeclarationKind, query_rowan};
    use enaml_parser::parse;

    #[test]
    fn snapshots_declarations_and_bindings_for_mixed_file() {
        let source = r#"enamldef MainWindow(Window):
    attr title: str
    event changed
    const suffix = "!"
    alias root: Label
    func update(self):
        pass
    Label: label_id:
        text << title

template Panel(item, *rest):
    const panel_title = "Panel"
"#;
        let queries = query_rowan(&parse(source));

        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::EnamlDef && query.name.as_deref() == Some("MainWindow")
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Attr && query.name.as_deref() == Some("title")
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Event && query.name.as_deref() == Some("changed")
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Const && query.name.as_deref() == Some("suffix")
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Alias && query.name.as_deref() == Some("root")
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::DeclarativeFunction
                && query.name.as_deref() == Some("update")
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Template && query.name.as_deref() == Some("Panel")
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Child && query.name.as_deref() == Some("label_id")
        }));
        assert!(queries.bindings.iter().any(|query| {
            query.lhs.as_deref() == Some("text") && query.operator.as_deref() == Some("<<")
        }));
        assert!(
            queries
                .template_parameters
                .iter()
                .any(|query| { query.name.as_deref() == Some("item") })
        );
        assert!(
            queries
                .template_parameters
                .iter()
                .any(|query| { query.name.as_deref() == Some("rest") && query.variadic })
        );
    }

    #[test]
    fn similarly_spelled_python_expression_is_not_a_declaration() {
        let source = "def attr(title):\n    return title.attr\n";
        let queries = query_rowan(&parse(source));

        assert!(!queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::EnamlDef
                || query.kind == DeclarationKind::Attr
                || query.kind == DeclarationKind::DeclarativeFunction
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::PythonParameter && query.name.as_deref() == Some("title")
        }));
        assert!(queries.bindings.is_empty());
    }

    #[test]
    fn incomplete_declarations_remain_queryable() {
        let source = "enamldef Main(Window):\n    Label: label_\n";
        let queries = query_rowan(&parse(source));

        assert!(
            queries
                .declarations
                .iter()
                .any(|query| { query.kind == DeclarationKind::EnamlDef })
        );
        assert!(
            queries
                .declarations
                .iter()
                .any(|query| { query.kind == DeclarationKind::Child })
        );
    }

    #[test]
    fn parameters_imports_and_explicit_child_ids_are_typed_declarations() {
        let source = r#"import os.path as osp
from package.module import Item as Renamed

def update(value: Renamed, default=osp):
    return value

enamldef Main(Window):
    Label:
        pass
    Label: explicit_id:
        pass
"#;
        let queries = query_rowan(&parse(source));

        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Import && query.name.as_deref() == Some("osp")
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Import && query.name.as_deref() == Some("Renamed")
                || query.kind == DeclarationKind::Import && query.name.as_deref() == Some("Renamed")
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::PythonParameter && query.name.as_deref() == Some("value")
        }));
        assert!(!queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::PythonParameter
                && matches!(query.name.as_deref(), Some("Renamed") | Some("osp"))
        }));
        assert!(queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Child && query.name.as_deref() == Some("explicit_id")
        }));
        assert!(!queries.declarations.iter().any(|query| {
            query.kind == DeclarationKind::Child && query.name.as_deref() == Some("Label")
        }));
    }

    #[test]
    fn annotation_and_default_names_are_not_parameters() {
        let source = "def update(annotation: Renamed, default=osp):\n    return annotation\n";
        let queries = query_rowan(&parse(source));
        let parameter_names = queries
            .declarations
            .iter()
            .filter(|query| query.kind == DeclarationKind::PythonParameter)
            .filter_map(|query| query.name.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(parameter_names, vec!["annotation", "default"]);
        assert!(!parameter_names.contains(&"Renamed"));
        assert!(!parameter_names.contains(&"osp"));
    }
}
