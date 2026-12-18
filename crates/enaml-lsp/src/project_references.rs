use std::fs;
use std::path::PathBuf;

use crate::ProjectIndex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceLocation {
    pub path: PathBuf,
    pub start: u32,
    pub end: u32,
}

fn identifier_ranges(text: &str, name: &str) -> Vec<(u32, u32)> {
    let mut result = Vec::new();
    let mut offset = 0usize;
    for (index, ch) in text.char_indices() {
        let _ = ch;
        let is_ident = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        let bytes = text.as_bytes();
        if index == 0
            || !is_ident(bytes[index.saturating_sub(1)])
        {
            if text[index..].starts_with(name) {
                let end = index + name.len();
                if end == text.len()
                    || !is_ident(bytes[end])
                {
                    result.push((index as u32, end as u32));
                    offset = end;
                }
            }
        }
    }
    let _ = offset;
    result
}

pub fn project_references(
    index: &ProjectIndex,
    name: &str,
) -> Vec<ReferenceLocation> {
    let mut result = Vec::new();
    for (path, file) in index.entries() {
        if let Some(text) = fs::read_to_string(path).ok() {
            for (start, end) in identifier_ranges(&text, name) {
                result.push(ReferenceLocation {
                    path: PathBuf::from(path),
                    start,
                    end,
                });
            }
        }
        for export in &file.exports {
            if export.name == name
                && !result.iter().any(|reference| {
                    reference.path == PathBuf::from(path)
                        && reference.start == export.start
                        && reference.end == export.end
                })
            {
                result.push(ReferenceLocation {
                    path: PathBuf::from(path),
                    start: export.start,
                    end: export.end,
                });
            }
        }
    }
    result.sort_by(|left, right| {
        (&left.path, left.start, left.end)
            .cmp(&(&right.path, right.start, right.end))
    });
    result
}

#[cfg(test)]
mod tests {
    use super::project_references;
    use crate::ProjectIndex;
    use std::fs;

    #[test]
    fn multi_file_references_include_definition_import_and_use() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-references-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let model = root.join("model.py");
        let view = root.join("view.enaml");
        fs::write(&model, "class Person:\n    pass\n").unwrap();
        fs::write(
            &view,
            "from model import Person\n\nenamldef View(Window):\n    attr person: Person\n",
        )
        .unwrap();

        let mut index = ProjectIndex::new();
        index.reindex_paths(&[model.clone(), view.clone()]);
        let references = project_references(&index, "Person");

        assert!(references.iter().any(|reference| reference.path == model));
        assert!(references.iter().filter(|reference| reference.path == view).count() >= 2);

        let _ = fs::remove_dir_all(root);
    }
}
