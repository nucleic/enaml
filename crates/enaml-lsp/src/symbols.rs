use enaml_syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use rowan::TextRange;
use std::collections::HashMap;

use crate::{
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

impl SymbolResolver {
    pub fn for_snapshot(snapshot: &DocumentSnapshot) -> Self {
        snapshot.analysis().resolver().clone()
    }

    pub fn for_symbol_table_root(table: &SymbolTable) -> Self {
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

        let root_range = table
            .scopes
            .first()
            .map(|scope| scope.range)
            .unwrap_or_else(|| TextRange::new(0.into(), 0.into()));
        let mut declarations = Vec::new();
        for symbol in &table.symbols {
            let scope_range = table
                .scopes
                .get(symbol.scope)
                .map(|scope| scope.range)
                .unwrap_or(root_range);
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
                .unwrap_or(root_range);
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
                .unwrap_or(root_range);
            let parameter_identity = table
                .symbols_by_scope_name
                .get(&(symbol.scope, symbol.name.clone()))
                .and_then(|indexes| {
                    indexes.iter().find_map(|index| {
                        let candidate = &table.symbols[*index];
                        (candidate.kind == PythonSymbolKind::Argument
                            && candidate.declaration.start() <= symbol.declaration.start())
                        .then_some(SymbolIdentity {
                            declaration_range: candidate.declaration,
                            scope_range,
                            kind: SymbolKind::PythonParameter,
                        })
                    })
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
        for token in &table.tokens {
            if matches!(token.kind, SyntaxKind::Ident | SyntaxKind::Keyword) {
                names_by_range.insert(token.range, token.text.clone());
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
            ) && table
                .symbols_by_scope_name
                .get(&(symbol.scope, symbol.name.clone()))
                .is_some_and(|indexes| {
                    indexes
                        .iter()
                        .any(|index| table.symbols[*index].kind == PythonSymbolKind::Argument)
                })
            {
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
        let table = build_symbol_table_for_parse_root(parse.syntax());
        Self::for_symbol_table_root(&table)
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
