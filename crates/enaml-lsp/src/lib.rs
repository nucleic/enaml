pub mod position;
pub mod protocol;
pub mod snapshot;
// Transport is owned by Tower-LSP.
pub mod document;
pub mod diagnostics;
pub mod semantic_tokens;
pub mod uri;

pub use position::{
    ConversionError, LineIndex, Position, Range,
};
pub use snapshot::DocumentSnapshot;
pub use document::{DocumentStore, DocumentStoreError};
pub use diagnostics::diagnostics_for_snapshot;
pub use semantic_tokens::{full_semantic_tokens, semantic_tokens_legend};
pub use protocol::ProtocolServer;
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
