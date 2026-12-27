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

pub fn type_hierarchy(index: &ProjectIndex, name: &str) -> TypeHierarchy {
    let types = index.entries().iter().flat_map(|(path, file)| {
        file.exports
            .iter()
            .filter(|export| {
                matches!(
                    export.kind,
                    ExportKind::EnamlDef | ExportKind::PythonClass | ExportKind::Template
                )
            })
            .map(move |export| (PathBuf::from(path), export))
    });
    let all = types.collect::<Vec<_>>();
    let supertypes = all
        .iter()
        .find(|(_, export)| export.name == name)
        .map(|(_, export)| {
            export
                .bases
                .iter()
                .filter_map(|base| {
                    all.iter()
                        .find(|(_, candidate)| candidate.name == *base)
                        .map(|(path, candidate)| HierarchyLocation {
                            name: base.clone(),
                            path: path.clone(),
                            start: candidate.start,
                            end: candidate.end,
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    let subtypes = all
        .iter()
        .filter(|(_, export)| export.bases.iter().any(|base| base == name))
        .map(|(path, export)| HierarchyLocation {
            name: export.name.clone(),
            path: path.clone(),
            start: export.start,
            end: export.end,
        })
        .collect();
    TypeHierarchy {
        supertypes,
        subtypes,
    }
}

#[cfg(test)]
mod tests {
    use super::type_hierarchy;
    use crate::{DocumentSnapshot, ProjectIndex};

    #[test]
    fn hierarchy_is_derived_without_rereading_source() {
        let path = std::env::temp_dir().join("hierarchy.enaml");
        let snapshot = DocumentSnapshot::new(
            "file:///hierarchy.enaml",
            1,
            "enamldef Base(Window):\n    pass\nenamldef Child(Base):\n    pass\n",
        );
        let mut index = ProjectIndex::new();
        index.reindex_snapshot(&path, &snapshot);
        let hierarchy = type_hierarchy(&index, "Base");
        assert_eq!(hierarchy.subtypes.len(), 1);
        assert_eq!(hierarchy.subtypes[0].name, "Child");
    }

    #[test]
    fn python_multiple_bases_are_owned_export_facts() {
        let path = std::env::temp_dir().join("hierarchy.py");
        let snapshot = DocumentSnapshot::new(
            "file:///hierarchy.py",
            1,
            "class Left:\n    pass\nclass Right:\n    pass\nclass Child(Left, Right):\n    pass\n",
        );
        let mut index = ProjectIndex::new();
        index.reindex_snapshot(&path, &snapshot);
        let hierarchy = type_hierarchy(&index, "Child");
        assert_eq!(hierarchy.supertypes.len(), 2);
    }
}
