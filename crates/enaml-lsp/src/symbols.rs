use enaml_syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use rowan::{NodeOrToken, TextRange};
use std::collections::HashMap;

use crate::{
    queries::{DeclarationKind, query_rowan},
    snapshot::DocumentSnapshot,
    symbol_table::{PythonSymbolKind, SymbolTable, build_symbol_table_for_parse_root},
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
    PythonImport,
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
    declarations_by_range: HashMap<TextRange, SymbolIdentity>,
    declarations_by_scope_name: HashMap<(TextRange, String), Vec<SymbolIdentity>>,
    names_by_range: HashMap<TextRange, String>,
    scope_by_range: HashMap<TextRange, TextRange>,
    stable_identity_keys: HashMap<TextRange, String>,
    scope_parents: HashMap<TextRange, TextRange>,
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
        Self::for_parse(snapshot.parse())
    }

    pub fn for_symbol_table(parse: &enaml_parser::Parse, table: &SymbolTable) -> Self {
        Self::for_symbol_table_root(parse.syntax(), table)
    }

    pub fn for_symbol_table_root(root: SyntaxNode, table: &SymbolTable) -> Self {
        fn legacy_kind(kind: PythonSymbolKind) -> SymbolKind {
            match kind {
                PythonSymbolKind::EnamlComponent => SymbolKind::EnamlDef,
                PythonSymbolKind::EnamlTemplate => SymbolKind::Template,
                PythonSymbolKind::EnamlAttr => SymbolKind::Attribute,
                PythonSymbolKind::EnamlEvent => SymbolKind::Event,
                PythonSymbolKind::EnamlConst => SymbolKind::Const,
                PythonSymbolKind::EnamlAlias => SymbolKind::Alias,
                PythonSymbolKind::EnamlChild => SymbolKind::Child,
                PythonSymbolKind::EnamlFunction => SymbolKind::DeclarativeFunction,
                PythonSymbolKind::TemplateParameter => SymbolKind::TemplateParameter,
                PythonSymbolKind::Function => SymbolKind::PythonFunction,
                PythonSymbolKind::Class => SymbolKind::PythonClass,
                PythonSymbolKind::Argument => SymbolKind::PythonParameter,
                PythonSymbolKind::Import => SymbolKind::PythonImport,
                PythonSymbolKind::Assignment
                | PythonSymbolKind::Comprehension
                | PythonSymbolKind::ForTarget
                | PythonSymbolKind::WithTarget
                | PythonSymbolKind::ExceptionTarget
                | PythonSymbolKind::GeneratedId
                | PythonSymbolKind::TemplateArgument
                | PythonSymbolKind::EnamlOverride => SymbolKind::PythonLocal,
            }
        }

        let mut declarations = Vec::new();
        for symbol in &table.symbols {
            let scope_range = table
                .scopes
                .get(symbol.scope)
                .map(|scope| scope.range)
                .unwrap_or_else(|| root.text_range());
            declarations.push(SymbolDeclaration {
                name: symbol.name.clone(),
                name_range: symbol.declaration,
                identity: SymbolIdentity {
                    declaration_range: symbol.declaration,
                    scope_range,
                    kind: legacy_kind(symbol.kind),
                },
            });
        }
        declarations.sort_by_key(|declaration| {
            (
                u32::from(declaration.name_range.start()),
                u32::from(declaration.name_range.end()),
            )
        });

        let mut declarations_by_range = HashMap::new();
        let mut declarations_by_scope_name: HashMap<(TextRange, String), Vec<SymbolIdentity>> =
            HashMap::new();
        for declaration in &declarations {
            declarations_by_range.insert(declaration.name_range, declaration.identity.clone());
            declarations_by_scope_name
                .entry((declaration.identity.scope_range, declaration.name.clone()))
                .or_default()
                .push(declaration.identity.clone());
        }

        for symbol in &table.symbols {
            if !matches!(
                symbol.kind,
                PythonSymbolKind::Assignment
                    | PythonSymbolKind::ForTarget
                    | PythonSymbolKind::WithTarget
                    | PythonSymbolKind::ExceptionTarget
                    | PythonSymbolKind::Comprehension
            ) {
                continue;
            }
            let scope_range = table
                .scopes
                .get(symbol.scope)
                .map(|scope| scope.range)
                .unwrap_or_else(|| root.text_range());
            let canonical = declarations_by_scope_name
                .get(&(scope_range, symbol.name.clone()))
                .and_then(|identities| identities.first())
                .cloned();
            if let Some(canonical) = canonical {
                declarations_by_range.insert(symbol.declaration, canonical);
            }
        }

        for symbol in &table.symbols {
            if !matches!(
                symbol.kind,
                PythonSymbolKind::Assignment
                    | PythonSymbolKind::ForTarget
                    | PythonSymbolKind::WithTarget
                    | PythonSymbolKind::ExceptionTarget
                    | PythonSymbolKind::Comprehension
            ) {
                continue;
            }
            let scope_range = table
                .scopes
                .get(symbol.scope)
                .map(|scope| scope.range)
                .unwrap_or_else(|| root.text_range());
            let parameter_identity = table.symbols.iter().find_map(|candidate| {
                if candidate.scope == symbol.scope
                    && candidate.name == symbol.name
                    && candidate.kind == PythonSymbolKind::Argument
                    && candidate.declaration.start() <= symbol.declaration.start()
                {
                    Some(SymbolIdentity {
                        declaration_range: candidate.declaration,
                        scope_range,
                        kind: SymbolKind::PythonParameter,
                    })
                } else {
                    None
                }
            });
            if let Some(parameter_identity) = parameter_identity {
                declarations_by_range.insert(symbol.declaration, parameter_identity.clone());
                declarations_by_scope_name
                    .entry((scope_range, symbol.name.clone()))
                    .or_default()
                    .push(parameter_identity);
            }
        }

        let mut names_by_range = HashMap::new();
        for element in root.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element
                && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
            {
                names_by_range.insert(token.text_range(), token.text().to_string());
            }
        }

        let mut scope_by_range = HashMap::new();
        for (range, scope_index) in &table.token_scope_by_range {
            if let Some(scope) = table.scopes.get(*scope_index) {
                scope_by_range.insert(*range, scope.range);
            }
        }

        let mut stable_identity_keys = HashMap::new();
        for declaration in &declarations {
            let peers = declarations_by_scope_name
                .get(&(declaration.identity.scope_range, declaration.name.clone()))
                .map(Vec::as_slice)
                .unwrap_or_default();
            let ordinal = peers
                .iter()
                .position(|identity| {
                    identity.declaration_range == declaration.identity.declaration_range
                })
                .unwrap_or(0);
            stable_identity_keys.insert(
                declaration.name_range,
                format!("{:?}|{}", declaration.identity.kind, ordinal),
            );
        }
        for symbol in &table.symbols {
            if matches!(
                symbol.kind,
                PythonSymbolKind::Assignment
                    | PythonSymbolKind::ForTarget
                    | PythonSymbolKind::WithTarget
                    | PythonSymbolKind::ExceptionTarget
                    | PythonSymbolKind::Comprehension
            ) && table.symbols.iter().any(|candidate| {
                candidate.scope == symbol.scope
                    && candidate.name == symbol.name
                    && candidate.kind == PythonSymbolKind::Argument
            }) {
                stable_identity_keys.insert(
                    symbol.declaration,
                    format!("{:?}|{}", SymbolKind::PythonParameter, 0),
                );
            }
        }

        let mut scope_parents = HashMap::new();
        for scope in table.scopes.iter() {
            if let Some(parent) = scope.parent
                && let Some(parent_scope) = table.scopes.get(parent)
            {
                scope_parents.insert(scope.range, parent_scope.range);
            }
        }

        Self {
            declarations,
            declarations_by_range,
            declarations_by_scope_name,
            names_by_range,
            scope_by_range,
            stable_identity_keys,
            scope_parents,
        }
    }

    pub fn for_parse(parse: &enaml_parser::Parse) -> Self {
        let root = parse.syntax();
        let table = build_symbol_table_for_parse_root(root.clone());
        Self::for_symbol_table_root(root, &table)
    }

    #[allow(dead_code)]
    fn for_parse_legacy(parse: &enaml_parser::Parse) -> Self {
        let root = parse.syntax();
        let queries = query_rowan(parse);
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
                DeclarationKind::PythonParameter => SymbolKind::PythonParameter,
                DeclarationKind::Import => SymbolKind::PythonImport,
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
                        if declarations.iter().any(|existing| {
                            existing.name == name
                                && existing.identity.scope_range == scope_range
                                && existing.identity.kind == SymbolKind::PythonLocal
                        }) {
                            continue;
                        }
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
                            if declarations.iter().any(|existing| {
                                existing.name == name
                                    && existing.identity.scope_range == scope_range
                                    && existing.identity.kind == SymbolKind::PythonLocal
                            }) {
                                continue;
                            }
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
        let parameter_bindings = declarations
            .iter()
            .filter(|declaration| {
                matches!(
                    declaration.identity.kind,
                    SymbolKind::PythonParameter | SymbolKind::TemplateParameter
                )
            })
            .map(|declaration| {
                (
                    declaration.identity.scope_range,
                    declaration.name.clone(),
                    declaration.identity.clone(),
                )
            })
            .collect::<Vec<_>>();
        for declaration in &mut declarations {
            if declaration.identity.kind == SymbolKind::PythonLocal
                && let Some((_, _, parameter_identity)) =
                    parameter_bindings.iter().find(|(scope, name, _)| {
                        *scope == declaration.identity.scope_range && name == &declaration.name
                    })
            {
                declaration.identity = parameter_identity.clone();
            }
        }
        declarations.dedup_by(|left, right| {
            left.name == right.name
                && left.name_range == right.name_range
                && left.identity.kind == right.identity.kind
        });

        let mut declarations_by_range = HashMap::new();
        let mut declarations_by_scope_name: HashMap<(TextRange, String), Vec<SymbolIdentity>> =
            HashMap::new();
        let mut names_by_range = HashMap::new();
        for declaration in &declarations {
            declarations_by_range.insert(declaration.name_range, declaration.identity.clone());
            declarations_by_scope_name
                .entry((declaration.identity.scope_range, declaration.name.clone()))
                .or_default()
                .push(declaration.identity.clone());
        }
        for element in root.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element
                && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
            {
                names_by_range.insert(token.text_range(), token.text().to_string());
            }
        }
        let mut scope_by_range = HashMap::new();
        for element in root.descendants_with_tokens() {
            let NodeOrToken::Token(token) = element else {
                continue;
            };
            let mut scope_range = root.text_range();
            let mut parent = token.parent();
            while let Some(node) = parent {
                if is_lexical_scope(node.kind()) {
                    scope_range = node.text_range();
                    break;
                }
                parent = node.parent();
            }
            scope_by_range.insert(token.text_range(), scope_range);
        }

        let mut stable_identity_keys = HashMap::new();
        for declaration in &declarations {
            let peers = declarations_by_scope_name
                .get(&(declaration.identity.scope_range, declaration.name.clone()))
                .map(Vec::as_slice)
                .unwrap_or_default();
            let ordinal = peers
                .iter()
                .position(|identity| {
                    identity.declaration_range == declaration.identity.declaration_range
                })
                .unwrap_or(0);
            stable_identity_keys.insert(
                declaration.name_range,
                format!("{:?}|{}", declaration.identity.kind, ordinal),
            );
        }

        let mut scope_parents = HashMap::new();
        for scope in root
            .descendants()
            .filter(|node| is_lexical_scope(node.kind()))
        {
            let parent = scope
                .parent()
                .and_then(|mut node| {
                    while !is_lexical_scope(node.kind()) {
                        node = node.parent()?;
                    }
                    Some(node.text_range())
                })
                .filter(|parent_range| *parent_range != scope.text_range());
            if let Some(parent_range) = parent {
                scope_parents.insert(scope.text_range(), parent_range);
            }
        }

        Self {
            declarations,
            declarations_by_range,
            declarations_by_scope_name,
            names_by_range,
            scope_by_range,
            stable_identity_keys,
            scope_parents,
        }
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

    pub fn identity_for_range(&self, range: TextRange) -> Option<&SymbolIdentity> {
        self.declarations_by_range.get(&range)
    }

    pub fn resolve_name(
        &self,
        range: TextRange,
        name: &str,
        scope_range: TextRange,
    ) -> Option<SymbolIdentity> {
        if let Some(identity) = self.identity_for_range(range) {
            return Some(identity.clone());
        }
        let mut scope = Some(scope_range);
        let mut visited = Vec::new();
        while let Some(current_scope) = scope {
            if visited.contains(&current_scope) {
                break;
            }
            visited.push(current_scope);
            if let Some(identity) = self
                .declarations_by_scope_name
                .get(&(current_scope, name.to_string()))
                .and_then(|candidates| candidates.first())
            {
                return Some(identity.clone());
            }
            scope = self.scope_parents.get(&current_scope).copied();
        }
        None
    }

    pub fn resolve_range(&self, root: &SyntaxNode, range: TextRange) -> Option<SymbolIdentity> {
        if let Some(identity) = self.identity_for_range(range) {
            return Some(identity.clone());
        }
        let name = self.names_by_range.get(&range)?;
        let scope = self
            .scope_by_range
            .get(&range)
            .copied()
            .unwrap_or(root.text_range());
        self.resolve_name(range, name, scope)
    }

    pub fn resolve_token(&self, root: &SyntaxNode, token: &SyntaxToken) -> Option<SymbolIdentity> {
        self.resolve_range(root, token.text_range())
    }

    pub fn stable_identity_key(
        &self,
        range: TextRange,
        name: &str,
        scope_range: TextRange,
    ) -> Option<String> {
        if let Some(key) = self.stable_identity_keys.get(&range) {
            return Some(key.clone());
        }
        let identity = self.resolve_name(range, name, scope_range)?;
        self.stable_identity_keys
            .get(&identity.declaration_range)
            .cloned()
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
    fn duplicate_assignments_preserve_first_canonical_identity() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            3,
            "value = 1\nvalue = 2\nprint(value)\n",
        );
        let resolver = SymbolResolver::for_snapshot(&snapshot);
        let root = snapshot.parse().syntax();
        let first = occurrence_range(&snapshot, "value", 0);
        let second = occurrence_range(&snapshot, "value", 1);
        let use_range = occurrence_range(&snapshot, "value", 2);
        let first_identity = resolver.resolve_range(&root, first).unwrap();
        let second_identity = resolver.resolve_range(&root, second).unwrap();
        let use_identity = resolver.resolve_range(&root, use_range).unwrap();
        assert_eq!(first_identity, use_identity);
        assert_eq!(second_identity, use_identity);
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
