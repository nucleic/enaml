use std::path::PathBuf;

use crate::ProjectIndex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceLocation {
    pub path: PathBuf,
    pub start: u32,
    pub end: u32,
}

pub fn project_references(index: &ProjectIndex, name: &str) -> Vec<ReferenceLocation> {
    let mut identities = index
        .entries()
        .values()
        .flat_map(|file| file.exports.iter())
        .filter(|export| export.name == name)
        .map(|export| export.identity.clone())
        .collect::<std::collections::HashSet<_>>();
    identities.extend(
        index
            .entries()
            .values()
            .flat_map(|file| file.occurrences.iter())
            .filter(|occurrence| occurrence.declaration && occurrence.name == name)
            .filter_map(|occurrence| occurrence.target_identity.clone()),
    );
    if identities.is_empty() {
        return Vec::new();
    }

    let mut result = index
        .entries()
        .iter()
        .flat_map(|(path, file)| {
            file.occurrences
                .iter()
                .filter(|occurrence| {
                    occurrence
                        .target_identity
                        .as_ref()
                        .is_some_and(|identity| identities.contains(identity))
                })
                .map(move |occurrence| ReferenceLocation {
                    path: PathBuf::from(path),
                    start: occurrence.start,
                    end: occurrence.end,
                })
        })
        .collect::<Vec<_>>();
    result.sort_by_key(|reference| (reference.path.clone(), reference.start, reference.end));
    result
}

#[cfg(test)]
mod tests {
    use super::project_references;
    use crate::{DocumentSnapshot, ProjectIndex};

    #[test]
    fn references_are_derived_from_owned_occurrence_records() {
        let path = std::env::temp_dir().join("references.enaml");
        let snapshot = DocumentSnapshot::new(
            "file:///references.enaml",
            1,
            "enamldef Main(Window):\n    attr title: str\n    title = \"x\"\n",
        );
        let mut index = ProjectIndex::new();
        index.reindex_snapshot(&path, &snapshot);

        let references = project_references(&index, "title");
        assert!(!references.is_empty());
        assert!(references.iter().all(|reference| reference.path == path));
    }
}
