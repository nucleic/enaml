use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use enaml_parser::Parse;
use rowan::TextRange;
use tower_lsp::lsp_types::FoldingRange;

use crate::parent_scope::{ParentScopeContract, build_parent_scope_contracts};
use crate::symbol_table::{
    IndexedToken, ScopeKind, SymbolTable, build_symbol_table_for_snapshot_root,
};
use crate::symbols::SymbolResolver;
use crate::syntax::OwnedSyntaxRecord;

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

pub type AnalysisToken = IndexedToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachedSemanticToken {
    pub delta_line: u32,
    pub delta_start: u32,
    pub length: u32,
    pub token_type: u32,
    pub token_modifiers_bitset: u32,
}

#[derive(Debug)]
pub struct SnapshotAnalysis {
    resolver: SymbolResolver,
    symbol_table: Arc<SymbolTable>,
    parent_scope_contracts: Vec<ParentScopeContract>,
    classification_signature: OnceLock<String>,
    semantic_tokens: OnceLock<Vec<CachedSemanticToken>>,
    folding_ranges: Vec<FoldingRange>,
}

impl SnapshotAnalysis {
    pub fn build(parse: &Parse, line_index: &crate::LineIndex) -> Self {
        let root = parse.syntax();
        let symbol_table = Arc::new(build_symbol_table_for_snapshot_root(root));
        let parent_scope_contracts = build_parent_scope_contracts(&symbol_table);
        let resolver = SymbolResolver::for_symbol_table_root(&symbol_table);
        let folding_ranges = crate::folding_ranges::build_folding_ranges(parse, line_index);
        Self {
            resolver,
            symbol_table,
            parent_scope_contracts,
            classification_signature: OnceLock::new(),
            semantic_tokens: OnceLock::new(),
            folding_ranges,
        }
    }

    pub fn resolver(&self) -> &SymbolResolver {
        &self.resolver
    }

    pub fn symbol_table(&self) -> &SymbolTable {
        &self.symbol_table
    }
    pub fn folding_ranges(&self) -> &[FoldingRange] {
        &self.folding_ranges
    }
    pub fn tokens(&self) -> &[AnalysisToken] {
        &self.symbol_table.tokens
    }

    pub fn is_binding_operator(&self, range: TextRange) -> bool {
        self.symbol_table.binding_operators.contains(&range)
    }

    pub fn is_child_type(&self, range: TextRange) -> bool {
        self.symbol_table.child_type_ranges.contains(&range)
    }

    pub fn is_enaml_base(&self, range: TextRange) -> bool {
        self.symbol_table.enaml_base_ranges.contains(&range)
    }

    pub fn scope_for_range(&self, range: TextRange) -> Option<TextRange> {
        self.symbol_table
            .token_scope_by_range
            .get(&range)
            .and_then(|scope| self.symbol_table.scopes.get(*scope))
            .map(|scope| scope.range)
    }

    pub fn scope_kind_for_range(&self, range: TextRange) -> Option<ScopeKind> {
        self.symbol_table
            .token_scope_by_range
            .get(&range)
            .and_then(|scope| self.symbol_table.scopes.get(*scope))
            .map(|scope| scope.kind)
    }

    pub fn is_explicit_self_member(&self, range: TextRange) -> bool {
        self.symbol_table
            .explicit_self_member_ranges
            .contains(&range)
    }

    pub fn declaration_count(&self) -> usize {
        self.symbol_table.symbols.len()
    }

    pub fn token_iteration_count(&self) -> usize {
        self.symbol_table.tokens.len()
    }

    pub fn syntax_records(&self) -> &[OwnedSyntaxRecord] {
        &self.symbol_table.syntax_records
    }

    pub fn parent_scope_contracts(&self) -> &[ParentScopeContract] {
        &self.parent_scope_contracts
    }

    pub fn classification_signature(&self) -> Option<&String> {
        self.classification_signature.get()
    }

    pub fn set_classification_signature(&self, signature: String) -> &String {
        self.classification_signature
            .get_or_init(|| signature.clone());
        self.classification_signature
            .get()
            .expect("classification signature initialized")
    }

    pub fn semantic_tokens(&self) -> Option<&[CachedSemanticToken]> {
        self.semantic_tokens.get().map(Vec::as_slice)
    }

    pub fn set_semantic_tokens(&self, tokens: Vec<CachedSemanticToken>) -> &[CachedSemanticToken] {
        self.semantic_tokens
            .get_or_init(|| tokens.clone())
            .as_slice()
    }
}
