use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use crate::{ExportKind, ProjectIndex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyLocation {
    pub name: String,
    pub path: PathBuf,
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeHierarchy {
    pub supertypes: Vec<HierarchyLocation>,
    pub subtypes: Vec<HierarchyLocation>,
}

fn find_type(
    index: &ProjectIndex,
    name: &str,
) -> Option<(PathBuf, u32, u32)> {
    let mut result = Vec::new();
    for (path, file) in index.entries() {
        for export in &file.exports {
            if export.name == name
                && matches!(
                    export.kind,
                    ExportKind::EnamlDef
                        | ExportKind::PythonClass
                        | ExportKind::Template
                )
            {
                result.push((
                    PathBuf::from(path),
                    export.start,
                    export.end,
                ));
            }
        }
    }
    if result.len() == 1 {
        Some(result[0].clone())
    } else {
        None
    }
}

fn base_names_for_type(text: &str, type_name: &str) -> Vec<String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line
            .strip_prefix("enamldef ")
            .or_else(|| line.strip_prefix("class "))
        {
            let rest = rest.trim();
            if let Some(open) = rest.find('(') {
                let declared = rest[..open].trim();
                if declared != type_name {
                    continue;
                }
                if let Some(close) = rest.find(')') {
                    return rest[open + 1..close]
                        .split(',')
                        .map(str::trim)
                        .filter(|base| !base.is_empty() && *base != "object")
                        .map(str::to_string)
                        .collect();
                }
            }
        }
    }
    Vec::new()
}

pub fn type_hierarchy(
    index: &ProjectIndex,
    name: &str,
) -> TypeHierarchy {
    let mut supertypes = Vec::new();
    let mut subtypes = Vec::new();

    if let Some((path, _, _)) = find_type(index, name)
        && let Ok(text) = fs::read_to_string(&path)
    {
        let mut visited = BTreeSet::new();
        for base in base_names_for_type(&text, name) {
            if !visited.insert(base.clone()) {
                continue;
            }
            if let Some((base_path, start, end)) = find_type(index, &base) {
                supertypes.push(HierarchyLocation {
                    name: base,
                    path: base_path,
                    start,
                    end,
                });
            }
        }
    }

    for (path, file) in index.entries() {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        for export in &file.exports {
            if base_names_for_type(&text, &export.name)
                .iter()
                .any(|base| base == name)
            {
                if matches!(
                    export.kind,
                    ExportKind::EnamlDef
                        | ExportKind::PythonClass
                        | ExportKind::Template
                ) && export.name != name
                {
                    subtypes.push(HierarchyLocation {
                        name: export.name.clone(),
                        path: PathBuf::from(path),
                        start: export.start,
                        end: export.end,
                    });
                }
            }
        }
    }

    supertypes.sort_by(|left, right| {
        (&left.path, left.name.as_str()).cmp(&(&right.path, right.name.as_str()))
    });
    subtypes.sort_by(|left, right| {
        (&left.path, left.name.as_str()).cmp(&(&right.path, right.name.as_str()))
    });
    subtypes.dedup();

    TypeHierarchy {
        supertypes,
        subtypes,
    }
}

#[cfg(test)]
mod tests {
    use super::type_hierarchy;
    use crate::ProjectIndex;
    use std::fs;

    #[test]
    fn hierarchy_contains_one_parent_chain_and_direct_children() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-hierarchy-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let source = root.join("types.enaml");
        fs::write(
            &source,
            "enamldef External(Window):\n    pass\n\
enamldef Base(External):\n    pass\n\
enamldef ChildA(Base):\n    pass\n\
enamldef ChildB(Base):\n    pass\n",
        )
        .unwrap();

        let mut index = ProjectIndex::new();
        index.reindex_paths(&[source]);

        let base = type_hierarchy(&index, "Base");
        assert_eq!(base.supertypes.len(), 1);
        assert_eq!(base.supertypes[0].name, "External");
        assert_eq!(base.subtypes.len(), 2);
        assert!(base.subtypes.iter().any(|child| child.name == "ChildA"));
        assert!(base.subtypes.iter().any(|child| child.name == "ChildB"));

        let external = type_hierarchy(&index, "External");
        assert_eq!(external.supertypes.len(), 0);
        assert_eq!(external.subtypes.len(), 1);
        assert_eq!(external.subtypes[0].name, "Base");

        let _ = fs::remove_dir_all(root);
    }
}
