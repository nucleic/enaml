use std::path::PathBuf;
use std::str::FromStr;

use lsp_types::{
    DocumentLink, Position as LspPosition, Range as LspRange, Uri,
};

use crate::{snapshot::DocumentSnapshot, workspace_folder_path};

fn line_range(line: u32, start: u32, end: u32) -> LspRange {
    LspRange {
        start: LspPosition::new(line, start),
        end: LspPosition::new(line, end),
    }
}

fn file_uri(path: &std::path::Path) -> Option<Uri> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut raw = absolute.to_string_lossy().replace('\\', "/");
    raw = raw.replace(' ', "%20");
    let uri = if raw.starts_with('/') {
        format!("file://{raw}")
    } else {
        format!("file:///{raw}")
    };
    Uri::from_str(&uri).ok()
}

pub fn document_links(snapshot: &DocumentSnapshot) -> Vec<DocumentLink> {
    let text = snapshot.text();
    let source_dir = workspace_folder_path(snapshot.uri())
        .and_then(|path| path.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    let mut links = Vec::new();

    for (line_index, line) in text.split_inclusive('\n').enumerate() {
        let line = line.trim_end_matches(['\r', '\n']);
        let line_number = line_index as u32;

        if let Some(http) = line.find("http://").or_else(|| line.find("https://")) {
            let tail = &line[http..];
            let end = tail
                .find(|ch: char| {
                    ch.is_whitespace()
                        || matches!(ch, '"' | '\'' | ')' | ',' | ';')
                })
                .unwrap_or(tail.len());
            let url = &tail[..end];
            if let Ok(uri) = Uri::from_str(url) {
                links.push(DocumentLink {
                    range: line_range(
                        line_number,
                        http as u32,
                        (http + url.len()) as u32,
                    ),
                    target: Some(uri),
                    tooltip: Some("Open documentation".to_string()),
                    data: None,
                });
            }
        }

        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if let Some(rest) = trimmed.strip_prefix("from ") {
            if let Some((module, _)) = rest.split_once(" import ") {
                let module = module.trim();
                let start_in_line = line.find(module).unwrap_or(indent);
                let relative = module.replace('.', "/");
                let candidate_py = source_dir.join(format!("{relative}.py"));
                let candidate_enaml = source_dir.join(format!("{relative}.enaml"));
                let target = if candidate_py.is_file() {
                    file_uri(&candidate_py)
                } else if candidate_enaml.is_file() {
                    file_uri(&candidate_enaml)
                } else {
                    None
                };
                if let Some(target) = target {
                    links.push(DocumentLink {
                        range: line_range(
                            line_number,
                            start_in_line as u32,
                            (start_in_line + module.len()) as u32,
                        ),
                        target: Some(target),
                        tooltip: Some("Open imported module".to_string()),
                        data: None,
                    });
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("import ") {
            let module = rest.split(',').next().unwrap_or("").trim();
            let relative = module.replace('.', "/");
            let start_in_line = line.find(module).unwrap_or(indent);
            let candidate_py = source_dir.join(format!("{relative}.py"));
            let candidate_enaml = source_dir.join(format!("{relative}.enaml"));
            let target = if candidate_py.is_file() {
                file_uri(&candidate_py)
            } else if candidate_enaml.is_file() {
                file_uri(&candidate_enaml)
            } else {
                None
            };
            if let Some(target) = target {
                links.push(DocumentLink {
                    range: line_range(
                        line_number,
                        start_in_line as u32,
                        (start_in_line + module.len()) as u32,
                    ),
                    target: Some(target),
                    tooltip: Some("Open imported module".to_string()),
                    data: None,
                });
            }
        }

        for quote in ['"', '\''] {
            let mut search = 0usize;
            while let Some(relative) = line[search..].find(quote) {
                let start = search + relative + 1;
                if let Some(end_relative) = line[start..].find(quote) {
                    let end = start + end_relative;
                    let value = &line[start..end];
                    if value.contains('/')
                        || value.ends_with(".png")
                        || value.ends_with(".svg")
                        || value.ends_with(".css")
                        || value.ends_with(".enaml")
                        || value.ends_with(".py")
                    {
                        let candidate = source_dir.join(value);
                        if candidate.is_file()
                            && let Some(target) = file_uri(&candidate)
                        {
                            links.push(DocumentLink {
                                range: line_range(
                                    line_number,
                                    start as u32,
                                    end as u32,
                                ),
                                target: Some(target),
                                tooltip: Some("Open local resource".to_string()),
                                data: None,
                            });
                        }
                    }
                    search = end + 1;
                } else {
                    break;
                }
            }
        }
    }

    links
}

#[cfg(test)]
mod tests {
    use super::document_links;
    use crate::snapshot::DocumentSnapshot;

    #[test]
    fn links_http_and_missing_local_resource_without_false_links() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef Main(Window):
    attr docs = "https://example.com/docs"
    attr missing = "./missing.png"
"#,
        );
        let links = document_links(&snapshot);

        assert_eq!(links.len(), 1);
        assert_eq!(
            links[0].target.as_ref().unwrap().as_str(),
            "https://example.com/docs"
        );
    }

    #[test]
    fn local_resource_link_is_added_when_target_exists() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-links-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("icon.svg"), "<svg/>").unwrap();
        let snapshot = DocumentSnapshot::new(
            &format!(
                "file:///{}",
                root.join("Main.enaml").to_string_lossy().replace('\\', "/")
            ),
            2,
            r#"enamldef Main(Window):
    attr icon = "icon.svg"
"#,
        );
        let links = document_links(&snapshot);
        assert_eq!(links.len(), 1);

        let _ = std::fs::remove_dir_all(root);
    }
}
