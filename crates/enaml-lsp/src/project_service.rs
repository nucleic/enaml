use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock as StdRwLock};

use enaml_lexer::decode_source_bytes;
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinHandle;
use tower_lsp::Client;
use tower_lsp::lsp_types::notification::Progress;
use tower_lsp::lsp_types::{
    CompletionItem, DocumentLink, Location, NumberOrString, Position, ProgressParams,
    ProgressParamsValue, Range, SymbolInformation, SymbolKind, TypeHierarchyItem, WorkDoneProgress,
    WorkDoneProgressBegin, WorkDoneProgressEnd, WorkDoneProgressReport, WorkspaceSymbolParams,
};

use crate::document::DocumentStore;
use crate::project_discovery::discover_project_files;
use crate::project_index::{FileExport, ProjectCacheError, ProjectIndex};
use crate::project_lifecycle::{IndexLifecycle, IndexProgress};
use crate::project_symbols::ProjectSymbol;
use crate::protocol::InitializationState;
use crate::snapshot::DocumentSnapshot;
use crate::{ExportKind, path_to_uri, uri_to_path};

#[derive(Debug)]
struct ProjectState {
    index: ProjectIndex,
    snapshots: BTreeMap<PathBuf, DocumentSnapshot>,
    roots: Vec<PathBuf>,
    lifecycle: IndexLifecycle,
}

impl Default for ProjectState {
    fn default() -> Self {
        Self {
            index: ProjectIndex::new(),
            snapshots: BTreeMap::new(),
            roots: Vec::new(),
            lifecycle: IndexLifecycle::new(),
        }
    }
}

#[derive(Clone)]
pub struct ProjectService {
    client: Client,
    documents: Arc<RwLock<DocumentStore>>,
    initialization: Arc<RwLock<InitializationState>>,
    state: Arc<StdRwLock<ProjectState>>,
    task: Arc<Mutex<Option<JoinHandle<()>>>>,
    generation: Arc<AtomicU64>,
}

impl std::fmt::Debug for ProjectService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProjectService")
            .field("generation", &self.generation.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl ProjectService {
    pub fn new(
        client: Client,
        documents: Arc<RwLock<DocumentStore>>,
        initialization: Arc<RwLock<InitializationState>>,
    ) -> Self {
        Self {
            client,
            documents,
            initialization,
            state: Arc::new(StdRwLock::new(ProjectState::default())),
            task: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    pub async fn start_indexing(&self) {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(task) = self.task.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
        let service = self.clone();
        let task = tokio::spawn(async move {
            service.index_project(generation).await;
        });
        *self.task.lock().await = Some(task);
    }

    pub async fn reindex_changed(&self, changed: &[PathBuf]) {
        if changed.is_empty() {
            return;
        }
        let valid = {
            let state = self.state.read().expect("project state poisoned");
            state
                .roots
                .iter()
                .any(|root| changed.iter().any(|path| path.starts_with(root)))
        };
        if valid {
            let mut index = {
                let state = self.state.read().expect("project state poisoned");
                state.index.clone()
            };
            let invalidated =
                crate::project_watcher::invalidate_watched_changes(&mut index, changed);
            {
                let mut state = self.state.write().expect("project state poisoned");
                state.index = index;
                for path in invalidated {
                    state.snapshots.remove(&path);
                }
            }
            self.start_indexing().await;
        }
    }

    pub async fn shutdown(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        {
            let mut state = self.state.write().expect("project state poisoned");
            state.lifecycle.cancel();
        }
        if let Some(task) = self.task.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
    }

    pub fn progress(&self) -> IndexProgress {
        self.state
            .read()
            .expect("project state poisoned")
            .lifecycle
            .progress()
            .clone()
    }

    async fn index_project(&self, generation: u64) {
        let initialization = self.initialization.read().await;
        let roots = initialization.workspace_paths.clone();
        let discovery_options = initialization.discovery.clone();
        drop(initialization);
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        let discovery_roots = roots.clone();
        let (paths, _) = tokio::task::spawn_blocking(move || {
            discover_project_files(&discovery_roots, &discovery_options)
        })
        .await
        .unwrap_or_default();

        let cache_path = roots.first().map(|root| root.join(".enaml-lsp-index.json"));
        let cached = if let Some(cache_path) = &cache_path {
            match ProjectIndex::load(cache_path) {
                Ok(index) => index,
                Err(ProjectCacheError::Missing) => ProjectIndex::new(),
                Err(error) => {
                    self.client
                        .log_message(
                            tower_lsp::lsp_types::MessageType::WARNING,
                            error.to_string(),
                        )
                        .await;
                    ProjectIndex::new()
                }
            }
        } else {
            ProjectIndex::new()
        };
        let mut index = cached;
        let mut snapshots = BTreeMap::new();
        let open = self.documents.read().await.snapshots();
        let open_by_path = open
            .into_iter()
            .filter_map(|(_, snapshot)| {
                let path = crate::uri::uri_to_path(
                    &tower_lsp::lsp_types::Url::parse(snapshot.uri()).ok()?,
                )
                .ok()?;
                Some((path, snapshot))
            })
            .collect::<BTreeMap<_, _>>();

        {
            let initial = self
                .state
                .write()
                .expect("project state poisoned")
                .lifecycle
                .start(paths.len());
            self.state.write().expect("project state poisoned").roots = roots.clone();
            self.send_progress(WorkDoneProgress::Begin(WorkDoneProgressBegin {
                title: "Indexing Enaml project".to_string(),
                cancellable: Some(true),
                message: Some(format!("0/{} files", initial.total)),
                percentage: Some(0),
            }))
            .await;
        }

        for (processed, path) in paths.iter().enumerate() {
            if generation != self.generation.load(Ordering::SeqCst) {
                break;
            }
            let snapshot = if let Some(snapshot) = open_by_path.get(path) {
                snapshot.clone()
            } else {
                let path_for_read = path.clone();
                let decoded = tokio::task::spawn_blocking(move || {
                    std::fs::read(path_for_read)
                        .ok()
                        .and_then(|bytes| decode_source_bytes(&bytes).ok().map(|value| value.text))
                })
                .await
                .ok()
                .flatten();
                let Some(text) = decoded else {
                    continue;
                };
                let uri = path_to_uri(path)
                    .map(|uri| uri.to_string())
                    .unwrap_or_else(|_| path.to_string_lossy().into_owned());
                self.documents.read().await.snapshot(uri, 0, text)
            };
            let index_copy = index.clone();
            let path_for_index = path.clone();
            let snapshot_for_index = snapshot.clone();
            let (updated_index, _) = tokio::task::spawn_blocking(move || {
                let mut index = index_copy;
                let changed = index.reindex_snapshot(&path_for_index, &snapshot_for_index);
                (index, changed)
            })
            .await
            .unwrap_or_else(|_| (index, false));
            index = updated_index;
            snapshots.insert(path.clone(), snapshot);

            let progress = self
                .state
                .write()
                .expect("project state poisoned")
                .lifecycle
                .partial(processed + 1);
            if let Some(progress) = progress {
                self.send_progress(WorkDoneProgress::Report(WorkDoneProgressReport {
                    cancellable: Some(true),
                    message: Some(format!("{}/{} files", progress.processed, progress.total)),
                    percentage: Some(
                        ((progress.processed.saturating_mul(100)) / progress.total.max(1)) as u32,
                    ),
                }))
                .await;
            }
        }

        if generation != self.generation.load(Ordering::SeqCst) {
            self.state
                .write()
                .expect("project state poisoned")
                .lifecycle
                .cancel();
            self.send_progress(WorkDoneProgress::End(WorkDoneProgressEnd {
                message: Some("Indexing cancelled".to_string()),
            }))
            .await;
            return;
        }

        index.clear_missing(&paths);
        {
            let mut state = self.state.write().expect("project state poisoned");
            state.index = index;
            state.snapshots = snapshots;
            state.lifecycle.complete();
        }
        if let Some(cache_path) = cache_path {
            let index = {
                let state = self.state.read().expect("project state poisoned");
                state.index.clone()
            };
            match tokio::task::spawn_blocking(move || index.save(&cache_path)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    self.client
                        .log_message(
                            tower_lsp::lsp_types::MessageType::WARNING,
                            format!("failed to save project cache: {error}"),
                        )
                        .await;
                }
                Err(error) => {
                    self.client
                        .log_message(
                            tower_lsp::lsp_types::MessageType::WARNING,
                            format!("project cache task failed: {error}"),
                        )
                        .await;
                }
            }
        }
        self.send_progress(WorkDoneProgress::End(WorkDoneProgressEnd {
            message: Some("Indexing complete".to_string()),
        }))
        .await;
    }

    async fn send_progress(&self, progress: WorkDoneProgress) {
        self.client
            .send_notification::<Progress>(ProgressParams {
                token: NumberOrString::String("enaml-project-index".to_string()),
                value: ProgressParamsValue::WorkDone(progress),
            })
            .await;
    }

    pub fn definition(&self, snapshot: &DocumentSnapshot, position: Position) -> Option<Location> {
        let state = self.state.read().ok()?;
        let from_path =
            uri_to_path(&tower_lsp::lsp_types::Url::parse(snapshot.uri()).ok()?).ok()?;
        let name = name_at_position(snapshot, position)?;
        let from_file = state.index.get(&from_path)?;
        let (path, start, end) = state.resolve_exported_identity(&from_path, from_file, &name)?;
        location(&state, &path, start, end)
    }

    pub fn references(
        &self,
        snapshot: &DocumentSnapshot,
        position: Position,
        include_declaration: bool,
    ) -> Vec<Location> {
        let Some(state) = self.state.read().ok() else {
            return Vec::new();
        };
        let Some(from_path) = tower_lsp::lsp_types::Url::parse(snapshot.uri())
            .ok()
            .and_then(|uri| uri_to_path(&uri).ok())
        else {
            return Vec::new();
        };
        let Some(name) = name_at_position(snapshot, position) else {
            return Vec::new();
        };
        let Some(from_file) = state.index.get(&from_path) else {
            return Vec::new();
        };
        let Some((_, _, _, identity)) =
            state.resolve_exported_identity_with_id(&from_path, from_file, &name)
        else {
            return Vec::new();
        };
        state
            .index
            .entries()
            .iter()
            .flat_map(|(path, file)| {
                file.occurrences
                    .iter()
                    .filter(|occurrence| {
                        occurrence.target_identity.as_deref() == Some(identity.as_str())
                            || state.resolve_occurrence_identity(path, occurrence)
                                == Some(identity.clone())
                    })
                    .filter(|occurrence| include_declaration || !occurrence.declaration)
                    .filter_map(|occurrence| {
                        location(&state, Path::new(path), occurrence.start, occurrence.end)
                    })
            })
            .collect()
    }

    pub fn completions(
        &self,
        snapshot: &DocumentSnapshot,
        position: Position,
    ) -> Vec<CompletionItem> {
        let Ok(state) = self.state.read() else {
            return crate::completion_items(snapshot, position);
        };
        crate::completion_items_for_project(snapshot, position, &state.index)
    }

    pub fn resolve_completion(
        &self,
        snapshot: &DocumentSnapshot,
        item: CompletionItem,
    ) -> Result<CompletionItem, String> {
        let state = self
            .state
            .read()
            .map_err(|_| "project state is unavailable".to_string())?;
        crate::completions::resolve_completion_item(snapshot, item, &state.index)
    }

    pub fn document_links(&self, snapshot: &DocumentSnapshot) -> Vec<DocumentLink> {
        let Ok(state) = self.state.read() else {
            return crate::document_links(snapshot);
        };
        crate::document_links_for_project(snapshot, &state.index)
    }

    pub fn workspace_symbols(&self, params: WorkspaceSymbolParams) -> Vec<SymbolInformation> {
        let Ok(state) = self.state.read() else {
            return Vec::new();
        };
        crate::project_symbols::workspace_symbols(&state.index, &params.query, 500)
            .into_iter()
            .filter_map(|symbol| project_symbol_location(&state, symbol))
            .collect()
    }

    pub fn prepare_type_hierarchy(
        &self,
        snapshot: &DocumentSnapshot,
        position: Position,
    ) -> Option<TypeHierarchyItem> {
        let state = self.state.read().ok()?;
        let name = name_at_position(snapshot, position)?;
        state.hierarchy_item(&name)
    }

    pub fn supertypes(&self, item: &TypeHierarchyItem) -> Vec<TypeHierarchyItem> {
        let Ok(state) = self.state.read() else {
            return Vec::new();
        };
        state
            .hierarchy(&item.name)
            .0
            .into_iter()
            .filter_map(|name| state.hierarchy_item(&name))
            .collect()
    }

    pub fn subtypes(&self, item: &TypeHierarchyItem) -> Vec<TypeHierarchyItem> {
        let Ok(state) = self.state.read() else {
            return Vec::new();
        };
        state
            .hierarchy(&item.name)
            .1
            .into_iter()
            .filter_map(|name| state.hierarchy_item(&name))
            .collect()
    }
}

impl ProjectState {
    fn resolve_exported_identity(
        &self,
        from_path: &Path,
        from_file: &FileExport,
        exposed: &str,
    ) -> Option<(PathBuf, u32, u32)> {
        self.resolve_exported_identity_with_id(from_path, from_file, exposed)
            .map(|(path, start, end, _)| (path, start, end))
    }

    fn resolve_exported_identity_with_id(
        &self,
        from_path: &Path,
        from_file: &FileExport,
        exposed: &str,
    ) -> Option<(PathBuf, u32, u32, String)> {
        if let Some(import) = from_file
            .imports
            .iter()
            .find(|import| import.exposed == exposed)
        {
            return self.resolve_imported_export(
                from_path,
                import.module.as_str(),
                &import.original,
                &mut BTreeSet::new(),
            );
        }
        if let Some(import) = from_file
            .imports
            .iter()
            .find(|import| import.exposed == "*")
        {
            if let Some(resolved) = self.resolve_imported_export(
                from_path,
                &import.module,
                exposed,
                &mut BTreeSet::new(),
            ) {
                return Some(resolved);
            }
        }
        if let Some(export) = from_file
            .exports
            .iter()
            .find(|export| export.name == exposed)
        {
            return Some((
                from_path.to_path_buf(),
                export.start,
                export.end,
                export.identity.clone(),
            ));
        }
        let candidates = self
            .index
            .entries()
            .iter()
            .flat_map(|(path, file)| {
                file.exports
                    .iter()
                    .filter(|export| export.name == exposed)
                    .map(move |export| {
                        (
                            PathBuf::from(path),
                            export.start,
                            export.end,
                            export.identity.clone(),
                        )
                    })
            })
            .collect::<Vec<_>>();
        (candidates.len() == 1).then(|| candidates[0].clone())
    }

    fn resolve_imported_export(
        &self,
        from_path: &Path,
        module: &str,
        original: &str,
        seen: &mut BTreeSet<PathBuf>,
    ) -> Option<(PathBuf, u32, u32, String)> {
        let target = self.resolve_module_path(from_path, module)?;
        if !seen.insert(target.clone()) {
            return None;
        }
        let file = self.index.get(&target)?;
        if let Some(export) = file.exports.iter().find(|export| export.name == original) {
            return Some((target, export.start, export.end, export.identity.clone()));
        }
        let reexport = file
            .imports
            .iter()
            .find(|import| import.exposed == original)?;
        self.resolve_imported_export(&target, &reexport.module, &reexport.original, seen)
    }

    fn resolve_module_path(&self, from_path: &Path, module: &str) -> Option<PathBuf> {
        let relative = module.starts_with('.');
        let mut leading_dots = 0usize;
        for ch in module.chars() {
            if ch == '.' {
                leading_dots += 1;
            } else {
                break;
            }
        }
        let name = module.trim_start_matches('.');
        let mut bases = Vec::new();
        if relative {
            let mut base = from_path.parent()?.to_path_buf();
            for _ in 1..leading_dots {
                base = base.parent()?.to_path_buf();
            }
            bases.push(base);
        } else {
            bases.push(from_path.parent()?.to_path_buf());
            bases.extend(self.roots.clone());
        }
        let candidates = bases
            .into_iter()
            .flat_map(|base| {
                let stem = base.join(name.replace('.', std::path::MAIN_SEPARATOR_STR));
                [
                    stem.with_extension("py"),
                    stem.with_extension("enaml"),
                    stem.join("__init__.py"),
                    stem.join("__init__.enaml"),
                ]
            })
            .collect::<BTreeSet<_>>();
        let existing = candidates
            .into_iter()
            .filter(|candidate| self.index.get(candidate).is_some())
            .collect::<Vec<_>>();
        (existing.len() == 1).then(|| existing[0].clone())
    }

    fn resolve_occurrence_identity(
        &self,
        path: &str,
        occurrence: &crate::ProjectOccurrence,
    ) -> Option<String> {
        let path = PathBuf::from(path);
        let file = self.index.get(&path)?;
        self.resolve_exported_identity_with_id(&path, file, &occurrence.name)
            .map(|(_, _, _, identity)| identity)
    }

    fn hierarchy(&self, name: &str) -> (Vec<String>, Vec<String>) {
        let export = self
            .index
            .entries()
            .iter()
            .flat_map(|(_, file)| file.exports.iter())
            .find(|export| export.name == name);
        let supertypes = export
            .map(|export| export.bases.clone())
            .unwrap_or_default();
        let mut subtypes = self
            .index
            .entries()
            .iter()
            .flat_map(|(_, file)| file.exports.iter())
            .filter(|candidate| candidate.bases.iter().any(|base| base == name))
            .map(|candidate| candidate.name.clone())
            .collect::<Vec<_>>();
        subtypes.sort();
        subtypes.dedup();
        (supertypes, subtypes)
    }

    fn hierarchy_item(&self, name: &str) -> Option<TypeHierarchyItem> {
        let mut candidates = self.index.entries().iter().flat_map(|(path, file)| {
            file.exports
                .iter()
                .filter(|export| {
                    export.name == name
                        && matches!(
                            export.kind,
                            ExportKind::EnamlDef | ExportKind::Template | ExportKind::PythonClass
                        )
                })
                .map(move |export| (PathBuf::from(path), export))
        });
        let (path, export) = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        let uri = path_to_uri(&path).ok()?;
        let range = lsp_range(self.snapshots.get(&path)?, export.start, export.end)?;
        Some(TypeHierarchyItem {
            name: name.to_string(),
            kind: symbol_kind(export.kind),
            tags: None,
            detail: None,
            uri,
            range,
            selection_range: range,
            data: None,
        })
    }
}

fn name_at_position(snapshot: &DocumentSnapshot, position: Position) -> Option<String> {
    let offset = snapshot
        .line_index()
        .position_to_offset(crate::Position {
            line: position.line,
            character: position.character,
        })
        .ok()? as u32;
    snapshot
        .analysis()
        .tokens()
        .iter()
        .find(|token| {
            u32::from(token.range.start()) <= offset && offset <= u32::from(token.range.end())
        })
        .map(|token| token.text.clone())
}

fn lsp_range(snapshot: &DocumentSnapshot, start: u32, end: u32) -> Option<Range> {
    let start = snapshot
        .line_index()
        .offset_to_position(start as usize)
        .ok()?;
    let end = snapshot
        .line_index()
        .offset_to_position(end as usize)
        .ok()?;
    Some(Range::new(
        Position::new(start.line, start.character),
        Position::new(end.line, end.character),
    ))
}

fn location(state: &ProjectState, path: &Path, start: u32, end: u32) -> Option<Location> {
    Some(Location {
        uri: path_to_uri(path).ok()?,
        range: lsp_range(state.snapshots.get(path)?, start, end)?,
    })
}

fn project_symbol_location(
    state: &ProjectState,
    symbol: ProjectSymbol,
) -> Option<SymbolInformation> {
    #[allow(deprecated)]
    Some(SymbolInformation {
        name: symbol.name,
        kind: symbol_kind(symbol.kind),
        tags: None,
        deprecated: None,
        location: location(state, &symbol.path, symbol.start, symbol.end)?,
        container_name: None,
    })
}

fn symbol_kind(kind: ExportKind) -> SymbolKind {
    match kind {
        ExportKind::EnamlDef | ExportKind::PythonClass => SymbolKind::CLASS,
        ExportKind::Template | ExportKind::PythonFunction => SymbolKind::FUNCTION,
        ExportKind::Import => SymbolKind::MODULE,
        ExportKind::Assignment => SymbolKind::VARIABLE,
    }
}
