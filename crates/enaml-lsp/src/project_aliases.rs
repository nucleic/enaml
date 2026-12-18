use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::{
    project_imports::{resolve_project_import, ImportResolution},
    project_index::ProjectIndex,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AliasResolution {
    Resolved {
        path: PathBuf,
        start: u32,
        end: u32,
    },
    Missing,
    Circular,
    Ambiguous,
}

fn parse_from_import(line: &str) -> Option<(String, String, Option<String>)> {
    let line = line.trim();
    let rest = line.strip_prefix("from ")?;
    let (module, imports) = rest.split_once(" import ")?;
    let imported = imports
        .split(',')
        .next()?
        .trim();
    if imported == "*" {
        return Some((module.trim().to_string(), "*".to_string(), None));
    }
    let mut parts = imported.split_whitespace();
    let original = parts.next()?.to_string();
    let alias = if parts.next() == Some("as") {
        parts.next().map(str::to_string)
    } else {
        None
    };
    Some((module.trim().to_string(), original, alias))
}

fn exported_symbol(
    index: &ProjectIndex,
    path: &Path,
    name: &str,
) -> Option<(u32, u32)> {
    index.get(path).and_then(|file| {
        file.exports
            .iter()
            .find(|symbol| symbol.name == name)
            .map(|symbol| (symbol.start, symbol.end))
    })
}

fn resolve_alias_seen(
    from_file: &Path,
    alias: &str,
    roots: &[PathBuf],
    index: &ProjectIndex,
    seen: &mut BTreeSet<PathBuf>,
) -> AliasResolution {
    let canonical = from_file
        .canonicalize()
        .unwrap_or_else(|_| from_file.to_path_buf());
    if seen.contains(&canonical) {
        return AliasResolution::Circular;
    }
    seen.insert(canonical.clone());

    let Ok(text) = fs::read_to_string(from_file) else {
        return AliasResolution::Missing;
    };

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((module, original, imported_alias)) =
            parse_from_import(trimmed)
        {
            let exposed = imported_alias.as_deref().unwrap_or(original.as_str());
            if original == "*" {
                let resolution = resolve_project_import(from_file, &module, roots);
                if let ImportResolution::File(target) = resolution {
                    let wildcard = resolve_alias_seen(
                        &target,
                        alias,
                        roots,
                        index,
                        seen,
                    );
                    if !matches!(wildcard, AliasResolution::Missing) {
                        return wildcard;
                    }
                } else if matches!(resolution, ImportResolution::Ambiguous(_)) {
                    return AliasResolution::Ambiguous;
                }
                continue;
            }
            if exposed != alias {
                continue;
            }
            match resolve_project_import(from_file, &module, roots) {
                ImportResolution::File(target) => {
                    if let Some((start, end)) =
                        exported_symbol(index, &target, &original)
                    {
                        return AliasResolution::Resolved {
                            path: target,
                            start,
                            end,
                        };
                    }
                    return resolve_alias_seen(
                        &target,
                        &original,
                        roots,
                        index,
                        seen,
                    );
                }
                ImportResolution::Ambiguous(_) => {
                    return AliasResolution::Ambiguous;
                }
                ImportResolution::Cycle => {
                    return AliasResolution::Circular;
                }
                ImportResolution::Missing | ImportResolution::Namespace(_) => {
                    return AliasResolution::Missing;
                }
            }
        }
    }

    if let Some((start, end)) = exported_symbol(index, from_file, alias) {
        AliasResolution::Resolved {
            path: from_file.to_path_buf(),
            start,
            end,
        }
    } else {
        AliasResolution::Missing
    }
}

pub fn resolve_project_alias(
    from_file: &Path,
    alias: &str,
    roots: &[PathBuf],
    index: &ProjectIndex,
) -> AliasResolution {
    resolve_alias_seen(
        from_file,
        alias,
        roots,
        index,
        &mut BTreeSet::new(),
    )
}

#[cfg(test)]
mod tests {
    use super::{resolve_project_alias, AliasResolution};
    use crate::ProjectIndex;
    use std::fs;

    #[test]
    fn direct_alias_wildcard_and_circular_reexports() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-aliases-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let base = root.join("base.py");
        let direct = root.join("direct.py");
        let wildcard = root.join("wildcard.py");
        let cycle_a = root.join("cycle_a.py");
        let cycle_b = root.join("cycle_b.py");
        fs::write(&base, "class Person:\n    pass\n").unwrap();
        fs::write(&direct, "from base import Person as Human\n").unwrap();
        fs::write(&wildcard, "from base import *\n").unwrap();
        fs::write(&cycle_a, "from cycle_b import X\n").unwrap();
        fs::write(&cycle_b, "from cycle_a import X\n").unwrap();

        let mut index = ProjectIndex::new();
        index.reindex_paths(&[
            base.clone(),
            direct.clone(),
            wildcard.clone(),
            cycle_a.clone(),
            cycle_b.clone(),
        ]);

        assert!(matches!(
            resolve_project_alias(&direct, "Human", &[root.clone()], &index),
            AliasResolution::Resolved { .. }
        ));
        assert!(matches!(
            resolve_project_alias(&wildcard, "Person", &[root.clone()], &index),
            AliasResolution::Resolved { .. }
        ));
        assert!(matches!(
            resolve_project_alias(&cycle_a, "X", &[root.clone()], &index),
            AliasResolution::Circular
        ));

        let _ = fs::remove_dir_all(root);
    }
}
