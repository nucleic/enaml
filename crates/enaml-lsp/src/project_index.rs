use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use enaml_lexer::decode_source_bytes;
use enaml_parser::parse;
use enaml_syntax::SyntaxKind;
use rowan::NodeOrToken;
use serde::{Deserialize, Serialize};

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileExport {
    pub path: String,
    pub fingerprint: u64,
    pub exports: Vec<ExportSymbol>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectIndexCache {
    pub schema_version: u32,
    pub files: BTreeMap<String, FileExport>,
}

impl Default for ProjectIndexCache {
    fn default() -> Self {
        Self {
            schema_version: 1,
            files: std::collections::BTreeMap::new(),
        }
    }
}

fn fingerprint(bytes: &[u8]) -> u64 {
    let mut value = 0xcbf29ce484222325u64;
    for byte in bytes {
        value ^= u64::from(*byte);
        value = value.wrapping_mul(0x100000001b3);
    }
    value
}

fn direct_name(node: &rowan::SyntaxNode<enaml_syntax::EnamlLanguage>) -> Option<(String, u32, u32)> {
    let mut saw_keyword = false;
    for element in node.children_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
        if matches!(
            token.text(),
            "enamldef"
                | "template"
                | "def"
                | "class"
                | "async"
                | "import"
                | "from"
        ) {
            saw_keyword = true;
            continue;
        }
        if saw_keyword
            && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
        {
            return Some((
                token.text().to_string(),
                u32::from(token.text_range().start()),
                u32::from(token.text_range().end()),
            ));
        }
    }
    node.children_with_tokens().find_map(|element| match element {
        NodeOrToken::Token(token)
            if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
        {
            Some((
                token.text().to_string(),
                u32::from(token.text_range().start()),
                u32::from(token.text_range().end()),
            ))
        }
        _ => None,
    })
}

fn export_file(path: &Path, bytes: &[u8]) -> Option<FileExport> {
    let text = decode_source_bytes(bytes).ok()?.text;
    let parse = parse(&text);
    let mut exports = Vec::new();
    let root = parse.syntax();

    for node in root.descendants() {
        let kind = match node.kind() {
            SyntaxKind::EnamlDef => Some(ExportKind::EnamlDef),
            SyntaxKind::Template => Some(ExportKind::Template),
            SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef => {
                Some(ExportKind::PythonFunction)
            }
            SyntaxKind::ClassDef => Some(ExportKind::PythonClass),
            SyntaxKind::ImportStmt => Some(ExportKind::Import),
            SyntaxKind::AssignStmt | SyntaxKind::AnnAssignStmt => {
                Some(ExportKind::Assignment)
            }
            _ => None,
        };
        let Some(kind) = kind else {
            continue;
        };

        if let Some((name, start, end)) = direct_name(&node) {
            exports.push(ExportSymbol {
                name,
                kind,
                start,
                end,
            });
        }
    }
    exports.sort_by(|left, right| {
        (left.start, left.name.as_str()).cmp(&(right.start, right.name.as_str()))
    });

    Some(FileExport {
        path: path.to_string_lossy().into_owned(),
        fingerprint: fingerprint(bytes),
        exports,
    })
}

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

    pub fn reindex_paths(&mut self, paths: &[PathBuf]) -> usize {
        let mut replacements = 0usize;
        let mut next = self.cache.files.clone();
        for path in paths {
            let Ok(bytes) = fs::read(path) else {
                continue;
            };
            let fp = fingerprint(&bytes);
            let key = path.to_string_lossy().into_owned();
            if let Some(existing) = next.get(&key)
                && existing.fingerprint == fp
            {
                continue;
            }
            if let Some(export) = export_file(path, &bytes) {
                next.insert(key, export);
                replacements += 1;
            }
        }
        self.cache.files = next;
        replacements
    }

    pub fn remove_path(&mut self, path: &Path) -> bool {
        self.cache.files.remove(&path.to_string_lossy().into_owned()).is_some()
    }

    pub fn clear_missing(&mut self, valid_paths: &[PathBuf]) -> usize {
        let valid = valid_paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<std::collections::BTreeSet<_>>();
        let before = self.cache.files.len();
        self.cache.files
            .retain(|path, _| valid.contains(path));
        before - self.cache.files.len()
    }

    pub fn cache(&self) -> &ProjectIndexCache {
        &self.cache
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let json = serde_json::to_vec_pretty(&self.cache)
            .map_err(std::io::Error::other)?;
        fs::write(path, json)
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::new());
            }
            Err(error) => return Err(error),
        };
        let cache: ProjectIndexCache = match serde_json::from_slice(&bytes) {
            Ok(cache) => cache,
            Err(_) => return Ok(Self::new()),
        };
        if cache.schema_version != 1 {
            return Ok(Self::new());
        }

        let mut valid = BTreeMap::new();
        for (key, file) in cache.files {
            if file.path != key
                || file.path.is_empty()
                || file.fingerprint == 0
            {
                continue;
            }
            valid.insert(key, file);
        }
        Ok(Self {
            cache: ProjectIndexCache {
                schema_version: 1,
                files: valid,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ProjectIndex;
    use std::fs;

    #[test]
    fn unchanged_reindex_reuses_entry_and_changed_replaces_one() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-index-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let main = root.join("Main.enaml");
        let model = root.join("model.py");
        fs::write(&main, "enamldef Main(Window):\n").unwrap();
        fs::write(&model, "class Model:\n    pass\n").unwrap();

        let mut index = ProjectIndex::new();
        assert_eq!(index.reindex_paths(&[main.clone(), model.clone()]), 2);
        assert_eq!(index.entries().len(), 2);

        let old_main = index.get(&main).unwrap().clone();
        assert_eq!(index.reindex_paths(&[main.clone(), model.clone()]), 0);
        assert_eq!(index.get(&main).unwrap(), &old_main);

        fs::write(&main, "enamldef Renamed(Window):\n").unwrap();
        assert_eq!(index.reindex_paths(&[main.clone(), model.clone()]), 1);
        assert!(index
            .get(&main)
            .unwrap()
            .exports
            .iter()
            .any(|symbol| symbol.name == "Renamed"));
        assert_eq!(index.entries().len(), 2);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cache_round_trip_and_schema_recovery() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-index-cache-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let source = root.join("Main.enaml");
        fs::write(&source, "enamldef Main(Window):\n").unwrap();
        let cache = root.join("index.json");

        let mut index = ProjectIndex::new();
        index.reindex_paths(&[source]);
        index.save(&cache).unwrap();

        let loaded = ProjectIndex::load(&cache).unwrap();
        assert_eq!(loaded.entries().len(), 1);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn corrupted_or_tampered_cache_entries_are_discarded() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-index-corrupt-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let corrupt = root.join("corrupt.json");
        fs::write(&corrupt, "{not-json").unwrap();
        assert_eq!(ProjectIndex::load(&corrupt).unwrap().entries().len(), 0);

        let tampered = root.join("tampered.json");
        let cache = super::ProjectIndexCache {
            schema_version: 1,
            files: std::collections::BTreeMap::from([(
                "fake.enaml".to_string(),
                super::FileExport {
                    path: "wrong.enaml".to_string(),
                    fingerprint: 0,
                    exports: Vec::new(),
                },
            )]),
        };
        fs::write(
            &tampered,
            serde_json::to_vec(&cache).unwrap(),
        )
        .unwrap();
        assert_eq!(ProjectIndex::load(&tampered).unwrap().entries().len(), 0);

        let incompatible = root.join("incompatible.json");
        let cache = super::ProjectIndexCache {
            schema_version: 99,
            files: std::collections::BTreeMap::new(),
        };
        fs::write(
            &incompatible,
            serde_json::to_vec(&cache).unwrap(),
        )
        .unwrap();
        assert_eq!(ProjectIndex::load(&incompatible).unwrap().entries().len(), 0);

        let _ = fs::remove_dir_all(root);
    }
}
