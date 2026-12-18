use std::sync::Arc;

use enaml_syntax::SyntaxKind;
use rowan::TextRange;

use crate::database::syntax_index;
use crate::snapshot::DocumentSnapshot;
use crate::syntax::OwnedSyntaxKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberMetadata {
    pub name: String,
    pub kind: String,
    pub type_name: Option<String>,
    pub default: Option<String>,
    pub read_only: bool,
    pub documentation: Option<String>,
    pub declaration: TextRange,
    pub owner: Option<TextRange>,
    pub parameters: Vec<String>,
}

#[salsa::tracked(returns(clone), no_eq)]
fn tracked_metadata(
    db: &dyn salsa::Database,
    text: Arc<String>,
    target_version: (u8, u8),
) -> Arc<Vec<MemberMetadata>> {
    let analysis = syntax_index(db, Arc::clone(&text), target_version);
    let table = analysis.symbol_table();
    let mut result = Vec::new();
    for record in table.syntax_records.iter() {
        let kind = match record.kind {
            OwnedSyntaxKind::Storage => {
                let token = table.tokens.iter().find(|token| {
                    token.range.start() >= record.range.start()
                        && token.range.end() <= record.range.end()
                        && matches!(token.text.as_str(), "attr" | "event" | "const" | "alias")
                });
                match token.map(|token| token.text.as_str()) {
                    Some("event") => Some(("event", false)),
                    Some("const") | Some("alias") => Some(("const", true)),
                    Some("attr") => Some(("attribute", false)),
                    _ => None,
                }
            }
            OwnedSyntaxKind::Function | OwnedSyntaxKind::Template => Some(("callable", false)),
            OwnedSyntaxKind::EnamlDef => Some(("Enaml component", false)),
            OwnedSyntaxKind::Class => Some(("Python class", false)),
            _ => None,
        };
        let Some((kind, read_only)) = kind else {
            continue;
        };
        let Some(name) = record.name.clone() else {
            continue;
        };
        let Some(name_range) = record.name_range else {
            continue;
        };
        let mut type_name = None;
        let mut default = None;
        let mut after_name = false;
        let mut after_colon = false;
        let mut after_equal = false;
        let mut type_tokens = Vec::new();
        let mut default_tokens = Vec::new();
        for token in table.tokens.iter().filter(|token| {
            token.range.start() >= record.range.start() && token.range.end() <= record.range.end()
        }) {
            if token.range.start() >= name_range.end() {
                after_name = true;
            }
            if !after_name {
                continue;
            }
            match token.kind {
                SyntaxKind::Colon => after_colon = true,
                SyntaxKind::Equal => {
                    after_equal = true;
                    after_colon = false;
                }
                SyntaxKind::Newline | SyntaxKind::Nl => break,
                _ if after_equal => default_tokens.push(token.text.as_str()),
                _ if after_colon => type_tokens.push(token.text.as_str()),
                _ => {}
            }
        }
        let joined_type = type_tokens.concat().trim().to_string();
        let joined_default = default_tokens.concat().trim().to_string();
        if !joined_type.is_empty() {
            type_name = Some(joined_type);
        }
        if !joined_default.is_empty() {
            default = Some(joined_default);
        }
        let documentation = table
            .tokens
            .iter()
            .filter(|token| {
                token.range.start() >= record.range.start()
                    && token.range.end() <= record.range.end()
            })
            .skip_while(|token| !matches!(token.kind, SyntaxKind::Indent | SyntaxKind::Colon))
            .find(|token| {
                matches!(
                    token.kind,
                    SyntaxKind::String | SyntaxKind::PlainString | SyntaxKind::FString
                )
            })
            .map(|token| clean_docstring(&token.text))
            .or_else(|| Some(format!("Enaml {kind} declaration")));
        let mut parameters = Vec::new();
        if matches!(
            record.kind,
            OwnedSyntaxKind::Function | OwnedSyntaxKind::Template
        ) {
            let tokens = table
                .tokens
                .iter()
                .filter(|token| {
                    token.range.start() >= name_range.end()
                        && token.range.end() <= record.range.end()
                })
                .collect::<Vec<_>>();
            if let Some(open) = tokens.iter().position(|token| token.text == "(") {
                let mut current = String::new();
                let mut nesting = 0usize;
                for token in tokens.into_iter().skip(open + 1) {
                    match token.text.as_str() {
                        "(" | "[" | "{" => {
                            nesting += 1;
                            current.push_str(&token.text);
                        }
                        ")" if nesting == 0 => {
                            if !current.trim().is_empty() {
                                parameters.push(current.trim().to_string());
                            }
                            break;
                        }
                        ")" | "]" | "}" => {
                            nesting = nesting.saturating_sub(1);
                            current.push_str(&token.text);
                        }
                        "," if nesting == 0 => {
                            if !current.trim().is_empty() {
                                parameters.push(current.trim().to_string());
                            }
                            current.clear();
                        }
                        value => current.push_str(value),
                    }
                }
            }
        }
        result.push(MemberMetadata {
            name,
            kind: kind.to_string(),
            type_name,
            default,
            read_only,
            documentation,
            declaration: name_range,
            owner: record.parent_range,
            parameters,
        });
    }

    fn clean_docstring(text: &str) -> String {
        let text = text.trim();
        let text = text
            .strip_prefix("r\"\"\"")
            .or_else(|| text.strip_prefix("\"\"\""))
            .or_else(|| text.strip_prefix("r'''"))
            .or_else(|| text.strip_prefix("'''"))
            .unwrap_or(text);
        let text = text
            .strip_suffix("\"\"\"")
            .or_else(|| text.strip_suffix("'''"))
            .unwrap_or(text);
        let lines = text.lines().collect::<Vec<_>>();
        let margin = lines
            .iter()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.chars().take_while(|ch| ch.is_whitespace()).count())
            .min()
            .unwrap_or(0);
        lines
            .iter()
            .map(|line| line.chars().skip(margin).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    }
    result.sort_by_key(|metadata| metadata.declaration.start());
    Arc::new(result)
}

pub fn metadata_for_snapshot(snapshot: &DocumentSnapshot) -> Vec<MemberMetadata> {
    snapshot
        .with_database(|db, text, target| tracked_metadata(db, text, target))
        .as_ref()
        .clone()
}

pub fn static_member_metadata(component: &str, name: &str) -> Option<MemberMetadata> {
    let (kind, type_name, default, read_only, documentation) = match (component, name) {
        ("Label" | "PushButton" | "CheckBox" | "Field", "text") => (
            "attribute",
            Some("str".to_string()),
            Some("\"\"".to_string()),
            false,
            "Static Enaml text metadata",
        ),
        ("PushButton" | "CheckBox", "clicked") => (
            "event",
            None,
            None,
            false,
            "Static Enaml click event metadata",
        ),
        ("Container" | "Window" | "Label", "children") => (
            "attribute",
            Some("list".to_string()),
            Some("[]".to_string()),
            true,
            "Static Enaml children metadata",
        ),
        _ => return None,
    };
    Some(MemberMetadata {
        name: name.to_string(),
        kind: kind.to_string(),
        type_name,
        default,
        read_only,
        documentation: Some(documentation.to_string()),
        declaration: TextRange::default(),
        owner: None,
        parameters: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::{metadata_for_snapshot, static_member_metadata};
    use crate::snapshot::DocumentSnapshot;

    #[test]
    fn declarations_expose_type_default_readonly_and_event_metadata() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            "enamldef MainWindow(Window):\n    attr title: str = \"Hello\"\n    event changed\n    const suffix: str = \"!\"\n    alias root: Label\n",
        );
        let metadata = metadata_for_snapshot(&snapshot);
        let title = metadata.iter().find(|item| item.name == "title").unwrap();
        assert_eq!(title.type_name.as_deref(), Some("str"));
        assert_eq!(title.default.as_deref(), Some("\"Hello\""));
        assert!(!title.read_only);
        assert!(
            metadata
                .iter()
                .any(|item| item.name == "changed" && item.kind == "event")
        );
        assert!(
            metadata
                .iter()
                .any(|item| item.name == "suffix" && item.read_only)
        );
    }

    #[test]
    fn static_component_metadata_is_available_without_import() {
        assert_eq!(
            static_member_metadata("Label", "text")
                .unwrap()
                .type_name
                .as_deref(),
            Some("str")
        );
    }
}
