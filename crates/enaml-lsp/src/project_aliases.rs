use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::project_imports::{ImportResolution, resolve_project_import_indexed};
use crate::project_index::ProjectIndex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AliasResolution {
    Resolved { path: PathBuf, start: u32, end: u32 },
    Missing,
    Circular,
    Ambiguous,
}

fn resolve_seen(
    from_file: &Path,
    alias: &str,
    roots: &[PathBuf],
    index: &ProjectIndex,
    seen: &mut BTreeSet<PathBuf>,
) -> AliasResolution {
    if !seen.insert(from_file.to_path_buf()) {
        return AliasResolution::Circular;
    }
    let Some(file) = index.get(from_file) else {
        return AliasResolution::Missing;
    };
    let import = file
        .imports
        .iter()
        .find(|import| import.exposed == alias)
        .or_else(|| file.imports.iter().find(|import| import.exposed == "*"));
    let Some(import) = import else {
        return file
            .exports
            .iter()
            .find(|export| export.name == alias)
            .map(|export| AliasResolution::Resolved {
                path: from_file.to_path_buf(),
                start: export.start,
                end: export.end,
            })
            .unwrap_or(AliasResolution::Missing);
    };
    let original = if import.exposed == "*" {
        alias
    } else {
        import.original.as_str()
    };
    let target = match resolve_project_import_indexed(from_file, &import.module, roots, index) {
        ImportResolution::File(path) => path,
        ImportResolution::Ambiguous(_) => return AliasResolution::Ambiguous,
        ImportResolution::Cycle => return AliasResolution::Circular,
        ImportResolution::Missing | ImportResolution::Namespace(_) => {
            return AliasResolution::Missing;
        }
    };
    resolve_seen(&target, original, roots, index, seen)
}

pub fn resolve_project_alias(
    from_file: &Path,
    alias: &str,
    roots: &[PathBuf],
    index: &ProjectIndex,
) -> AliasResolution {
    resolve_seen(from_file, alias, roots, index, &mut BTreeSet::new())
}

#[cfg(test)]
mod tests {
    use super::{AliasResolution, resolve_project_alias};
    use crate::ProjectIndex;

    #[test]
    fn alias_resolution_uses_indexed_import_records() {
        let root = std::env::temp_dir().join(format!("enaml-lsp-alias-{}", std::process::id()));
        let base = root.join("base.py");
        let direct = root.join("direct.py");
        let mut index = ProjectIndex::new();
        index.reindex_snapshot(
            &base,
            &crate::DocumentSnapshot::new("file:///base.py", 1, "class Person:\n    pass\n"),
        );
        index.reindex_snapshot(
            &direct,
            &crate::DocumentSnapshot::new(
                "file:///direct.py",
                1,
                "from base import Person as Human\n",
            ),
        );
        assert!(matches!(
            resolve_project_alias(&direct, "Human", &[root], &index),
            AliasResolution::Resolved { path, .. } if path == base
        ));
    }
}
