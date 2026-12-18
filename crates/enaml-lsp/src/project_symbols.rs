use std::path::PathBuf;

use crate::{ExportKind, ProjectIndex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSymbol {
    pub name: String,
    pub kind: ExportKind,
    pub path: PathBuf,
    pub start: u32,
    pub end: u32,
}

fn fuzzy_match(query: &str, name: &str) -> bool {
    let query = query.chars().collect::<Vec<_>>();
    let name = name.to_ascii_lowercase();
    if query.is_empty() {
        return true;
    }
    let mut index = 0usize;
    for ch in query {
        let needle = ch.to_ascii_lowercase();
        let rest = &name[index..];
        let Some(found) = rest.find(needle) else {
            return false;
        };
        index += found + needle.len_utf8();
    }
    true
}

pub fn workspace_symbols(index: &ProjectIndex, query: &str, limit: usize) -> Vec<ProjectSymbol> {
    let mut symbols = Vec::new();
    for (path, file) in index.entries() {
        for export in &file.exports {
            if fuzzy_match(query, &export.name) {
                symbols.push(ProjectSymbol {
                    name: export.name.clone(),
                    kind: export.kind,
                    path: PathBuf::from(path),
                    start: export.start,
                    end: export.end,
                });
            }
        }
    }
    symbols.sort_by(|left, right| {
        (&left.path, left.name.as_str(), left.start).cmp(&(
            &right.path,
            right.name.as_str(),
            right.start,
        ))
    });
    symbols.truncate(limit);
    symbols
}

#[cfg(test)]
mod tests {
    use super::workspace_symbols;
    use crate::{DocumentStore, ProjectIndex};
    use std::fs;

    #[test]
    fn workspace_symbols_support_prefix_fuzzy_and_limit() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-workspace-symbols-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let source = root.join("main.enaml");
        fs::write(&source, "enamldef MainWindow(Window):\n    pass\n").unwrap();

        let mut index = ProjectIndex::new();
        index.reindex_paths(&[source]);
        let symbols = workspace_symbols(&index, "MW", 10);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "MainWindow");

        let bounded = workspace_symbols(&index, "", 0);
        assert!(bounded.is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn thousand_file_project_symbol_lookup_is_bounded() {
        if cfg!(debug_assertions) {
            return;
        }
        let store = DocumentStore::new();
        let mut index = ProjectIndex::new();
        for file in 0..1000 {
            let path = std::env::temp_dir().join(format!("project-{file}.py"));
            let snapshot = store.snapshot(
                format!("file:///project-{file}.py"),
                1,
                format!("class Model{file}:\n    pass\n"),
            );
            index.reindex_snapshot(&path, &snapshot);
        }
        let started = std::time::Instant::now();
        let symbols = workspace_symbols(&index, "Model999", 10);
        assert_eq!(symbols.len(), 1);
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
    }
}
