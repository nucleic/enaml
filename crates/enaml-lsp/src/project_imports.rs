#[cfg(test)]
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::ProjectIndex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportResolution {
    File(PathBuf),
    Namespace(PathBuf),
    Missing,
    Cycle,
    Ambiguous(Vec<PathBuf>),
}

#[cfg(test)]
fn candidates_for_module(module: &str, base: &Path, roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let dotted = module.replace('.', "/");
    let base_candidate = base.join(&dotted);
    candidates.push(base_candidate.with_extension("py"));
    candidates.push(base_candidate.with_extension("enaml"));
    candidates.push(base_candidate.join("__init__.py"));
    candidates.push(base_candidate.join("__init__.enaml"));

    for root in roots {
        let candidate = root.join(&dotted);
        candidates.push(candidate.with_extension("py"));
        candidates.push(candidate.with_extension("enaml"));
        candidates.push(candidate.join("__init__.py"));
        candidates.push(candidate.join("__init__.enaml"));
    }

    candidates
        .into_iter()
        .filter(|path| path.is_file())
        .collect()
}

#[cfg(test)]
fn namespace_for_module(module: &str, base: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let dotted = module.replace('.', "/");
    let mut dirs = vec![base.join(&dotted)];
    for root in roots {
        dirs.push(root.join(&dotted));
    }
    dirs.into_iter().find(|dir| dir.is_dir())
}

fn normalize_relative(module: &str, from_file: &Path) -> Option<(String, PathBuf)> {
    let mut dots = 0usize;
    for ch in module.chars() {
        if ch == '.' {
            dots += 1;
        } else {
            break;
        }
    }
    if dots == 0 {
        return None;
    }
    let tail = &module[dots..];
    let from_dir = from_file.parent()?;
    let mut base = from_dir.to_path_buf();
    for _ in 1..dots {
        base = base.parent()?.to_path_buf();
    }
    Some((tail.replace('.', "/"), base))
}

#[cfg(test)]
pub fn resolve_project_import(
    from_file: &Path,
    module: &str,
    roots: &[PathBuf],
) -> ImportResolution {
    resolve_project_import_seen(from_file, module, roots, &mut BTreeSet::new())
}

pub fn resolve_project_import_indexed(
    from_file: &Path,
    module: &str,
    roots: &[PathBuf],
    index: &ProjectIndex,
) -> ImportResolution {
    let (base, module) = if module.starts_with('.') {
        match normalize_relative(module, from_file) {
            Some((tail, base)) => (base, tail),
            None => {
                return ImportResolution::Missing;
            }
        }
    } else {
        (
            from_file.parent().unwrap_or(Path::new(".")).to_path_buf(),
            module.replace('.', "/"),
        )
    };
    let stem = base.join(&module);
    let mut candidates = vec![
        stem.with_extension("py"),
        stem.with_extension("enaml"),
        stem.join("__init__.py"),
        stem.join("__init__.enaml"),
    ];
    for root in roots {
        let stem = root.join(&module);
        candidates.extend([
            stem.with_extension("py"),
            stem.with_extension("enaml"),
            stem.join("__init__.py"),
            stem.join("__init__.enaml"),
        ]);
    }
    candidates.sort();
    candidates.dedup();
    let candidates = candidates
        .into_iter()
        .filter(|path| index.get(path).is_some())
        .collect::<Vec<_>>();
    match candidates.as_slice() {
        [] => ImportResolution::Missing,
        [path] => ImportResolution::File(path.clone()),
        many => ImportResolution::Ambiguous(many.to_vec()),
    }
}

#[cfg(test)]
fn resolve_project_import_seen(
    from_file: &Path,
    module: &str,
    roots: &[PathBuf],
    seen: &mut BTreeSet<PathBuf>,
) -> ImportResolution {
    let (base, module) = if module.starts_with('.') {
        match normalize_relative(module, from_file) {
            Some((tail, base)) => (base, tail),
            None => (
                from_file.parent().unwrap_or(Path::new(".")).to_path_buf(),
                String::new(),
            ),
        }
    } else {
        (
            from_file.parent().unwrap_or(Path::new(".")).to_path_buf(),
            module.to_string(),
        )
    };

    let candidates = candidates_for_module(&module, &base, roots);
    let mut unique = candidates;
    unique.sort();
    unique.dedup();

    if unique.len() == 1 {
        let target = unique[0].clone();
        if seen.contains(&target) {
            ImportResolution::Cycle
        } else {
            seen.insert(target.clone());
            ImportResolution::File(target)
        }
    } else if unique.len() > 1 {
        ImportResolution::Ambiguous(unique)
    } else if let Some(namespace) = namespace_for_module(&module, &base, roots) {
        ImportResolution::Namespace(namespace)
    } else {
        ImportResolution::Missing
    }
}

#[cfg(test)]
mod tests {
    use super::{ImportResolution, resolve_project_import};
    use std::fs;

    #[test]
    fn resolves_same_directory_package_namespace_missing_and_ambiguous() {
        let root = std::env::temp_dir().join(format!("enaml-lsp-imports-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(root.join("pkg/a.py"), "").unwrap();
        fs::write(root.join("pkg/b.enaml"), "").unwrap();
        fs::write(root.join("pkg/ambiguous.py"), "").unwrap();
        fs::write(root.join("pkg/ambiguous.enaml"), "").unwrap();
        fs::create_dir_all(root.join("pkg/ns")).unwrap();

        let same = root.join("pkg/caller.py");
        fs::write(&same, "").unwrap();
        assert!(matches!(
            resolve_project_import(&same, "a", std::slice::from_ref(&root)),
            ImportResolution::File(path) if path.ends_with("a.py")
        ));
        assert!(matches!(
            resolve_project_import(&same, "pkg.b", std::slice::from_ref(&root)),
            ImportResolution::File(path) if path.ends_with("pkg/b.enaml")
        ));
        assert!(matches!(
            resolve_project_import(&same, "pkg.ns", std::slice::from_ref(&root)),
            ImportResolution::Namespace(_)
        ));
        assert!(matches!(
            resolve_project_import(&same, "missing", std::slice::from_ref(&root)),
            ImportResolution::Missing
        ));
        assert!(matches!(
            resolve_project_import(&same, "pkg.ambiguous", std::slice::from_ref(&root)),
            ImportResolution::Ambiguous(_)
        ));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn resolves_relative_imports_and_cycle() {
        let root =
            std::env::temp_dir().join(format!("enaml-lsp-relative-imports-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("pkg/sub")).unwrap();
        fs::write(root.join("pkg/sub/helper.py"), "").unwrap();
        fs::write(root.join("pkg/sub/caller.py"), "").unwrap();

        let caller = root.join("pkg/sub/caller.py");
        assert!(matches!(
            resolve_project_import(&caller, ".helper", std::slice::from_ref(&root)),
            ImportResolution::File(path) if path.ends_with("helper.py")
        ));

        let mut seen = std::collections::BTreeSet::new();
        seen.insert(caller.clone());
        let resolution = super::resolve_project_import_seen(
            &caller,
            ".caller",
            std::slice::from_ref(&root),
            &mut seen,
        );
        assert_eq!(resolution, ImportResolution::Cycle);

        let _ = fs::remove_dir_all(root);
    }
}
