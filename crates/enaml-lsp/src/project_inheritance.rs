use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::{ExportKind, ProjectIndex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InheritedMember {
    pub name: String,
    pub kind: String,
    pub origin: Option<PathBuf>,
    pub overridden: bool,
}

fn find_type(index: &ProjectIndex, name: &str) -> Option<(PathBuf, Vec<String>, Vec<String>)> {
    let mut candidates = index.entries().iter().flat_map(|(path, file)| {
        file.exports
            .iter()
            .filter(|export| {
                export.name == name
                    && matches!(
                        export.kind,
                        ExportKind::EnamlDef | ExportKind::PythonClass | ExportKind::Template
                    )
            })
            .map(move |export| {
                (
                    PathBuf::from(path),
                    export.bases.clone(),
                    export.members.clone(),
                )
            })
    });
    let result = candidates.next()?;
    candidates.next().is_none().then_some(result)
}

pub fn inherited_members(
    index: &ProjectIndex,
    _file: &Path,
    type_name: &str,
) -> Vec<InheritedMember> {
    fn visit(
        index: &ProjectIndex,
        name: &str,
        seen: &mut BTreeSet<String>,
        members: &mut BTreeMap<String, InheritedMember>,
    ) {
        if !seen.insert(name.to_string()) {
            return;
        }
        let Some((path, bases, local_members)) = find_type(index, name) else {
            return;
        };
        for base in bases {
            visit(index, &base, seen, members);
        }
        for name in local_members {
            let overridden = members.contains_key(&name);
            members.insert(
                name.clone(),
                InheritedMember {
                    name,
                    kind: "member".to_string(),
                    origin: Some(path.clone()),
                    overridden,
                },
            );
        }
    }

    let mut members = BTreeMap::new();
    visit(index, type_name, &mut BTreeSet::new(), &mut members);
    members.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::inherited_members;
    use crate::{DocumentSnapshot, ProjectIndex};

    #[test]
    fn inherited_members_use_tracked_export_facts() {
        let path = std::env::temp_dir().join("inheritance.enaml");
        let snapshot = DocumentSnapshot::new(
            "file:///inheritance.enaml",
            1,
            "enamldef Base(Window):\n    attr title: str\nenamldef Child(Base):\n    event changed\n",
        );
        let mut index = ProjectIndex::new();
        index.reindex_snapshot(&path, &snapshot);
        let members = inherited_members(&index, &path, "Child");
        assert!(members.iter().any(|member| member.name == "title"));
        assert!(members.iter().any(|member| member.name == "changed"));
    }
}
