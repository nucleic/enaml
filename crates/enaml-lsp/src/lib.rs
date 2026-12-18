pub mod analysis;
pub mod position;
pub mod protocol;
pub mod snapshot;
// Transport is owned by Tower-LSP.
pub mod diagnostics;
pub mod document;
pub mod document_highlights;
pub mod document_symbols;
pub mod folding_ranges;
pub mod queries;
pub mod selection_ranges;
pub mod semantic_tokens;
pub mod symbols;
pub mod uri;

pub use diagnostics::diagnostics_for_snapshot;
pub use document::{DocumentStore, DocumentStoreError};
pub use document_highlights::{document_highlights, document_highlights_for_position};
pub use document_symbols::{document_symbols, top_level_document_symbols};
pub use folding_ranges::{folding_ranges, folding_ranges_for_snapshot};
pub use position::{ConversionError, LineIndex, Position, Range};
pub use protocol::ProtocolServer;
pub use queries::{
    BindingQuery, DeclarationKind, DeclarationQuery, RowanQueries, TemplateParamQuery,
};
pub use selection_ranges::{selection_ranges, selection_ranges_for_positions};
pub use semantic_tokens::{full_semantic_tokens, range_semantic_tokens, semantic_tokens_legend};
pub use snapshot::DocumentSnapshot;
pub use uri::{path_to_uri, uri_to_path};

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::{
        DocumentSnapshot, document_highlights, document_symbols, folding_ranges,
        full_semantic_tokens, selection_ranges, semantic_tokens_legend, version,
    };
    use std::time::Instant;
    use tower_lsp::lsp_types::Position;

    #[test]
    fn package_version_is_available() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn milestone1_ten_thousand_line_navigation_and_token_gate() {
        let source = include_str!("../../../tests/lsp/milestone1_10k.enaml");
        eprintln!("M1 gate: parsing fixture");
        let snapshot = DocumentSnapshot::new("file:///tmp/Milestone1Large.enaml", 1, source);
        eprintln!("M1 gate: fixture parsed");

        let symbols_started = Instant::now();
        let symbols = document_symbols(&snapshot);
        let symbols_elapsed = symbols_started.elapsed();
        assert_eq!(symbols.len(), 5000);
        eprintln!("M1 gate: symbols elapsed={symbols_elapsed:?}");
        assert!(symbols_elapsed.as_millis() < 50);
        eprintln!("M1 gate: symbols");

        let selection_started = Instant::now();
        let selections =
            selection_ranges(&snapshot, &[tower_lsp::lsp_types::Position::new(9998, 8)]);
        let selection_elapsed = selection_started.elapsed();
        assert_eq!(selections.len(), 1);
        assert!(selection_elapsed.as_millis() < 50);
        eprintln!("M1 gate: selection");

        let folding_started = Instant::now();
        let folds = folding_ranges(&snapshot);
        let folding_elapsed = folding_started.elapsed();
        assert!(!folds.is_empty());
        assert!(folding_elapsed.as_millis() < 50);
        eprintln!("M1 gate: folding");

        let highlight_started = Instant::now();
        let highlights = document_highlights(&snapshot, Position::new(9998, 8));
        let highlight_elapsed = highlight_started.elapsed();
        assert!(highlights.is_empty());
        assert!(highlight_elapsed.as_millis() < 50);
        eprintln!("M1 gate: highlights");

        let token_started = Instant::now();
        let tokens = full_semantic_tokens(&snapshot);
        let token_elapsed = token_started.elapsed();
        assert!(
            tokens
                .data
                .iter()
                .all(|token| token.token_type < semantic_tokens_legend().token_types.len() as u32)
        );
        eprintln!(
            "M1 10k gate: symbols={symbols_elapsed:?} selection={selection_elapsed:?} folding={folding_elapsed:?} highlights={highlight_elapsed:?} tokens={token_elapsed:?}"
        );
    }
}
