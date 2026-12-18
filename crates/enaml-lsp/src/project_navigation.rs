use std::fs;
use std::path::{Path, PathBuf};

use crate::{
    project_aliases::{resolve_project_alias, AliasResolution},
    project_imports::resolve_project_import,
    project_index::{ExportKind, ProjectIndex},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationLocation {
    pub path: PathBuf,
    pub start: u32,
    pub end: u32,
}

fn candidate_name(line: &str, name: &str) -> Option<String> {
    let base = line.trim();
    if let Some(rest) = base.strip_prefix("enamldef ") {
        let rest = rest.trim();
        if let Some(open) = rest.find('(') {
            let declared = rest[..open].trim();
            if declared == name {
                if let Some(close) = rest.find(')') {
                    let inheritance = rest[open + 1..close].trim();
                    return Some(inheritance.to_string());
                }
            }
        }
    }
    None
}

fn exact_exports(
    index: &ProjectIndex,
    name: &str,
    kind_filter: Option<ExportKind>,
) -> Vec<(PathBuf, u32, u32)> {
    let mut result = Vec::new();
    for (path, file) in index.entries() {
        for export in &file.exports {
            if export.name == name
                && kind_filter.is_none_or(|kind| export.kind == kind)
            {
                result.push((
                    PathBuf::from(path),
                    export.start,
                    export.end,
                ));
            }
        }
    }
    result
}

pub fn cross_file_definition(
    index: &ProjectIndex,
    from_file: &Path,
    name: &str,
    roots: &[PathBuf],
) -> Option<NavigationLocation> {
    let from_text = fs::read_to_string(from_file).ok();

    if let Some(text) = from_text.as_deref() {
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("from ") {
                if let Some((module, imports)) = rest.split_once(" import ") {
                    for imported in imports.split(',') {
                        let mut parts = imported.trim().split_whitespace();
                        let original = parts.next()?;
                        let alias = if parts.next() == Some("as") {
                            parts.next()
                        } else {
                            None
                        };
                        if alias.unwrap_or(original) == name {
                            match resolve_project_alias(
                                from_file,
                                alias.unwrap_or(original),
                                roots,
                                index,
                            ) {
                                AliasResolution::Resolved { path, start, end } => {
                                    return Some(NavigationLocation {
                                        path,
                                        start,
                                        end,
                                    });
                                }
                                _ => {}
                            }
                            match resolve_project_import(
                                from_file,
                                module.trim(),
                                roots,
                            ) {
                                crate::project_imports::ImportResolution::File(path) => {
                                    if let Some(file) = index.get(&path)
                                        && let Some(symbol) =
                                            file.exports.iter().find(|symbol| {
                                                symbol.name == original
                                            })
                                    {
                                        return Some(NavigationLocation {
                                            path,
                                            start: symbol.start,
                                            end: symbol.end,
                                        });
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }

            if let Some(base) = candidate_name(line, name) {
                let candidates = exact_exports(index, &base, None);
                if candidates.len() == 1 {
                    let (path, start, end) = candidates[0].clone();
                    return Some(NavigationLocation { path, start, end });
                }
            }
        }
    }

    let same = exact_exports(index, name, None)
        .into_iter()
        .filter(|(path, _, _)| path == from_file);
    let mut same = same.collect::<Vec<_>>();
    if same.len() == 1 {
        let (path, start, end) = same.remove(0);
        return Some(NavigationLocation { path, start, end });
    }

    let candidates = exact_exports(index, name, None);
    if candidates.len() == 1 {
        let (path, start, end) = candidates[0].clone();
        Some(NavigationLocation { path, start, end })
    } else {
        None
    }
}

pub fn cross_file_type_definition(
    index: &ProjectIndex,
    from_file: &Path,
    name: &str,
    roots: &[PathBuf],
) -> Option<NavigationLocation> {
    let candidates = exact_exports(
        index,
        name,
        Some(ExportKind::PythonClass),
    );
    if candidates.len() == 1 {
        let (path, start, end) = candidates[0].clone();
        return Some(NavigationLocation { path, start, end });
    }
    cross_file_definition(index, from_file, name, roots)
}

#[cfg(test)]
mod tests {
    use super::{cross_file_definition, cross_file_type_definition};
    use crate::ProjectIndex;
    use std::fs;

    #[test]
    fn fixture_graph_resolves_imports_aliases_bases_and_inherited_types() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-navigation-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let model = root.join("model.py");
        let view = root.join("view.enaml");
        let base = root.join("base.enaml");
        fs::write(&model, "class Person:\n    pass\n").unwrap();
        fs::write(&view, "from model import Person as Human\n\nenamldef Main(Human):\n    pass\n").unwrap();
        fs::write(&base, "enamldef BaseWindow(Window):\n    pass\n\nenamldef View(BaseWindow):\n    pass\n").unwrap();

        let mut index = ProjectIndex::new();
        index.reindex_paths(&[model.clone(), view.clone(), base.clone()]);

        let human = cross_file_definition(&index, &view, "Human", &[root.clone()]);
        assert!(human.is_some());
        assert_eq!(human.as_ref().unwrap().path, model);

        let person_type = cross_file_type_definition(
            &index,
            &view,
            "Person",
            &[root.clone()],
        );
        assert!(person_type.is_some());

        let inherited = cross_file_definition(
            &index,
            &base,
            "View",
            &[root.clone()],
        );
        assert!(inherited.is_some());

        let _ = fs::remove_dir_all(root);
    }
}
