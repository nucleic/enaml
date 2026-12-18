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
    use super::version;

    #[test]
    fn package_version_is_available() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }
}
