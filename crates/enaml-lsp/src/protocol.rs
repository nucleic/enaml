use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::notification::Notification;
use tower_lsp::lsp_types::request::{GotoTypeDefinitionParams, GotoTypeDefinitionResponse};
use tower_lsp::lsp_types::{
    ClientCapabilities, CompletionItem, CompletionOptions, CompletionParams, CompletionResponse,
    DidChangeConfigurationParams, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidChangeWorkspaceFoldersParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DocumentHighlight, DocumentHighlightParams, DocumentLink, DocumentLinkOptions,
    DocumentLinkParams, DocumentSymbolParams, DocumentSymbolResponse, FoldingRange,
    FoldingRangeParams, FoldingRangeProviderCapability, GotoDefinitionParams,
    GotoDefinitionResponse, Hover, HoverParams, HoverProviderCapability, InitializeParams,
    InitializeResult, InitializedParams, InlayHint, InlayHintParams, Location, OneOf,
    ReferenceParams, SelectionRange, SelectionRangeParams, SelectionRangeProviderCapability,
    SemanticTokensFullOptions, SemanticTokensOptions, SemanticTokensParams,
    SemanticTokensRangeParams, SemanticTokensRangeResult, SemanticTokensResult,
    SemanticTokensServerCapabilities, ServerCapabilities, ServerInfo, SignatureHelp,
    SignatureHelpOptions, SignatureHelpParams, SymbolInformation, TextDocumentSyncCapability,
    TextDocumentSyncKind, TypeDefinitionProviderCapability, TypeHierarchyItem,
    TypeHierarchyPrepareParams, TypeHierarchySubtypesParams, TypeHierarchySupertypesParams, Url,
    WorkspaceFoldersServerCapabilities, WorkspaceServerCapabilities, WorkspaceSymbolParams,
};
use tower_lsp::{Client, LanguageServer};

use crate::analysis::AnalysisControl;
use crate::definitions::definition_for_position;
use crate::diagnostics::{
    diagnostics_for_snapshot, dynamic_diagnostics_for_snapshot,
    instantiation_diagnostics_for_snapshot,
};
use crate::document::DocumentStore;
use crate::document_highlights::document_highlights;
use crate::document_symbols::document_symbols;
use crate::folding_ranges::folding_ranges;
use crate::hover::hover_for_position;
use crate::project_discovery::DiscoveryOptions;
use crate::project_service::ProjectService;
use crate::selection_ranges::selection_ranges;
use crate::semantic_tokens::{
    full_semantic_tokens_cancellable, range_semantic_tokens, semantic_classification_signature,
    semantic_tokens_legend,
};
use crate::snapshot::DocumentSnapshot;
use crate::uri::uri_to_path;
use crate::{inlay_hints, signature_help_for_position};

#[derive(Debug, Serialize, Deserialize)]
pub struct ProcessInfoParams {
    pub pid: u32,
}

pub enum ProcessInfoNotification {}

impl Notification for ProcessInfoNotification {
    type Params = ProcessInfoParams;
    const METHOD: &'static str = "enaml/processInfo";
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProcessExitParams {
    pub code: i32,
    pub reason: String,
}

pub enum ProcessExitNotification {}

impl Notification for ProcessExitNotification {
    type Params = ProcessExitParams;
    const METHOD: &'static str = "enaml/processExit";
}

#[derive(Debug, Clone)]
pub struct InitializationState {
    pub workspace_roots: Vec<Url>,
    pub workspace_paths: Vec<PathBuf>,
    pub root_uri: Option<Url>,
    pub target_version: (u8, u8),
    pub strict_dynamic_diagnostics: bool,
    pub inlay_hints: bool,
    pub type_inlay_hints: bool,
    pub parent_provider_hints: bool,
    pub discovery: DiscoveryOptions,
    pub client_capabilities: ClientCapabilities,
}

impl Default for InitializationState {
    fn default() -> Self {
        Self {
            workspace_roots: Vec::new(),
            workspace_paths: Vec::new(),
            root_uri: None,
            target_version: (3, 15),
            strict_dynamic_diagnostics: false,
            inlay_hints: false,
            type_inlay_hints: false,
            parent_provider_hints: false,
            discovery: DiscoveryOptions::default(),
            client_capabilities: ClientCapabilities::default(),
        }
    }
}

fn parse_target_version(value: &serde_json::Value) -> std::result::Result<(u8, u8), String> {
    let target = match value {
        serde_json::Value::Array(values) if values.len() == 2 => {
            let major = values[0].as_u64();
            let minor = values[1].as_u64();
            match (major, minor) {
                (Some(major), Some(minor))
                    if major <= u8::MAX as u64 && minor <= u8::MAX as u64 =>
                {
                    (major as u8, minor as u8)
                }
                _ => return Err("targetVersion array must contain two integers".to_string()),
            }
        }
        serde_json::Value::String(text) => {
            let mut parts = text.split('.');
            let major = parts.next().and_then(|part| part.parse::<u8>().ok());
            let minor = parts.next().and_then(|part| part.parse::<u8>().ok());
            if parts.next().is_some() {
                return Err("targetVersion string must be MAJOR.MINOR".to_string());
            }
            match (major, minor) {
                (Some(major), Some(minor)) => (major, minor),
                _ => return Err("targetVersion string must be MAJOR.MINOR".to_string()),
            }
        }
        serde_json::Value::Object(object) => {
            let major = object.get("major").and_then(serde_json::Value::as_u64);
            let minor = object.get("minor").and_then(serde_json::Value::as_u64);
            match (major, minor) {
                (Some(major), Some(minor))
                    if major <= u8::MAX as u64 && minor <= u8::MAX as u64 =>
                {
                    (major as u8, minor as u8)
                }
                _ => {
                    return Err("targetVersion object requires integer major and minor".to_string());
                }
            }
        }
        _ => return Err("targetVersion must be an array, string, or object".to_string()),
    };
    if target.0 != 3 || !(11..=15).contains(&target.1) {
        return Err(format!(
            "unsupported target version {}.{}; expected Python 3.11 through 3.15",
            target.0, target.1
        ));
    }
    Ok(target)
}

fn parse_string_array(
    object: &serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<Vec<String>> {
    object
        .get(name)
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
}

fn configured_target_version(
    options: Option<&serde_json::Value>,
) -> std::result::Result<(u8, u8), String> {
    let Some(options) = options else {
        return Ok((3, 15));
    };
    let serde_json::Value::Object(object) = options else {
        return Err("initializationOptions must be a JSON object".to_string());
    };
    let camel = object.get("targetVersion");
    let snake = object.get("target_version");
    match (camel, snake) {
        (Some(camel), Some(snake)) => {
            let camel_target = parse_target_version(camel)?;
            let snake_target = parse_target_version(snake)?;
            if camel_target != snake_target {
                return Err(
                    "conflicting targetVersion and target_version initialization options"
                        .to_string(),
                );
            }
            Ok(camel_target)
        }
        (Some(value), None) | (None, Some(value)) => parse_target_version(value),
        (None, None) => Ok((3, 15)),
    }
}

#[cfg(test)]
#[derive(Debug)]
pub struct AnalysisBarrier {
    entered: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
    blocking_release: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    enabled: AtomicBool,
}

#[cfg(test)]
impl AnalysisBarrier {
    pub fn new() -> Self {
        Self {
            entered: tokio::sync::Semaphore::new(0),
            release: tokio::sync::Semaphore::new(0),
            blocking_release: std::sync::Arc::new((
                std::sync::Mutex::new(false),
                std::sync::Condvar::new(),
            )),
            enabled: AtomicBool::new(false),
        }
    }

    pub fn enable(&self) {
        self.enabled.store(true, Ordering::SeqCst);
    }

    pub fn disable(&self) {
        self.enabled.store(false, Ordering::SeqCst);
    }

    pub async fn wait_entered(&self) {
        let permit = self.entered.acquire().await.unwrap();
        permit.forget();
    }

    pub fn release(&self) {
        self.release.add_permits(1);
        let (lock, condvar) = &*self.blocking_release;
        let mut released = lock.lock().unwrap();
        *released = true;
        condvar.notify_all();
    }

    fn pause_blocking(&self) {
        if !self.enabled.load(Ordering::SeqCst) {
            return;
        }
        self.entered.add_permits(1);
        let (lock, condvar) = &*self.blocking_release;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = condvar.wait(released).unwrap();
        }
        *released = false;
    }
}

#[cfg(test)]
impl Default for AnalysisBarrier {
    fn default() -> Self {
        Self::new()
    }
}

struct AnalysisWaitGuard {
    control: Arc<AnalysisControl>,
    cancel_on_drop: bool,
}

impl Drop for AnalysisWaitGuard {
    fn drop(&mut self) {
        if self.cancel_on_drop {
            self.control.cancel();
        }
    }
}

#[derive(Debug, Clone)]
struct SemanticSignatureState {
    generation: u64,
    signature: String,
    pending_generation: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ProtocolServer {
    client: Client,
    documents: Arc<RwLock<DocumentStore>>,
    shutdown_received: Arc<AtomicBool>,
    initialization: Arc<RwLock<InitializationState>>,
    document_generations: Arc<RwLock<HashMap<String, u64>>>,
    semantic_refresh_pending: Arc<AtomicBool>,
    semantic_signatures: Arc<RwLock<HashMap<String, String>>>,
    semantic_signature_generations: Arc<RwLock<HashMap<String, u64>>>,
    semantic_signature_states: Arc<RwLock<HashMap<String, SemanticSignatureState>>>,
    project: ProjectService,
    #[cfg(test)]
    analysis_barrier: Option<Arc<AnalysisBarrier>>,
    #[cfg(test)]
    semantic_signature_barrier: Option<Arc<AnalysisBarrier>>,
}
impl ProtocolServer {
    pub fn new(client: Client) -> Self {
        Self::with_shutdown_state(client, Arc::new(AtomicBool::new(false)))
    }

    pub fn with_shutdown_state(client: Client, shutdown_received: Arc<AtomicBool>) -> Self {
        Self::with_shared_state(
            client,
            shutdown_received,
            Arc::new(RwLock::new(InitializationState::default())),
        )
    }

    pub fn with_shared_state(
        client: Client,
        shutdown_received: Arc<AtomicBool>,
        initialization: Arc<RwLock<InitializationState>>,
    ) -> Self {
        let documents = Arc::new(RwLock::new(DocumentStore::new()));
        let project = ProjectService::new(
            client.clone(),
            Arc::clone(&documents),
            Arc::clone(&initialization),
        );
        Self {
            client,
            documents,
            shutdown_received,
            initialization,
            document_generations: Arc::new(RwLock::new(HashMap::new())),
            semantic_refresh_pending: Arc::new(AtomicBool::new(false)),
            semantic_signatures: Arc::new(RwLock::new(HashMap::new())),
            semantic_signature_generations: Arc::new(RwLock::new(HashMap::new())),
            semantic_signature_states: Arc::new(RwLock::new(HashMap::new())),
            project,
            #[cfg(test)]
            analysis_barrier: None,
            #[cfg(test)]
            semantic_signature_barrier: None,
        }
    }

    pub fn document_store(&self) -> Arc<RwLock<DocumentStore>> {
        Arc::clone(&self.documents)
    }

    pub fn take_semantic_refresh(&self) -> bool {
        self.semantic_refresh_pending.swap(false, Ordering::SeqCst)
    }

    #[cfg(test)]
    pub async fn wait_for_semantic_refresh(&self) {
        tokio::time::timeout(Duration::from_secs(1), async {
            while !self.semantic_refresh_pending.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("semantic classification did not finish");
    }

    #[cfg(test)]
    pub async fn wait_for_semantic_generation(&self, uri: &str, generation: u64) {
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let complete = self
                    .semantic_signature_states
                    .read()
                    .await
                    .get(uri)
                    .is_some_and(|state| state.generation >= generation);
                if complete {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("semantic generation did not finish");
    }

    pub fn initialization_state(&self) -> Arc<RwLock<InitializationState>> {
        Arc::clone(&self.initialization)
    }

    #[cfg(test)]
    pub fn set_analysis_barrier(&mut self, barrier: Arc<AnalysisBarrier>) {
        self.analysis_barrier = Some(barrier);
    }

    #[cfg(test)]
    pub fn set_semantic_signature_barrier(&mut self, barrier: Arc<AnalysisBarrier>) {
        self.semantic_signature_barrier = Some(barrier);
    }

    async fn document_generation(&self, uri: &str) -> u64 {
        self.document_generations
            .read()
            .await
            .get(uri)
            .copied()
            .unwrap_or(0)
    }

    async fn increment_document_generation(&self, uri: &str) {
        let mut generations = self.document_generations.write().await;
        let generation = generations.entry(uri.to_string()).or_insert(0);
        *generation = generation.saturating_add(1);
    }

    async fn run_blocking_analysis<T, F>(
        &self,
        uri: &str,
        snapshot: DocumentSnapshot,
        generation: u64,
        analysis: F,
    ) -> Option<T>
    where
        T: Send + 'static,
        F: FnOnce(&DocumentSnapshot, &AnalysisControl) -> Option<T> + Send + 'static,
    {
        self.run_blocking_analysis_impl(uri, snapshot, generation, analysis, true)
            .await
    }

    async fn run_blocking_analysis_impl<T, F>(
        &self,
        uri: &str,
        snapshot: DocumentSnapshot,
        generation: u64,
        analysis: F,
        use_request_barrier: bool,
    ) -> Option<T>
    where
        T: Send + 'static,
        F: FnOnce(&DocumentSnapshot, &AnalysisControl) -> Option<T> + Send + 'static,
    {
        let uri = uri.to_string();
        let shutdown = Arc::clone(&self.shutdown_received);
        let documents = Arc::clone(&self.documents);
        let generations = Arc::clone(&self.document_generations);
        let control = AnalysisControl::new(generation, Arc::clone(&shutdown));
        #[cfg(test)]
        let barrier = use_request_barrier
            .then(|| self.analysis_barrier.clone())
            .flatten();
        #[cfg(not(test))]
        let _ = use_request_barrier;

        let control_for_blocking = Arc::clone(&control);
        let task = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            if let Some(barrier) = barrier {
                barrier.pause_blocking();
            }

            if shutdown.load(Ordering::SeqCst) {
                return None;
            }
            if generations
                .try_read()
                .ok()
                .and_then(|map| map.get(&uri).copied())
                .unwrap_or(0)
                != generation
            {
                return None;
            }
            if documents
                .try_read()
                .ok()
                .and_then(|store| store.get(&uri).cloned())
                .is_none_or(|current| {
                    current.version() != snapshot.version()
                        || current.text() != snapshot.text()
                        || current.target_version() != snapshot.target_version()
                })
            {
                return None;
            }

            if control_for_blocking.is_cancelled() {
                return None;
            }
            let result = analysis(&snapshot, control_for_blocking.as_ref())?;

            if shutdown.load(Ordering::SeqCst) {
                return None;
            }
            if generations
                .try_read()
                .ok()
                .and_then(|map| map.get(&uri).copied())
                .unwrap_or(0)
                != generation
            {
                return None;
            }
            if documents
                .try_read()
                .ok()
                .and_then(|store| store.get(&uri).cloned())
                .is_none_or(|current| {
                    current.version() != snapshot.version()
                        || current.text() != snapshot.text()
                        || current.target_version() != snapshot.target_version()
                })
            {
                return None;
            }
            Some(result)
        });
        let mut wait_guard = AnalysisWaitGuard {
            control: Arc::clone(&control),
            cancel_on_drop: true,
        };
        let result = task.await.ok().flatten();
        wait_guard.cancel_on_drop = false;
        result
    }

    async fn record_semantic_change(&self, uri: &str, snapshot: &DocumentSnapshot) {
        #[cfg(test)]
        if let Some(barrier) = &self.semantic_signature_barrier
            && barrier.enabled.load(Ordering::SeqCst)
        {
            let barrier = Arc::clone(barrier);
            let _ = tokio::task::spawn_blocking(move || {
                barrier.entered.add_permits(1);
                let (lock, condvar) = &*barrier.blocking_release;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = condvar.wait(released).unwrap();
                }
                *released = false;
            })
            .await;
        }
        let generation = self.document_generation(uri).await;
        let signature = self
            .run_blocking_analysis_impl(
                uri,
                snapshot.clone(),
                generation,
                |snapshot, _control| Some(semantic_classification_signature(snapshot)),
                false,
            )
            .await;
        let Some(signature) = signature else {
            return;
        };

        let current_generation = self.document_generation(uri).await;
        if current_generation != generation
            || self.shutdown_received.load(Ordering::SeqCst)
            || !self.documents.read().await.get(uri).is_some_and(|current| {
                current.version() == snapshot.version()
                    && current.text() == snapshot.text()
                    && current.target_version() == snapshot.target_version()
            })
        {
            return;
        }

        let mut states = self.semantic_signature_states.write().await;
        let changed = states
            .get(uri)
            .is_some_and(|state| state.signature != signature);
        let is_new = !states.contains_key(uri);
        if states
            .get(uri)
            .is_some_and(|state| state.generation > generation)
        {
            drop(states);
            return;
        }
        states.insert(
            uri.to_string(),
            SemanticSignatureState {
                generation,
                signature,
                pending_generation: if changed || is_new {
                    Some(generation)
                } else {
                    None
                },
            },
        );
        drop(states);
        if changed || is_new {
            self.semantic_refresh_pending.store(true, Ordering::SeqCst);
            self.send_semantic_refresh_if_supported().await;
        }
    }

    fn schedule_semantic_change(&self, uri: String, snapshot: DocumentSnapshot) {
        let server = self.clone();
        tokio::spawn(async move {
            server.record_semantic_change(&uri, &snapshot).await;
        });
    }

    async fn send_semantic_refresh_if_supported(&self) {
        if self.shutdown_received.load(Ordering::SeqCst)
            || !self.semantic_refresh_pending.load(Ordering::SeqCst)
        {
            return;
        }
        let supports_refresh = self
            .initialization
            .read()
            .await
            .client_capabilities
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.semantic_tokens.as_ref())
            .and_then(|semantic| semantic.refresh_support)
            .unwrap_or(false);
        if !supports_refresh {
            return;
        }
        let mut states = self.semantic_signature_states.write().await;
        let has_pending = states
            .values()
            .any(|state| state.pending_generation.is_some());
        if !has_pending {
            return;
        }
        for state in states.values_mut() {
            state.pending_generation = None;
        }
        drop(states);
        self.semantic_refresh_pending.store(false, Ordering::SeqCst);
        match self.client.semantic_tokens_refresh().await {
            Ok(()) => {}
            Err(error) => {
                self.client
                    .log_message(
                        tower_lsp::lsp_types::MessageType::WARNING,
                        format!("semantic token refresh request failed: {error}"),
                    )
                    .await;
            }
        }
    }
    async fn publish_current_diagnostics(&self, uri: tower_lsp::lsp_types::Url, _version: i32) {
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        if let Some(snapshot) = snapshot {
            let document_generation = self.document_generation(uri.as_str()).await;
            let strict_dynamic_diagnostics =
                self.initialization.read().await.strict_dynamic_diagnostics;
            if let Some(diagnostics) = self
                .run_blocking_analysis(
                    uri.as_str(),
                    snapshot.clone(),
                    document_generation,
                    move |snapshot, _control| {
                        let mut diagnostics = diagnostics_for_snapshot(snapshot);
                        diagnostics.extend(instantiation_diagnostics_for_snapshot(snapshot));
                        diagnostics.extend(dynamic_diagnostics_for_snapshot(
                            snapshot,
                            strict_dynamic_diagnostics,
                        ));
                        Some(diagnostics)
                    },
                )
                .await
            {
                self.client
                    .publish_diagnostics(uri, diagnostics, Some(snapshot.version() as i32))
                    .await;
            }
        }
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for ProtocolServer {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        let target_version = configured_target_version(params.initialization_options.as_ref())
            .map_err(tower_lsp::jsonrpc::Error::invalid_params)?;
        let strict_dynamic_diagnostics = params
            .initialization_options
            .as_ref()
            .and_then(|options| options.as_object())
            .and_then(|object| {
                object
                    .get("diagnosticsMode")
                    .or_else(|| object.get("diagnostics_mode"))
                    .and_then(|value| value.as_str())
                    .map(|value| value == "strict")
            })
            .unwrap_or(false);
        let option_bool = |name: &str, default: bool| {
            params
                .initialization_options
                .as_ref()
                .and_then(|options| options.get(name))
                .and_then(|value| value.as_bool())
                .unwrap_or(default)
        };
        let inlay_hints = option_bool("inlayHints", false);
        let type_inlay_hints = option_bool("typeInlayHints", inlay_hints);
        let parent_provider_hints = option_bool("parentProviderHints", inlay_hints);

        let mut workspace_roots = Vec::new();
        if let Some(root_uri) = params.root_uri.clone() {
            if root_uri.scheme() != "file" {
                return Err(tower_lsp::jsonrpc::Error::invalid_params(
                    "rootUri must be a file URI",
                ));
            }
            workspace_roots.push(root_uri);
        }
        if let Some(folders) = &params.workspace_folders {
            for folder in folders {
                if folder.uri.scheme() != "file" {
                    return Err(tower_lsp::jsonrpc::Error::invalid_params(
                        "workspace folder URIs must be file URIs",
                    ));
                }
                if !workspace_roots.contains(&folder.uri) {
                    workspace_roots.push(folder.uri.clone());
                }
            }
        }
        let workspace_paths = workspace_roots
            .iter()
            .filter_map(|uri| uri_to_path(uri).ok())
            .collect();
        let discovery = params
            .initialization_options
            .as_ref()
            .and_then(|options| options.as_object())
            .map(|object| DiscoveryOptions {
                include: parse_string_array(object, "projectInclude")
                    .unwrap_or_else(|| DiscoveryOptions::default().include),
                exclude: parse_string_array(object, "projectExclude")
                    .unwrap_or_else(|| DiscoveryOptions::default().exclude),
            })
            .unwrap_or_default();

        {
            let mut documents = self.documents.write().await;
            documents.set_target_version(target_version);
        }
        {
            let mut initialization = self.initialization.write().await;
            *initialization = InitializationState {
                workspace_roots: workspace_roots.clone(),
                workspace_paths,
                root_uri: params.root_uri.clone(),
                target_version,
                strict_dynamic_diagnostics,
                inlay_hints,
                type_inlay_hints,
                parent_provider_hints,
                discovery,
                client_capabilities: params.capabilities,
            };
        }
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                completion_provider: Some(CompletionOptions {
                    resolve_provider: Some(true),
                    trigger_characters: Some(vec![".".to_string(), ":".to_string()]),
                    ..CompletionOptions::default()
                }),
                document_symbol_provider: Some(OneOf::Left(true)),
                definition_provider: Some(OneOf::Left(true)),
                type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
                references_provider: Some(OneOf::Left(true)),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                experimental: Some(serde_json::json!({
                    "typeHierarchyProvider": true
                })),
                signature_help_provider: Some(SignatureHelpOptions {
                    trigger_characters: Some(vec!["(".to_string(), ",".to_string()]),
                    retrigger_characters: None,
                    ..SignatureHelpOptions::default()
                }),
                document_link_provider: Some(DocumentLinkOptions {
                    resolve_provider: Some(false),
                    work_done_progress_options: Default::default(),
                }),
                inlay_hint_provider: Some(OneOf::Left(true)),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
                document_highlight_provider: Some(OneOf::Left(true)),
                selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
                semantic_tokens_provider: Some(
                    SemanticTokensServerCapabilities::SemanticTokensOptions(
                        SemanticTokensOptions {
                            work_done_progress_options: Default::default(),
                            legend: semantic_tokens_legend(),
                            range: Some(true),
                            full: Some(SemanticTokensFullOptions::Bool(true)),
                        },
                    ),
                ),
                workspace: Some(WorkspaceServerCapabilities {
                    workspace_folders: Some(WorkspaceFoldersServerCapabilities {
                        supported: Some(true),
                        change_notifications: Some(OneOf::Left(true)),
                    }),
                    file_operations: None,
                }),
                ..ServerCapabilities::default()
            },
            server_info: Some(ServerInfo {
                name: "enaml-lsp".to_string(),
                version: Some(env!("CARGO_PKG_VERSION").to_string()),
            }),
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        let pid = std::process::id();
        self.client
            .send_notification::<ProcessInfoNotification>(ProcessInfoParams { pid })
            .await;
        self.client
            .log_message(
                tower_lsp::lsp_types::MessageType::INFO,
                "enaml-lsp initialized",
            )
            .await;
        self.project.start_indexing().await;
    }

    async fn did_change_configuration(&self, params: DidChangeConfigurationParams) {
        let object = params.settings.as_object();
        let strict_value = object
            .and_then(|object| {
                object
                    .get("diagnosticsMode")
                    .or_else(|| object.get("diagnostics_mode"))
            })
            .or_else(|| {
                ["enaml-lsp", "enaml"].iter().find_map(|section| {
                    object
                        .and_then(|object| object.get(*section))
                        .and_then(|settings| settings.as_object())
                        .and_then(|settings| {
                            settings
                                .get("diagnosticsMode")
                                .or_else(|| settings.get("diagnostics_mode"))
                        })
                })
            });
        let mut strict_changed = false;
        if let Some(strict_value) = strict_value {
            let strict = match strict_value.as_str() {
                Some("strict") => true,
                Some("normal") => false,
                _ => {
                    self.client
                        .log_message(
                            tower_lsp::lsp_types::MessageType::WARNING,
                            "invalid diagnosticsMode configuration",
                        )
                        .await;
                    false
                }
            };
            let mut initialization = self.initialization.write().await;
            strict_changed = initialization.strict_dynamic_diagnostics != strict;
            initialization.strict_dynamic_diagnostics = strict;
        }
        let inlay_settings = object
            .and_then(|object| object.get("enaml-lsp"))
            .and_then(|value| value.as_object())
            .or(object);
        let mut inlay_changed = false;
        if let Some(settings) = inlay_settings {
            let mut initialization = self.initialization.write().await;
            let new_inlay = settings.get("inlayHints").and_then(|value| value.as_bool());
            let new_types = settings
                .get("typeInlayHints")
                .and_then(|value| value.as_bool());
            let new_providers = settings
                .get("parentProviderHints")
                .and_then(|value| value.as_bool());
            if let Some(value) = new_inlay {
                inlay_changed |= initialization.inlay_hints != value;
                initialization.inlay_hints = value;
            }
            if let Some(value) = new_types {
                inlay_changed |= initialization.type_inlay_hints != value;
                initialization.type_inlay_hints = value;
            }
            if let Some(value) = new_providers {
                inlay_changed |= initialization.parent_provider_hints != value;
                initialization.parent_provider_hints = value;
            }
        }
        if inlay_changed
            && self
                .initialization
                .read()
                .await
                .client_capabilities
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.inlay_hint.as_ref())
                .and_then(|inlay| inlay.refresh_support)
                .unwrap_or(false)
        {
            let _ = self.client.inlay_hint_refresh().await;
        }

        let target_value = object
            .and_then(|object| {
                object
                    .get("targetVersion")
                    .or_else(|| object.get("target_version"))
            })
            .or_else(|| {
                object
                    .and_then(|object| object.get("enaml"))
                    .and_then(|settings| settings.as_object())
                    .and_then(|settings| {
                        settings
                            .get("targetVersion")
                            .or_else(|| settings.get("target_version"))
                    })
            });

        let Some(target_value) = target_value else {
            if strict_changed {
                let open_documents = self.documents.read().await.snapshots();
                for (uri, snapshot) in open_documents {
                    if let Ok(uri) = tower_lsp::lsp_types::Url::parse(&uri) {
                        self.publish_current_diagnostics(uri, snapshot.version() as i32)
                            .await;
                    }
                }
            }
            return;
        };
        let target = match parse_target_version(target_value) {
            Ok(target) => target,
            Err(error) => {
                self.client
                    .log_message(
                        tower_lsp::lsp_types::MessageType::WARNING,
                        format!("invalid targetVersion configuration: {error}"),
                    )
                    .await;
                return;
            }
        };
        {
            let current = self.documents.read().await.target_version();
            if current == target {
                if strict_changed {
                    let open_documents = self.documents.read().await.snapshots();
                    for (uri, snapshot) in open_documents {
                        if let Ok(uri) = tower_lsp::lsp_types::Url::parse(&uri) {
                            self.publish_current_diagnostics(uri, snapshot.version() as i32)
                                .await;
                        }
                    }
                }
                return;
            }
        }

        let retargeted = {
            let mut documents = self.documents.write().await;
            documents.retarget_documents(target)
        };
        for (uri, _) in &retargeted {
            self.increment_document_generation(uri).await;
        }
        let affected_uris = retargeted
            .iter()
            .map(|(uri, snapshot)| (uri.clone(), snapshot.version()))
            .collect::<Vec<_>>();
        {
            let mut initialization = self.initialization.write().await;
            initialization.target_version = target;
        }

        for (uri, snapshot) in retargeted {
            self.record_semantic_change(&uri, &snapshot).await;
        }
        for (uri, version) in affected_uris {
            if let Ok(uri) = tower_lsp::lsp_types::Url::parse(&uri) {
                let latest = self.documents.read().await.get(uri.as_str()).cloned();
                if let Some(snapshot) = latest
                    && snapshot.target_version() == target
                {
                    let mut diagnostics = diagnostics_for_snapshot(&snapshot);
                    diagnostics.extend(instantiation_diagnostics_for_snapshot(&snapshot));
                    let strict = self.initialization.read().await.strict_dynamic_diagnostics;
                    diagnostics.extend(dynamic_diagnostics_for_snapshot(&snapshot, strict));
                    self.client
                        .publish_diagnostics(
                            uri,
                            diagnostics,
                            Some(snapshot.version().max(version).max(0) as i32),
                        )
                        .await;
                }
            }
        }
    }

    async fn did_change_workspace_folders(&self, params: DidChangeWorkspaceFoldersParams) {
        let mut initialization = self.initialization.write().await;
        let mut roots = initialization.workspace_roots.clone();
        for removed in params.event.removed {
            roots.retain(|root| root != &removed.uri);
        }
        for added in params.event.added {
            if added.uri.scheme() != "file" {
                self.client
                    .log_message(
                        tower_lsp::lsp_types::MessageType::ERROR,
                        "ignored non-file workspace folder".to_string(),
                    )
                    .await;
                continue;
            }
            if !roots.contains(&added.uri) {
                roots.push(added.uri);
            }
        }
        initialization.workspace_roots = roots;
        initialization.workspace_paths = initialization
            .workspace_roots
            .iter()
            .filter_map(|uri| uri_to_path(uri).ok())
            .collect();
        drop(initialization);
        self.project.start_indexing().await;
    }

    async fn shutdown(&self) -> Result<()> {
        self.shutdown_received.store(true, Ordering::SeqCst);
        self.project.shutdown().await;
        self.semantic_refresh_pending.store(false, Ordering::SeqCst);
        self.semantic_signature_states.write().await.clear();
        self.client
            .send_notification::<ProcessExitNotification>(ProcessExitParams {
                code: 0,
                reason: "shutdown".to_string(),
            })
            .await;
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri;
        let version = params.text_document.version;
        let text = params.text_document.text;
        if self.shutdown_received.load(Ordering::SeqCst) {
            return;
        }
        let snapshot = self
            .documents
            .read()
            .await
            .snapshot(uri.as_str(), i64::from(version), text);
        let changed = self.documents.write().await.open_snapshot(snapshot);
        if changed {
            self.increment_document_generation(uri.as_str()).await;
        }
        if !changed {
            return;
        }
        if let Some(snapshot) = self.documents.read().await.get(uri.as_str()).cloned() {
            self.publish_current_diagnostics(uri.clone(), version).await;
            self.schedule_semantic_change(uri.to_string(), snapshot);
        } else {
            self.publish_current_diagnostics(uri.clone(), version).await;
        }
        if let Ok(path) = uri_to_path(&uri) {
            self.project.reindex_changed(&[path]).await;
        }
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri;
        let version = params.text_document.version;
        let changes = params.content_changes;
        let text = changes
            .iter()
            .rev()
            .find(|change| change.range.is_none())
            .map(|change| change.text.clone());
        let Some(text) = text else {
            return;
        };
        if self.shutdown_received.load(Ordering::SeqCst) {
            return;
        }
        let accepts_change = {
            let documents = self.documents.read().await;
            documents
                .get(uri.as_str())
                .is_some_and(|current| current.version() < i64::from(version))
        };
        if !accepts_change {
            return;
        }
        let snapshot = self
            .documents
            .read()
            .await
            .snapshot(uri.as_str(), i64::from(version), text);
        let changed = self.documents.write().await.change_snapshot(snapshot);
        if changed {
            self.increment_document_generation(uri.as_str()).await;
        }
        if changed {
            if let Some(snapshot) = self.documents.read().await.get(uri.as_str()).cloned() {
                self.publish_current_diagnostics(uri.clone(), version).await;
                self.schedule_semantic_change(uri.to_string(), snapshot);
            } else {
                self.publish_current_diagnostics(uri.clone(), version).await;
            }
            if let Ok(path) = uri_to_path(&uri) {
                self.project.reindex_changed(&[path]).await;
            }
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        if self.shutdown_received.load(Ordering::SeqCst) {
            return;
        }
        self.increment_document_generation(uri.as_str()).await;
        self.documents.write().await.close(uri.as_str());
        self.semantic_signatures.write().await.remove(uri.as_str());
        self.semantic_signature_generations
            .write()
            .await
            .remove(uri.as_str());
        self.semantic_signature_states
            .write()
            .await
            .remove(uri.as_str());
        if self.semantic_signatures.read().await.is_empty() {
            self.semantic_refresh_pending.store(false, Ordering::SeqCst);
        }
        if let Ok(path) = uri_to_path(&uri) {
            self.project.reindex_changed(&[path]).await;
        }
        self.client.publish_diagnostics(uri, Vec::new(), None).await;
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let changed = params
            .changes
            .into_iter()
            .filter_map(|change| uri_to_path(&change.uri).ok())
            .collect::<Vec<_>>();
        self.project.reindex_changed(&changed).await;
    }

    async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let document_generation = self.document_generation(uri.as_str()).await;
        let position = params.text_document_position.position;
        let project = self.project.clone();
        let items = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                document_generation,
                move |snapshot, _control| Some(project.completions(snapshot, position)),
            )
            .await;
        match items {
            Some(items) => Ok(Some(CompletionResponse::Array(items))),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn completion_resolve(&self, item: CompletionItem) -> Result<CompletionItem> {
        let uri = item
            .data
            .as_ref()
            .and_then(|data| data.get("uri"))
            .and_then(|value| value.as_str())
            .ok_or_else(|| {
                tower_lsp::jsonrpc::Error::invalid_params("completion item has no source URI")
            })?;
        let snapshot = self
            .documents
            .read()
            .await
            .get(uri)
            .cloned()
            .ok_or_else(|| {
                tower_lsp::jsonrpc::Error::invalid_params("completion source document is closed")
            })?;
        self.project
            .resolve_completion(&snapshot, item)
            .map_err(|message| tower_lsp::jsonrpc::Error::invalid_params(message))
    }

    async fn signature_help(&self, params: SignatureHelpParams) -> Result<Option<SignatureHelp>> {
        let uri = params.text_document_position_params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let generation = self.document_generation(uri.as_str()).await;
        let position = params.text_document_position_params.position;
        let result = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                generation,
                move |snapshot, _control| Some(signature_help_for_position(snapshot, position)),
            )
            .await;
        match result {
            Some(help) => Ok(help),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn document_link(&self, params: DocumentLinkParams) -> Result<Option<Vec<DocumentLink>>> {
        let uri = params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let generation = self.document_generation(uri.as_str()).await;
        let project = self.project.clone();
        let result = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                generation,
                move |snapshot, _control| Some(project.document_links(snapshot)),
            )
            .await;
        result
            .map(Some)
            .ok_or_else(tower_lsp::jsonrpc::Error::request_cancelled)
    }

    async fn inlay_hint(&self, params: InlayHintParams) -> Result<Option<Vec<InlayHint>>> {
        let uri = params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let state = self.initialization.read().await;
        let enabled = state.inlay_hints;
        let types = state.type_inlay_hints;
        let providers = state.parent_provider_hints;
        drop(state);
        let generation = self.document_generation(uri.as_str()).await;
        let range = params.range;
        let result = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                generation,
                move |snapshot, _control| {
                    Some(
                        inlay_hints(snapshot, enabled, types, providers)
                            .into_iter()
                            .filter(|hint| {
                                hint.position.line >= range.start.line
                                    && hint.position.line <= range.end.line
                            })
                            .collect(),
                    )
                },
            )
            .await;
        result
            .map(Some)
            .ok_or_else(tower_lsp::jsonrpc::Error::request_cancelled)
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let position_params = params.text_document_position_params;
        let uri = position_params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let document_generation = self.document_generation(uri.as_str()).await;
        let position = position_params.position;
        let project = self.project.clone();
        let definition = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                document_generation,
                move |snapshot, _control| {
                    Some(
                        project
                            .definition(snapshot, position)
                            .or_else(|| definition_for_position(snapshot, position)),
                    )
                },
            )
            .await;
        match definition {
            Some(location) => Ok(location.map(GotoDefinitionResponse::Scalar)),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn goto_type_definition(
        &self,
        params: GotoTypeDefinitionParams,
    ) -> Result<Option<GotoTypeDefinitionResponse>> {
        let params = params.text_document_position_params;
        let uri = params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let generation = self.document_generation(uri.as_str()).await;
        let project = self.project.clone();
        let position = params.position;
        let result = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                generation,
                move |snapshot, _control| Some(project.definition(snapshot, position)),
            )
            .await;
        match result {
            Some(location) => Ok(location.map(GotoTypeDefinitionResponse::Scalar)),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn references(&self, params: ReferenceParams) -> Result<Option<Vec<Location>>> {
        let uri = params.text_document_position.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let generation = self.document_generation(uri.as_str()).await;
        let position = params.text_document_position.position;
        let include_declaration = params.context.include_declaration;
        let project = self.project.clone();
        let result = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                generation,
                move |snapshot, _control| {
                    Some(project.references(snapshot, position, include_declaration))
                },
            )
            .await;
        result
            .map(Some)
            .ok_or_else(tower_lsp::jsonrpc::Error::request_cancelled)
    }

    async fn symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> Result<Option<Vec<SymbolInformation>>> {
        Ok(Some(self.project.workspace_symbols(params)))
    }

    async fn prepare_type_hierarchy(
        &self,
        params: TypeHierarchyPrepareParams,
    ) -> Result<Option<Vec<TypeHierarchyItem>>> {
        let uri = params.text_document_position_params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        Ok(self
            .project
            .prepare_type_hierarchy(&snapshot, params.text_document_position_params.position)
            .map(|item| vec![item]))
    }

    async fn supertypes(
        &self,
        params: TypeHierarchySupertypesParams,
    ) -> Result<Option<Vec<TypeHierarchyItem>>> {
        Ok(Some(self.project.supertypes(&params.item)))
    }

    async fn subtypes(
        &self,
        params: TypeHierarchySubtypesParams,
    ) -> Result<Option<Vec<TypeHierarchyItem>>> {
        Ok(Some(self.project.subtypes(&params.item)))
    }

    async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
        let position_params = params.text_document_position_params;
        let uri = position_params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let document_generation = self.document_generation(uri.as_str()).await;
        let position = position_params.position;
        let hover = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                document_generation,
                move |snapshot, _control| Some(hover_for_position(snapshot, position)),
            )
            .await;
        match hover {
            Some(hover) => Ok(hover),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> Result<Option<DocumentSymbolResponse>> {
        let uri = params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let document_generation = self.document_generation(uri.as_str()).await;
        let symbols = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                document_generation,
                |snapshot, _control| Some(document_symbols(snapshot)),
            )
            .await;
        match symbols {
            Some(symbols) => Ok(Some(DocumentSymbolResponse::Nested(symbols))),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn selection_range(
        &self,
        params: SelectionRangeParams,
    ) -> Result<Option<Vec<SelectionRange>>> {
        let uri = params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let document_generation = self.document_generation(uri.as_str()).await;
        let positions = params.positions;
        let ranges = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                document_generation,
                move |snapshot, _control| Some(selection_ranges(snapshot, &positions)),
            )
            .await;
        match ranges {
            Some(ranges) => Ok(Some(ranges)),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn folding_range(&self, params: FoldingRangeParams) -> Result<Option<Vec<FoldingRange>>> {
        let uri = params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let document_generation = self.document_generation(uri.as_str()).await;
        let ranges = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                document_generation,
                |snapshot, _control| Some(folding_ranges(snapshot)),
            )
            .await;
        match ranges {
            Some(ranges) => Ok(Some(ranges)),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn document_highlight(
        &self,
        params: DocumentHighlightParams,
    ) -> Result<Option<Vec<DocumentHighlight>>> {
        let position_params = params.text_document_position_params;
        let uri = position_params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let document_generation = self.document_generation(uri.as_str()).await;
        let position = position_params.position;
        let highlights = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                document_generation,
                move |snapshot, _control| Some(document_highlights(snapshot, position)),
            )
            .await;
        match highlights {
            Some(highlights) => Ok(Some(highlights)),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn semantic_tokens_range(
        &self,
        params: SemanticTokensRangeParams,
    ) -> Result<Option<SemanticTokensRangeResult>> {
        let uri = params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let document_generation = self.document_generation(uri.as_str()).await;
        let range = params.range;
        let ranged = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                document_generation,
                move |snapshot, _control| Some(range_semantic_tokens(snapshot, range)),
            )
            .await;
        match ranged {
            Some(tokens) => Ok(Some(SemanticTokensRangeResult::Tokens(tokens))),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }

    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> Result<Option<SemanticTokensResult>> {
        let uri = params.text_document.uri;
        let snapshot = self.documents.read().await.get(uri.as_str()).cloned();
        let Some(snapshot) = snapshot else {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(
                "document is not open",
            ));
        };
        let document_generation = self.document_generation(uri.as_str()).await;
        let tokens = self
            .run_blocking_analysis(
                uri.as_str(),
                snapshot,
                document_generation,
                full_semantic_tokens_cancellable,
            )
            .await;
        match tokens {
            Some(tokens) => Ok(Some(SemanticTokensResult::Tokens(tokens))),
            None => Err(tower_lsp::jsonrpc::Error::request_cancelled()),
        }
    }
}

#[cfg(test)]
mod tower_lsp_tests {
    use crate::snapshot::DocumentSnapshot;
    use futures::{SinkExt, StreamExt};
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;
    use tower::Service;
    use tower::ServiceExt;
    use tower_lsp::{LspService, jsonrpc::Request};

    use super::{AnalysisBarrier, InitializationState, ProtocolServer};

    fn initialize_request(id: i64) -> Request {
        Request::build("initialize")
            .params(json!({"processId":null,"rootUri":null,"capabilities":{}}))
            .id(id)
            .finish()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_indexes_project_protocol_features_and_emits_progress() {
        let root =
            std::env::temp_dir().join(format!("enaml-lsp-project-protocol-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let model = root.join("model.py");
        let view = root.join("view.enaml");
        std::fs::write(&model, "class Person:\n    pass\n").unwrap();
        let view_text =
            "from model import Person\n\nenamldef View(Person):\n    attr person: Person\n";
        std::fs::write(&view, view_text).unwrap();
        let root_uri = crate::path_to_uri(&root).unwrap();
        let view_uri = crate::path_to_uri(&view).unwrap();

        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let initialize = Request::build("initialize")
            .params(json!({
                "processId": null,
                "rootUri": root_uri,
                "workspaceFolders": [{
                    "uri": root_uri,
                    "name": "project"
                }],
                "capabilities": {}
            }))
            .id(1)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(initialize)
            .await
            .unwrap();
        assert!(response.unwrap().error().is_none());
        let initialized = Request::build("initialized").params(json!({})).finish();
        let initialized_call = service.ready().await.unwrap().call(initialized);
        let first_notification = socket.next();
        let (_, first_notification) = tokio::join!(initialized_call, first_notification);
        assert!(first_notification.is_some());

        let mut saw_progress = false;
        while !saw_progress {
            let notification = tokio::time::timeout(Duration::from_secs(2), socket.next())
                .await
                .expect("index progress notification")
                .expect("notification stream closed");
            saw_progress = notification.method() == "$/progress";
        }
        let drain = tokio::spawn(async move { while socket.next().await.is_some() {} });

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": view_uri,
                    "languageId": "enaml",
                    "version": 1,
                    "text": view_text
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        let mut workspace_symbols = Vec::new();
        for id in 2..100 {
            let request = Request::build("workspace/symbol")
                .params(json!({"query": "Person"}))
                .id(id)
                .finish();
            let result = service
                .ready()
                .await
                .unwrap()
                .call(request)
                .await
                .unwrap()
                .unwrap();
            workspace_symbols = result
                .result()
                .and_then(|value| value.as_array())
                .cloned()
                .unwrap_or_default();
            if !workspace_symbols.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!workspace_symbols.is_empty());

        let definition = Request::build("textDocument/definition")
            .params(json!({
                "textDocument": {"uri": view_uri},
                "position": {"line": 2, "character": 15}
            }))
            .id(30)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(definition)
            .await
            .unwrap()
            .unwrap();
        let location = response.result().expect("cross-file definition result");
        assert_eq!(
            location["uri"],
            crate::path_to_uri(&model).unwrap().to_string()
        );

        let references = Request::build("textDocument/references")
            .params(json!({
                "textDocument": {"uri": view_uri},
                "position": {"line": 2, "character": 15},
                "context": {"includeDeclaration": true}
            }))
            .id(31)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(references)
            .await
            .unwrap()
            .unwrap();
        assert!(
            response
                .result()
                .and_then(|value| value.as_array())
                .is_some_and(|items| !items.is_empty())
        );

        let hierarchy = Request::build("textDocument/prepareTypeHierarchy")
            .params(json!({
                "textDocument": {"uri": view_uri},
                "position": {"line": 2, "character": 11}
            }))
            .id(32)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(hierarchy)
            .await
            .unwrap()
            .unwrap();
        let item = response
            .result()
            .and_then(|result| result.as_array())
            .and_then(|items| items.first())
            .cloned()
            .expect("prepared hierarchy item");

        let supertypes = Request::build("typeHierarchy/supertypes")
            .params(json!({"item": item}))
            .id(33)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(supertypes)
            .await
            .unwrap()
            .unwrap();
        assert!(
            response
                .result()
                .and_then(|result| result.as_array())
                .is_some_and(|items| !items.is_empty())
        );

        drain.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_serves_m4_providers_and_rejects_stale_completion() {
        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let uri = "file:///tmp/M4Providers.enaml";
        let source = "def update(first, second=2):\n    pass\n\nenamldef Main(Window):\n    attr title: str = \"Hello\"\n    attr docs = \"https://example.com\"\n    update(1, ";
        let initialize = Request::build("initialize")
            .params(json!({
                "processId": null,
                "rootUri": null,
                "initializationOptions": {
                    "inlayHints": true,
                    "typeInlayHints": true,
                    "parentProviderHints": false
                },
                "capabilities": {
                    "workspace": {
                        "inlayHint": {"refreshSupport": true}
                    }
                }
            }))
            .id(1)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(initialize)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            response.result().unwrap()["capabilities"]["completionProvider"]["resolveProvider"],
            true
        );
        assert!(response.result().unwrap()["capabilities"]["signatureHelpProvider"].is_object());
        assert!(response.result().unwrap()["capabilities"]["documentLinkProvider"].is_object());
        assert!(response.result().unwrap()["capabilities"]["inlayHintProvider"].is_boolean());
        let initialized = Request::build("initialized").params(json!({})).finish();
        let initialized_call = service.ready().await.unwrap().call(initialized);
        let first_notification = socket.next();
        let _ = tokio::join!(initialized_call, first_notification);
        let drain = tokio::spawn(async move { while socket.next().await.is_some() {} });

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": "enaml",
                    "version": 1,
                    "text": source
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        let signature = Request::build("textDocument/signatureHelp")
            .params(json!({
                "textDocument": {"uri": uri},
                "position": {"line": 6, "character": 14}
            }))
            .id(2)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(signature)
            .await
            .unwrap()
            .unwrap();
        assert!(response.result().unwrap()["signatures"].is_array());

        let links = Request::build("textDocument/documentLink")
            .params(json!({"textDocument": {"uri": uri}}))
            .id(3)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(links)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.result().unwrap().as_array().unwrap().len(), 1);

        let hints = Request::build("textDocument/inlayHint")
            .params(json!({
                "textDocument": {"uri": uri},
                "range": {
                    "start": {"line": 0, "character": 0},
                    "end": {"line": 8, "character": 0}
                }
            }))
            .id(4)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(hints)
            .await
            .unwrap()
            .unwrap();
        assert!(
            response
                .result()
                .and_then(|value| value.as_array())
                .unwrap()
                .iter()
                .any(|hint| { hint.pointer("/label") == Some(&serde_json::json!(": str")) })
        );

        let completion = Request::build("textDocument/completion")
            .params(json!({
                "textDocument": {"uri": uri},
                "position": {"line": 6, "character": 14},
                "context": {"triggerKind": 1}
            }))
            .id(5)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(completion)
            .await
            .unwrap()
            .unwrap();
        let item = response
            .result()
            .and_then(|value| value.as_array())
            .and_then(|items| items.iter().find(|item| item["label"] == "title").cloned());
        assert!(item.is_some());

        let change = Request::build("textDocument/didChange")
            .params(json!({
                "textDocument": {"uri": uri, "version": 2},
                "contentChanges": [{"text": source.replace("title: str", "title: int")}]
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(change).await;
        let resolve = Request::build("completionItem/resolve")
            .params(item.unwrap())
            .id(6)
            .finish();
        let response = service
            .ready()
            .await
            .unwrap()
            .call(resolve)
            .await
            .unwrap()
            .unwrap();
        assert!(response.error().is_some());
        drain.abort();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_initialize_is_routed_once() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let initialize = initialize_request(1);

        let response = service
            .ready()
            .await
            .unwrap()
            .call(initialize.clone())
            .await;
        assert!(matches!(response, Ok(Some(_))));

        let duplicate = service.ready().await.unwrap().call(initialize).await;
        assert!(matches!(duplicate, Ok(Some(response)) if response.error().is_some()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_initialized_sends_process_info() {
        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let initialized = Request::build("initialized").params(json!({})).finish();
        let call_future = service.ready().await.unwrap().call(initialized);
        let receive_future = socket.next();
        let (response, notification) = tokio::join!(call_future, receive_future);
        assert!(matches!(response, Ok(None) | Ok(Some(_))));
        let notification = notification.expect("client socket");
        assert_eq!(notification.method(), "enaml/processInfo");
        let params = notification.params().expect("process info params");
        assert!(params["pid"].as_u64().is_some());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_consumes_typed_initialization_state() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let initialization = Arc::new(tokio::sync::RwLock::new(InitializationState::default()));
        let initialization_for_server = Arc::clone(&initialization);
        let (mut service, mut socket) = LspService::new(move |client| {
            ProtocolServer::with_shared_state(
                client,
                Arc::clone(&shutdown),
                Arc::clone(&initialization_for_server),
            )
        });

        let initialize = Request::build("initialize")
            .params(json!({
                "processId": null,
                "clientInfo": {"name": "Visual Studio Code", "version": "1.85.0"},
                "locale": "en",
                "rootUri": "file:///c:/Enaml",
                "rootPath": "c:\\Enaml",
                "trace": "off",
                "workspaceFolders": [
                    {"uri": "file:///c:/Enaml", "name": "Enaml"}
                ],
                "initializationOptions": {
                    "targetVersion": [3, 14]
                },
                "capabilities": {}
            }))
            .id(1)
            .finish();
        let response = service.ready().await.unwrap().call(initialize).await;
        assert!(matches!(response, Ok(Some(_))));

        let state = initialization.read().await;
        assert_eq!(state.target_version, (3, 14));
        assert_eq!(state.workspace_roots.len(), 1);
        assert_eq!(state.workspace_roots[0].as_str(), "file:///c:/Enaml");
        drop(state);

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///c:/Enaml/Main.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "lazy import package\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        let notification = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("diagnostic notification")
            .expect("client socket");
        assert_eq!(notification.method(), "textDocument/publishDiagnostics");
        let params = notification.params().expect("diagnostic params");
        let diagnostics = params["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0]["severity"], 2);
        assert_eq!(diagnostics[0]["code"], "TargetVersion");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_updates_workspace_folders_after_initialization() {
        let root_a = std::env::temp_dir().join("enaml-lsp-workspace-a");
        let root_b = std::env::temp_dir().join("enaml-lsp-workspace-b");
        let initialization = Arc::new(tokio::sync::RwLock::new(InitializationState::default()));
        let state = Arc::clone(&initialization);
        let (mut service, mut socket) = LspService::new(move |client| {
            ProtocolServer::with_shared_state(
                client,
                Arc::new(AtomicBool::new(false)),
                Arc::clone(&state),
            )
        });
        let root_a_uri = crate::path_to_uri(&root_a).unwrap();
        let root_b_uri = crate::path_to_uri(&root_b).unwrap();
        let initialize = Request::build("initialize")
            .params(json!({
                "processId": null,
                "rootUri": root_a_uri,
                "workspaceFolders": [{
                    "uri": root_a_uri,
                    "name": "a"
                }],
                "capabilities": {}
            }))
            .id(1)
            .finish();
        let _ = service.ready().await.unwrap().call(initialize).await;

        let change = Request::build("workspace/didChangeWorkspaceFolders")
            .params(json!({
                "event": {
                    "added": [{"uri": root_b_uri, "name": "b"}],
                    "removed": [{"uri": root_a_uri, "name": "a"}]
                }
            }))
            .finish();
        let change_call = service.ready().await.unwrap().call(change);
        let notification = socket.next();
        let _ = tokio::join!(change_call, notification);
        let state = initialization.read().await;
        assert_eq!(state.workspace_roots, vec![root_b_uri.clone()]);
        assert_eq!(state.workspace_paths, vec![root_b]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_rejects_conflicting_initialization_options() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let initialize = Request::build("initialize")
            .params(json!({
                "processId": null,
                "rootUri": null,
                "workspaceFolders": null,
                "initializationOptions": {
                    "targetVersion": [3, 14],
                    "target_version": [3, 15]
                },
                "capabilities": {}
            }))
            .id(1)
            .finish();
        let response = service.ready().await.unwrap().call(initialize).await;
        assert!(matches!(
            response,
            Ok(Some(response))
                if response.error().is_some_and(|error| error.code == tower_lsp::jsonrpc::ErrorCode::InvalidParams)
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_diagnostic_overlap_drops_stale_change() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(AnalysisBarrier::new());
        let barrier_for_server = Arc::clone(&barrier);
        let (mut service, mut socket) = LspService::new(move |client| {
            let mut server = ProtocolServer::with_shutdown_state(client, Arc::clone(&shutdown));
            server.set_analysis_barrier(Arc::clone(&barrier_for_server));
            server
        });
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Overlap.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Broken(\n"
                }
            }))
            .finish();
        barrier.disable();
        let _ = service.ready().await.unwrap().call(open).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("initial diagnostic");

        barrier.enable();
        let held_request = Request::build("textDocument/semanticTokens/full")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/Overlap.enaml"}
            }))
            .id(2)
            .finish();
        let held_future = service.ready().await.unwrap().call(held_request);
        let held_task = tokio::spawn(held_future);
        tokio::time::timeout(Duration::from_secs(2), barrier.wait_entered())
            .await
            .expect("diagnostic work did not enter barrier");
        barrier.disable();

        let newer_change = Request::build("textDocument/didChange")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Overlap.enaml",
                    "version": 2
                },
                "contentChanges": [{
                    "text": "enamldef Repaired(Window):\n    pass\n"
                }]
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(newer_change).await;
        barrier.release();
        let held_response = held_task.await.unwrap();
        assert!(matches!(
            held_response,
            Ok(Some(response)) if response.error().is_some()
                || response.result().is_some()
        ));

        let notification = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("newer diagnostic notification")
            .expect("client socket");
        assert_eq!(notification.method(), "textDocument/publishDiagnostics");
        let params = notification.params().expect("diagnostic params");
        assert_eq!(params["uri"], "file:///tmp/Overlap.enaml");
        assert_eq!(params["version"], 2);
        assert_eq!(params["diagnostics"], json!([]));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_cross_document_overlap_is_isolated() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(AnalysisBarrier::new());
        let barrier_for_server = Arc::clone(&barrier);
        let (mut service, mut socket) = LspService::new(move |client| {
            let mut server = ProtocolServer::with_shutdown_state(client, Arc::clone(&shutdown));
            server.set_analysis_barrier(Arc::clone(&barrier_for_server));
            server
        });
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;

        barrier.disable();
        let open_a = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/A.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef A(Window):\n    pass\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open_a).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("document A diagnostic");

        let open_b = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/B.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef B(Window):\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open_b).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("document B diagnostic");

        barrier.enable();
        let held_a = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/A.enaml"}}))
            .id(2)
            .finish();
        let held_future = service.ready().await.unwrap().call(held_a);
        let held_task = tokio::spawn(held_future);
        barrier.wait_entered().await;

        barrier.disable();
        let change_b = Request::build("textDocument/didChange")
            .params(json!({
                "textDocument":{"uri":"file:///tmp/B.enaml","version":2},
                "contentChanges":[{"text":"enamldef B(Window):\n    pass\n"}]
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(change_b).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("document B repaired diagnostic");
        barrier.release();

        let response_a = held_task.await.unwrap();
        assert!(matches!(response_a, Ok(Some(response)) if response.error().is_none()));

        let semantic_b = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/B.enaml"}}))
            .id(3)
            .finish();
        let response_b = service.ready().await.unwrap().call(semantic_b).await;
        assert!(matches!(response_b, Ok(Some(response)) if response.error().is_none()));

        let close_b = Request::build("textDocument/didClose")
            .params(json!({"textDocument":{"uri":"file:///tmp/B.enaml"}}))
            .finish();
        let _ = service.ready().await.unwrap().call(close_b).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("document B close diagnostic");

        barrier.enable();
        let held_a_after_close = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/A.enaml"}}))
            .id(4)
            .finish();
        let held_future = service.ready().await.unwrap().call(held_a_after_close);
        let held_task = tokio::spawn(held_future);
        barrier.wait_entered().await;
        barrier.release();
        let response_a = held_task.await.unwrap();
        assert!(matches!(response_a, Ok(Some(response)) if response.error().is_none()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_close_and_shutdown_drop_held_token_work() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(AnalysisBarrier::new());
        let barrier_for_server = Arc::clone(&barrier);
        let (mut service, _) = LspService::new(move |client| {
            let mut server = ProtocolServer::with_shutdown_state(client, Arc::clone(&shutdown));
            server.set_analysis_barrier(Arc::clone(&barrier_for_server));
            server
        });
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Close.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Main(Window):\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        barrier.enable();
        let semantic = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/Close.enaml"}}))
            .id(2)
            .finish();
        let semantic_future = service.ready().await.unwrap().call(semantic);
        let semantic_task = tokio::spawn(semantic_future);
        barrier.wait_entered().await;
        barrier.disable();

        let close = Request::build("textDocument/didClose")
            .params(json!({
                "textDocument":{"uri":"file:///tmp/Close.enaml"}
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(close).await;
        barrier.release();
        let response = semantic_task.await.unwrap();
        assert!(matches!(
            response,
            Ok(Some(response))
                if response.error().is_some_and(|error| {
                    error.code == tower_lsp::jsonrpc::ErrorCode::RequestCancelled
                })
        ));

        let reopen = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Close.enaml",
                    "languageId": "enaml",
                    "version": 2,
                    "text": "enamldef NewWindow(Window):\n    pass\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(reopen).await;
        let new_semantic = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/Close.enaml"}}))
            .id(3)
            .finish();
        let response = service.ready().await.unwrap().call(new_semantic).await;
        assert!(matches!(response, Ok(Some(response)) if response.error().is_none()));

        barrier.enable();
        let held = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/Close.enaml"}}))
            .id(4)
            .finish();
        let held_future = service.ready().await.unwrap().call(held);
        let held_task = tokio::spawn(held_future);
        barrier.wait_entered().await;
        barrier.disable();
        let shutdown = Request::build("shutdown").id(5).finish();
        let _ = service.ready().await.unwrap().call(shutdown).await;
        barrier.release();
        let response = tokio::time::timeout(Duration::from_secs(2), held_task)
            .await
            .expect("retargeted held request did not settle")
            .unwrap();
        assert!(matches!(
            response,
            Ok(Some(response))
                if response.error().is_some_and(|error| {
                    error.code == tower_lsp::jsonrpc::ErrorCode::RequestCancelled
                })
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_cancel_drops_held_work_and_new_request_succeeds() {
        let barrier = Arc::new(AnalysisBarrier::new());
        let barrier_for_server = Arc::clone(&barrier);
        let (mut service, _) = LspService::new(move |client| {
            let mut server = ProtocolServer::new(client);
            server.set_analysis_barrier(Arc::clone(&barrier_for_server));
            server
        });
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Cancel.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Main(Window):\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        barrier.enable();
        let semantic = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/Cancel.enaml"}}))
            .id(2)
            .finish();
        let semantic_future = service.ready().await.unwrap().call(semantic);
        let semantic_task = tokio::spawn(semantic_future);
        barrier.wait_entered().await;
        barrier.disable();

        let change = Request::build("textDocument/didChange")
            .params(json!({
                "textDocument":{"uri":"file:///tmp/Cancel.enaml","version":2},
                "contentChanges":[{"text":"enamldef NewMain(Window):\n    pass\n"}]
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(change).await;

        let cancel = Request::build("$/cancelRequest")
            .params(json!({"id":2}))
            .finish();
        let _ = service.ready().await.unwrap().call(cancel).await;
        barrier.release();
        let response = semantic_task.await.unwrap();
        assert!(matches!(
            response,
            Ok(Some(response))
                if response.error().is_some_and(|error| {
                    error.code == tower_lsp::jsonrpc::ErrorCode::RequestCancelled
                })
        ));

        barrier.disable();

        let new_semantic = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/Cancel.enaml"}}))
            .id(3)
            .finish();
        let response = service.ready().await.unwrap().call(new_semantic).await;
        assert!(matches!(response, Ok(Some(response)) if response.error().is_none()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_did_change_configuration_records_refresh_without_support() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/ConfigRefresh.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Main(Window):\n    attr title: str\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        service.inner().wait_for_semantic_refresh().await;
        assert!(service.inner().take_semantic_refresh());

        let configuration = Request::build("workspace/didChangeConfiguration")
            .params(json!({"settings":{"targetVersion":[3,14]}}))
            .finish();
        let _ = service.ready().await.unwrap().call(configuration).await;
        assert!(!service.inner().take_semantic_refresh());

        let invalid = Request::build("workspace/didChangeConfiguration")
            .params(json!({"settings":{"targetVersion":[2,7]}}))
            .finish();
        let _ = service.ready().await.unwrap().call(invalid).await;
        assert!(!service.inner().take_semantic_refresh());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_semantic_refresh_uses_client_request_and_response() {
        let (mut service, socket) = LspService::new(ProtocolServer::new);
        let initialize = Request::build("initialize")
            .params(json!({
                "processId": null,
                "rootUri": null,
                "capabilities": {
                    "workspace": {
                        "semanticTokens": {"refreshSupport": true}
                    }
                }
            }))
            .id(1)
            .finish();
        let _ = service.ready().await.unwrap().call(initialize).await;

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/RefreshRequest.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Main(Window):\n    attr title: str\n"
                }
            }))
            .finish();
        let open_task =
            tokio::spawn(async move { service.ready().await.unwrap().call(open).await });

        let (mut request_stream, mut response_sink) = socket.split();
        let refresh = loop {
            let request = tokio::time::timeout(Duration::from_secs(2), request_stream.next())
                .await
                .expect("server semantic refresh request")
                .expect("client socket");
            if request.method() == "workspace/semanticTokens/refresh" {
                break request;
            }
        };
        let refresh_id = refresh.id().cloned().expect("refresh request id");
        response_sink
            .send(tower_lsp::jsonrpc::Response::from_ok(
                refresh_id,
                json!(null),
            ))
            .await
            .expect("refresh response");
        let open_response = open_task.await.expect("open task");
        assert!(matches!(open_response, Ok(None) | Ok(Some(_))));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_target_retarget_invalidates_held_analysis() {
        let barrier = Arc::new(AnalysisBarrier::new());
        let barrier_for_server = Arc::clone(&barrier);
        let (mut service, mut socket) = LspService::new(move |client| {
            let mut server = ProtocolServer::new(client);
            server.set_analysis_barrier(Arc::clone(&barrier_for_server));
            server
        });
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Retarget.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Main(Window):\n    pass\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("initial retarget diagnostic")
            .expect("client socket");

        barrier.enable();
        let held = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/Retarget.enaml"}}))
            .id(2)
            .finish();
        let held_future = service.ready().await.unwrap().call(held);
        let held_task = tokio::spawn(held_future);
        barrier.wait_entered().await;

        barrier.disable();
        let configuration = Request::build("workspace/didChangeConfiguration")
            .params(json!({"settings":{"targetVersion":[3,12]}}))
            .finish();
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            service.ready().await.unwrap().call(configuration).await
        })
        .await
        .expect("target retarget configuration did not settle");
        barrier.disable();
        barrier.release();

        let response = tokio::time::timeout(Duration::from_secs(2), held_task)
            .await
            .expect("retargeted held request did not settle")
            .unwrap();
        assert!(matches!(
            response,
            Ok(Some(response))
                if response.error().is_some_and(|error| {
                    error.code == tower_lsp::jsonrpc::ErrorCode::RequestCancelled
                })
        ));

        let diagnostic = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("retarget diagnostic")
            .expect("client socket");
        assert_eq!(diagnostic.method(), "textDocument/publishDiagnostics");

        let new_request = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/Retarget.enaml"}}))
            .id(3)
            .finish();
        let response = service.ready().await.unwrap().call(new_request).await;
        assert!(matches!(response, Ok(Some(response)) if response.error().is_none()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_newer_signature_commit_invalidates_older_version() {
        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/SignatureRace.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Main(Window):\n    attr title: str\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("initial signature diagnostic")
            .expect("client socket");
        service.inner().wait_for_semantic_refresh().await;
        assert!(service.inner().take_semantic_refresh());

        let server = service.inner();
        let older = server
            .document_store()
            .read()
            .await
            .get("file:///tmp/SignatureRace.enaml")
            .cloned()
            .unwrap();
        let newer = DocumentSnapshot::new(
            "file:///tmp/SignatureRace.enaml",
            2,
            "enamldef Main(Window):\n    event newest\n",
        );
        server
            .document_store()
            .write()
            .await
            .change_snapshot(newer.clone());
        server
            .increment_document_generation("file:///tmp/SignatureRace.enaml")
            .await;

        server
            .record_semantic_change("file:///tmp/SignatureRace.enaml", &older)
            .await;
        assert!(!server.take_semantic_refresh());

        server
            .record_semantic_change("file:///tmp/SignatureRace.enaml", &newer)
            .await;
        assert!(server.take_semantic_refresh());
        assert!(!server.take_semantic_refresh());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_semantic_refresh_is_one_per_classification_change() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Refresh.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Main(Window):\n    attr title: str\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        service.inner().wait_for_semantic_refresh().await;
        assert!(service.inner().take_semantic_refresh());
        assert!(!service.inner().take_semantic_refresh());

        let whitespace = Request::build("textDocument/didChange")
            .params(json!({
                "textDocument":{"uri":"file:///tmp/Refresh.enaml","version":2},
                "contentChanges":[{"text":"enamldef Main(Window):\n        attr   title: str\n"}]
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(whitespace).await;
        let generation = service
            .inner()
            .document_generation("file:///tmp/Refresh.enaml")
            .await;
        service
            .inner()
            .wait_for_semantic_generation("file:///tmp/Refresh.enaml", generation)
            .await;
        assert!(!service.inner().take_semantic_refresh());

        let declaration = Request::build("textDocument/didChange")
            .params(json!({
                "textDocument":{"uri":"file:///tmp/Refresh.enaml","version":3},
                "contentChanges":[{"text":"enamldef Main(Window):\n    event title\n"}]
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(declaration).await;
        let generation = service
            .inner()
            .document_generation("file:///tmp/Refresh.enaml")
            .await;
        service
            .inner()
            .wait_for_semantic_generation("file:///tmp/Refresh.enaml", generation)
            .await;
        assert!(service.inner().take_semantic_refresh());
        assert!(!service.inner().take_semantic_refresh());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_cancel_request_without_a_document_mutation() {
        let barrier = Arc::new(AnalysisBarrier::new());
        let barrier_for_server = Arc::clone(&barrier);
        let (mut service, _) = LspService::new(move |client| {
            let mut server = ProtocolServer::new(client);
            server.set_analysis_barrier(Arc::clone(&barrier_for_server));
            server
        });
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/PureCancel.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Main(Window):\n    pass\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        barrier.enable();
        let held = Request::build("textDocument/semanticTokens/full")
            .params(json!({"textDocument":{"uri":"file:///tmp/PureCancel.enaml"}}))
            .id(2)
            .finish();
        let held_future = service.ready().await.unwrap().call(held);
        let held_task = tokio::spawn(held_future);
        barrier.wait_entered().await;

        let cancel = Request::build("$/cancelRequest")
            .params(json!({"id":2}))
            .finish();
        let _ = service.ready().await.unwrap().call(cancel).await;
        barrier.disable();
        barrier.release();

        let response = held_task.await.unwrap();
        assert!(matches!(
            response,
            Ok(Some(response))
                if response.error().is_some_and(|error| {
                    error.code == tower_lsp::jsonrpc::ErrorCode::RequestCancelled
                })
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_shutdown_then_exit_obeys_service_lifecycle() {
        let shutdown_received = Arc::new(AtomicBool::new(false));
        let state = Arc::clone(&shutdown_received);
        let (mut service, mut socket) = LspService::new(move |client| {
            ProtocolServer::with_shutdown_state(client, Arc::clone(&state))
        });
        let initialize = initialize_request(1);
        let _ = service.ready().await.unwrap().call(initialize).await;

        let shutdown = Request::build("shutdown").id(2).finish();
        let _ = service.ready().await.unwrap().call(shutdown.clone()).await;
        assert!(shutdown_received.load(std::sync::atomic::Ordering::SeqCst));
        let notification = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("process exit notification")
            .expect("client socket");
        assert_eq!(notification.method(), "enaml/processExit");
        let params = notification.params().expect("process exit params");
        assert_eq!(params["code"], 0);
        assert_eq!(params["reason"], "shutdown");
        let duplicate = service.ready().await.unwrap().call(shutdown).await;
        assert!(matches!(duplicate, Ok(Some(response)) if response.error().is_some()));

        let exit = Request::build("exit").finish();
        let _ = service.ready().await.unwrap().call(exit).await;
        assert!(service.ready().await.is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_m2_6_result_type_transcript() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;

        let missing_hover = Request::build("textDocument/hover")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/Missing.enaml"},
                "position": {"line": 0, "character": 0}
            }))
            .id(2)
            .finish();
        let missing_hover_response = service.ready().await.unwrap().call(missing_hover).await;
        assert!(matches!(
            missing_hover_response,
            Ok(Some(response)) if response.error().is_some()
        ));

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/ZeroOne.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef ChildView(Label):\n    text << model.title\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        let zero_definition = Request::build("textDocument/definition")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/ZeroOne.enaml"},
                "position": {"line": 1, "character": 12}
            }))
            .id(3)
            .finish();
        let zero_definition_response = service.ready().await.unwrap().call(zero_definition).await;
        assert!(matches!(
            zero_definition_response,
            Ok(Some(response)) if response.error().is_none()
            && response.result() == Some(&serde_json::Value::Null)
        ));

        let completion = Request::build("textDocument/completion")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/ZeroOne.enaml"},
                "position": {"line": 1, "character": 16}
            }))
            .id(4)
            .finish();
        let completion_response = service.ready().await.unwrap().call(completion).await;
        let completion_result = match completion_response {
            Ok(Some(response)) if response.error().is_none() => {
                response.result().cloned().expect("completion result")
            }
            _ => panic!("completion returned an error"),
        };
        assert!(completion_result.as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["label"] == "model" && item["detail"] == "unsatisfied parent requirement"
            })
        }));

        let open_ambiguous = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Ambiguous.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef ChildView(Label):\n    text << model.title\n\nenamldef ParentA(Window):\n    attr model: Person\n    attr model: OtherPerson\n    ChildView:\n        pass\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open_ambiguous).await;
        let ambiguous_definition = Request::build("textDocument/definition")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/Ambiguous.enaml"},
                "position": {"line": 1, "character": 12}
            }))
            .id(5)
            .finish();
        let ambiguous_definition_response = service
            .ready()
            .await
            .unwrap()
            .call(ambiguous_definition)
            .await;
        assert!(matches!(
            ambiguous_definition_response,
            Ok(Some(response)) if response.error().is_none()
                && response.result() == Some(&serde_json::Value::Null)
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_target_scopes_hover_and_completion_transcript() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Targets.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "for item in items:\n    print(item)\nprint(item)\n\nwith manager as resource:\n    print(resource)\nprint(resource)\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        let inside_hover = Request::build("textDocument/hover")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/Targets.enaml"},
                "position": {"line": 1, "character": 10}
            }))
            .id(2)
            .finish();
        let inside_hover_response = service.ready().await.unwrap().call(inside_hover).await;
        assert!(matches!(
            inside_hover_response,
            Ok(Some(response)) if response.error().is_none()
                && response.result().is_some()
        ));

        let after_completion = Request::build("textDocument/completion")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/Targets.enaml"},
                "position": {"line": 6, "character": 10}
            }))
            .id(3)
            .finish();
        let after_completion_response = service.ready().await.unwrap().call(after_completion).await;
        assert!(matches!(
            after_completion_response,
            Ok(Some(response)) if response.error().is_none()
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_header_and_comprehension_outer_scope_transcript() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Evaluation.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "value = 1\nitem = 2\ndef f(value=value):\n    pass\nvalues = [item for item in item]\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        for (request_id, position, target_line) in [
            (2, json!({"line":2,"character":12}), 0),
            (3, json!({"line":4,"character":27}), 1),
        ] {
            let definition = Request::build("textDocument/definition")
                .params(json!({
                    "textDocument": {"uri": "file:///tmp/Evaluation.enaml"},
                    "position": position
                }))
                .id(request_id)
                .finish();
            let response = service.ready().await.unwrap().call(definition).await;
            let result = match response {
                Ok(Some(response)) if response.error().is_none() => {
                    response.result().cloned().expect("definition result")
                }
                _ => panic!("definition request failed"),
            };
            assert_eq!(result["range"]["start"]["line"].as_u64(), Some(target_line));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_strict_initialization_publishes_dynamic_diagnostic() {
        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let initialize = Request::build("initialize")
            .params(json!({
                "processId": null,
                "rootUri": null,
                "initializationOptions": {"diagnosticsMode": "strict"},
                "capabilities": {}
            }))
            .id(1)
            .finish();
        let _ = service.ready().await.unwrap().call(initialize).await;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/StrictInit.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef MainView(Window):\n    text << model.title\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        let notification = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("strict initialization diagnostic")
            .expect("strict initialization socket");
        let params = notification.params().expect("strict initialization params");
        let diagnostics = params["diagnostics"].as_array().unwrap();
        assert_eq!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic["code"] == "DynamicName")
                .count(),
            1
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_strict_dynamic_diagnostics_transition() {
        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Strict.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef MainView(Window):\n    text << model.title\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        let normal = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("normal diagnostic notification")
            .expect("normal diagnostic socket");
        let normal_params = normal.params().expect("normal diagnostic params");
        let normal_diagnostics = normal_params["diagnostics"].as_array().unwrap();
        assert!(
            normal_diagnostics
                .iter()
                .all(|diagnostic| { diagnostic["code"] != "DynamicName" })
        );

        let strict = Request::build("workspace/didChangeConfiguration")
            .params(json!({"settings":{"diagnosticsMode":"strict"}}))
            .finish();
        let _ = service.ready().await.unwrap().call(strict).await;
        let strict_state = service
            .inner()
            .initialization_state()
            .read()
            .await
            .strict_dynamic_diagnostics;
        assert!(strict_state);
        let strict_notification = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("strict diagnostic notification")
            .expect("strict diagnostic socket");
        let strict_params = strict_notification
            .params()
            .expect("strict diagnostic params");
        let strict_diagnostics = strict_params["diagnostics"].as_array().unwrap();
        assert_eq!(
            strict_diagnostics
                .iter()
                .filter(|diagnostic| diagnostic["code"] == "DynamicName")
                .count(),
            1
        );

        let normal = Request::build("workspace/didChangeConfiguration")
            .params(json!({"settings":{"diagnosticsMode":"normal"}}))
            .finish();
        let _ = service.ready().await.unwrap().call(normal).await;
        let normal_notification = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("normal transition diagnostic notification")
            .expect("normal transition diagnostic socket");
        let normal_params = normal_notification
            .params()
            .expect("normal transition params");
        let normal_diagnostics = normal_params["diagnostics"].as_array().unwrap();
        assert!(
            normal_diagnostics
                .iter()
                .all(|diagnostic| { diagnostic["code"] != "DynamicName" })
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_m2_childview_provider_transcript() {
        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;

        let source = r#"enamldef ChildView(Label):
    text << model.title

enamldef MainA(Window):
    attr model: Person
    ChildView:
        pass

enamldef MainB(Window):
    attr model: Person
    ChildView:
        pass
"#;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/ChildView.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": source
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        let initial = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("initial ChildView diagnostic")
            .expect("initial ChildView notification");
        assert_eq!(initial.method(), "textDocument/publishDiagnostics");
        let initial_params = initial.params().expect("initial diagnostic params");
        let initial_diagnostics = initial_params["diagnostics"].as_array().unwrap();
        assert!(initial_diagnostics.iter().all(|diagnostic| {
            diagnostic["code"] != "DynamicName" && diagnostic["code"] != "UndefinedName"
        }));

        let full_tokens = Request::build("textDocument/semanticTokens/full")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/ChildView.enaml"}
            }))
            .id(2)
            .finish();
        let full_tokens_response = service.ready().await.unwrap().call(full_tokens).await;
        let full_tokens_result = match full_tokens_response {
            Ok(Some(response)) if response.error().is_none() => {
                response.result().cloned().expect("semantic token result")
            }
            _ => panic!("semantic tokens returned an error"),
        };
        let ancestor_provided_index = crate::semantic_tokens_legend()
            .token_types
            .iter()
            .position(|kind| kind.as_str() == "ancestorProvided")
            .unwrap() as u64;
        let mut previous_line = 0u64;
        let mut previous_start = 0u64;
        let mut model_is_ancestor_provided = false;
        if let Some(data) = full_tokens_result["data"].as_array() {
            for (token_index, values) in data.chunks(5).enumerate() {
                if values.len() != 5 {
                    break;
                }
                let delta_line = values[0].as_u64().unwrap_or(0);
                let delta_start = values[1].as_u64().unwrap_or(0);
                let length = values[2].as_u64().unwrap_or(0);
                let token_type = values[3].as_u64().unwrap_or(0);
                let line = previous_line + delta_line;
                let start = if token_index == 0 || delta_line != 0 {
                    delta_start
                } else {
                    previous_start + delta_start
                };
                if line == 1 && start == 12 && token_type == ancestor_provided_index && length == 5
                {
                    model_is_ancestor_provided = true;
                }
                previous_line = line;
                previous_start = start;
            }
        }
        assert!(model_is_ancestor_provided);

        let hover = Request::build("textDocument/hover")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/ChildView.enaml"},
                "position": {"line": 1, "character": 12}
            }))
            .id(2)
            .finish();
        let hover_response = service.ready().await.unwrap().call(hover).await;
        let hover_result = match hover_response {
            Ok(Some(response)) if response.error().is_none() => {
                response.result().cloned().expect("hover result")
            }
            _ => panic!("hover returned an error"),
        };
        let hover_text = hover_result["contents"]["value"]
            .as_str()
            .unwrap_or_default();
        assert!(hover_text.contains("MainA"));
        assert!(hover_text.contains("defined at line"));

        let definition = Request::build("textDocument/definition")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/ChildView.enaml"},
                "position": {"line": 1, "character": 12}
            }))
            .id(3)
            .finish();
        let definition_response = service.ready().await.unwrap().call(definition).await;
        assert!(matches!(
            definition_response,
            Ok(Some(response)) if response.error().is_none()
                && response.result() == Some(&serde_json::Value::Null)
        ));

        let completion = Request::build("textDocument/completion")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/ChildView.enaml"},
                "position": {"line": 1, "character": 16}
            }))
            .id(4)
            .finish();
        let completion_response = service.ready().await.unwrap().call(completion).await;
        let completion_result = match completion_response {
            Ok(Some(response)) if response.error().is_none() => {
                response.result().cloned().expect("completion result")
            }
            _ => panic!("completion returned an error"),
        };
        assert!(completion_result.as_array().is_some_and(|items| {
            items
                .iter()
                .any(|item| item["label"] == "model" && item["detail"] == "ancestor-provided")
        }));

        let changed = Request::build("textDocument/didChange")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/ChildView.enaml",
                    "version": 2
                },
                "contentChanges": [{
                    "text": r#"enamldef ChildView(Label):
    text << model.title

enamldef MainA(Window):
    ChildView:
        pass

enamldef MainB(Window):
    attr model: Person
    ChildView:
        pass
"#
                }]
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(changed).await;
        let removed = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("removed provider diagnostic")
            .expect("removed provider notification");
        let removed_params = removed.params().expect("removed provider params");
        let diagnostics = removed_params["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0]["code"], "MissingParentRequirement");
        assert_eq!(diagnostics[0]["range"]["start"]["line"].as_u64(), Some(4));
        assert_eq!(
            diagnostics[0]["range"]["start"]["character"].as_u64(),
            Some(4)
        );
        assert_eq!(
            diagnostics[0]["relatedInformation"][0]["location"]["range"]["start"]["line"].as_u64(),
            Some(1)
        );
        assert_eq!(
            diagnostics[0]["relatedInformation"][0]["location"]["range"]["start"]["character"]
                .as_u64(),
            Some(12)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_m2_two_unsatisfied_roots_transcript() {
        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;

        let source = r#"enamldef ChildView(Label):
    text << model.title

enamldef MainA(Window):
    ChildView:
        pass

enamldef MainB(Window):
    ChildView:
        pass
"#;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/TwoUnsatisfied.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": source
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        let notification = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("two-unsatisfied diagnostic notification")
            .expect("two-unsatisfied client notification");
        assert_eq!(notification.method(), "textDocument/publishDiagnostics");
        let diagnostics = notification.params().unwrap()["diagnostics"]
            .as_array()
            .expect("diagnostics array");

        let missing = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic["code"] == "MissingParentRequirement")
            .collect::<Vec<_>>();
        assert_eq!(missing.len(), 2);
        assert!(diagnostics.iter().all(|diagnostic| {
            diagnostic["code"] != "DynamicName" && diagnostic["code"] != "UndefinedName"
        }));
        assert_eq!(missing[0]["range"]["start"]["line"].as_u64(), Some(4));
        assert_eq!(missing[1]["range"]["start"]["line"].as_u64(), Some(8));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_chained_assignment_document_highlights() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/Chained.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "a = b = value\nprint(a)\nprint(b)\n"
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;

        let highlights_a = Request::build("textDocument/documentHighlight")
            .params(json!({
                "textDocument": {"uri": "file:///tmp/Chained.enaml"},
                "position": {"line": 0, "character": 0}
            }))
            .id(2)
            .finish();
        let result = service
            .ready()
            .await
            .unwrap()
            .call(highlights_a)
            .await
            .expect("highlight call")
            .expect("highlight response");
        let highlights = result.result().cloned().expect("highlight result");
        let array = highlights.as_array().expect("highlight array");
        assert_eq!(array.len(), 2);
        assert!(
            array
                .iter()
                .any(|highlight| { highlight["range"]["start"]["line"] == 1 })
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_repeated_child_instances_emit_two_concrete_diagnostics() {
        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;

        let source = r#"enamldef ChildView(Label):
    text << model.title

enamldef MainA(Window):
    ChildView:
        pass
    ChildView:
        pass
"#;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/RepeatedChildren.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": source
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        let notification = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("repeated-child diagnostic notification")
            .expect("repeated-child client notification");
        let diagnostics = notification.params().unwrap()["diagnostics"]
            .as_array()
            .expect("diagnostics array");
        let missing = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic["code"] == "MissingParentRequirement")
            .collect::<Vec<_>>();
        assert_eq!(missing.len(), 2);
        assert_eq!(missing[0]["range"]["start"]["line"].as_u64(), Some(4));
        assert_eq!(missing[1]["range"]["start"]["line"].as_u64(), Some(6));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_repeated_intermediate_instances_keep_concrete_diagnostic_ranges() {
        let (mut service, mut socket) = LspService::new(ProtocolServer::new);
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;
        let source = r#"enamldef ChildView(Label):
    text << model.title

enamldef MiddleView(Window):
    ChildView:
        pass

enamldef MainA(Window):
    MiddleView:
        pass
    MiddleView:
        pass
"#;
        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/RepeatedIntermediate.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": source
                }
            }))
            .finish();
        let _ = service.ready().await.unwrap().call(open).await;
        let notification = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("intermediate diagnostic notification")
            .expect("intermediate client notification");
        let diagnostics = notification.params().unwrap()["diagnostics"]
            .as_array()
            .expect("diagnostics array");
        let missing = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic["code"] == "MissingParentRequirement")
            .collect::<Vec<_>>();
        assert_eq!(missing.len(), 2);
        assert_eq!(missing[0]["range"]["start"]["line"].as_u64(), Some(8));
        assert_eq!(missing[1]["range"]["start"]["line"].as_u64(), Some(10));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_did_open_publishes_diagnostics() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let initialize = initialize_request(1);
        let _ = service.ready().await.unwrap().call(initialize).await;

        let initialized = Request::build("initialized").params(json!({})).finish();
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
    async fn tower_lsp_diagnostics_precede_blocked_semantic_signature_work() {
        let barrier = Arc::new(AnalysisBarrier::new());
        barrier.enable();
        let barrier_for_server = Arc::clone(&barrier);
        let (mut service, mut socket) = LspService::new(move |client| {
            let mut server = ProtocolServer::new(client);
            server.set_semantic_signature_barrier(Arc::clone(&barrier_for_server));
            server
        });
        let _ = service
            .ready()
            .await
            .unwrap()
            .call(initialize_request(1))
            .await;

        let open = Request::build("textDocument/didOpen")
            .params(json!({
                "textDocument": {
                    "uri": "file:///tmp/DiagnosticFirst.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "enamldef Broken(\n"
                }
            }))
            .finish();
        let open_future = service.ready().await.unwrap().call(open);
        let open_task = tokio::spawn(open_future);
        barrier.wait_entered().await;

        let diagnostic = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .expect("diagnostic was blocked by semantic signature work")
            .expect("diagnostic notification");
        assert_eq!(diagnostic.method(), "textDocument/publishDiagnostics");

        barrier.release();
        let _ = open_task.await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tower_lsp_rejects_duplicate_shutdown_and_post_shutdown_requests() {
        let (mut service, _) = LspService::new(ProtocolServer::new);
        let initialize = initialize_request(1);
        let _ = service.ready().await.unwrap().call(initialize).await;
        let initialized = Request::build("initialized").params(json!({})).finish();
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
