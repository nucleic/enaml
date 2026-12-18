use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tower_lsp::lsp_types::{Url, WorkspaceFolder};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRoot {
    pub name: String,
    pub uri: String,
    pub path: Option<PathBuf>,
}

impl WorkspaceRoot {
    pub fn from_folder(folder: &WorkspaceFolder) -> Self {
        let uri = folder.uri.as_str().to_string();
        Self {
            name: folder.name.clone(),
            uri: uri.clone(),
            path: workspace_folder_path(&uri),
        }
    }

    pub fn from_uri(uri: &Url) -> Self {
        let uri = uri.as_str().to_string();
        Self {
            name: uri
                .rsplit('/')
                .find(|segment| !segment.is_empty())
                .unwrap_or("workspace")
                .to_string(),
            uri: uri.clone(),
            path: workspace_folder_path(&uri),
        }
    }
}

pub fn workspace_folder_path(uri: &str) -> Option<PathBuf> {
    let uri = uri.strip_prefix("file://")?;
    let uri = uri.replace("%20", " ");
    if cfg!(windows)
        && uri.len() >= 3
        && uri.as_bytes()[0] == b'/'
        && uri.as_bytes()[2] == b':'
    {
        return Some(PathBuf::from(&uri[1..]));
    }
    Some(PathBuf::from(uri))
}

pub fn workspace_uri_is_member(uri: &str, roots: &[WorkspaceRoot]) -> bool {
    let Some(path) = workspace_folder_path(uri) else {
        return false;
    };
    roots.iter().filter_map(|root| root.path.as_deref()).any(|root| {
        path.starts_with(root)
    })
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceRoots {
    roots: BTreeMap<String, WorkspaceRoot>,
}

impl WorkspaceRoots {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_initial(
        &mut self,
        folders: Option<Vec<WorkspaceFolder>>,
        legacy_root: Option<&Url>,
    ) {
        self.roots.clear();
        if let Some(folders) = folders {
            for folder in folders {
                self.add(WorkspaceRoot::from_folder(&folder));
            }
        }
        if self.roots.is_empty()
            && let Some(root) = legacy_root
        {
            self.add(WorkspaceRoot::from_uri(root));
        }
    }

    pub fn add(&mut self, root: WorkspaceRoot) {
        self.roots.insert(root.uri.clone(), root);
    }

    pub fn remove(&mut self, uri: &str) -> bool {
        self.roots.remove(uri).is_some()
    }

    pub fn roots(&self) -> impl Iterator<Item = &WorkspaceRoot> {
        self.roots.values()
    }

    pub fn len(&self) -> usize {
        self.roots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub fn contains_uri(&self, uri: &str) -> bool {
        self.roots.contains_key(uri)
    }

    pub fn contains_path(&self, path: &Path) -> bool {
        self.roots.values().filter_map(|root| root.path.as_deref()).any(|root| {
            path.starts_with(root)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{WorkspaceRoot, WorkspaceRoots, workspace_uri_is_member};
    use tower_lsp::lsp_types::{Url, WorkspaceFolder};
    use std::str::FromStr;

    fn folder(uri: &str, name: &str) -> WorkspaceFolder {
        WorkspaceFolder {
            uri: Url::from_str(uri).unwrap(),
            name: name.to_string(),
        }
    }

    #[test]
    fn initial_editor_folders_and_legacy_root_are_supported() {
        let mut roots = WorkspaceRoots::new();
        roots.set_initial(
            Some(vec![folder("file:///C:/project", "project")]),
            None,
        );

        assert_eq!(roots.len(), 1);
        assert!(roots.contains_uri("file:///C:/project"));

        let mut fallback = WorkspaceRoots::new();
        fallback.set_initial(
            None,
            Some(&Url::from_str("file:///C:/legacy").unwrap()),
        );
        assert_eq!(fallback.len(), 1);
    }

    #[test]
    fn additions_removals_overlaps_and_membership_are_deterministic() {
        let mut roots = WorkspaceRoots::new();
        roots.add(WorkspaceRoot::from_folder(&folder(
            "file:///C:/project",
            "project",
        )));
        roots.add(WorkspaceRoot::from_folder(&folder(
            "file:///C:/project/sub",
            "sub",
        )));

        assert_eq!(roots.len(), 2);
        assert!(workspace_uri_is_member(
            "file:///C:/project/sub/Main.enaml",
            roots.roots().cloned().collect::<Vec<_>>().as_slice(),
        ));
        assert!(roots.remove("file:///C:/project/sub"));
        assert_eq!(roots.len(), 1);
    }
}
