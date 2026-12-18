use std::path::{Path, PathBuf};

use enaml_syntax::SyntaxKind;
use tower_lsp::lsp_types::{DocumentLink, Range as LspRange, Url};

use crate::project_index::ProjectIndex;
use crate::snapshot::DocumentSnapshot;

fn lsp_range(snapshot: &DocumentSnapshot, start: u32, end: u32) -> Option<LspRange> {
    let index = snapshot.line_index();
    let start = index.offset_to_position(start as usize).ok()?;
    let end = index.offset_to_position(end as usize).ok()?;
    Some(LspRange::new(
        tower_lsp::lsp_types::Position::new(start.line, start.character),
        tower_lsp::lsp_types::Position::new(end.line, end.character),
    ))
}

fn string_value(token: &str) -> String {
    let value = token.trim();
    value
        .strip_prefix("r#\"")
        .and_then(|value| value.strip_suffix('"'))
        .or_else(|| {
            value
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
        })
        .or_else(|| {
            value
                .strip_prefix('\'')
                .and_then(|value| value.strip_suffix('\''))
        })
        .unwrap_or(value)
        .to_string()
}

fn token_links(
    snapshot: &DocumentSnapshot,
    target_exists: impl Fn(&Path) -> bool,
) -> Vec<DocumentLink> {
    let source_path = Url::parse(snapshot.uri())
        .ok()
        .and_then(|uri| uri.to_file_path().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let source_dir = source_path.parent().unwrap_or(Path::new("."));
    snapshot
        .analysis()
        .tokens()
        .iter()
        .filter(|token| {
            matches!(
                token.kind,
                SyntaxKind::String | SyntaxKind::PlainString | SyntaxKind::FString
            )
        })
        .filter_map(|token| {
            let value = string_value(&token.text);
            if let Ok(url) = Url::parse(&value) {
                if matches!(url.scheme(), "http" | "https" | "file") {
                    return Some(DocumentLink {
                        range: lsp_range(
                            snapshot,
                            u32::from(token.range.start()) + 1,
                            u32::from(token.range.end()).saturating_sub(1),
                        )?,
                        target: Some(url),
                        tooltip: Some("Open resource".to_string()),
                        data: None,
                    });
                }
            }
            if !value.contains('/') && !value.contains('\\') && !value.contains('.') {
                return None;
            }
            let target = source_dir.join(&value);
            if !target_exists(&target) {
                return None;
            }
            Some(DocumentLink {
                range: lsp_range(
                    snapshot,
                    u32::from(token.range.start()) + 1,
                    u32::from(token.range.end()).saturating_sub(1),
                )?,
                target: Url::from_file_path(&target).ok(),
                tooltip: Some("Open local resource".to_string()),
                data: None,
            })
        })
        .collect()
}

pub fn document_links(snapshot: &DocumentSnapshot) -> Vec<DocumentLink> {
    token_links(snapshot, |_| false)
}

pub fn document_links_for_project(
    snapshot: &DocumentSnapshot,
    project: &ProjectIndex,
) -> Vec<DocumentLink> {
    let source_path = Url::parse(snapshot.uri())
        .ok()
        .and_then(|uri| uri.to_file_path().ok());
    let mut links = token_links(snapshot, |path| project.get(path).is_some());
    let Some(source_path) = source_path else {
        return links;
    };
    let Some(file) = project.get(&source_path) else {
        return links;
    };
    for import in &file.imports {
        let module = import.module.trim_start_matches('.');
        let mut candidates = vec![
            source_path
                .parent()
                .unwrap_or(Path::new("."))
                .join(module.replace('.', std::path::MAIN_SEPARATOR_STR))
                .with_extension("py"),
            source_path
                .parent()
                .unwrap_or(Path::new("."))
                .join(module.replace('.', std::path::MAIN_SEPARATOR_STR))
                .with_extension("enaml"),
        ];
        candidates.retain(|candidate| project.get(candidate).is_some());
        let Some(target) = candidates.first() else {
            continue;
        };
        if let (Some(range), Some(target)) = (
            lsp_range(snapshot, import.range_start, import.range_end),
            Url::from_file_path(target).ok(),
        ) {
            links.push(DocumentLink {
                range,
                target: Some(target),
                tooltip: Some("Open imported module".to_string()),
                data: None,
            });
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::document_links;
    use crate::snapshot::DocumentSnapshot;

    #[test]
    fn links_http_and_omits_missing_local_resource() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            "enamldef Main(Window):\n    attr docs = \"https://example.com/docs\"\n    attr missing = \"./missing.png\"\n",
        );
        let links = document_links(&snapshot);
        assert_eq!(links.len(), 1);
        assert_eq!(
            links[0].target.as_ref().unwrap().as_str(),
            "https://example.com/docs"
        );
    }
}
