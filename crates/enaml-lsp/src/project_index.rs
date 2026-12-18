use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use enaml_syntax::SyntaxKind;
use rowan::TextRange;
use serde::{Deserialize, Serialize};

use crate::PythonSymbolKind;
use crate::database::syntax_index;
use crate::snapshot::DocumentSnapshot;
use crate::syntax::OwnedSyntaxKind;

pub const PROJECT_INDEX_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportKind {
    EnamlDef,
    Template,
    PythonFunction,
    PythonClass,
    Import,
    Assignment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportSymbol {
    pub name: String,
    pub kind: ExportKind,
    pub start: u32,
    pub end: u32,
    pub identity: String,
    pub bases: Vec<String>,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectOccurrence {
    pub name: String,
    pub start: u32,
    pub end: u32,
    pub target_identity: Option<String>,
    pub declaration: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectImport {
    pub module: String,
    pub original: String,
    pub exposed: String,
    pub range_start: u32,
    pub range_end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileExport {
    pub path: String,
    pub fingerprint: u64,
    pub target_version: (u8, u8),
    pub exports: Vec<ExportSymbol>,
    pub occurrences: Vec<ProjectOccurrence>,
    pub imports: Vec<ProjectImport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectIndexCache {
    pub schema_version: u32,
    pub files: BTreeMap<String, FileExport>,
}

impl Default for ProjectIndexCache {
    fn default() -> Self {
        Self {
            schema_version: PROJECT_INDEX_SCHEMA_VERSION,
            files: BTreeMap::new(),
        }
    }
}

fn fingerprint(text: &str, target_version: (u8, u8)) -> u64 {
    let mut value = 0xcbf29ce484222325u64;
    for byte in text.as_bytes().iter().copied() {
        value ^= u64::from(byte);
        value = value.wrapping_mul(0x100000001b3);
    }
    value ^= u64::from(target_version.0);
    value = value.wrapping_mul(0x100000001b3);
    value ^= u64::from(target_version.1);
    value.wrapping_mul(0x100000001b3)
}

fn export_kind(kind: SyntaxKind) -> Option<ExportKind> {
    match kind {
        SyntaxKind::EnamlDef => Some(ExportKind::EnamlDef),
        SyntaxKind::Template => Some(ExportKind::Template),
        SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef => Some(ExportKind::PythonFunction),
        SyntaxKind::ClassDef => Some(ExportKind::PythonClass),
        SyntaxKind::ImportStmt => Some(ExportKind::Import),
        SyntaxKind::AssignStmt | SyntaxKind::AnnAssignStmt => Some(ExportKind::Assignment),
        _ => None,
    }
}

#[salsa::tracked(returns(clone), no_eq)]
fn tracked_file_export(
    db: &dyn salsa::Database,
    text: Arc<String>,
    target_version: (u8, u8),
    path: String,
) -> Arc<FileExport> {
    let analysis = syntax_index(db, Arc::clone(&text), target_version);
    let table = analysis.symbol_table();
    let mut exports = table
        .document_symbols
        .iter()
        .filter(|record| record.parent_range.is_none())
        .filter_map(|record| {
            let kind = export_kind(record.kind)?;
            let name_range = record.name_range?;
            let module_range = table.scopes.first()?.range;
            let identity = analysis
                .resolver()
                .stable_identity_key(name_range, &record.name, module_range)
                .unwrap_or_else(|| {
                    format!(
                        "export:{path}:{}:{}",
                        u32::from(record.range.start()),
                        u32::from(record.range.end())
                    )
                });
            let scope = table
                .scope_by_range
                .get(&record.range)
                .copied()
                .or_else(|| table.scope_by_range.get(&name_range).copied());
            let members = scope
                .map(|scope| {
                    table
                        .symbols_in_scope(scope)
                        .map(|symbol| symbol.name.clone())
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect()
                })
                .unwrap_or_default();
            let mut bases = Vec::new();
            let mut in_bases = false;
            let mut current = String::new();
            for token in table.tokens.iter().filter(|token| {
                token.range.start() >= record.range.start()
                    && token.range.end() <= record.range.end()
            }) {
                match token.text.as_str() {
                    "(" => in_bases = true,
                    ")" if in_bases => {
                        if let Some(base) =
                            current.rsplit('.').next().filter(|base| !base.is_empty())
                        {
                            bases.push(base.to_string());
                        }
                        break;
                    }
                    "," if in_bases => {
                        if let Some(base) =
                            current.rsplit('.').next().filter(|base| !base.is_empty())
                        {
                            bases.push(base.to_string());
                        }
                        current.clear();
                    }
                    value if in_bases && !value.trim().is_empty() => current.push_str(value),
                    _ => {}
                }
            }
            Some(ExportSymbol {
                name: record.name.clone(),
                kind,
                start: u32::from(name_range.start()),
                end: u32::from(name_range.end()),
                identity,
                bases,
                members,
            })
        })
        .collect::<Vec<_>>();
    exports.sort_by_key(|export| (export.start, export.name.clone()));
    for symbol in table.symbols.iter().filter(|symbol| {
        symbol.scope == 0
            && matches!(
                symbol.kind,
                PythonSymbolKind::Import | PythonSymbolKind::Assignment
            )
    }) {
        if exports
            .iter()
            .any(|export| export.start == u32::from(symbol.declaration.start()))
        {
            continue;
        }
        exports.push(ExportSymbol {
            name: symbol.name.clone(),
            kind: if symbol.kind == PythonSymbolKind::Import {
                ExportKind::Import
            } else {
                ExportKind::Assignment
            },
            start: u32::from(symbol.declaration.start()),
            end: u32::from(symbol.declaration.end()),
            identity: analysis
                .resolver()
                .stable_identity_key(symbol.declaration, &symbol.name, table.scopes[0].range)
                .unwrap_or_else(|| {
                    format!(
                        "export:{path}:{}:{}",
                        u32::from(symbol.declaration.start()),
                        u32::from(symbol.declaration.end())
                    )
                }),
            bases: Vec::new(),
            members: Vec::new(),
        });
    }
    exports.sort_by_key(|export| (export.start, export.name.clone()));

    let declarations = table
        .declaration_by_range
        .keys()
        .copied()
        .collect::<HashSet<TextRange>>();
    let occurrences = table
        .tokens
        .iter()
        .filter(|token| matches!(token.kind, SyntaxKind::Ident | SyntaxKind::Keyword))
        .map(|token| ProjectOccurrence {
            name: token.text.clone(),
            start: u32::from(token.range.start()),
            end: u32::from(token.range.end()),
            target_identity: analysis.resolver().stable_identity_key(
                token.range,
                &token.text,
                token.scope_range,
            ),
            declaration: declarations.contains(&token.range),
        })
        .collect();
    let mut imports = Vec::new();
    for record in table
        .syntax_records
        .iter()
        .filter(|record| record.kind == OwnedSyntaxKind::Import)
    {
        let tokens = table
            .tokens
            .iter()
            .filter(|token| {
                token.range.start() >= record.range.start()
                    && token.range.end() <= record.range.end()
            })
            .filter(|token| {
                matches!(token.kind, SyntaxKind::Ident | SyntaxKind::Keyword)
                    || matches!(token.text.as_str(), "." | "," | "*")
            })
            .collect::<Vec<_>>();
        let from_index = tokens.iter().position(|token| token.text == "from");
        let import_index = tokens.iter().position(|token| token.text == "import");
        let Some(import_index) = import_index else {
            continue;
        };
        let module = from_index
            .map(|from| {
                tokens[from + 1..import_index]
                    .iter()
                    .map(|token| token.text.as_str())
                    .collect::<String>()
            })
            .unwrap_or_default();
        for segment in tokens[import_index + 1..].split(|token| token.text == ",") {
            if segment.is_empty() {
                continue;
            }
            let as_index = segment.iter().position(|token| token.text == "as");
            let imported = as_index.map_or(segment, |index| &segment[..index]);
            let original = imported
                .iter()
                .map(|token| token.text.as_str())
                .collect::<String>();
            let alias = as_index.and_then(|index| segment.get(index + 1));
            let exposed = alias.map(|token| token.text.clone()).unwrap_or_else(|| {
                if from_index.is_some() {
                    original.clone()
                } else {
                    original
                        .split('.')
                        .next()
                        .unwrap_or(original.as_str())
                        .to_string()
                }
            });
            if let (Some(first), Some(last)) = (imported.first(), imported.last()) {
                imports.push(ProjectImport {
                    module: if from_index.is_some() {
                        module.clone()
                    } else {
                        original.clone()
                    },
                    original: if from_index.is_some() {
                        original
                    } else {
                        original.clone()
                    },
                    exposed,
                    range_start: u32::from(first.range.start()),
                    range_end: u32::from(last.range.end()),
                });
            }
        }
    }

    Arc::new(FileExport {
        path,
        fingerprint: fingerprint(&text, target_version),
        target_version,
        exports,
        occurrences,
        imports,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectCacheError {
    Missing,
    Io(String),
    Corrupt(String),
    Incompatible { found: u32, expected: u32 },
}

impl fmt::Display for ProjectCacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(formatter, "project cache is missing"),
            Self::Io(error) => write!(formatter, "project cache I/O failed: {error}"),
            Self::Corrupt(error) => write!(formatter, "project cache is corrupt: {error}"),
            Self::Incompatible { found, expected } => write!(
                formatter,
                "project cache schema {found} is incompatible with schema {expected}"
            ),
        }
    }
}

impl std::error::Error for ProjectCacheError {}

#[derive(Debug, Clone, Default)]
pub struct ProjectIndex {
    cache: ProjectIndexCache,
}

impl ProjectIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn entries(&self) -> &BTreeMap<String, FileExport> {
        &self.cache.files
    }

    pub fn get(&self, path: &Path) -> Option<&FileExport> {
        self.cache.files.get(&path.to_string_lossy().into_owned())
    }

    pub fn reindex_snapshot(&mut self, path: &Path, snapshot: &DocumentSnapshot) -> bool {
        let key = path.to_string_lossy().into_owned();
        let expected = fingerprint(snapshot.text(), snapshot.target_version());
        if self.cache.files.get(&key).is_some_and(|existing| {
            existing.fingerprint == expected && existing.target_version == snapshot.target_version()
        }) {
            return false;
        }
        let export = snapshot
            .with_database(|db, text, target| tracked_file_export(db, text, target, key.clone()));
        self.cache.files.insert(key, export.as_ref().clone());
        true
    }

    #[cfg(test)]
    pub(crate) fn reindex_paths(&mut self, paths: &[PathBuf]) -> usize {
        let mut replacements = 0;
        for path in paths {
            let Ok(bytes) = fs::read(path) else {
                continue;
            };
            let uri = crate::path_to_uri(path)
                .map(|uri| uri.to_string())
                .unwrap_or_else(|_| path.to_string_lossy().into_owned());
            let Ok(snapshot) = DocumentSnapshot::from_bytes(uri, 0, &bytes) else {
                continue;
            };
            replacements += usize::from(self.reindex_snapshot(path, &snapshot));
        }
        replacements
    }

    pub fn remove_path(&mut self, path: &Path) -> bool {
        self.cache
            .files
            .remove(&path.to_string_lossy().into_owned())
            .is_some()
    }

    pub fn clear_missing(&mut self, valid_paths: &[PathBuf]) -> usize {
        let valid = valid_paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<BTreeSet<_>>();
        let before = self.cache.files.len();
        self.cache.files.retain(|path, _| valid.contains(path));
        before - self.cache.files.len()
    }

    pub fn cache(&self) -> &ProjectIndexCache {
        &self.cache
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(&self.cache).map_err(std::io::Error::other)?;
        fs::write(path, json)
    }

    pub fn load(path: &Path) -> Result<Self, ProjectCacheError> {
        let bytes = fs::read(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ProjectCacheError::Missing
            } else {
                ProjectCacheError::Io(error.to_string())
            }
        })?;
        let cache: ProjectIndexCache = serde_json::from_slice(&bytes)
            .map_err(|error| ProjectCacheError::Corrupt(error.to_string()))?;
        if cache.schema_version != PROJECT_INDEX_SCHEMA_VERSION {
            return Err(ProjectCacheError::Incompatible {
                found: cache.schema_version,
                expected: PROJECT_INDEX_SCHEMA_VERSION,
            });
        }

        let mut files = BTreeMap::new();
        for (key, file) in cache.files {
            if file.path != key
                || file.path.is_empty()
                || file.fingerprint == 0
                || file.target_version.0 != 3
            {
                return Err(ProjectCacheError::Corrupt(format!(
                    "invalid project record {key}"
                )));
            }
            files.insert(key, file);
        }
        Ok(Self {
            cache: ProjectIndexCache {
                schema_version: PROJECT_INDEX_SCHEMA_VERSION,
                files,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{PROJECT_INDEX_SCHEMA_VERSION, ProjectCacheError, ProjectIndex};
    use crate::{DocumentSnapshot, DocumentStore};
    use std::fs;

    #[test]
    fn unchanged_reindex_reuses_entry_and_changed_replaces_one() {
        let root = std::env::temp_dir().join(format!("enaml-lsp-index-{}", std::process::id()));
        let path = root.join("Main.enaml");
        let mut index = ProjectIndex::new();
        let first = DocumentSnapshot::new("file:///Main.enaml", 1, "enamldef Main(Window):\n");
        assert!(index.reindex_snapshot(&path, &first));
        assert!(!index.reindex_snapshot(&path, &first));
        let changed = DocumentSnapshot::new("file:///Main.enaml", 2, "enamldef Renamed(Window):\n");
        assert!(index.reindex_snapshot(&path, &changed));
        assert!(
            index
                .get(&path)
                .unwrap()
                .exports
                .iter()
                .any(|symbol| symbol.name == "Renamed")
        );
    }

    #[test]
    fn cache_reports_corruption_and_schema_mismatch() {
        let root =
            std::env::temp_dir().join(format!("enaml-lsp-index-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let corrupt = root.join("corrupt.json");
        fs::write(&corrupt, "{not-json").unwrap();
        assert!(matches!(
            ProjectIndex::load(&corrupt),
            Err(ProjectCacheError::Corrupt(_))
        ));

        let incompatible = root.join("incompatible.json");
        fs::write(
            &incompatible,
            serde_json::json!({
                "schema_version": PROJECT_INDEX_SCHEMA_VERSION + 1,
                "files": {}
            })
            .to_string(),
        )
        .unwrap();
        assert!(matches!(
            ProjectIndex::load(&incompatible),
            Err(ProjectCacheError::Incompatible { .. })
        ));
        let tampered = root.join("tampered.json");
        fs::write(
            &tampered,
            serde_json::json!({
                "schema_version": PROJECT_INDEX_SCHEMA_VERSION,
                "files": {
                    "key.py": {
                        "path": "other.py",
                        "fingerprint": 1,
                        "target_version": [3, 15],
                        "exports": [],
                        "occurrences": [],
                        "imports": []
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        assert!(matches!(
            ProjectIndex::load(&tampered),
            Err(ProjectCacheError::Corrupt(_))
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn equal_source_snapshots_share_tracked_file_exports() {
        let store = DocumentStore::new();
        let first = store.snapshot(
            "file:///first.enaml",
            1,
            "enamldef Main(Window):\n    pass\n",
        );
        let second = store.snapshot(
            "file:///second.enaml",
            9,
            "enamldef Main(Window):\n    pass\n",
        );
        let first_path = "first.enaml".to_string();
        let second_path = "second.enaml".to_string();
        let first_export = first.with_database(|db, text, target| {
            super::tracked_file_export(db, text, target, first_path)
        });
        let second_export = second.with_database(|db, text, target| {
            super::tracked_file_export(db, text, target, second_path)
        });

        assert!(!std::sync::Arc::ptr_eq(&first_export, &second_export));
        let first_again = first.with_database(|db, text, target| {
            super::tracked_file_export(db, text, target, "first.enaml".to_string())
        });
        assert!(std::sync::Arc::ptr_eq(&first_export, &first_again));
    }

    #[test]
    fn valid_cache_reuses_unchanged_file_without_reindexing() {
        let root =
            std::env::temp_dir().join(format!("enaml-lsp-index-reuse-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let source = root.join("Main.enaml");
        let snapshot = DocumentSnapshot::new("file:///Main.enaml", 1, "enamldef Main(Window):\n");
        let cache_path = root.join("index.json");
        let mut index = ProjectIndex::new();
        assert!(index.reindex_snapshot(&source, &snapshot));
        index.save(&cache_path).unwrap();
        let mut loaded = ProjectIndex::load(&cache_path).unwrap();
        assert!(!loaded.reindex_snapshot(&source, &snapshot));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn project_export_uses_the_canonical_single_red_root_index() {
        let store = DocumentStore::new();
        let snapshot = store.snapshot(
            "file:///Main.enaml",
            1,
            "enamldef Main(Window):\n    attr title: str\n",
        );
        let mut index = ProjectIndex::new();
        index.reindex_snapshot(&std::path::PathBuf::from("Main.enaml"), &snapshot);
        let counters = snapshot.analysis().symbol_table().construction_counters;
        assert_eq!(counters.red_roots_constructed, 1);
        assert_eq!(counters.node_passes, 1);
        assert_eq!(counters.token_passes, 1);
        assert_eq!(index.entries().len(), 1);
    }
}
