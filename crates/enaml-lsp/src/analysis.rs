use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use enaml_parser::Parse;
use rowan::TextRange;

use crate::parent_scope::{ParentScopeContract, build_parent_scope_contracts};
use crate::symbol_table::{IndexedToken, SymbolTable, build_symbol_table_for_snapshot_root};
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

#[derive(Debug)]
pub struct SnapshotAnalysis {
    resolver: SymbolResolver,
    symbol_table: Arc<SymbolTable>,
    parent_scope_contracts: Vec<ParentScopeContract>,
}

impl SnapshotAnalysis {
    pub fn build(parse: &Parse) -> Self {
        let root = parse.syntax();
        let symbol_table = Arc::new(build_symbol_table_for_snapshot_root(root));
        let parent_scope_contracts = build_parent_scope_contracts(&symbol_table);
        let resolver = SymbolResolver::for_symbol_table_root(&symbol_table);
        Self {
            resolver,
            symbol_table,
            parent_scope_contracts,
        }
    }

    pub fn resolver(&self) -> &SymbolResolver {
        &self.resolver
    }

    pub fn symbol_table(&self) -> &SymbolTable {
        &self.symbol_table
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
}
