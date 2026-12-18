use enaml_syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use rowan::{NodeOrToken, TextRange};

use crate::{
    queries::{DeclarationKind, query_rowan},
    snapshot::DocumentSnapshot,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    EnamlDef,
    Template,
    Attribute,
    Event,
    Const,
    Alias,
    Child,
    DeclarativeFunction,
    TemplateParameter,
    PythonFunction,
    PythonClass,
    PythonParameter,
    PythonLocal,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SymbolIdentity {
    pub declaration_range: TextRange,
    pub scope_range: TextRange,
    pub kind: SymbolKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolDeclaration {
    pub name: String,
    pub name_range: TextRange,
    pub identity: SymbolIdentity,
}

#[derive(Debug, Clone)]
pub struct SymbolResolver {
    declarations: Vec<SymbolDeclaration>,
}

fn is_lexical_scope(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::EnamlDef
            | SyntaxKind::Template
            | SyntaxKind::ChildDef
            | SyntaxKind::DeclFunc
            | SyntaxKind::FunctionDef
            | SyntaxKind::AsyncFunctionDef
            | SyntaxKind::ClassDef
    )
}

fn smallest_scope(root: &SyntaxNode, range: TextRange) -> Option<TextRange> {
    root.descendants()
        .filter(|node| is_lexical_scope(node.kind()) && node.text_range().contains_range(range))
        .min_by_key(|node| {
            u32::from(node.text_range().end()) - u32::from(node.text_range().start())
        })
        .map(|node| node.text_range())
        .or_else(|| Some(root.text_range()))
}

fn direct_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
    node.children_with_tokens()
        .find_map(|element| match element {
            NodeOrToken::Token(token)
                if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                    && !matches!(
                        token.text(),
                        "enamldef"
                            | "template"
                            | "attr"
                            | "event"
                            | "const"
                            | "alias"
                            | "func"
                            | "async"
                            | "def"
                            | "class"
                    ) =>
            {
                Some((token.text().to_string(), token.text_range()))
            }
            _ => None,
        })
}

fn direct_parameter_name(node: &SyntaxNode) -> Option<(String, TextRange)> {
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

fn declaration_scope(root: &SyntaxNode, range: TextRange) -> TextRange {
    smallest_scope(root, range).unwrap_or_else(|| root.text_range())
}

fn target_names(node: &SyntaxNode) -> Vec<(String, TextRange)> {
    let mut result = Vec::new();
    for element in node.descendants_with_tokens() {
        let NodeOrToken::Token(token) = element else {
            continue;
        };
        if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
            result.push((token.text().to_string(), token.text_range()));
        }
    }
    result
}

impl SymbolResolver {
    pub fn for_snapshot(snapshot: &DocumentSnapshot) -> Self {
        let root = snapshot.parse().syntax();
        let queries = query_rowan(snapshot.parse());
        let mut declarations = Vec::new();

        for declaration in queries.declarations {
            let Some(name_range) = declaration.name_range else {
                continue;
            };
            let Some(name) = declaration.name else {
                continue;
            };
            let kind = match declaration.kind {
                DeclarationKind::EnamlDef => SymbolKind::EnamlDef,
                DeclarationKind::Template => SymbolKind::Template,
                DeclarationKind::Attr => SymbolKind::Attribute,
                DeclarationKind::Event => SymbolKind::Event,
                DeclarationKind::Const => SymbolKind::Const,
                DeclarationKind::Alias => SymbolKind::Alias,
                DeclarationKind::Child => SymbolKind::Child,
                DeclarationKind::DeclarativeFunction => SymbolKind::DeclarativeFunction,
                DeclarationKind::TemplateParameter => SymbolKind::TemplateParameter,
            };
            let scope_range = if matches!(kind, SymbolKind::Child) {
                root.descendants()
                    .find(|node| {
                        node.kind() == SyntaxKind::ChildDef
                            && node.text_range().contains_range(name_range)
                    })
                    .map(|node| node.text_range())
                    .unwrap_or_else(|| declaration_scope(&root, name_range))
            } else {
                declaration_scope(&root, name_range)
            };
            declarations.push(SymbolDeclaration {
                name,
                name_range,
                identity: SymbolIdentity {
                    declaration_range: name_range,
                    scope_range,
                    kind,
                },
            });
        }

        for parameter in queries.template_parameters {
            if let (Some(name), Some(name_range)) = (parameter.name, parameter.name_range) {
                let scope_range = declaration_scope(&root, name_range);
                declarations.push(SymbolDeclaration {
                    name,
                    name_range,
                    identity: SymbolIdentity {
                        declaration_range: name_range,
                        scope_range,
                        kind: SymbolKind::TemplateParameter,
                    },
                });
            }
        }

        for node in root.descendants() {
            match node.kind() {
                SyntaxKind::Param | SyntaxKind::VarargParam | SyntaxKind::KwargParam => {
                    if let Some((name, name_range)) = direct_parameter_name(&node) {
                        let scope_range = root
                            .descendants()
                            .filter(|scope| {
                                matches!(
                                    scope.kind(),
                                    SyntaxKind::FunctionDef
                                        | SyntaxKind::AsyncFunctionDef
                                        | SyntaxKind::DeclFunc
                                ) && scope.text_range().contains_range(name_range)
                            })
                            .min_by_key(|scope| {
                                u32::from(scope.text_range().end())
                                    - u32::from(scope.text_range().start())
                            })
                            .map(|scope| scope.text_range())
                            .unwrap_or_else(|| declaration_scope(&root, name_range));
                        declarations.push(SymbolDeclaration {
                            name,
                            name_range,
                            identity: SymbolIdentity {
                                declaration_range: name_range,
                                scope_range,
                                kind: SymbolKind::PythonParameter,
                            },
                        });
                    }
                }
                SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef => {
                    if let Some((name, name_range)) = direct_name(&node) {
                        let scope_range = declaration_scope(&root, name_range);
                        declarations.push(SymbolDeclaration {
                            name,
                            name_range,
                            identity: SymbolIdentity {
                                declaration_range: name_range,
                                scope_range,
                                kind: SymbolKind::PythonFunction,
                            },
                        });
                    }
                }
                SyntaxKind::ClassDef => {
                    if let Some((name, name_range)) = direct_name(&node) {
                        let scope_range = declaration_scope(&root, name_range);
                        declarations.push(SymbolDeclaration {
                            name,
                            name_range,
                            identity: SymbolIdentity {
                                declaration_range: name_range,
                                scope_range,
                                kind: SymbolKind::PythonClass,
                            },
                        });
                    }
                }
                SyntaxKind::Target => {
                    for (name, name_range) in target_names(&node) {
                        let scope_range = root
                            .descendants()
                            .filter(|scope| {
                                matches!(
                                    scope.kind(),
                                    SyntaxKind::FunctionDef
                                        | SyntaxKind::AsyncFunctionDef
                                        | SyntaxKind::ClassDef
                                        | SyntaxKind::EnamlDef
                                        | SyntaxKind::Template
                                ) && scope.text_range().contains_range(name_range)
                            })
                            .min_by_key(|scope| {
                                u32::from(scope.text_range().end())
                                    - u32::from(scope.text_range().start())
                            })
                            .map(|scope| scope.text_range())
                            .unwrap_or_else(|| root.text_range());
                        declarations.push(SymbolDeclaration {
                            name,
                            name_range,
                            identity: SymbolIdentity {
                                declaration_range: name_range,
                                scope_range,
                                kind: SymbolKind::PythonLocal,
                            },
                        });
                    }
                }
                SyntaxKind::AnnAssignStmt | SyntaxKind::AugAssignStmt => {
                    for target in node.descendants() {
                        if target.kind() != SyntaxKind::Target {
                            continue;
                        }
                        for (name, name_range) in target_names(&target) {
                            let scope_range = root
                                .descendants()
                                .filter(|scope| {
                                    matches!(
                                        scope.kind(),
                                        SyntaxKind::FunctionDef
                                            | SyntaxKind::AsyncFunctionDef
                                            | SyntaxKind::ClassDef
                                            | SyntaxKind::EnamlDef
                                            | SyntaxKind::Template
                                    ) && scope.text_range().contains_range(name_range)
                                })
                                .min_by_key(|scope| {
                                    u32::from(scope.text_range().end())
                                        - u32::from(scope.text_range().start())
                                })
                                .map(|scope| scope.text_range())
                                .unwrap_or_else(|| root.text_range());
                            declarations.push(SymbolDeclaration {
                                name,
                                name_range,
                                identity: SymbolIdentity {
                                    declaration_range: name_range,
                                    scope_range,
                                    kind: SymbolKind::PythonLocal,
                                },
                            });
                        }
                    }
                }
                _ => {}
            }
        }

        declarations.sort_by_key(|declaration| {
            (
                u32::from(declaration.name_range.start()),
                u32::from(declaration.name_range.end()),
            )
        });
        declarations.dedup_by(|left, right| {
            left.name == right.name
                && left.name_range == right.name_range
                && left.identity.kind == right.identity.kind
        });
        Self { declarations }
    }

    pub fn declarations(&self) -> &[SymbolDeclaration] {
        &self.declarations
    }

    pub fn declaration_for_range(&self, range: TextRange) -> Option<&SymbolDeclaration> {
        self.declarations
            .iter()
            .find(|declaration| declaration.name_range == range)
    }

    pub fn declaration_for_name(&self, name: &str) -> Option<&SymbolDeclaration> {
        self.declarations
            .iter()
            .find(|declaration| declaration.name == name)
    }

    pub fn resolve_range(&self, root: &SyntaxNode, range: TextRange) -> Option<SymbolIdentity> {
        if let Some(declaration) = self.declaration_for_range(range) {
            return Some(declaration.identity.clone());
        }

        let name = root
            .descendants_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) if token.text_range() == range => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .next()?;

        let occurrence_scope = smallest_scope(root, range);
        let mut candidates = self
            .declarations
            .iter()
            .filter(|declaration| declaration.name == name)
            .filter(|declaration| {
                u32::from(declaration.name_range.end()) <= u32::from(range.start())
            })
            .filter(|declaration| {
                occurrence_scope
                    .is_some_and(|scope| declaration.identity.scope_range.contains_range(scope))
                    || declaration.identity.scope_range.contains_range(range)
            })
            .collect::<Vec<_>>();

        candidates.sort_by_key(|declaration| {
            let scope_size = u32::from(declaration.identity.scope_range.end())
                - u32::from(declaration.identity.scope_range.start());
            let kind_priority = match declaration.identity.kind {
                SymbolKind::PythonParameter | SymbolKind::TemplateParameter => 0,
                SymbolKind::Child => 1,
                SymbolKind::Attribute
                | SymbolKind::Event
                | SymbolKind::Const
                | SymbolKind::Alias => 2,
                SymbolKind::PythonLocal => 3,
                _ => 4,
            };
            (
                scope_size,
                kind_priority,
                u32::MAX - u32::from(declaration.name_range.start()),
            )
        });

        candidates
            .first()
            .map(|declaration| declaration.identity.clone())
    }

    pub fn resolve_token(&self, root: &SyntaxNode, token: &SyntaxToken) -> Option<SymbolIdentity> {
        self.resolve_range(root, token.text_range())
    }

    pub fn stable_identity_key(&self, root: &SyntaxNode, range: TextRange) -> Option<String> {
        let identity = self.resolve_range(root, range)?;
        let mut peers = self
            .declarations
            .iter()
            .filter(|declaration| {
                declaration.identity.kind == identity.kind
                    && declaration.identity.scope_range == identity.scope_range
            })
            .collect::<Vec<_>>();
        peers.sort_by_key(|declaration| u32::from(declaration.name_range.start()));
        let ordinal = peers
            .iter()
            .position(|declaration| {
                declaration.identity.declaration_range == identity.declaration_range
            })
            .unwrap_or(0);
        Some(format!("{:?}|{}", identity.kind, ordinal))
    }

    pub fn identity_is_in_scope(&self, identity: &SymbolIdentity, range: TextRange) -> bool {
        identity.scope_range.contains_range(range)
    }
}

#[cfg(test)]
mod tests {
    use super::SymbolResolver;
    use crate::snapshot::DocumentSnapshot;
    use rowan::NodeOrToken;

    fn occurrence_range(
        snapshot: &DocumentSnapshot,
        text: &str,
        occurrence: usize,
    ) -> rowan::TextRange {
        snapshot
            .parse()
            .syntax()
            .descendants_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) if token.text() == text => Some(token.text_range()),
                _ => None,
            })
            .nth(occurrence)
            .expect("occurrence")
    }

    #[test]
    fn resolves_two_child_ids_as_distinct_scoped_identites() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef Main(Window):
    Label: title:
        text << title
    HGroup: title:
        text << title
"#,
        );
        let resolver = SymbolResolver::for_snapshot(&snapshot);
        let root = snapshot.parse().syntax();

        let first_use = occurrence_range(&snapshot, "title", 1);
        let second_use = occurrence_range(&snapshot, "title", 3);
        let first = resolver.resolve_range(&root, first_use).unwrap();
        let second = resolver.resolve_range(&root, second_use).unwrap();

        assert_ne!(first, second);
        assert_ne!(first.scope_range, second.scope_range);
    }

    #[test]
    fn resolves_function_parameters_and_python_locals() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            r#"def outer(argument):
    local_value = argument
    return local_value
"#,
        );
        let resolver = SymbolResolver::for_snapshot(&snapshot);
        let root = snapshot.parse().syntax();

        let argument_use = occurrence_range(&snapshot, "argument", 1);
        let local_use = occurrence_range(&snapshot, "local_value", 1);

        assert_eq!(
            resolver.resolve_range(&root, argument_use).unwrap().kind,
            super::SymbolKind::PythonParameter
        );
        assert_eq!(
            resolver.resolve_range(&root, local_use).unwrap().kind,
            super::SymbolKind::PythonLocal
        );
    }
}
