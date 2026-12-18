use std::path::{Path, PathBuf};

use crate::{
    ProjectIndex,
    project_aliases::{AliasResolution, resolve_project_alias},
    project_index::ExportKind,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationLocation {
    pub path: PathBuf,
    pub start: u32,
    pub end: u32,
}

fn exact_exports(
    index: &ProjectIndex,
    name: &str,
    kind_filter: Option<ExportKind>,
) -> Vec<NavigationLocation> {
    index
        .entries()
        .iter()
        .flat_map(|(path, file)| {
            file.exports
                .iter()
                .filter(|export| {
                    export.name == name && kind_filter.is_none_or(|kind| export.kind == kind)
                })
                .map(move |export| NavigationLocation {
                    path: PathBuf::from(path),
                    start: export.start,
                    end: export.end,
                })
        })
        .collect()
}

pub fn cross_file_definition(
    index: &ProjectIndex,
    from_file: &Path,
    name: &str,
    roots: &[PathBuf],
) -> Option<NavigationLocation> {
    if let AliasResolution::Resolved { path, start, end } =
        resolve_project_alias(from_file, name, roots, index)
    {
        return Some(NavigationLocation { path, start, end });
    }
    let mut candidates = exact_exports(index, name, None);
    (candidates.len() == 1).then(|| candidates.remove(0))
}

pub fn cross_file_type_definition(
    index: &ProjectIndex,
    from_file: &Path,
    name: &str,
    roots: &[PathBuf],
) -> Option<NavigationLocation> {
    let mut candidates = exact_exports(index, name, Some(ExportKind::PythonClass));
    if candidates.len() == 1 {
        return candidates.pop();
    }
    cross_file_definition(index, from_file, name, roots)
}

#[cfg(test)]
mod tests {
    use super::cross_file_definition;
    use crate::{DocumentSnapshot, ProjectIndex};

    #[test]
    fn navigation_resolves_indexed_aliases_without_source_reads() {
        let root = std::env::temp_dir().join(format!("enaml-lsp-nav-{}", std::process::id()));
        let base = root.join("base.py");
        let view = root.join("view.enaml");
        let mut index = ProjectIndex::new();
        index.reindex_snapshot(
            &base,
            &DocumentSnapshot::new("file:///base.py", 1, "class Person:\n    pass\n"),
        );
        index.reindex_snapshot(
            &view,
            &DocumentSnapshot::new(
                "file:///view.enaml",
                1,
                "from base import Person as Human\n\nenamldef Main(Human):\n    pass\n",
            ),
        );
        let location = cross_file_definition(&index, &view, "Human", &[root]).unwrap();
        assert_eq!(location.path, base);
    }
}
