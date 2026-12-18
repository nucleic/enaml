use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ProjectIndex;

fn stems_for_path(path: &Path) -> BTreeSet<String> {
    let mut stems = BTreeSet::new();
    if let Some(file_stem) = path.file_stem().and_then(|stem| stem.to_str()) {
        stems.insert(file_stem.to_string());
    }
    if let Some(parent) = path.parent()
        && let Some(package) = parent.file_name().and_then(|name| name.to_str())
    {
        stems.insert(format!("{package}.{}", path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("")));
    }
    stems
}

fn text_depends_on(text: &str, stems: &BTreeSet<String>) -> bool {
    stems.iter().any(|stem| {
        text.contains(&format!("import {stem}"))
            || text.contains(&format!("from {stem}"))
            || text.contains(&format!("import {stem}."))
            || text.contains(&format!("from {stem}."))
    })
}

pub fn invalidate_watched_changes(
    index: &mut ProjectIndex,
    changed: &[PathBuf],
) -> Vec<PathBuf> {
    let mut invalidated = BTreeSet::new();
    let mut queue = VecDeque::new();
    for path in changed {
        invalidated.insert(path.clone());
        queue.push_back(path.clone());
        index.remove_path(path);
    }

    while let Some(changed) = queue.pop_front() {
        let stems = stems_for_path(&changed);
        let entries = index.entries().keys().cloned().collect::<Vec<_>>();
        for path in entries {
            let path_buf = PathBuf::from(&path);
            if invalidated.contains(&path_buf) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path_buf) else {
                continue;
            };
            if text_depends_on(&text, &stems) {
                invalidated.insert(path_buf.clone());
                queue.push_back(path_buf.clone());
                index.remove_path(&path_buf);
            }
        }
    }

    invalidated.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::invalidate_watched_changes;
    use crate::ProjectIndex;
    use std::fs;

    #[test]
    fn change_propagates_through_intermediary_and_not_unrelated() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-watcher-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let model = root.join("model.py");
        let intermediary = root.join("intermediary.py");
        let view = root.join("view.enaml");
        let unrelated = root.join("unrelated.py");
        fs::write(&model, "class Model:\n    pass\n").unwrap();
        fs::write(&intermediary, "from model import Model\n").unwrap();
        fs::write(&view, "from intermediary import Model\n").unwrap();
        fs::write(&unrelated, "value = 1\n").unwrap();

        let mut index = ProjectIndex::new();
        index.reindex_paths(&[
            model.clone(),
            intermediary.clone(),
            view.clone(),
            unrelated.clone(),
        ]);

        let invalidated = invalidate_watched_changes(
            &mut index,
            &[model.clone()],
        );
        assert!(invalidated.contains(&model));
        assert!(invalidated.contains(&intermediary));
        assert!(invalidated.contains(&view));
        assert!(!invalidated.contains(&unrelated));
        assert!(index.get(&unrelated).is_some());

        let _ = fs::remove_dir_all(root);
    }
}
