use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use enaml_parser::Parse;
use enaml_syntax::{SyntaxKind, SyntaxNode};
use rowan::{NodeOrToken, TextRange};

use crate::symbol_table::{SymbolTable, build_symbol_table_for_parse_root};
use crate::symbols::SymbolResolver;
use crate::syntax::explicit_self_member_ranges;

#[derive(Debug)]
pub struct AnalysisControl {
    cancelled: AtomicBool,
    shutdown: Arc<AtomicBool>,
    generation: AtomicU64,
    started_chunks: AtomicU64,
}

impl AnalysisControl {
    pub fn new(generation: u64, shutdown: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            cancelled: AtomicBool::new(false),
            shutdown,
            generation: AtomicU64::new(generation),
            started_chunks: AtomicU64::new(0),
        })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst) || self.shutdown.load(Ordering::SeqCst)
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub fn mark_chunk_started(&self) {
        self.started_chunks.fetch_add(1, Ordering::SeqCst);
    }

    pub fn started_chunks(&self) -> u64 {
        self.started_chunks.load(Ordering::SeqCst)
    }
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

#[derive(Debug, Clone)]
pub struct AnalysisToken {
    pub kind: SyntaxKind,
    pub text: String,
    pub range: TextRange,
    pub parent_kind: Option<SyntaxKind>,
    pub scope_range: TextRange,
}

#[derive(Debug)]
pub struct SnapshotAnalysis {
    resolver: SymbolResolver,
    symbol_table: Arc<SymbolTable>,
    tokens: Vec<AnalysisToken>,
    binding_operators: HashSet<TextRange>,
    child_type_ranges: HashSet<TextRange>,
    enaml_base_ranges: HashSet<TextRange>,
    scope_by_range: std::collections::HashMap<TextRange, TextRange>,
    explicit_self_member_ranges: HashSet<TextRange>,
    declaration_count: usize,
    token_iteration_count: usize,
}

impl SnapshotAnalysis {
    pub fn build(parse: &Parse) -> Self {
        let root: SyntaxNode = parse.syntax();
        let symbol_table = Arc::new(build_symbol_table_for_parse_root(root.clone()));
        let resolver = SymbolResolver::for_symbol_table_root(root.clone(), &symbol_table);
        let declaration_count = symbol_table.symbols.len();
        let mut tokens = Vec::new();
        let mut binding_operators = HashSet::new();
        let mut child_type_ranges = HashSet::new();
        let mut enaml_base_ranges = HashSet::new();
        let mut scope_by_range = HashMap::new();
        let explicit_self_member_ranges = explicit_self_member_ranges(&root);

        for element in root.descendants_with_tokens() {
            let NodeOrToken::Token(token) = element else {
                continue;
            };
            let kind = token.kind();
            let range = token.text_range();
            let parent_kind = token.parent().map(|parent| parent.kind());
            if matches!(
                kind,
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
            let mut scope_range = root.text_range();
            let mut parent = token.parent();
            while let Some(node) = parent {
                if is_lexical_scope(node.kind()) {
                    scope_range = node.text_range();
                    break;
                }
                parent = node.parent();
            }
            tokens.push(AnalysisToken {
                kind,
                text: token.text().to_string(),
                range,
                parent_kind,
                scope_range,
            });
            scope_by_range.insert(range, scope_range);
        }
        for node in root.descendants() {
            if node.kind() == SyntaxKind::ChildDef {
                let mut identifiers =
                    node.children_with_tokens()
                        .filter_map(|element| match element {
                            NodeOrToken::Token(token)
                                if matches!(
                                    token.kind(),
                                    SyntaxKind::Ident | SyntaxKind::Keyword
                                ) =>
                            {
                                Some(token.text_range())
                            }
                            _ => None,
                        });
                if let Some(type_range) = identifiers.next() {
                    child_type_ranges.insert(type_range);
                }
            }
            if node.kind() == SyntaxKind::EnamlDef {
                let name_range = node
                    .children_with_tokens()
                    .find_map(|element| match element {
                        NodeOrToken::Token(token)
                            if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                                && token.text() != "enamldef" =>
                        {
                            Some(token.text_range())
                        }
                        _ => None,
                    });
                let colon_range = node
                    .children_with_tokens()
                    .find_map(|element| match element {
                        NodeOrToken::Token(token) if token.kind() == SyntaxKind::Colon => {
                            Some(token.text_range())
                        }
                        _ => None,
                    });
                if let (Some(name_range), Some(colon_range)) = (name_range, colon_range) {
                    for element in node.children_with_tokens() {
                        if let NodeOrToken::Token(token) = element
                            && token.text_range().start() > name_range.end()
                            && token.text_range().end() < colon_range.start()
                            && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                        {
                            enaml_base_ranges.insert(token.text_range());
                        }
                    }
                }
            }
        }

        let token_iteration_count = tokens.len();
        Self {
            resolver,
            symbol_table,
            tokens,
            binding_operators,
            child_type_ranges,
            enaml_base_ranges,
            scope_by_range,
            explicit_self_member_ranges,
            declaration_count,
            token_iteration_count,
        }
    }

    pub fn resolver(&self) -> &SymbolResolver {
        &self.resolver
    }

    pub fn symbol_table(&self) -> &SymbolTable {
        &self.symbol_table
    }
    pub fn tokens(&self) -> &[AnalysisToken] {
        &self.tokens
    }

    pub fn is_binding_operator(&self, range: TextRange) -> bool {
        self.binding_operators.contains(&range)
    }

    pub fn is_child_type(&self, range: TextRange) -> bool {
        self.child_type_ranges.contains(&range)
    }

    pub fn is_enaml_base(&self, range: TextRange) -> bool {
        self.enaml_base_ranges.contains(&range)
    }

    pub fn scope_for_range(&self, range: TextRange) -> Option<TextRange> {
        if let Some(scope) = self.symbol_table.token_scope_by_range.get(&range)
            && let Some(scope_symbol) = self.symbol_table.scopes.get(*scope)
        {
            return Some(scope_symbol.range);
        }
        self.scope_by_range.get(&range).copied()
    }

    pub fn is_explicit_self_member(&self, range: TextRange) -> bool {
        self.explicit_self_member_ranges.contains(&range)
    }

    pub fn declaration_count(&self) -> usize {
        self.declaration_count
    }

    pub fn token_iteration_count(&self) -> usize {
        self.token_iteration_count
    }
}
