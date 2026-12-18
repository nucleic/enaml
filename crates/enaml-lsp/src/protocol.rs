use lsp_types::{
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    InitializeParams, InitializeResult, InitializedParams, ServerCapabilities, ServerInfo,
    PublishDiagnosticsParams, TextDocumentSyncCapability, TextDocumentSyncKind, Uri,
    SemanticTokensFullOptions, SemanticTokensOptions, SemanticTokensServerCapabilities,
    SemanticTokens,
};
use crate::document::{DocumentStore, DocumentStoreError};
use crate::snapshot::DocumentSnapshot;
use crate::diagnostics::diagnostics_for_snapshot;
use crate::semantic_tokens::{full_semantic_tokens, semantic_tokens_legend};
use std::str::FromStr;

pub const INVALID_REQUEST: i32 = -32600;
pub const SERVER_NOT_INITIALIZED: i32 = -32002;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolError {
    pub code: i32,
    pub message: String,
}

impl ProtocolError {
    fn invalid_request(message: impl Into<String>) -> Self {
        Self {
            code: INVALID_REQUEST,
            message: message.into(),
        }
    }

    fn server_not_initialized() -> Self {
        Self {
            code: SERVER_NOT_INITIALIZED,
            message: "Server not initialized".to_string(),
        }
    }
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for ProtocolError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolRequest {
    Initialize,
    Initialized,
    Shutdown,
    Exit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProtocolResponse {
    Initialize(InitializeResult),
    Initialized,
    Shutdown,
    Exit(i32),
    Error(ProtocolError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Lifecycle {
    #[default]
    Created,
    InitializeReceived,
    Initialized,
    ShuttingDown,
    Exited,
}

#[derive(Debug, Clone)]
pub struct ProtocolServer {
    lifecycle: Lifecycle,
    documents: DocumentStore,
}

impl Default for ProtocolServer {
    fn default() -> Self {
        Self {
            lifecycle: Lifecycle::Created,
            documents: DocumentStore::new(),
        }
    }
}

impl ProtocolServer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(
        &mut self,
        _params: InitializeParams,
    ) -> Result<InitializeResult, ProtocolError> {
        match self.lifecycle {
            Lifecycle::Created => {
                self.lifecycle = Lifecycle::InitializeReceived;
                Ok(InitializeResult {
                    capabilities: ServerCapabilities {
                        text_document_sync: Some(TextDocumentSyncCapability::Kind(
                            TextDocumentSyncKind::FULL,
                        )),
                        semantic_tokens_provider: Some(
                            SemanticTokensServerCapabilities::SemanticTokensOptions(
                                SemanticTokensOptions {
                                    work_done_progress_options:
                                        Default::default(),
                                    legend: semantic_tokens_legend(),
                                    range: Some(false),
                                    full: Some(SemanticTokensFullOptions::Bool(true)),
                                },
                            ),
                        ),
                        ..ServerCapabilities::default()
                    },
                    server_info: Some(ServerInfo {
                        name: "enaml-lsp".to_string(),
                        version: Some(env!("CARGO_PKG_VERSION").to_string()),
                    }),
                })
            }
            Lifecycle::InitializeReceived => Err(ProtocolError::invalid_request(
                "initialize received more than once",
            )),
            Lifecycle::Initialized
            | Lifecycle::ShuttingDown
            | Lifecycle::Exited => Err(ProtocolError::invalid_request(
                "initialize received after initialization",
            )),
        }
    }

    pub fn initialized(
        &mut self,
        _params: InitializedParams,
    ) -> Result<(), ProtocolError> {
        match self.lifecycle {
            Lifecycle::InitializeReceived => {
                self.lifecycle = Lifecycle::Initialized;
                Ok(())
            }
            Lifecycle::Created => Err(ProtocolError::server_not_initialized()),
            Lifecycle::Initialized => Err(ProtocolError::invalid_request(
                "initialized received more than once",
            )),
            Lifecycle::ShuttingDown | Lifecycle::Exited => Err(ProtocolError::invalid_request(
                "initialized received after shutdown",
            )),
        }
    }

    pub fn shutdown(&mut self) -> Result<(), ProtocolError> {
        match self.lifecycle {
            Lifecycle::Initialized => {
                self.lifecycle = Lifecycle::ShuttingDown;
                Ok(())
            }
            Lifecycle::Created | Lifecycle::InitializeReceived => {
                Err(ProtocolError::server_not_initialized())
            }
            Lifecycle::ShuttingDown => Err(ProtocolError::invalid_request(
                "shutdown received more than once",
            )),
            Lifecycle::Exited => Err(ProtocolError::invalid_request(
                "shutdown received after exit",
            )),
        }
    }

    pub fn exit(&mut self) -> i32 {
        let exit_code = if self.lifecycle == Lifecycle::ShuttingDown {
            0
        } else {
            1
        };
        self.lifecycle = Lifecycle::Exited;
        exit_code
    }

    pub fn did_open(&mut self, params: DidOpenTextDocumentParams) -> bool {
        self.documents.open(
            params.text_document.uri.as_str(),
            params.text_document.version,
            params.text_document.text,
        )
    }

    pub fn did_change(
        &mut self,
        params: DidChangeTextDocumentParams,
    ) -> Result<bool, DocumentStoreError> {
        self.documents.change(
            params.text_document.uri.as_str(),
            params.text_document.version,
            &params.content_changes,
        )
    }

    pub fn did_close(&mut self, params: DidCloseTextDocumentParams) -> bool {
        self.documents.close(params.text_document.uri.as_str())
    }

    pub fn document(&self, uri: &str) -> Option<&DocumentSnapshot> {
        self.documents.get(uri)
    }

    pub fn set_target_version(&mut self, target_version: (u8, u8)) {
        self.documents.set_target_version(target_version);
    }

    pub fn publish_diagnostics(
        &self,
        uri: &str,
    ) -> Option<PublishDiagnosticsParams> {
        let snapshot = self.documents.get(uri)?;
        let parsed_uri = Uri::from_str(uri).ok()?;
        let version = i32::try_from(snapshot.version()).ok();
        Some(PublishDiagnosticsParams::new(
            parsed_uri,
            diagnostics_for_snapshot(snapshot),
            version,
        ))
    }

    pub fn clear_diagnostics(&self, uri: &str) -> Option<PublishDiagnosticsParams> {
        let parsed_uri = Uri::from_str(uri).ok()?;
        Some(PublishDiagnosticsParams::new(parsed_uri, Vec::new(), None))
    }

    pub fn full_semantic_tokens(&self, uri: &str) -> Option<SemanticTokens> {
        let snapshot = self.documents.get(uri)?;
        Some(full_semantic_tokens(snapshot))
    }

    pub fn document_count(&self) -> usize {
        self.documents.len()
    }

    pub fn dispatch(&mut self, request: ProtocolRequest) -> ProtocolResponse {
        match request {
            ProtocolRequest::Initialize => {
                match self.initialize(InitializeParams::default()) {
                    Ok(result) => ProtocolResponse::Initialize(result),
                    Err(error) => ProtocolResponse::Error(error),
                }
            }
            ProtocolRequest::Initialized => {
                match self.initialized(InitializedParams {}) {
                    Ok(_) => ProtocolResponse::Initialized,
                    Err(error) => ProtocolResponse::Error(error),
                }
            }
            ProtocolRequest::Shutdown => match self.shutdown() {
                Ok(_) => ProtocolResponse::Shutdown,
                Err(error) => ProtocolResponse::Error(error),
            },
            ProtocolRequest::Exit => ProtocolResponse::Exit(self.exit()),
        }
    }
}

pub type InProcessProtocolServer = ProtocolServer;

#[cfg(test)]
mod tests {
    use super::{
        Lifecycle, ProtocolRequest, ProtocolResponse, ProtocolServer, SERVER_NOT_INITIALIZED,
    };
    use lsp_types::{
        DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
        InitializeParams, InitializedParams, TextDocumentContentChangeEvent, TextDocumentIdentifier,
        TextDocumentItem, Uri, VersionedTextDocumentIdentifier,
    };
    use std::str::FromStr;

    fn uri() -> Uri {
        Uri::from_str("file:///tmp/Main.enaml").unwrap()
    }

    fn did_open(version: i32, text: &str) -> DidOpenTextDocumentParams {
        DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri: uri(),
                language_id: "enaml".to_string(),
                version,
                text: text.to_string(),
            },
        }
    }

    fn did_change(version: i32, text: &str) -> DidChangeTextDocumentParams {
        DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier {
                uri: uri(),
                version,
            },
            content_changes: vec![TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: text.to_string(),
            }],
        }
    }

    #[test]
    fn successful_handshake_advertises_no_unimplemented_capabilities() {
        let mut server = ProtocolServer::new();

        let result = server.initialize(InitializeParams::default()).unwrap();
        assert_eq!(result.server_info.unwrap().name, "enaml-lsp");
        assert_eq!(
            result.capabilities.text_document_sync,
            Some(lsp_types::TextDocumentSyncCapability::Kind(
                lsp_types::TextDocumentSyncKind::FULL
            ))
        );
        assert!(result.capabilities.semantic_tokens_provider.is_some());

        server.initialized(InitializedParams {}).unwrap();
        assert_eq!(server.lifecycle, Lifecycle::Initialized);
        server.shutdown().unwrap();
        assert_eq!(server.exit(), 0);
    }

    #[test]
    fn scripted_handshake_dispatches_typed_responses() {
        let mut server = ProtocolServer::new();

        assert!(matches!(
            server.dispatch(ProtocolRequest::Initialize),
            ProtocolResponse::Initialize(_)
        ));
        assert_eq!(
            server.dispatch(ProtocolRequest::Initialized),
            ProtocolResponse::Initialized
        );
        assert_eq!(
            server.dispatch(ProtocolRequest::Shutdown),
            ProtocolResponse::Shutdown
        );
        assert_eq!(server.dispatch(ProtocolRequest::Exit), ProtocolResponse::Exit(0));
    }

    #[test]
    fn premature_and_repeated_shutdown_requests_are_rejected() {
        let mut server = ProtocolServer::new();

        let premature = server.shutdown().unwrap_err();
        assert_eq!(premature.code, SERVER_NOT_INITIALIZED);

        server.initialize(InitializeParams::default()).unwrap();
        server.initialized(InitializedParams {}).unwrap();
        server.shutdown().unwrap();

        let repeated = server.shutdown().unwrap_err();
        assert_eq!(repeated.code, super::INVALID_REQUEST);
    }

    #[test]
    fn exit_without_shutdown_returns_failure_code() {
        let mut server = ProtocolServer::new();
        server.initialize(InitializeParams::default()).unwrap();
        server.initialized(InitializedParams {}).unwrap();
        assert_eq!(server.exit(), 1);
    }

    #[test]
    fn repeated_initialize_is_rejected() {
        let mut server = ProtocolServer::new();
        server.initialize(InitializeParams::default()).unwrap();

        let repeated = server.initialize(InitializeParams::default()).unwrap_err();
        assert_eq!(repeated.code, super::INVALID_REQUEST);
    }

    #[test]
    fn document_open_change_close_and_out_of_order_versions() {
        let mut server = ProtocolServer::new();

        assert!(server.did_open(did_open(1, "value <<")));
        assert_eq!(
            server.document("file:///tmp/Main.enaml").unwrap().text(),
            "value <<"
        );
        assert!(server.did_change(did_change(2, "value << source")).unwrap());
        assert_eq!(
            server.document("file:///tmp/Main.enaml").unwrap().text(),
            "value << source"
        );

        assert!(!server.did_change(did_change(1, "older")).unwrap());
        assert_eq!(
            server.document("file:///tmp/Main.enaml").unwrap().text(),
            "value << source"
        );

        assert!(server.did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier { uri: uri() },
        }));
        assert!(server.document("file:///tmp/Main.enaml").is_none());
        assert_eq!(server.document_count(), 0);
    }

    #[test]
    fn published_diagnostics_follow_parse_and_target_version() {
        let mut server = ProtocolServer::new();
        server.set_target_version((3, 14));

        assert!(server.did_open(did_open(1, "enamldef Broken(\n")));
        let malformed = server
            .publish_diagnostics("file:///tmp/Main.enaml")
            .unwrap();
        assert_eq!(malformed.version, Some(1));
        assert!(!malformed.diagnostics.is_empty());

        assert!(server.did_change(did_change(2, "enamldef Main(Window):\n    pass\n")).unwrap());
        let repaired = server
            .publish_diagnostics("file:///tmp/Main.enaml")
            .unwrap();
        assert_eq!(repaired.version, Some(2));
        assert!(repaired.diagnostics.is_empty());

        assert!(server.did_change(did_change(3, "lazy import package\n")).unwrap());
        let target = server
            .publish_diagnostics("file:///tmp/Main.enaml")
            .unwrap();
        assert!(!target.diagnostics.is_empty());
        assert_eq!(
            target.diagnostics[0].severity,
            Some(lsp_types::DiagnosticSeverity::WARNING)
        );
    }

    #[test]
    fn full_semantic_tokens_require_an_open_document() {
        let mut server = ProtocolServer::new();
        assert!(server.full_semantic_tokens("file:///tmp/Main.enaml").is_none());

        server.did_open(did_open(
            1,
            "# comment\nenamldef Main(Window):\n    text << \"hello\"\n",
        ));
        let tokens = server
            .full_semantic_tokens("file:///tmp/Main.enaml")
            .unwrap();
        assert!(!tokens.data.is_empty());
    }

    #[test]
    fn milestone0_fixture_diagnostics_and_tokens_recover_after_repair() {
        let fixture = include_str!("../../../tests/lsp/milestone0.enaml");
        let mut server = ProtocolServer::new();

        assert!(server.did_open(did_open(1, fixture)));
        let before = server
            .publish_diagnostics("file:///tmp/Main.enaml")
            .unwrap();
        assert!(!before.diagnostics.is_empty());
        assert!(!server
            .full_semantic_tokens("file:///tmp/Main.enaml")
            .unwrap()
            .data
            .is_empty());

        let repaired = r#"enamldef MainWindow(Window):
    attr title: str
    Label:
        text := "hello"
    HGroup:
        pass
"#;
        assert!(server.did_change(did_change(2, repaired)).unwrap());
        let after = server
            .publish_diagnostics("file:///tmp/Main.enaml")
            .unwrap();
        assert!(
            after.diagnostics.is_empty(),
            "{:?}",
            after.diagnostics
        );
        assert!(!server
            .full_semantic_tokens("file:///tmp/Main.enaml")
            .unwrap()
            .data
            .is_empty());
    }
}
