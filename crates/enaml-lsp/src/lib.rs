pub mod analysis;
pub mod position;
pub mod protocol;
pub mod snapshot;
pub mod syntax;
// Transport is owned by Tower-LSP.
pub mod completions;
pub(crate) mod database;
pub mod definitions;
pub mod diagnostics;
pub mod document;
pub mod document_highlights;
pub mod document_links;
pub mod document_symbols;
pub mod folding_ranges;
pub mod hover;
pub mod inlay_hints;
pub mod metadata;
pub mod parent_matching;
pub mod parent_scope;
pub mod project_aliases;
pub mod project_discovery;
pub mod project_hierarchy;
pub mod project_imports;
pub mod project_index;
pub mod project_inheritance;
pub mod project_lifecycle;
pub mod project_navigation;
pub mod project_references;
pub mod project_service;
pub mod project_symbols;
pub mod project_watcher;
pub mod queries;
pub mod selection_ranges;
pub mod semantic_tokens;
pub mod signature_help;
pub mod symbol_table;
pub mod symbols;
pub mod uri;
pub mod workspace;

pub use completions::{
    completion_items, completion_items_for_position, completion_items_for_project,
    resolve_completion_item,
};
pub use definitions::{definition_for_position, definition_for_snapshot};
pub use diagnostics::{
    diagnostics_for_snapshot, dynamic_diagnostics_for_snapshot,
    instantiation_diagnostics_for_snapshot,
};
pub use document::{DocumentStore, DocumentStoreError};
pub use document_highlights::{document_highlights, document_highlights_for_position};
pub use document_links::{document_links, document_links_for_project};
pub use document_symbols::{document_symbols, top_level_document_symbols};
pub use folding_ranges::{folding_ranges, folding_ranges_for_snapshot};
pub use hover::{hover_for_position, hover_for_snapshot};
pub use inlay_hints::inlay_hints;
pub use metadata::{MemberMetadata, metadata_for_snapshot, static_member_metadata};
pub use parent_matching::{
    AggregatedRequirementMatch, ConcreteRequirementOutcome, ParentMatchStatus,
    ParentRequirementMatch, aggregate_parent_requirements, match_parent_requirements,
};
pub use parent_scope::{
    ParentRequirement, ParentScopeContract, infer_parent_scope_contracts, is_ancestor_requirement,
};
pub use position::{ConversionError, LineIndex, Position, Range};
pub use project_aliases::{AliasResolution, resolve_project_alias};
pub use project_discovery::{DiscoveryOptions, discover_project_files};
pub use project_hierarchy::{HierarchyLocation, type_hierarchy};
pub use project_imports::{ImportResolution, resolve_project_import_indexed};
pub use project_index::{
    ExportKind, ExportSymbol, FileExport, PROJECT_INDEX_SCHEMA_VERSION, ProjectCacheError,
    ProjectImport, ProjectIndex, ProjectIndexCache, ProjectOccurrence,
};
pub use project_inheritance::{InheritedMember, inherited_members};
pub use project_lifecycle::{IndexLifecycle, IndexProgress, IndexStatus};
pub use project_navigation::{
    NavigationLocation, cross_file_definition, cross_file_type_definition,
};
pub use project_references::{ReferenceLocation, project_references};
pub use project_service::ProjectService;
pub use project_symbols::{ProjectSymbol, workspace_symbols};
pub use project_watcher::invalidate_watched_changes;
pub use protocol::ProtocolServer;
pub use queries::{
    BindingQuery, DeclarationKind, DeclarationQuery, RowanQueries, TemplateParamQuery,
};
pub use selection_ranges::{selection_ranges, selection_ranges_for_positions};
pub use semantic_tokens::{
    full_semantic_tokens, range_semantic_tokens, semantic_classification_signature,
    semantic_tokens_legend,
};
pub use signature_help::signature_help_for_position;
pub use snapshot::DocumentSnapshot;
pub use symbol_table::{
    NameResolution, NameResolutionKind, PythonSymbolKind, ScopeKind, ScopeSymbol, SymbolTable,
    SymbolTableSymbol, build_symbol_table_for_parse,
};
pub use syntax::{
    OwnedSyntaxKind, OwnedSyntaxPointer, OwnedSyntaxRecord, binding_lhs, bound_target_names,
    child_name as syntax_child_name, direct_name as syntax_direct_name, direct_parameter_names,
    enaml_name as syntax_enaml_name, explicit_child_id, make_pointer, records as syntax_records,
    resolve_pointer, storage_kind,
};
pub use uri::{path_to_uri, uri_to_path};
pub use workspace::{
    WorkspaceRoot, WorkspaceRoots, workspace_folder_path, workspace_uri_is_member,
};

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
    use crate::build_symbol_table_for_parse;
    use enaml_parser::parse;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};
    use tower_lsp::lsp_types::Position;

    fn nanos(duration: Duration) -> u128 {
        duration.as_nanos()
    }

    fn p95_duration(mut durations: Vec<Duration>) -> Duration {
        durations.sort();
        let index = ((durations.len() as f64 * 0.95).ceil() as usize)
            .saturating_sub(1)
            .min(durations.len().saturating_sub(1));
        durations[index]
    }

    #[test]
    fn milestone2_release_gate_has_hard_timeout() {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let source = (0..10000usize)
                .map(|index| format!("enamldef View{index}(Window):\n    attr value{index}: str\n"))
                .collect::<String>();
            let parsed = parse(&source);
            let _ = build_symbol_table_for_parse(&parsed);
            let _ = DocumentSnapshot::new("file:///tmp/M2HardTimeout.enaml", 1, &source);
            let _ = sender.send(());
        });
        receiver
            .recv_timeout(Duration::from_secs(120))
            .expect("M2 release gate exceeded its 120 second hard timeout");
    }

    #[test]
    fn package_version_is_available() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn milestone2_release_snapshot_index_gate() {
        if cfg!(debug_assertions) {
            eprintln!("M2.0 release gate skipped in debug profile");
            return;
        }

        let mut timings = Vec::new();
        for line_count in [5000usize, 10000usize] {
            let source = (0..line_count)
                .map(|index| format!("enamldef View{index}(Window):\n    attr value{index}: str\n"))
                .collect::<String>();
            let warm_parsed = parse(&source);
            let _ = build_symbol_table_for_parse(&warm_parsed);
            let _ = DocumentSnapshot::new("file:///tmp/M2ReleaseWarmup.enaml", 1, &source);

            let mut parse_runs = Vec::new();
            let mut index_runs = Vec::new();
            let mut snapshot_runs = Vec::new();
            let mut index = None;
            for _ in 0..20 {
                let parse_started = Instant::now();
                let parsed = parse(&source);
                parse_runs.push(parse_started.elapsed());

                let index_started = Instant::now();
                index = Some(build_symbol_table_for_parse(&parsed));
                index_runs.push(index_started.elapsed());

                let snapshot_started = Instant::now();
                let _snapshot = DocumentSnapshot::new("file:///tmp/M2Release.enaml", 1, &source);
                snapshot_runs.push(snapshot_started.elapsed());
            }
            let parse_elapsed = p95_duration(parse_runs);
            let index_elapsed = p95_duration(index_runs);
            let snapshot_elapsed = p95_duration(snapshot_runs);
            let index = index.expect("M2 index run");
            assert_eq!(index.construction_counters.red_roots_constructed, 1);
            assert_eq!(index.construction_counters.node_passes, 1);
            assert_eq!(index.construction_counters.token_passes, 1);
            assert_eq!(index.construction_counters.repeated_scope_work, 0);
            assert_eq!(index.construction_counters.repeated_declaration_work, 0);
            assert!(
                index.construction_counters.scope_nodes_visited
                    <= index.scopes.len().saturating_add(line_count)
            );
            assert!(index.construction_counters.tokens_indexed <= line_count.saturating_mul(30));

            eprintln!(
                "M2.0 release gate: lines={} parse={:?} index={:?} snapshot={:?} scopes={} declarations={} scopes_visited={} red_roots={} node_passes={} token_passes={} target_extractions={} repeated_scope={} repeated_declaration={}",
                line_count,
                parse_elapsed,
                index_elapsed,
                snapshot_elapsed,
                index.scopes.len(),
                index.symbols.len(),
                index.construction_counters.scope_nodes_visited,
                index.construction_counters.red_roots_constructed,
                index.construction_counters.node_passes,
                index.construction_counters.token_passes,
                index.construction_counters.target_extractions,
                index.construction_counters.repeated_scope_work,
                index.construction_counters.repeated_declaration_work,
            );

            timings.push((parse_elapsed, index_elapsed, snapshot_elapsed));
        }

        let (parse_5000, index_5000, snapshot_5000) = timings[0];
        let (parse_10000, index_10000, snapshot_10000) = timings[1];
        assert!(index_10000 < Duration::from_millis(250));
        assert!(snapshot_10000 < Duration::from_millis(350));
        assert!(
            nanos(parse_10000) as f64 <= nanos(parse_5000) as f64 * 2.6 || parse_5000.is_zero()
        );
        assert!(
            nanos(index_10000) as f64 <= nanos(index_5000) as f64 * 2.6 || index_5000.is_zero()
        );
        assert!(
            nanos(snapshot_10000) as f64 <= nanos(snapshot_5000) as f64 * 2.6
                || snapshot_5000.is_zero()
        );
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
            let _ = snapshot.parse();
            let parse_elapsed = parse_started.elapsed();
            let _ = snapshot.analysis();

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
        eprintln!(
            "M1 10k timings: parse={parse_elapsed:?} symbols={symbols_elapsed:?} selection={selection_elapsed:?} folding={folding_elapsed:?} highlights={highlight_elapsed:?} tokens={token_elapsed:?} signature={signature_elapsed:?}"
        );
        assert!(symbols_elapsed.as_millis() < 50);
        assert!(selection_elapsed.as_millis() < 50);
        assert!(folding_elapsed.as_millis() < 50);
        assert!(highlight_elapsed.as_millis() < 50);
        eprintln!(
            "M1 10k gate: parse={parse_elapsed:?} symbols={symbols_elapsed:?} selection={selection_elapsed:?} folding={folding_elapsed:?} highlights={highlight_elapsed:?} tokens={token_elapsed:?} signature={signature_elapsed:?}"
        );
    }
}
