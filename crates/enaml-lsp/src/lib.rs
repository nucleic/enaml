pub mod analysis;
pub mod position;
pub mod protocol;
pub mod snapshot;
// Transport is owned by Tower-LSP.
pub mod diagnostics;
pub mod document;
pub mod document_highlights;
pub mod document_symbols;
pub mod completions;
pub mod definitions;
pub mod folding_ranges;
pub mod hover;
pub mod queries;
pub mod selection_ranges;
pub mod semantic_tokens;
pub mod symbols;
pub mod symbol_table;
pub mod parent_scope;
pub mod parent_matching;
pub mod uri;

pub use diagnostics::{
    diagnostics_for_snapshot, instantiation_diagnostics_for_snapshot,
    dynamic_diagnostics_for_snapshot,
};
pub use document::{DocumentStore, DocumentStoreError};
pub use document_highlights::{document_highlights, document_highlights_for_position};
pub use document_symbols::{document_symbols, top_level_document_symbols};
pub use completions::{completion_items, completion_items_for_position};
pub use definitions::{definition_for_position, definition_for_snapshot};
pub use folding_ranges::{folding_ranges, folding_ranges_for_snapshot};
pub use hover::{hover_for_position, hover_for_snapshot};
pub use position::{ConversionError, LineIndex, Position, Range};
pub use protocol::ProtocolServer;
pub use queries::{
    BindingQuery, DeclarationKind, DeclarationQuery, RowanQueries, TemplateParamQuery,
};
pub use selection_ranges::{selection_ranges, selection_ranges_for_positions};
pub use semantic_tokens::{
    full_semantic_tokens, range_semantic_tokens, semantic_classification_signature,
    semantic_tokens_legend,
};
pub use snapshot::DocumentSnapshot;
pub use symbol_table::{
    PythonSymbolKind, ScopeKind, ScopeSymbol, SymbolTable, SymbolTableSymbol,
    NameResolution, NameResolutionKind,
};
pub use parent_scope::{
    ParentRequirement, ParentScopeContract, infer_parent_scope_contracts,
    is_ancestor_requirement,
};
pub use parent_matching::{
    ParentMatchStatus, ParentRequirementMatch, match_parent_requirements,
};
pub use uri::{path_to_uri, uri_to_path};

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::{
        DocumentSnapshot, document_highlights, document_symbols, folding_ranges,
        full_semantic_tokens, selection_ranges, semantic_classification_signature,
        semantic_tokens_legend, version,
    };
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};
    use tower_lsp::lsp_types::Position;

    #[test]
    fn package_version_is_available() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn milestone1_ten_thousand_line_navigation_and_token_gate() {
        let source = include_str!("../../../tests/lsp/milestone1_10k.enaml");
        let (sender, receiver) = mpsc::channel();
        let gate_source = source.to_string();
        thread::spawn(move || {
            let parse_started = Instant::now();
            let snapshot =
                DocumentSnapshot::new("file:///tmp/Milestone1Large.enaml", 1, gate_source);
            let parse_elapsed = parse_started.elapsed();

            let symbols_started = Instant::now();
            let symbols = document_symbols(&snapshot);
            let symbols_elapsed = symbols_started.elapsed();

            let selection_started = Instant::now();
            let selections =
                selection_ranges(&snapshot, &[tower_lsp::lsp_types::Position::new(9998, 8)]);
            let selection_elapsed = selection_started.elapsed();

            let folding_started = Instant::now();
            let folds = folding_ranges(&snapshot);
            let folding_elapsed = folding_started.elapsed();

            let highlight_started = Instant::now();
            let highlights = document_highlights(&snapshot, Position::new(9998, 8));
            let highlight_elapsed = highlight_started.elapsed();

            let token_started = Instant::now();
            let tokens = full_semantic_tokens(&snapshot);
            let token_elapsed = token_started.elapsed();

            let signature_started = Instant::now();
            let signature = semantic_classification_signature(&snapshot);
            let signature_elapsed = signature_started.elapsed();

            let _ = sender.send((
                parse_elapsed,
                symbols_elapsed,
                selection_elapsed,
                folding_elapsed,
                highlight_elapsed,
                token_elapsed,
                signature_elapsed,
                symbols.len(),
                selections.len(),
                folds.len(),
                highlights.len(),
                signature.len(),
                tokens.data.iter().all(|token| {
                    token.token_type < semantic_tokens_legend().token_types.len() as u32
                }),
            ));
        });

        let result = receiver
            .recv_timeout(Duration::from_secs(300))
            .expect("M1 10k gate timed out");
        let (
            parse_elapsed,
            symbols_elapsed,
            selection_elapsed,
            folding_elapsed,
            highlight_elapsed,
            token_elapsed,
            signature_elapsed,
            symbol_count,
            selection_count,
            fold_count,
            highlight_count,
            signature_len,
            tokens_advertised,
        ) = result;

        assert_eq!(symbol_count, 5000);
        assert_eq!(selection_count, 1);
        assert!(fold_count > 0);
        assert_eq!(highlight_count, 0);
        assert!(signature_len > 0);
        assert!(tokens_advertised);
        assert!(symbols_elapsed.as_millis() < 50);
        assert!(selection_elapsed.as_millis() < 50);
        assert!(folding_elapsed.as_millis() < 50);
        assert!(highlight_elapsed.as_millis() < 50);
        eprintln!(
            "M1 10k gate: parse={parse_elapsed:?} symbols={symbols_elapsed:?} selection={selection_elapsed:?} folding={folding_elapsed:?} highlights={highlight_elapsed:?} tokens={token_elapsed:?} signature={signature_elapsed:?}"
        );
    }
}
