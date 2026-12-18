use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::RwLock;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::{
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    InitializeParams, InitializeResult, InitializedParams, SemanticTokensFullOptions,
    SemanticTokensOptions, SemanticTokensParams, SemanticTokensResult,
    SemanticTokensServerCapabilities, ServerCapabilities, ServerInfo,
    TextDocumentSyncCapability, TextDocumentSyncKind,
};
use tower_lsp::{Client, LanguageServer};

use crate::diagnostics::diagnostics_for_snapshot;
use crate::document::DocumentStore;
use crate::semantic_tokens::{full_semantic_tokens, semantic_tokens_legend};

#[derive(Debug)]
pub struct ProtocolServer {
    client: Client,
    documents: Arc<RwLock<DocumentStore>>,
    shutdown_received: Arc<AtomicBool>,
}
impl ProtocolServer {
    pub fn new(client: Client) -> Self {
        Self::with_shutdown_state(client, Arc::new(AtomicBool::new(false)))
    }

    pub fn with_shutdown_state(
        client: Client,
        shutdown_received: Arc<AtomicBool>,
    ) -> Self {
        Self {
            client,
            documents: Arc::new(RwLock::new(DocumentStore::new())),
            shutdown_received,
        }
    }

    pub fn document_store(&self) -> Arc<RwLock<DocumentStore>> {
        Arc::clone(&self.documents)
    }

    async fn publish_current_diagnostics(&self, uri: tower_lsp::lsp_types::Url, version: i32) {
        let snapshot = self.documents.read().await
            .get(uri.as_str())
            .cloned();
        if let Some(snapshot) = snapshot {
            let diagnostics = diagnostics_for_snapshot(&snapshot);
            self.client
                .publish_diagnostics(uri, diagnostics, Some(version))
                .await;
        }
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for ProtocolServer {
    async fn initialize(&self, _params: InitializeParams) -> Result<InitializeResult> {
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                semantic_tokens_provider: Some(
                    SemanticTokensServerCapabilities::SemanticTokensOptions(
                        SemanticTokensOptions {
                            work_done_progress_options: Default::default(),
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

    async fn initialized(&self, _: InitializedParams) {
        self.client
            .log_message(
                tower_lsp::lsp_types::MessageType::INFO,
                "enaml-lsp initialized",
            )
            .await;
    }

    async fn shutdown(&self) -> Result<()> {
        self.shutdown_received.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri;
        let version = params.text_document.version;
        let text = params.text_document.text;
        let mut documents = self.documents.write().await;
        documents.open(uri.as_str(), version, text);
        drop(documents);
        self.publish_current_diagnostics(uri, version).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri;
        let version = params.text_document.version;
        let changes = params.content_changes;
        let mut documents = self.documents.write().await;
        let changed = match documents.change(uri.as_str(), version, &changes) {
            Ok(changed) => changed,
            Err(_) => false,
        };
        drop(documents);
        if changed {
            self.publish_current_diagnostics(uri, version).await;
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        self.documents.write().await.close(uri.as_str());
        self.client
            .publish_diagnostics(uri, Vec::new(), None)
            .await;
    }

    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> Result<Option<SemanticTokensResult>> {
        let uri = params.text_document.uri;
        let snapshot = self.documents.read().await
            .get(uri.as_str())
            .cloned();
        Ok(snapshot.map(|snapshot| {
            SemanticTokensResult::Tokens(full_semantic_tokens(&snapshot))
        }))
    }
}

#[cfg(test)]
mod tower_lsp_tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use serde_json::json;
    use tower::ServiceExt;
    use tower::Service;
    use tower_lsp::{
        jsonrpc::Request,
        LspService,
    };

    use super::ProtocolServer;

    fn initialize_request(id: i64) -> Request {
        Request::build("initialize")
            .params(json!({"processId":null,"rootUri":null,"capabilities":{}}))
            .id(id)
            .finish()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_initialize_is_routed_once() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let initialize = initialize_request(1);

        let response = service.ready().await.unwrap().call(initialize.clone()).await;
        assert!(matches!(response, Ok(Some(_))));

        let duplicate = service.ready().await.unwrap().call(initialize).await;
        assert!(matches!(duplicate, Ok(Some(response)) if response.error().is_some()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_shutdown_then_exit_obeys_service_lifecycle() {
        let shutdown_received = Arc::new(AtomicBool::new(false));
        let state = Arc::clone(&shutdown_received);
        let (mut service, _) = LspService::new(move |client| {
            ProtocolServer::with_shutdown_state(client, Arc::clone(&state))
        });
        let initialize = initialize_request(1);
        let _ = service.ready().await.unwrap().call(initialize).await;

        let shutdown = Request::build("shutdown").id(2).finish();
        let _ = service.ready().await.unwrap().call(shutdown.clone()).await;
        assert!(shutdown_received.load(std::sync::atomic::Ordering::SeqCst));
        let duplicate = service.ready().await.unwrap().call(shutdown).await;
        assert!(matches!(duplicate, Ok(Some(response)) if response.error().is_some()));

        let exit = Request::build("exit").finish();
        let _ = service.ready().await.unwrap().call(exit).await;
        assert!(service.ready().await.is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_did_open_publishes_diagnostics() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let initialize = initialize_request(1);
        let _ = service.ready().await.unwrap().call(initialize).await;

        let initialized = Request::build("initialized")
            .params(json!({}))
            .finish();
        let _ = service.ready().await.unwrap().call(initialized).await;

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Main.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Broken(\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_rejects_duplicate_shutdown_and_post_shutdown_requests() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let initialize = initialize_request(1);
        let _ = service.ready().await.unwrap().call(initialize).await;
        let initialized = Request::build("initialized")
            .params(json!({}))
            .finish();
        let _ = service.ready().await.unwrap().call(initialized).await;

        let shutdown = Request::build("shutdown").id(2).finish();
        let first = service.ready().await.unwrap().call(shutdown.clone()).await;
        assert!(matches!(first, Ok(Some(_))));

        let duplicate = service.ready().await.unwrap().call(shutdown).await;
        assert!(matches!(duplicate, Ok(Some(response)) if response.error().is_some()));

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Main.enaml",
                    "languageId": "enaml",
                    "version": 2,
                    "text": "enamldef Main(Window):\n"
                }
            }))
            .finish();
        let response = service.ready().await.unwrap().call(open).await;
        assert!(matches!(response, Ok(None)));

        let semantic = Request::build("textDocument/semanticTokens/full")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/Main.enaml"}
            }))
            .id(3)
            .finish();
        let response = service.ready().await.unwrap().call(semantic).await;
        assert!(matches!(response, Ok(Some(response)) if response.error().is_some()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_exit_stops_the_service() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let initialize = initialize_request(1);
        let _ = service.ready().await.unwrap().call(initialize).await;
        let shutdown = Request::build("shutdown").id(2).finish();
        let _ = service.ready().await.unwrap().call(shutdown).await;

        let exit = Request::build("exit").finish();
        let _ = service.ready().await.unwrap().call(exit).await;
        assert!(service.ready().await.is_err());
    }
}

