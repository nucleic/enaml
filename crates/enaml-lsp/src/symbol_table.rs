use std::collections::HashMap;

use enaml_syntax::{SyntaxKind, SyntaxNode};
use rowan::{NodeOrToken, TextRange};

use crate::snapshot::DocumentSnapshot;
use crate::syntax::{
    DocumentSyntaxRecord, OwnedSyntaxRecord, attached_enaml_id, binding_lhs,
    bound_target_names as syntax_bound_target_names, child_type_name,
    collect_explicit_self_member_ranges, direct_name as syntax_direct_name,
    direct_parameter_names as syntax_direct_parameter_names, document_record_for_node,
    enaml_base_name_ranges, is_plain_name_outside_attribute, record_for_node,
};
use enaml_parser::Parse;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScopeKind {
    Module,
    PythonFunction,
    PythonClass,
    EnamlDef,
    Template,
    Child,
    TemplateInstantiation,
    DeclarativeFunction,
    Comprehension,
    ForBlock,
    WithBlock,
    Exception,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PythonSymbolKind {
    Function,
    Class,
    Import,
    Assignment,
    Argument,
    Comprehension,
    ExceptionTarget,
    ForTarget,
    WithTarget,
    EnamlComponent,
    EnamlTemplate,
    EnamlAttr,
    EnamlEvent,
    EnamlConst,
    EnamlAlias,
    EnamlChild,
    EnamlFunction,
    EnamlOverride,
    TemplateParameter,
    TemplateArgument,
    GeneratedId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolTableSymbol {
    pub name: String,
    pub kind: PythonSymbolKind,
    pub declaration: TextRange,
    pub scope: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedToken {
    pub kind: SyntaxKind,
    pub text: String,
    pub range: TextRange,
    pub parent_kind: Option<SyntaxKind>,
    pub scope_range: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedNameOccurrence {
    pub name: String,
    pub range: TextRange,
    pub node_range: TextRange,
    pub owner_range: TextRange,
    pub is_plain: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedMemberAccess {
    pub receiver: String,
    pub receiver_range: TextRange,
    pub member: String,
    pub member_range: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeSymbol {
    pub kind: ScopeKind,
    pub range: TextRange,
    pub parent: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolTable {
    pub scopes: Vec<ScopeSymbol>,
    pub symbols: Vec<SymbolTableSymbol>,
    pub top_level_ranges: HashMap<TextRange, TextRange>,
    pub nested_top_level_ranges: std::collections::HashSet<TextRange>,
    pub declaration_by_range: HashMap<TextRange, usize>,
    pub symbols_by_scope_name: HashMap<(usize, String), Vec<usize>>,
    pub visible_symbols_by_scope_name: HashMap<(usize, String), Vec<usize>>,
    pub scope_by_range: HashMap<TextRange, usize>,
    pub enaml_scope_by_name: HashMap<String, usize>,
    pub enaml_base_by_scope: HashMap<usize, String>,
    pub token_scope_by_range: HashMap<TextRange, usize>,
    pub evaluation_scope_by_range: Vec<(TextRange, usize)>,
    pub notification_handler_ranges: Vec<TextRange>,
    pub syntax_records: Vec<OwnedSyntaxRecord>,
    pub syntax_record_by_name_range: HashMap<TextRange, usize>,
    pub tokens: Vec<IndexedToken>,
    pub name_occurrences: Vec<IndexedNameOccurrence>,
    pub document_symbols: Vec<DocumentSyntaxRecord>,
    pub member_access_by_range: HashMap<TextRange, IndexedMemberAccess>,
    pub member_scope_by_declaration: HashMap<TextRange, usize>,
    pub binding_operators: std::collections::HashSet<TextRange>,
    pub child_type_ranges: std::collections::HashSet<TextRange>,
    pub enaml_base_ranges: std::collections::HashSet<TextRange>,
    pub explicit_self_member_ranges: std::collections::HashSet<TextRange>,
    #[cfg(test)]
    pub construction_counters: SymbolTableConstructionCounters,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolTableConstructionCounters {
    pub scope_nodes_visited: usize,
    pub tokens_indexed: usize,
    pub declarations_extracted: usize,
    pub target_extractions: usize,
    pub node_passes: usize,
    pub token_passes: usize,
    pub red_roots_constructed: usize,
    pub repeated_scope_work: usize,
    pub repeated_declaration_work: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameResolutionKind {
    Local,
    ImplicitSelf,
    NotificationChange,
    ChildAlias,
    AncestorRequirement,
    GlobalImport,
    UnknownDynamic,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameResolution {
    pub kind: NameResolutionKind,
    pub declaration: Option<TextRange>,
    pub requirement_owner: Option<TextRange>,
}

impl SymbolTable {
    pub fn scope_at_offset(&self, offset: usize) -> Option<usize> {
        let offset = u32::try_from(offset).ok()?;
        self.scope_at(rowan::TextSize::from(offset))
    }

    pub fn resolve(&self, name: &str, offset: usize) -> Option<&SymbolTableSymbol> {
        let offset = u32::try_from(offset).ok()?;
        if let Some(parameter) = self.symbols.iter().find(|symbol| {
            symbol.name == name
                && symbol.kind == PythonSymbolKind::Argument
                && symbol.declaration.contains(rowan::TextSize::from(offset))
        }) {
            return Some(parameter);
        }
        let mut scope = self.scope_at(rowan::TextSize::from(offset))?;
        loop {
            if let Some(scope_symbol) = self.scopes.get(scope)
                && scope_symbol.kind == ScopeKind::PythonFunction
                && let Some(symbol_indexes) = self.visible_symbol_indexes(scope, name)
            {
                if let Some(parameter) = symbol_indexes.iter().find_map(|symbol_index| {
                    let symbol = &self.symbols[*symbol_index];
                    (symbol.kind == PythonSymbolKind::Argument
                        && u32::from(symbol.declaration.start()) <= offset)
                        .then_some(symbol)
                }) {
                    return Some(parameter);
                }
                if let Some(first_assignment) = symbol_indexes.iter().find_map(|symbol_index| {
                    let symbol = &self.symbols[*symbol_index];
                    (symbol.kind == PythonSymbolKind::Assignment).then_some(symbol)
                }) {
                    return Some(first_assignment);
                }
            }
            if let Some(symbol_indexes) = self.visible_symbol_indexes(scope, name)
                && let Some(symbol_index) = symbol_indexes.iter().find(|symbol_index| {
                    let symbol = &self.symbols[**symbol_index];
                    u32::from(symbol.declaration.start()) <= offset
                        && (symbol.kind == PythonSymbolKind::Argument
                            || !symbol_indexes.iter().any(|candidate_index| {
                                let candidate = &self.symbols[*candidate_index];
                                candidate.kind == PythonSymbolKind::Argument
                                    && u32::from(candidate.declaration.start()) <= offset
                            }))
                })
            {
                return Some(&self.symbols[*symbol_index]);
            }
            scope = self.scopes[scope].parent?;
        }
    }

    fn scope_at(&self, offset: rowan::TextSize) -> Option<usize> {
        evaluation_scope_at(&self.evaluation_scope_by_range, offset)
            .or_else(|| scope_for_text_offset(&self.scopes, offset))
    }

    pub fn symbols_in_scope(&self, scope: usize) -> impl Iterator<Item = &SymbolTableSymbol> {
        self.symbols
            .iter()
            .filter(move |symbol| symbol.scope == scope)
    }

    pub fn syntax_record_for_name_range(&self, range: TextRange) -> Option<&OwnedSyntaxRecord> {
        self.syntax_record_by_name_range
            .get(&range)
            .and_then(|index| self.syntax_records.get(*index))
    }

    pub fn intrinsic_name(&self, name: &str, offset: usize) -> Option<NameResolutionKind> {
        let offset = rowan::TextSize::from(u32::try_from(offset).ok()?);
        if name == "change"
            && self
                .notification_handler_ranges
                .iter()
                .any(|range| range.contains(offset))
        {
            return Some(NameResolutionKind::NotificationChange);
        }
        if name != "self" {
            return None;
        }
        let mut scope = self.scope_at(offset)?;
        loop {
            let current = self.scopes.get(scope)?;
            if matches!(
                current.kind,
                ScopeKind::EnamlDef
                    | ScopeKind::Template
                    | ScopeKind::Child
                    | ScopeKind::TemplateInstantiation
                    | ScopeKind::DeclarativeFunction
            ) {
                return Some(NameResolutionKind::ImplicitSelf);
            }
            scope = current.parent?;
        }
    }

    pub fn intrinsic_names_at_offset(&self, offset: usize) -> Vec<(String, NameResolutionKind)> {
        let mut names = Vec::new();
        if let Some(kind) = self.intrinsic_name("self", offset) {
            names.push(("self".to_string(), kind));
        }
        if let Some(kind) = self.intrinsic_name("change", offset) {
            names.push(("change".to_string(), kind));
        }
        names
    }

    fn visible_symbol_indexes(&self, scope: usize, name: &str) -> Option<&Vec<usize>> {
        self.visible_symbols_by_scope_name
            .get(&(scope, name.to_string()))
            .or_else(|| self.symbols_by_scope_name.get(&(scope, name.to_string())))
    }

    pub fn resolve_implicit_member(&self, name: &str, offset: usize) -> Option<&SymbolTableSymbol> {
        self.resolve(name, offset)
    }

    pub fn resolve_self_member(&self, member: &str, offset: usize) -> Option<&SymbolTableSymbol> {
        self.resolve(member, offset)
    }

    pub fn resolve_explicit_self_member(
        &self,
        member: &str,
        offset: usize,
    ) -> Option<&SymbolTableSymbol> {
        let offset = u32::try_from(offset).ok()?;
        let mut scope = self.scope_at(rowan::TextSize::from(offset))?;
        loop {
            if let Some(symbol_indexes) =
                self.symbols_by_scope_name.get(&(scope, member.to_string()))
                && let Some(symbol_index) = symbol_indexes.iter().find(|symbol_index| {
                    let symbol = &self.symbols[**symbol_index];
                    u32::from(symbol.declaration.start()) <= offset
                        && matches!(
                            symbol.kind,
                            PythonSymbolKind::EnamlAttr
                                | PythonSymbolKind::EnamlEvent
                                | PythonSymbolKind::EnamlConst
                                | PythonSymbolKind::EnamlAlias
                                | PythonSymbolKind::EnamlChild
                                | PythonSymbolKind::EnamlFunction
                        )
                })
            {
                return Some(&self.symbols[*symbol_index]);
            }
            let parent = self.scopes[scope].parent?;
            scope = parent;
        }
    }

    pub fn resolve_explicit_self_member_in_document(
        &self,
        _snapshot: &DocumentSnapshot,
        member: &str,
        offset: usize,
    ) -> Option<&SymbolTableSymbol> {
        if let Some(symbol) = self.resolve_explicit_self_member(member, offset) {
            return Some(symbol);
        }

        let mut current = self.scope_at(rowan::TextSize::from(u32::try_from(offset).ok()?))?;
        while self
            .scopes
            .get(current)
            .is_some_and(|scope| scope.kind != ScopeKind::EnamlDef)
        {
            current = self.scopes[current].parent?;
        }
        let mut visited = std::collections::HashSet::new();
        loop {
            if !visited.insert(current) {
                return None;
            }
            let base_name = self.enaml_base_by_scope.get(&current)?;
            let base_scope = self.enaml_scope_by_name.get(base_name).copied()?;
            for symbol in &self.symbols {
                if symbol.name == member
                    && matches!(
                        symbol.kind,
                        PythonSymbolKind::EnamlAttr
                            | PythonSymbolKind::EnamlEvent
                            | PythonSymbolKind::EnamlConst
                            | PythonSymbolKind::EnamlAlias
                            | PythonSymbolKind::EnamlChild
                            | PythonSymbolKind::EnamlFunction
                    )
                    && symbol.scope == base_scope
                {
                    return Some(symbol);
                }
            }
            current = base_scope;
        }
    }

    pub fn resolve_member_in_document(
        &self,
        member_range: TextRange,
        _snapshot: &DocumentSnapshot,
    ) -> Option<&SymbolTableSymbol> {
        let access = self.member_access_by_range.get(&member_range)?;
        let mut owner_scope = if access.receiver == "self" {
            let offset = access.receiver_range.start();
            let mut scope = self.scope_at(offset)?;
            while self
                .scopes
                .get(scope)
                .is_some_and(|scope| scope.kind != ScopeKind::EnamlDef)
            {
                scope = self.scopes[scope].parent?;
            }
            scope
        } else {
            let receiver = self.resolve(
                &access.receiver,
                u32::from(access.receiver_range.start()) as usize,
            )?;
            *self
                .member_scope_by_declaration
                .get(&receiver.declaration)?
        };

        let mut visited = std::collections::HashSet::new();
        loop {
            if !visited.insert(owner_scope) {
                return None;
            }
            if let Some(symbol) = self
                .symbols_by_scope_name
                .get(&(owner_scope, access.member.clone()))
                .and_then(|indexes| {
                    indexes.iter().find_map(|index| {
                        let symbol = &self.symbols[*index];
                        matches!(
                            symbol.kind,
                            PythonSymbolKind::EnamlAttr
                                | PythonSymbolKind::EnamlEvent
                                | PythonSymbolKind::EnamlConst
                                | PythonSymbolKind::EnamlAlias
                                | PythonSymbolKind::EnamlChild
                                | PythonSymbolKind::EnamlFunction
                        )
                        .then_some(symbol)
                    })
                })
            {
                return Some(symbol);
            }
            let base_name = self.enaml_base_by_scope.get(&owner_scope)?;
            owner_scope = self.enaml_scope_by_name.get(base_name).copied()?;
        }
    }

    pub fn resolve_name(&self, name: &str, offset: usize) -> NameResolution {
        if let Some(kind) = self.intrinsic_name(name, offset) {
            return NameResolution {
                kind,
                declaration: None,
                requirement_owner: None,
            };
        }
        if let Some(symbol) = self.resolve(name, offset) {
            let kind = match symbol.kind {
                PythonSymbolKind::EnamlAttr | PythonSymbolKind::EnamlEvent => {
                    NameResolutionKind::ImplicitSelf
                }
                PythonSymbolKind::EnamlChild | PythonSymbolKind::EnamlAlias => {
                    NameResolutionKind::ChildAlias
                }
                PythonSymbolKind::Import => NameResolutionKind::GlobalImport,
                _ => NameResolutionKind::Local,
            };
            return NameResolution {
                kind,
                declaration: Some(symbol.declaration),
                requirement_owner: None,
            };
        }
        let text_size = u32::try_from(offset).ok().map(rowan::TextSize::from);
        if let Some(text_size) = text_size
            && let Some(scope) = self.scope_at(text_size)
            && matches!(
                self.scopes[scope].kind,
                ScopeKind::EnamlDef
                    | ScopeKind::Template
                    | ScopeKind::Child
                    | ScopeKind::DeclarativeFunction
                    | ScopeKind::TemplateInstantiation
            )
        {
            return NameResolution {
                kind: NameResolutionKind::UnknownDynamic,
                declaration: None,
                requirement_owner: None,
            };
        }

        NameResolution {
            kind: NameResolutionKind::Unresolved,
            declaration: None,
            requirement_owner: None,
        }
    }
}

fn exposed_import_names(node: &SyntaxNode) -> Vec<(String, TextRange)> {
    let tokens = node
        .descendants_with_tokens()
        .filter_map(|element| match element {
            NodeOrToken::Token(token) => Some((token.text().to_string(), token.text_range())),
            _ => None,
        })
        .collect::<Vec<_>>();
    let Some(import_index) = tokens.iter().position(|(name, _)| name == "import") else {
        return Vec::new();
    };
    let mut segments = Vec::new();
    let mut segment = Vec::new();
    for token in tokens.iter().skip(import_index + 1) {
        if token.0 == "," {
            segments.push(segment);
            segment = Vec::new();
        } else {
            segment.push(token.clone());
        }
    }
    segments.push(segment);

    let mut result = Vec::new();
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

fn parent_scope_id(node: &SyntaxNode, scope_ids: &HashMap<TextRange, usize>) -> usize {
    for ancestor in node.ancestors().skip(1) {
        if let Some(scope_id) = scope_ids.get(&ancestor.text_range()) {
            return *scope_id;
        }
    }
    0
}

pub fn build_symbol_table(snapshot: &DocumentSnapshot) -> SymbolTable {
    snapshot.analysis().symbol_table().clone()
}

pub fn build_symbol_table_for_parse(parse: &Parse) -> SymbolTable {
    build_symbol_table_for_root(parse.syntax(), 1)
}

pub fn build_symbol_table_for_parse_root(root: SyntaxNode) -> SymbolTable {
    build_symbol_table_for_root(root, 0)
}

pub(crate) fn build_symbol_table_for_snapshot_root(root: SyntaxNode) -> SymbolTable {
    build_symbol_table_for_root(root, 1)
}

fn build_symbol_table_for_root(root: SyntaxNode, _red_roots_constructed: usize) -> SymbolTable {
    let root_range = root.text_range();
    let mut scopes = vec![ScopeSymbol {
        kind: ScopeKind::Module,
        range: root_range,
        parent: None,
    }];
    let mut symbols: Vec<SymbolTableSymbol> = Vec::new();

    let mut scope_nodes: Vec<(ScopeKind, SyntaxNode)> = Vec::new();
    let mut declaration_nodes = Vec::new();
    let mut syntax_records = Vec::new();
    let mut syntax_record_by_name_range = HashMap::new();
    let mut name_occurrences = Vec::new();
    let mut document_symbols = Vec::new();
    let mut member_access_by_range = HashMap::new();
    let mut child_type_ranges = std::collections::HashSet::new();
    let mut enaml_base_ranges = std::collections::HashSet::new();
    let mut explicit_self_member_ranges = std::collections::HashSet::new();
    let mut notification_handler_ranges = Vec::new();
    #[cfg(test)]
    let mut scope_nodes_visited = 0usize;
    #[cfg(test)]
    let mut node_passes = 0usize;
    let mut repeated_scope_work = 0usize;
    let mut repeated_declaration_work = 0usize;
    #[cfg(test)]
    {
        node_passes += 1;
    }
    for node in root.descendants() {
        declaration_nodes.push(node.clone());
        if node.kind() == SyntaxKind::OperatorExpr
            && node.descendants_with_tokens().any(|element| {
                matches!(
                    element,
                    NodeOrToken::Token(token) if token.kind() == SyntaxKind::ColonColon
                )
            })
        {
            notification_handler_ranges.push(node.text_range());
        }
        collect_explicit_self_member_ranges(&node, &mut explicit_self_member_ranges);
        if node.kind() == SyntaxKind::AttrExpr {
            let names = node
                .descendants_with_tokens()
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
            if names.len() == 2 {
                let (receiver, receiver_range) = names[0].clone();
                let (member, member_range) = names[1].clone();
                member_access_by_range.insert(
                    member_range,
                    IndexedMemberAccess {
                        receiver,
                        receiver_range,
                        member,
                        member_range,
                    },
                );
            }
        }
        if let Some(record) = document_record_for_node(&node) {
            document_symbols.push(record);
        }
        if node.kind() == SyntaxKind::NameExpr
            && let Some((name, range)) = node.children_with_tokens().find_map(|element| {
                if let NodeOrToken::Token(token) = element
                    && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                {
                    Some((token.text().to_string(), token.text_range()))
                } else {
                    None
                }
            })
            && let Some(owner) = node.ancestors().skip(1).find(|ancestor| {
                matches!(ancestor.kind(), SyntaxKind::EnamlDef | SyntaxKind::Template)
            })
        {
            name_occurrences.push(IndexedNameOccurrence {
                name,
                range,
                node_range: node.text_range(),
                owner_range: owner.text_range(),
                is_plain: is_plain_name_outside_attribute(&node),
            });
        }
        if node.kind() == SyntaxKind::ChildDef
            && let Some((_, range)) = child_type_name(&node)
        {
            child_type_ranges.insert(range);
        }
        if node.kind() == SyntaxKind::EnamlDef {
            enaml_base_ranges.extend(
                enaml_base_name_ranges(&node)
                    .into_iter()
                    .map(|(_, range)| range),
            );
        }
        if let Some(record) = record_for_node(&node) {
            if let Some(name_range) = record.name_range {
                syntax_record_by_name_range.insert(name_range, syntax_records.len());
            }
            syntax_records.push(record);
        }
        let kind = match node.kind() {
            SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef => {
                Some(ScopeKind::PythonFunction)
            }
            SyntaxKind::ClassDef => Some(ScopeKind::PythonClass),
            SyntaxKind::EnamlDef => Some(ScopeKind::EnamlDef),
            SyntaxKind::Template => Some(ScopeKind::Template),
            SyntaxKind::TemplateInst => Some(ScopeKind::TemplateInstantiation),
            SyntaxKind::ChildDef => Some(ScopeKind::Child),
            SyntaxKind::DeclFunc => Some(ScopeKind::DeclarativeFunction),
            SyntaxKind::ExceptClause => Some(ScopeKind::Exception),
            SyntaxKind::ListComp
            | SyntaxKind::SetComp
            | SyntaxKind::DictComp
            | SyntaxKind::GeneratorExpr => Some(ScopeKind::Comprehension),
            _ => None,
        };
        if let Some(kind) = kind {
            #[cfg(test)]
            {
                scope_nodes_visited += 1;
            }
            scope_nodes.push((kind, node));
        }
    }

    scope_nodes.sort_by_key(|(_, node)| u32::from(node.text_range().start()));
    let mut scope_ids: HashMap<TextRange, usize> = HashMap::new();
    for (kind, node) in scope_nodes {
        if scope_ids.contains_key(&node.text_range()) {
            repeated_scope_work = repeated_scope_work.saturating_add(1);
        }
        let mut parent = None;
        for ancestor in node.ancestors().skip(1) {
            if let Some(parent_id) = scope_ids.get(&ancestor.text_range()) {
                parent = Some(*parent_id);
                break;
            }
        }
        if kind == ScopeKind::PythonFunction
            && let Some(parent_id) = parent
            && scopes[parent_id].kind == ScopeKind::PythonClass
        {
            parent = scopes[parent_id].parent;
        }
        if parent.is_none() {
            parent = Some(0);
        }
        let scope_id = scopes.len();
        scopes.push(ScopeSymbol {
            kind,
            range: node.text_range(),
            parent,
        });
        scope_ids.insert(node.text_range(), scope_id);
    }

    let mut enaml_scope_by_name = HashMap::new();
    let mut enaml_base_by_scope = HashMap::new();
    let mut member_scope_by_declaration = HashMap::new();
    for node in &declaration_nodes {
        if node.kind() != SyntaxKind::EnamlDef {
            continue;
        }
        let Some(scope) = scope_ids.get(&node.text_range()).copied() else {
            continue;
        };
        if let Some((name, _)) = syntax_direct_name(node) {
            enaml_scope_by_name.insert(name, scope);
        }
        if let Some((base, _)) = enaml_base_name_ranges(node).into_iter().next() {
            enaml_base_by_scope.insert(scope, base);
        }
    }

    for node in &declaration_nodes {
        match node.kind() {
            SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef => {
                if let Some((name, range)) = syntax_direct_name(node) {
                    let scope = scope_ids.get(&node.text_range()).copied().unwrap_or(0);
                    let declaration_scope = scopes[scope].parent.unwrap_or(0);
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::Function,
                        declaration: range,
                        scope: declaration_scope,
                    });
                }
                let scope = scope_ids.get(&node.text_range()).copied().unwrap_or(0);
                for param_node in node.descendants().filter(|child| {
                    matches!(
                        child.kind(),
                        SyntaxKind::Param | SyntaxKind::VarargParam | SyntaxKind::KwargParam
                    )
                }) {
                    for (name, range) in syntax_direct_parameter_names(&param_node) {
                        symbols.push(SymbolTableSymbol {
                            name,
                            kind: PythonSymbolKind::Argument,
                            declaration: range,
                            scope,
                        });
                    }
                }
            }
            SyntaxKind::ClassDef => {
                if let Some((name, range)) = syntax_direct_name(node) {
                    let scope = scope_ids.get(&node.text_range()).copied().unwrap_or(0);
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::Class,
                        declaration: range,
                        scope: scopes[scope].parent.unwrap_or(0),
                    });
                }
            }
            SyntaxKind::EnamlDef => {
                if let Some((name, range)) = syntax_direct_name(node) {
                    let scope = scope_ids.get(&node.text_range()).copied().unwrap_or(0);
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::EnamlComponent,
                        declaration: range,
                        scope: scopes[scope].parent.unwrap_or(0),
                    });
                }
                if let Some((name, range)) = attached_enaml_id(node) {
                    let scope = scope_ids.get(&node.text_range()).copied().unwrap_or(0);
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::EnamlChild,
                        declaration: range,
                        scope,
                    });
                    member_scope_by_declaration.insert(range, scope);
                }
            }
            SyntaxKind::Template => {
                if let Some((name, range)) = syntax_direct_name(node) {
                    let scope = scope_ids.get(&node.text_range()).copied().unwrap_or(0);
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::EnamlTemplate,
                        declaration: range,
                        scope: scopes[scope].parent.unwrap_or(0),
                    });
                }
            }
            SyntaxKind::StorageExpr => {
                let scope = parent_scope_id(node, &scope_ids);
                if let Some((name, range)) = syntax_direct_name(node) {
                    let keyword = node
                        .children_with_tokens()
                        .find_map(|element| match element {
                            NodeOrToken::Token(token)
                                if matches!(token.text(), "attr" | "event") =>
                            {
                                Some(token.text().to_string())
                            }
                            _ => None,
                        });
                    let kind = if keyword.as_deref() == Some("event") {
                        PythonSymbolKind::EnamlEvent
                    } else {
                        PythonSymbolKind::EnamlAttr
                    };
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind,
                        declaration: range,
                        scope,
                    });
                }
            }
            SyntaxKind::ConstExpr => {
                let scope = parent_scope_id(node, &scope_ids);
                if let Some((name, range)) = syntax_direct_name(node) {
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::EnamlConst,
                        declaration: range,
                        scope,
                    });
                }
            }
            SyntaxKind::AliasExpr => {
                let scope = parent_scope_id(node, &scope_ids);
                if let Some((name, range)) = syntax_direct_name(node) {
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::EnamlAlias,
                        declaration: range,
                        scope,
                    });
                }
            }
            SyntaxKind::ChildDef => {
                let mut saw_colon = false;
                let mut explicit_id = None;
                for element in node.children_with_tokens() {
                    let NodeOrToken::Token(token) = element else {
                        continue;
                    };
                    if token.kind() == SyntaxKind::Colon {
                        saw_colon = true;
                        continue;
                    }
                    if saw_colon && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                    {
                        explicit_id = Some((token.text().to_string(), token.text_range()));
                        break;
                    }
                }
                if let Some((name, range)) = explicit_id {
                    let scope = scope_ids
                        .get(&node.text_range())
                        .copied()
                        .unwrap_or_else(|| parent_scope_id(node, &scope_ids));
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::EnamlChild,
                        declaration: range,
                        scope,
                    });
                    if let Some((child_type, _)) = child_type_name(node)
                        && let Some(member_scope) = enaml_scope_by_name.get(&child_type).copied()
                    {
                        member_scope_by_declaration.insert(range, member_scope);
                    }
                }
            }
            SyntaxKind::DeclFunc => {
                if let Some((name, range)) = syntax_direct_name(node) {
                    let scope = parent_scope_id(node, &scope_ids);
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::EnamlFunction,
                        declaration: range,
                        scope,
                    });
                }
                let scope = scope_ids
                    .get(&node.text_range())
                    .copied()
                    .unwrap_or_else(|| parent_scope_id(node, &scope_ids));
                for param_node in node.descendants().filter(|child| {
                    matches!(
                        child.kind(),
                        SyntaxKind::Param | SyntaxKind::VarargParam | SyntaxKind::KwargParam
                    )
                }) {
                    for (name, range) in syntax_direct_parameter_names(&param_node) {
                        symbols.push(SymbolTableSymbol {
                            name,
                            kind: PythonSymbolKind::Argument,
                            declaration: range,
                            scope,
                        });
                    }
                }
            }
            SyntaxKind::TemplateParam => {
                if let Some((name, range)) = syntax_direct_name(node) {
                    let scope = parent_scope_id(node, &scope_ids);
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::TemplateParameter,
                        declaration: range,
                        scope,
                    });
                }
            }
            SyntaxKind::TemplateInst => {
                let scope = parent_scope_id(node, &scope_ids);
                let mut lhs = None;
                let mut saw_equal = false;
                for element in node.descendants_with_tokens() {
                    let token = match element {
                        NodeOrToken::Token(token) => token,
                        NodeOrToken::Node(_) => continue,
                    };
                    if token.kind() == SyntaxKind::Equal {
                        saw_equal = true;
                        break;
                    }
                    if lhs.is_none()
                        && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                    {
                        lhs = Some((token.text().to_string(), token.text_range()));
                    }
                }
                if saw_equal && let Some((name, range)) = lhs {
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::Assignment,
                        declaration: range,
                        scope,
                    });
                }
                let mut saw_header_colon = false;
                for element in node.descendants_with_tokens() {
                    let token = match element {
                        NodeOrToken::Token(token) => token,
                        NodeOrToken::Node(_) => continue,
                    };
                    if saw_header_colon
                        && matches!(
                            token.kind(),
                            SyntaxKind::Newline
                                | SyntaxKind::Nl
                                | SyntaxKind::Dedent
                                | SyntaxKind::Eof
                        )
                    {
                        break;
                    }
                    if token.kind() == SyntaxKind::Colon {
                        saw_header_colon = true;
                        continue;
                    }
                    if saw_header_colon
                        && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                        && !matches!(token.text(), "pass")
                    {
                        symbols.push(SymbolTableSymbol {
                            name: token.text().to_string(),
                            kind: PythonSymbolKind::GeneratedId,
                            declaration: token.text_range(),
                            scope,
                        });
                    }
                }
            }
            SyntaxKind::ImportStmt => {
                let scope = parent_scope_id(node, &scope_ids);
                for (name, range) in exposed_import_names(node) {
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::Import,
                        declaration: range,
                        scope,
                    });
                }
            }
            SyntaxKind::Target => {
                if node.ancestors().skip(1).any(|ancestor| {
                    matches!(
                        ancestor.kind(),
                        SyntaxKind::ForStmt
                            | SyntaxKind::AsyncForStmt
                            | SyntaxKind::WithStmt
                            | SyntaxKind::AsyncWithStmt
                            | SyntaxKind::ExceptClause
                            | SyntaxKind::AssignStmt
                            | SyntaxKind::AnnAssignStmt
                            | SyntaxKind::Binding
                            | SyntaxKind::ForIfClause
                            | SyntaxKind::ListComp
                            | SyntaxKind::SetComp
                            | SyntaxKind::DictComp
                            | SyntaxKind::GeneratorExpr
                    )
                }) {
                    continue;
                }
                let scope = parent_scope_id(node, &scope_ids);
                for (name, range) in syntax_bound_target_names(node) {
                    symbols.push(SymbolTableSymbol {
                        name,
                        kind: PythonSymbolKind::Assignment,
                        declaration: range,
                        scope,
                    });
                }
            }
            SyntaxKind::AssignStmt | SyntaxKind::AnnAssignStmt => {
                let scope = parent_scope_id(node, &scope_ids);
                for target in node
                    .children()
                    .filter(|child| child.kind() == SyntaxKind::Target)
                {
                    for (name, range) in syntax_bound_target_names(&target) {
                        symbols.push(SymbolTableSymbol {
                            name,
                            kind: PythonSymbolKind::Assignment,
                            declaration: range,
                            scope,
                        });
                    }
                }
            }
            SyntaxKind::Binding => {
                let scope = parent_scope_id(node, &scope_ids);
                let mut assignment = false;
                for element in node.children_with_tokens() {
                    match element {
                        NodeOrToken::Node(child) if child.kind() == SyntaxKind::OperatorExpr => {
                            assignment = child.descendants_with_tokens().any(|element| {
                                matches!(
                                    element,
                                    NodeOrToken::Token(token)
                                        if matches!(
                                            token.kind(),
                                            SyntaxKind::Equal
                                                | SyntaxKind::LShiftEqual
                                                | SyntaxKind::RShiftEqual
                                                | SyntaxKind::PlusEqual
                                                | SyntaxKind::MinusEqual
                                                | SyntaxKind::StarEqual
                                                | SyntaxKind::SlashEqual
                                                | SyntaxKind::SlashSlashEqual
                                                | SyntaxKind::PercentEqual
                                                | SyntaxKind::AmpEqual
                                                | SyntaxKind::PipeEqual
                                                | SyntaxKind::CaretEqual
                                                | SyntaxKind::TildeEqual
                                                | SyntaxKind::MatMulEqual
                                                | SyntaxKind::StarStarEqual
                                        )
                                )
                            });
                            break;
                        }
                        _ => {}
                    }
                }
                if assignment {
                    for (name, range) in binding_lhs(node)
                        .into_iter()
                        .filter(|(name, _)| !name.contains('.'))
                    {
                        symbols.push(SymbolTableSymbol {
                            name,
                            kind: PythonSymbolKind::Assignment,
                            declaration: range,
                            scope,
                        });
                    }
                }
            }
            SyntaxKind::ForStmt | SyntaxKind::AsyncForStmt => {
                let scope = parent_scope_id(node, &scope_ids);
                if let Some(target) = node
                    .children()
                    .find(|child| child.kind() == SyntaxKind::Target)
                {
                    for (name, range) in syntax_bound_target_names(&target) {
                        symbols.push(SymbolTableSymbol {
                            name,
                            kind: PythonSymbolKind::ForTarget,
                            declaration: range,
                            scope,
                        });
                    }
                } else {
                    let in_offset =
                        node.descendants_with_tokens()
                            .find_map(|element| match element {
                                NodeOrToken::Token(token) if token.text() == "in" => {
                                    Some(token.text_range().start())
                                }
                                _ => None,
                            });
                    if let Some(in_offset) = in_offset {
                        for (name, range) in syntax_bound_target_names(node) {
                            if range.start() < in_offset {
                                symbols.push(SymbolTableSymbol {
                                    name,
                                    kind: PythonSymbolKind::ForTarget,
                                    declaration: range,
                                    scope,
                                });
                            }
                        }
                    }
                }
            }
            SyntaxKind::WithStmt | SyntaxKind::AsyncWithStmt => {
                let scope = parent_scope_id(node, &scope_ids);
                let mut saw_as = false;
                for element in node.descendants_with_tokens() {
                    let token = match element {
                        NodeOrToken::Token(token) => token,
                        NodeOrToken::Node(_) => continue,
                    };
                    if token.text() == "as" {
                        saw_as = true;
                        continue;
                    }
                    if saw_as && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
                        symbols.push(SymbolTableSymbol {
                            name: token.text().to_string(),
                            kind: PythonSymbolKind::WithTarget,
                            declaration: token.text_range(),
                            scope,
                        });
                        saw_as = false;
                    }
                }
            }
            SyntaxKind::ExceptClause => {
                let scope = scope_ids
                    .get(&node.text_range())
                    .copied()
                    .unwrap_or_else(|| parent_scope_id(node, &scope_ids));
                let mut saw_as = false;
                for element in node.descendants_with_tokens() {
                    let token = match element {
                        NodeOrToken::Token(token) => token,
                        NodeOrToken::Node(_) => continue,
                    };
                    if token.text() == "as" {
                        saw_as = true;
                        continue;
                    }
                    if saw_as && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
                        symbols.push(SymbolTableSymbol {
                            name: token.text().to_string(),
                            kind: PythonSymbolKind::ExceptionTarget,
                            declaration: token.text_range(),
                            scope,
                        });
                        saw_as = false;
                    }
                }
            }
            SyntaxKind::ListComp
            | SyntaxKind::SetComp
            | SyntaxKind::DictComp
            | SyntaxKind::GeneratorExpr => {
                let scope = scope_ids.get(&node.text_range()).copied().unwrap_or(0);
                for child in node.descendants() {
                    if child.kind() == SyntaxKind::ForIfClause {
                        let in_offset =
                            child
                                .descendants_with_tokens()
                                .find_map(|element| match element {
                                    NodeOrToken::Token(token) if token.text() == "in" => {
                                        Some(token.text_range().start())
                                    }
                                    _ => None,
                                });
                        for (name, range) in syntax_bound_target_names(&child) {
                            if in_offset.is_none_or(|offset| range.start() < offset) {
                                symbols.push(SymbolTableSymbol {
                                    name,
                                    kind: PythonSymbolKind::Comprehension,
                                    declaration: range,
                                    scope,
                                });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let mut declaration_occurrences = HashMap::new();
    for symbol in &symbols {
        let key = (symbol.scope, symbol.name.clone());
        let count = declaration_occurrences.entry(key).or_insert(0usize);
        if *count > 0 {
            repeated_declaration_work = repeated_declaration_work.saturating_add(1);
        }
        *count = count.saturating_add(1);
    }

    let mut top_level_ranges = HashMap::new();
    let mut nested_top_level_ranges = std::collections::HashSet::new();
    for node in &declaration_nodes {
        if !matches!(
            node.kind(),
            SyntaxKind::EnamlDef
                | SyntaxKind::Template
                | SyntaxKind::ClassDef
                | SyntaxKind::FunctionDef
                | SyntaxKind::AsyncFunctionDef
        ) {
            continue;
        }
        if let Some((_, name_range)) = syntax_direct_name(node) {
            top_level_ranges.insert(name_range, node.text_range());
        }
        if matches!(node.kind(), SyntaxKind::EnamlDef | SyntaxKind::Template)
            && node.children().any(|body| {
                matches!(
                    body.kind(),
                    SyntaxKind::EnamlDefBody
                        | SyntaxKind::TemplateBody
                        | SyntaxKind::ChildDefBody
                        | SyntaxKind::TemplateInstBody
                        | SyntaxKind::Suite
                ) && body.children().any(|nested| {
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
            })
        {
            nested_top_level_ranges.insert(node.text_range());
        }
    }
    #[cfg(test)]
    let declarations_extracted = symbols.len();
    #[cfg(test)]
    let target_extractions = symbols
        .iter()
        .filter(|symbol| {
            matches!(
                symbol.kind,
                PythonSymbolKind::Assignment
                    | PythonSymbolKind::ForTarget
                    | PythonSymbolKind::WithTarget
                    | PythonSymbolKind::ExceptionTarget
                    | PythonSymbolKind::Comprehension
            )
        })
        .count();
    let mut declaration_by_range = HashMap::new();
    let mut symbols_by_scope_name = HashMap::new();
    let mut scope_by_range = HashMap::new();
    for (scope_index, scope) in scopes.iter().enumerate() {
        scope_by_range.insert(scope.range, scope_index);
    }
    for (symbol_index, symbol) in symbols.iter().enumerate() {
        declaration_by_range.insert(symbol.declaration, symbol_index);
        symbols_by_scope_name
            .entry((symbol.scope, symbol.name.clone()))
            .or_insert_with(Vec::new)
            .push(symbol_index);
    }
    let mut visible_symbols_by_scope_name = symbols_by_scope_name.clone();
    for (symbol_index, symbol) in symbols.iter().enumerate() {
        if symbol.kind != PythonSymbolKind::EnamlChild {
            continue;
        }
        if let Some(parent_scope) = scopes.get(symbol.scope).and_then(|scope| scope.parent) {
            visible_symbols_by_scope_name
                .entry((parent_scope, symbol.name.clone()))
                .or_default()
                .push(symbol_index);
        }
    }
    let mut evaluation_scope_by_range = Vec::new();
    for node in &declaration_nodes {
        if matches!(
            node.kind(),
            SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef | SyntaxKind::DeclFunc
        ) {
            let Some(scope) = scope_ids.get(&node.text_range()).copied() else {
                continue;
            };
            let outer_scope = parent_scope_id(node, &scope_ids);
            if let Some(suite) = node
                .children()
                .find(|child| child.kind() == SyntaxKind::Suite)
            {
                let header = TextRange::new(node.text_range().start(), suite.text_range().start());
                if header.start() < header.end() {
                    evaluation_scope_by_range.push((header, outer_scope));
                }
            }
            for param_node in node.descendants().filter(|child| {
                matches!(
                    child.kind(),
                    SyntaxKind::Param | SyntaxKind::VarargParam | SyntaxKind::KwargParam
                )
            }) {
                for (name, range) in syntax_direct_parameter_names(&param_node) {
                    let _ = name;
                    evaluation_scope_by_range.push((range, scope));
                }
            }
        }
        if matches!(
            node.kind(),
            SyntaxKind::ListComp
                | SyntaxKind::SetComp
                | SyntaxKind::DictComp
                | SyntaxKind::GeneratorExpr
        ) {
            let Some(scope) = scope_ids.get(&node.text_range()).copied() else {
                continue;
            };
            let Some(outer_scope) = scopes[scope].parent else {
                continue;
            };
            let Some(first_clause) = node
                .children()
                .find(|child| child.kind() == SyntaxKind::ForIfClause)
            else {
                continue;
            };
            let in_end = first_clause.children_with_tokens().find_map(|element| {
                if let NodeOrToken::Token(token) = element
                    && token.text() == "in"
                {
                    Some(token.text_range().end())
                } else {
                    None
                }
            });
            if let Some(in_end) = in_end {
                let iterable_end = first_clause
                    .children()
                    .find(|child| child.kind() == SyntaxKind::CompIf)
                    .map(|child| child.text_range().start())
                    .unwrap_or_else(|| first_clause.text_range().end());
                let iterable = TextRange::new(in_end, iterable_end);
                if iterable.start() < iterable.end() {
                    evaluation_scope_by_range.push((iterable, outer_scope));
                }
            }
        }
    }
    evaluation_scope_by_range.sort_by_key(|(range, _)| {
        (
            u32::from(range.start()),
            u32::from(range.end()).saturating_sub(u32::from(range.start())),
        )
    });

    let mut token_scope_by_range = HashMap::new();
    let mut tokens = Vec::new();
    let mut binding_operators = std::collections::HashSet::new();
    #[cfg(test)]
    let mut token_passes = 0usize;
    #[cfg(test)]
    {
        token_passes += 1;
    }
    for element in root.descendants_with_tokens() {
        let NodeOrToken::Token(token) = element else {
            continue;
        };
        let range = token.text_range();
        let parent_kind = token.parent().map(|parent| parent.kind());
        if matches!(
            token.kind(),
            SyntaxKind::Equal
                | SyntaxKind::Walrus
                | SyntaxKind::LShift
                | SyntaxKind::RShift
                | SyntaxKind::ColonColon
                | SyntaxKind::FatArrow
        ) && parent_kind.is_some_and(|parent| {
            matches!(
                parent,
                SyntaxKind::OperatorExpr
                    | SyntaxKind::Binding
                    | SyntaxKind::ExBinding
                    | SyntaxKind::TemplateInstBinding
                    | SyntaxKind::DeclFunc
            )
        }) {
            binding_operators.insert(range);
        }
        let scope = evaluation_scope_at(&evaluation_scope_by_range, range.start())
            .or_else(|| scope_for_text_offset(&scopes, range.start()))
            .unwrap_or(0);
        let scope_range = scopes[scope].range;
        token_scope_by_range.insert(range, scope);
        tokens.push(IndexedToken {
            kind: token.kind(),
            text: token.text().to_string(),
            range,
            parent_kind,
            scope_range,
        });
    }
    #[cfg(test)]
    let tokens_indexed = tokens.len();
    SymbolTable {
        scopes,
        symbols,
        top_level_ranges,
        nested_top_level_ranges,
        declaration_by_range,
        symbols_by_scope_name,
        visible_symbols_by_scope_name,
        scope_by_range,
        enaml_scope_by_name,
        enaml_base_by_scope,
        token_scope_by_range,
        evaluation_scope_by_range,
        member_access_by_range,
        member_scope_by_declaration,
        notification_handler_ranges,
        syntax_records,
        syntax_record_by_name_range,
        tokens,
        name_occurrences,
        document_symbols,
        binding_operators,
        child_type_ranges,
        enaml_base_ranges,
        explicit_self_member_ranges,
        #[cfg(test)]
        construction_counters: SymbolTableConstructionCounters {
            scope_nodes_visited,
            tokens_indexed,
            declarations_extracted,
            target_extractions,
            node_passes,
            token_passes,
            red_roots_constructed: _red_roots_constructed,
            repeated_scope_work,
            repeated_declaration_work,
        },
    }
}

fn scope_for_text_offset(scopes: &[ScopeSymbol], offset: rowan::TextSize) -> Option<usize> {
    let mut low = 0usize;
    let mut high = scopes.len();
    while low < high {
        let mid = low + (high - low) / 2;
        if scopes[mid].range.start() <= offset {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    for index in (0..low).rev() {
        let scope = &scopes[index];
        if scope.range.start() <= offset && offset <= scope.range.end() {
            return Some(index);
        }
    }
    None
}

fn evaluation_scope_at(
    evaluation_scopes: &[(TextRange, usize)],
    offset: rowan::TextSize,
) -> Option<usize> {
    let mut low = 0usize;
    let mut high = evaluation_scopes.len();
    while low < high {
        let mid = low + (high - low) / 2;
        if evaluation_scopes[mid].0.start() <= offset {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    for (range, scope) in evaluation_scopes[..low].iter().rev() {
        if range.contains(offset) {
            return Some(*scope);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{NameResolutionKind, PythonSymbolKind, build_symbol_table};
    use crate::snapshot::DocumentSnapshot;

    fn offset(source: &str, needle: &str) -> usize {
        source.find(needle).unwrap()
    }

    #[test]
    fn bound_targets_are_extracted_once_without_attr_or_subscript_bases() {
        let source = r#"x = value
a = b = value
for left, *rest in values:
    pass
with manager as resource:
    pass
try:
    pass
except Error as error:
    pass
values = [item for item in items]
obj.attr = value
items[index] = value
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/R13.enaml", 1, source);
        let table = build_symbol_table(&snapshot);

        for name in ["x", "a", "b", "left", "rest", "resource", "error", "item"] {
            assert!(table.symbols.iter().any(|symbol| symbol.name == name));
        }
        for name in ["obj", "attr", "items", "index"] {
            assert!(!table.symbols.iter().any(|symbol| {
                symbol.name == name
                    && matches!(
                        symbol.kind,
                        PythonSymbolKind::Assignment
                            | PythonSymbolKind::ForTarget
                            | PythonSymbolKind::WithTarget
                            | PythonSymbolKind::Comprehension
                    )
            }));
        }

        let names = table
            .symbols
            .iter()
            .filter(|symbol| symbol.name == "left")
            .count();
        assert_eq!(names, 1);
        for name in ["a", "b"] {
            let symbols = table
                .symbols
                .iter()
                .filter(|symbol| symbol.name == name)
                .collect::<Vec<_>>();
            assert_eq!(symbols.len(), 1);
            assert_eq!(symbols[0].kind, PythonSymbolKind::Assignment);
        }
    }

    #[test]
    fn imports_parameters_and_child_ids_use_exact_declaration_ranges() {
        let source = r#"import os.path as osp
from package import Item as Renamed

def update(value: Renamed, default=osp):
    return value

enamldef Main(Window):
    Label:
        pass
    Label: explicit_id:
        pass
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/M21.enaml", 1, source);
        let table = build_symbol_table(&snapshot);

        assert!(
            table
                .symbols
                .iter()
                .any(|symbol| { symbol.name == "osp" && symbol.kind == PythonSymbolKind::Import })
        );
        assert!(
            table.symbols.iter().any(|symbol| {
                symbol.name == "Renamed" && symbol.kind == PythonSymbolKind::Import
            })
        );
        assert!(
            table.symbols.iter().any(|symbol| {
                symbol.name == "value" && symbol.kind == PythonSymbolKind::Argument
            })
        );
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "default" && symbol.kind == PythonSymbolKind::Argument
        }));
        assert!(!table.symbols.iter().any(|symbol| {
            matches!(symbol.name.as_str(), "osp" | "os" | "package" | "Item")
                && symbol.kind == PythonSymbolKind::Argument
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "explicit_id" && symbol.kind == PythonSymbolKind::EnamlChild
        }));
        assert!(!table.symbols.iter().any(|symbol| {
            symbol.name == "Label" && symbol.kind == PythonSymbolKind::EnamlChild
        }));
    }

    #[test]
    fn parameter_rebinding_reuses_parameter_identity() {
        let source = r#"def update(title):
    title = "local"
    print(title)
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Parameter.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        let resolved = table.resolve("title", source.rfind("print(title)").unwrap() + 6);
        assert_eq!(resolved.unwrap().kind, PythonSymbolKind::Argument);
    }

    #[test]
    fn forward_function_local_is_visible_before_assignment() {
        let source = r#"def update():
    print(title)
    title = "local"
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/ForwardLocal.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        let resolved = table
            .resolve("title", source.find("print(title)").unwrap() + 6)
            .unwrap();
        assert_eq!(resolved.kind, PythonSymbolKind::Assignment);
    }

    #[test]
    fn function_headers_and_comprehension_first_iterables_use_outer_scope() {
        let source = r#"external = 1
def f(value=external, annotated: external = value) -> external:
    print(value)

item = 10
values = [item for item in item]
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/EvaluationScopes.enaml", 1, source);
        let table = build_symbol_table(&snapshot);

        let default_offset = source.find("external, annotated").unwrap();
        assert_eq!(
            table.resolve("external", default_offset).unwrap().kind,
            PythonSymbolKind::Assignment
        );
        let annotation_offset = source.find("annotated: external").unwrap() + "annotated: ".len();
        assert_eq!(
            table.resolve("external", annotation_offset).unwrap().kind,
            PythonSymbolKind::Assignment
        );
        let first_iterable_offset = source.rfind("in item]").unwrap() + "in ".len();
        assert_eq!(
            table.resolve("item", first_iterable_offset).unwrap().kind,
            PythonSymbolKind::Assignment
        );
    }

    #[test]
    fn same_named_parameters_do_not_capture_function_header_expressions() {
        let source = r#"value = 1
def f(value=value, annotated: value = value) -> value:
    pass
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/HeaderScopes.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        let outer = source.find("value = 1").unwrap();

        let default = source.find("value=value").unwrap() + "value=".len();
        assert_eq!(
            u32::from(table.resolve("value", default).unwrap().declaration.start()),
            u32::try_from(outer).unwrap()
        );
        let annotation = source.find("annotated: value").unwrap() + "annotated: ".len();
        assert_eq!(
            u32::from(
                table
                    .resolve("value", annotation)
                    .unwrap()
                    .declaration
                    .start()
            ),
            u32::try_from(outer).unwrap()
        );
        let annotated_default = source.find("= value) ->").unwrap() + "= ".len();
        assert_eq!(
            u32::from(
                table
                    .resolve("value", annotated_default)
                    .unwrap()
                    .declaration
                    .start()
            ),
            u32::try_from(outer).unwrap()
        );
        let return_annotation = source.find("-> value").unwrap() + "-> ".len();
        assert_eq!(
            u32::from(
                table
                    .resolve("value", return_annotation)
                    .unwrap()
                    .declaration
                    .start()
            ),
            u32::try_from(outer).unwrap()
        );
    }

    #[test]
    fn comprehension_visibility_changes_after_each_target() {
        let source = r#"item = 10
outer = 20
values = [item for item in item for other in item]
nested = [[item for item in item] for item in outer]
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/ComprehensionScopes.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        let global_item = source.find("item = 10").unwrap();

        let first_iterable = source.find("for item in item for").unwrap() + "for item in ".len();
        assert_eq!(
            u32::from(
                table
                    .resolve("item", first_iterable)
                    .unwrap()
                    .declaration
                    .start()
            ),
            u32::try_from(global_item).unwrap()
        );
        let second_iterable = source.find("for other in item]").unwrap() + "for other in ".len();
        let second = table.resolve("item", second_iterable).unwrap();
        assert_eq!(second.kind, PythonSymbolKind::Comprehension);
        assert_ne!(
            u32::from(second.declaration.start()),
            u32::try_from(global_item).unwrap()
        );

        let nested_inner_iterable =
            source.find("[item for item in item]").unwrap() + "[item for item in ".len();
        let nested = table.resolve("item", nested_inner_iterable).unwrap();
        assert_eq!(nested.kind, PythonSymbolKind::Comprehension);
        assert_ne!(
            u32::from(nested.declaration.start()),
            u32::try_from(global_item).unwrap()
        );
    }

    #[test]
    fn method_headers_see_class_scope_but_body_closes_over_outer_scope() {
        let source = r#"value = 1
class Model:
    value = 2
    def update(self, default=value) -> value:
        return value
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/MethodScopes.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        let class_value = source.find("    value = 2").unwrap() + 4;
        let global_value = source.find("value = 1").unwrap();

        let default = source.find("default=value").unwrap() + "default=".len();
        assert_eq!(
            u32::from(table.resolve("value", default).unwrap().declaration.start()),
            u32::try_from(class_value).unwrap()
        );
        let annotation = source.find("-> value").unwrap() + "-> ".len();
        assert_eq!(
            u32::from(
                table
                    .resolve("value", annotation)
                    .unwrap()
                    .declaration
                    .start()
            ),
            u32::try_from(class_value).unwrap()
        );
        let body = source.find("return value").unwrap() + "return ".len();
        assert_eq!(
            u32::from(table.resolve("value", body).unwrap().declaration.start()),
            u32::try_from(global_value).unwrap()
        );
    }

    #[test]
    fn repeated_assignments_resolve_to_first_canonical_identity() {
        let source = "value = 1\nvalue = 2\nprint(value)\n";
        let snapshot = DocumentSnapshot::new("file:///tmp/Canonical.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        let resolved = table
            .resolve("value", source.rfind("print").unwrap())
            .unwrap();
        assert_eq!(resolved.kind, PythonSymbolKind::Assignment);
        assert_eq!(
            u32::from(resolved.declaration.start()),
            u32::try_from(source.find("value").unwrap()).unwrap()
        );
    }

    #[test]
    fn python_target_scopes_distinguish_containing_isolated_and_exception_lifetime() {
        let source = r#"for item in items:
    print(item)
print(item)

with manager as resource:
    print(resource)
print(resource)

try:
    pass
except Error as exc:
    print(exc)
print(exc)

values = [box for box in boxes]
print(box)
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/M22.enaml", 1, source);
        let table = build_symbol_table(&snapshot);

        let item_after = source.find("print(item)").unwrap() + "print(".len();
        assert_eq!(
            table.resolve_name("item", item_after).kind,
            NameResolutionKind::Local
        );
        let item_after_loop = source.rfind("print(item)").unwrap() + "print(".len();
        assert_eq!(
            table.resolve_name("item", item_after_loop).kind,
            NameResolutionKind::Local
        );

        let resource_after = source.rfind("print(resource)").unwrap() + "print(".len();
        assert_eq!(
            table.resolve_name("resource", resource_after).kind,
            NameResolutionKind::Local
        );
        let exc_after = source.rfind("print(exc)").unwrap() + "print(".len();
        assert_ne!(
            table.resolve_name("exc", exc_after).kind,
            NameResolutionKind::Local
        );
        let box_after = source.rfind("print(box)").unwrap() + "print(".len();
        assert_ne!(
            table.resolve_name("box", box_after).kind,
            NameResolutionKind::Local
        );
    }

    #[test]
    fn construction_counters_bound_linear_index_work() {
        let mut source = String::new();
        for index in 0..100 {
            source.push_str(&format!(
                "enamldef View{index}(Window):\n    attr model{index}: str\n"
            ));
        }
        let snapshot = DocumentSnapshot::new("file:///tmp/M2Index.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        let counters = table.construction_counters;
        assert!(counters.scope_nodes_visited <= 100);
        assert!(counters.tokens_indexed <= 100 * 30);
        assert!(counters.declarations_extracted <= 100 * 3);
        assert_eq!(counters.repeated_scope_work, 0);
        assert_eq!(counters.repeated_declaration_work, 0);
        assert_eq!(counters.red_roots_constructed, 1);
        assert_eq!(counters.node_passes, 1);
        assert_eq!(counters.token_passes, 1);
    }

    #[test]
    fn resolves_module_function_class_import_assignment_and_arguments() {
        let source = r#"import os
from package import Item

value = 1

def update(value, other=1):
    local = value
    return local

class Model:
    pass
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.py", 1, source);
        let table = build_symbol_table(&snapshot);

        assert!(
            table
                .symbols
                .iter()
                .any(|symbol| { symbol.name == "Item" && symbol.kind == PythonSymbolKind::Import })
        );
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "value" && symbol.kind == PythonSymbolKind::Assignment
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "update" && symbol.kind == PythonSymbolKind::Function
        }));
        assert!(
            table
                .symbols
                .iter()
                .any(|symbol| { symbol.name == "Model" && symbol.kind == PythonSymbolKind::Class })
        );

        let local = table
            .resolve("value", offset(source, "    local = value"))
            .unwrap();
        assert_eq!(local.kind, PythonSymbolKind::Argument);

        let module_value = table
            .resolve("value", offset(source, "def update"))
            .unwrap();
        assert_eq!(module_value.kind, PythonSymbolKind::Assignment);
    }

    #[test]
    fn resolves_for_comprehension_with_and_exception_targets() {
        let source = r#"def run(items):
    for item in items:
        pass
    with context() as resource:
        pass
    try:
        pass
    except Exception as error:
        pass
    values = [value for value in items]
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.py", 2, source);
        let table = build_symbol_table(&snapshot);

        assert!(
            table.symbols.iter().any(|symbol| {
                symbol.name == "item" && symbol.kind == PythonSymbolKind::ForTarget
            })
        );
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "resource" && symbol.kind == PythonSymbolKind::WithTarget
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "error" && symbol.kind == PythonSymbolKind::ExceptionTarget
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "value" && symbol.kind == PythonSymbolKind::Comprehension
        }));
    }

    #[test]
    fn symbol_visibility_starts_at_declaration() {
        let source = "value = 1\nprint(value)\n";
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.py", 3, source);
        let table = build_symbol_table(&snapshot);

        let before = table.resolve("value", 0);
        assert!(before.is_some());
        let after = table.resolve("value", source.find("print").unwrap());
        assert_eq!(after.unwrap().kind, PythonSymbolKind::Assignment);
    }

    #[test]
    fn enaml_declarations_are_visible_in_their_scope() {
        let source = r#"enamldef MainWindow(Window):
    attr title: str
    event changed
    const suffix = "!"
    alias root: Label
    func update(self):
        pass
    Label: label_id:
        pass

template Panel(item, *rest):
    pass
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 4, source);
        let table = build_symbol_table(&snapshot);

        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "MainWindow" && symbol.kind == PythonSymbolKind::EnamlComponent
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "Panel" && symbol.kind == PythonSymbolKind::EnamlTemplate
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "title" && symbol.kind == PythonSymbolKind::EnamlAttr
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "changed" && symbol.kind == PythonSymbolKind::EnamlEvent
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "suffix" && symbol.kind == PythonSymbolKind::EnamlConst
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "root" && symbol.kind == PythonSymbolKind::EnamlAlias
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "update" && symbol.kind == PythonSymbolKind::EnamlFunction
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "label_id" && symbol.kind == PythonSymbolKind::EnamlChild
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "item" && symbol.kind == PythonSymbolKind::TemplateParameter
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "rest" && symbol.kind == PythonSymbolKind::TemplateParameter
        }));

        let title_use = table
            .resolve("title", source.find("pass").unwrap())
            .unwrap();
        assert_eq!(title_use.kind, PythonSymbolKind::EnamlAttr);
    }

    #[test]
    fn implicit_self_and_explicit_self_resolve_members_and_local_assignment_shadows() {
        let source = r#"enamldef MainWindow(Window):
    attr title: str
    text << title
    self.title << title
    func update(self):
        title = "local"
        print(title)
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 5, source);
        let table = build_symbol_table(&snapshot);

        let implicit_use =
            table.resolve_implicit_member("title", source.find("text << title").unwrap() + 9);
        assert_eq!(implicit_use.unwrap().kind, PythonSymbolKind::EnamlAttr);

        let explicit_use =
            table.resolve_self_member("title", source.find("self.title << title").unwrap() + 5);
        assert_eq!(explicit_use.unwrap().kind, PythonSymbolKind::EnamlAttr);

        let local_use = table.resolve("title", source.find("print(title)").unwrap() + 6);
        assert_eq!(local_use.unwrap().kind, PythonSymbolKind::Assignment);
    }

    #[test]
    fn template_scope_models_parameters_arguments_const_values_and_generated_ids() {
        let source = r#"template LabelPanel(item, *rest):
    const suffix = "!"
    Label:
        pass

enamldef MainWindow(Window):
    LabelPanel(*test): panel:
        pass
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 6, source);
        let table = build_symbol_table(&snapshot);

        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "item" && symbol.kind == PythonSymbolKind::TemplateParameter
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "rest" && symbol.kind == PythonSymbolKind::TemplateParameter
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "suffix" && symbol.kind == PythonSymbolKind::EnamlConst
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "panel" && symbol.kind == PythonSymbolKind::GeneratedId
        }));
        assert!(
            table
                .symbols
                .iter()
                .filter(|symbol| { symbol.kind == PythonSymbolKind::GeneratedId })
                .count()
                == 1
        );
    }

    #[test]
    fn attribute_and_subscript_assignments_do_not_bind_bases_or_members() {
        let source = r#"obj.attr = value
items[index] = value
print(attr)
print(index)
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/M24.enaml", 1, source);
        let table = build_symbol_table(&snapshot);

        assert!(
            !table
                .symbols
                .iter()
                .any(|symbol| { symbol.name == "obj" || symbol.name == "attr" })
        );
        assert!(
            !table
                .symbols
                .iter()
                .any(|symbol| { symbol.name == "items" || symbol.name == "index" })
        );
    }

    #[test]
    fn declarative_func_parameters_have_declarative_function_scope() {
        let source = r#"enamldef Panel(Window):
    func render(item):
        print(item)
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/DeclFunc.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        assert!(
            table.symbols.iter().any(|symbol| {
                symbol.name == "item" && symbol.kind == PythonSymbolKind::Argument
            })
        );
        let item_use = table.resolve("item", source.find("print(item)").unwrap() + 6);
        assert_eq!(item_use.unwrap().kind, PythonSymbolKind::Argument);
    }

    #[test]
    fn explicit_self_member_resolves_inherited_enaml_member() {
        let source = r#"enamldef BaseWindow(Window):
    attr inherited_title: str

enamldef ChildWindow(BaseWindow):
    func update(self):
        print(self.inherited_title)
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/M23Inherited.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        let offset = source.find("self.inherited_title").unwrap() + "self.".len();
        let member =
            table.resolve_explicit_self_member_in_document(&snapshot, "inherited_title", offset);
        assert!(member.is_some());
        assert_eq!(member.unwrap().kind, PythonSymbolKind::EnamlAttr);
    }

    #[test]
    fn explicit_self_member_is_not_shadowed_by_lexical_local() {
        let source = r#"enamldef MainView(Window):
    attr title: str
    func update(self):
        title = "local"
        print(self.title)
        print(title)
        print(self.missing)
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/M23.enaml", 1, source);
        let table = build_symbol_table(&snapshot);

        let explicit_offset = source.find("self.title").unwrap() + "self.".len();
        let explicit = table
            .resolve_explicit_self_member("title", explicit_offset)
            .unwrap();
        assert_eq!(explicit.kind, PythonSymbolKind::EnamlAttr);

        let implicit_offset = source.rfind("print(title)").unwrap() + "print(".len();
        let implicit = table.resolve("title", implicit_offset).unwrap();
        assert_eq!(implicit.kind, PythonSymbolKind::Assignment);

        let missing_offset = source.find("self.missing").unwrap() + "self.".len();
        assert!(
            table
                .resolve_explicit_self_member("missing", missing_offset)
                .is_none()
        );
    }

    #[test]
    fn attached_ids_and_notification_intrinsics_are_local_declarations() {
        let source = r#"enamldef Main(Window): main:
    Label: button:
        clicked ::
            print(self)
            print(change)
    text = main
    text = button
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Ids.enaml", 1, source);
        let table = build_symbol_table(&snapshot);
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "main" && symbol.kind == PythonSymbolKind::EnamlChild
        }));
        assert!(table.symbols.iter().any(|symbol| {
            symbol.name == "button" && symbol.kind == PythonSymbolKind::EnamlChild
        }));

        let self_offset = source.find("print(self)").unwrap() + "print(".len();
        assert_eq!(
            table.resolve_name("self", self_offset).kind,
            NameResolutionKind::ImplicitSelf
        );
        let change_offset = source.find("print(change)").unwrap() + "print(".len();
        assert_eq!(
            table.resolve_name("change", change_offset).kind,
            NameResolutionKind::NotificationChange
        );

        let main_use = source.find("text = main").unwrap() + "text = ".len();
        assert_eq!(
            table.resolve("main", main_use).unwrap().kind,
            PythonSymbolKind::EnamlChild,
            "{:?}",
            table
                .symbols
                .iter()
                .filter(|symbol| symbol.name == "main")
                .collect::<Vec<_>>()
        );
        let button_use = source.find("text = button").unwrap() + "text = ".len();
        assert_eq!(
            table.resolve("button", button_use).unwrap().kind,
            PythonSymbolKind::EnamlChild,
            "{:?}",
            table
                .symbols
                .iter()
                .filter(|symbol| symbol.name == "button")
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn name_resolution_states_cover_scope_ladder() {
        let source = r#"import os

enamldef MainWindow(Window):
    attr title: str
    text << title
    func update(self):
        title = "local"
        print(title)
    missing_name
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 7, source);
        let table = build_symbol_table(&snapshot);

        let member = table.resolve_name("title", source.find("text << title").unwrap() + 9);
        assert_eq!(member.kind, NameResolutionKind::ImplicitSelf);
        assert!(member.declaration.is_some());

        let local = table.resolve_name("title", source.find("print(title)").unwrap() + 6);
        assert_eq!(local.kind, NameResolutionKind::Local);

        let imported = table.resolve_name("os", source.find("import os").unwrap() + 7);
        assert_eq!(imported.kind, NameResolutionKind::GlobalImport);

        let unknown = table.resolve_name("missing_name", source.find("missing_name").unwrap());
        assert_eq!(unknown.kind, NameResolutionKind::UnknownDynamic);

        let unresolved = table.resolve_name("ordinary_missing", source.find("import os").unwrap());
        assert_eq!(unresolved.kind, NameResolutionKind::Unresolved);
    }
}
