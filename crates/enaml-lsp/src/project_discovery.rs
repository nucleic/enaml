use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryOptions {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            include: vec!["**/*.enaml".to_string(), "**/*.py".to_string()],
            exclude: vec![
                "**/.git/**".to_string(),
                "**/.venv/**".to_string(),
                "**/target/**".to_string(),
            ],
        }
    }
}

fn glob_match(pattern: &str, path: &str) -> bool {
    let pattern = pattern.replace('\\', "/");
    let path = path.replace('\\', "/");
    let pattern = pattern.trim_start_matches("./");
    let path = path.trim_start_matches("./");
    let pattern_parts = pattern
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let path_parts = path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();

    fn component_match(pattern: &str, path: &str) -> bool {
        let pattern = pattern.as_bytes();
        let path = path.as_bytes();
        let mut dp = vec![vec![false; path.len() + 1]; pattern.len() + 1];
        dp[0][0] = true;
        for i in 0..pattern.len() {
            for j in 0..=path.len() {
                if !dp[i][j] {
                    continue;
                }
                if pattern[i] == b'*' {
                    dp[i + 1][j] = true;
                    if j < path.len() {
                        dp[i][j + 1] = true;
                    }
                } else if pattern[i] == b'?' {
                    if j < path.len() {
                        dp[i + 1][j + 1] = true;
                    }
                } else if j < path.len() && pattern[i] == path[j] {
                    dp[i + 1][j + 1] = true;
                }
            }
        }
        dp[pattern.len()][path.len()]
    }

    fn parts_match(
        pattern: &[&str],
        path: &[&str],
        dp: &mut [Vec<Option<bool>>],
        i: usize,
        j: usize,
    ) -> bool {
        if let Some(cached) = dp[i][j] {
            return cached;
        }
        let result = if i == pattern.len() {
            j == path.len()
        } else if pattern[i] == "**" {
            parts_match(pattern, path, dp, i + 1, j)
                || (j < path.len() && parts_match(pattern, path, dp, i, j + 1))
        } else {
            j < path.len()
                && component_match(pattern[i], path[j])
                && parts_match(pattern, path, dp, i + 1, j + 1)
        };
        dp[i][j] = Some(result);
        result
    }

    let mut dp = vec![vec![None; path_parts.len() + 1]; pattern_parts.len() + 1];
    parts_match(&pattern_parts, &path_parts, &mut dp, 0, 0)
}

fn excluded(path: &Path, root: &Path, patterns: &[String]) -> bool {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let relative = relative.to_string_lossy().replace('\\', "/");
    let absolute = path.to_string_lossy().replace('\\', "/");
    patterns
        .iter()
        .any(|pattern| glob_match(pattern, &relative) || glob_match(pattern, &absolute))
}

fn included(path: &Path, root: &Path, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("enaml" | "py")
        );
    }
    let relative = path.strip_prefix(root).unwrap_or(path);
    let relative = relative.to_string_lossy().replace('\\', "/");
    let absolute = path.to_string_lossy().replace('\\', "/");
    patterns
        .iter()
        .any(|pattern| glob_match(pattern, &relative) || glob_match(pattern, &absolute))
}

fn visit(
    directory: &Path,
    root: &Path,
    options: &DiscoveryOptions,
    files: &mut Vec<PathBuf>,
    symlinks: &mut Vec<PathBuf>,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut entries = entries.filter_map(|entry| entry.ok()).collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            symlinks.push(path);
            continue;
        }
        if metadata.is_dir() {
            if !excluded(&path, root, &options.exclude) {
                visit(&path, root, options, files, symlinks);
            }
        } else if metadata.is_file()
            && !excluded(&path, root, &options.exclude)
            && included(&path, root, &options.include)
        {
            files.push(path);
        }
    }
}

pub fn discover_project_files(
    roots: &[PathBuf],
    options: &DiscoveryOptions,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut roots = roots.to_vec();
    roots.sort();
    roots.dedup();

    let mut files = Vec::new();
    let mut symlinks = Vec::new();
    for root in roots {
        if root.is_dir() {
            visit(&root, &root, options, &mut files, &mut symlinks);
        } else if root.is_file()
            && included(
                &root,
                root.parent().unwrap_or(Path::new("")),
                &options.include,
            )
            && !excluded(
                &root,
                root.parent().unwrap_or(Path::new("")),
                &options.exclude,
            )
        {
            files.push(root);
        }
    }
    files.sort();
    files.dedup();
    symlinks.sort();
    symlinks.dedup();
    (files, symlinks)
}

#[cfg(test)]
mod tests {
    use super::{DiscoveryOptions, discover_project_files};
    use std::fs;

    #[test]
    fn discovery_is_exact_deterministic_and_skips_symlinks() {
        let root = std::env::temp_dir().join(format!("enaml-lsp-discovery-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("src/Main.enaml"), "enamldef Main(Window):\n").unwrap();
        fs::write(root.join("src/model.py"), "class Model:\n    pass\n").unwrap();
        fs::write(root.join("src/ignore.txt"), "ignore").unwrap();
        fs::write(root.join("target/generated.py"), "x = 1\n").unwrap();

        let (files, symlinks) =
            discover_project_files(std::slice::from_ref(&root), &DiscoveryOptions::default());
        assert_eq!(files.len(), 2);
        assert!(files.iter().any(|path| path.ends_with("src/Main.enaml")));
        assert!(files.iter().any(|path| path.ends_with("src/model.py")));
        assert!(!files.iter().any(|path| path.ends_with("generated.py")));
        assert!(symlinks.is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn overlapping_roots_deduplicate_results() {
        let root = std::env::temp_dir().join(format!("enaml-lsp-overlap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/Main.enaml"), "enamldef Main(Window):\n").unwrap();

        let (files, _) = discover_project_files(
            &[root.clone(), root.join("sub")],
            &DiscoveryOptions::default(),
        );
        assert_eq!(files.len(), 1);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn include_and_exclude_patterns_are_honoured() {
        let root = std::env::temp_dir().join(format!("enaml-lsp-patterns-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(root.join("pkg/keep.enaml"), "").unwrap();
        fs::write(root.join("pkg/drop.enaml"), "").unwrap();

        let (files, _) = discover_project_files(
            std::slice::from_ref(&root),
            &DiscoveryOptions {
                include: vec!["**/*.enaml".to_string()],
                exclude: vec!["**/drop.enaml".to_string()],
            },
        );
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with("keep.enaml"));

        let _ = fs::remove_dir_all(root);
    }
}
