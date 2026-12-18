use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::ProjectIndex;

fn module_matches(path: &Path, module: &str) -> bool {
    let components = module
        .trim_start_matches('.')
        .split('.')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if components.is_empty() {
        return false;
    }
    let expected = components.join(std::path::MAIN_SEPARATOR_STR);
    let normalized = path.to_string_lossy().replace('\\', "/");
    let expected = expected.replace('\\', "/");
    normalized.ends_with(&format!("{expected}.py"))
        || normalized.ends_with(&format!("{expected}.enaml"))
        || normalized.ends_with(&format!("{expected}/__init__.py"))
        || normalized.ends_with(&format!("{expected}/__init__.enaml"))
}

pub fn invalidate_watched_changes(index: &mut ProjectIndex, changed: &[PathBuf]) -> Vec<PathBuf> {
    let mut invalidated = changed.iter().cloned().collect::<BTreeSet<_>>();
    let mut queue = changed.iter().cloned().collect::<VecDeque<_>>();
    for path in changed {
        index.remove_path(path);
    }

    while let Some(changed) = queue.pop_front() {
        let dependants = index
            .entries()
            .iter()
            .filter_map(|(path, file)| {
                let path = PathBuf::from(path);
                let depends = file
                    .imports
                    .iter()
                    .any(|import| module_matches(&changed, &import.module));
                depends.then_some(path)
            })
            .collect::<Vec<_>>();
        for dependant in dependants {
            if invalidated.insert(dependant.clone()) {
                queue.push_back(dependant.clone());
                index.remove_path(&dependant);
            }
        }
    }
    invalidated.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::invalidate_watched_changes;
    use crate::{DocumentSnapshot, ProjectIndex};

    #[test]
    fn change_invalidates_only_owned_import_dependants() {
        let root = std::env::temp_dir().join(format!("enaml-lsp-watch-{}", std::process::id()));
        let model = root.join("model.py");
        let intermediary = root.join("intermediary.py");
        let view = root.join("view.enaml");
        let unrelated = root.join("unrelated.py");
        let mut index = ProjectIndex::new();
        for (path, text) in [
            (&model, "class Model:\n    pass\n"),
            (&intermediary, "from model import Model\n"),
            (&view, "from intermediary import Model\n"),
            (&unrelated, "value = 1\n"),
        ] {
            index.reindex_snapshot(
                path,
                &DocumentSnapshot::new(path.to_string_lossy(), 1, text),
            );
        }
        let invalidated = invalidate_watched_changes(&mut index, std::slice::from_ref(&model));
        assert!(invalidated.contains(&model));
        assert!(invalidated.contains(&intermediary));
        assert!(invalidated.contains(&view));
        assert!(!invalidated.contains(&unrelated));
    }
}
