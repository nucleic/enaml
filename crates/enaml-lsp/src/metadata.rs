use crate::snapshot::DocumentSnapshot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberMetadata {
    pub name: String,
    pub kind: String,
    pub type_name: Option<String>,
    pub default: Option<String>,
    pub read_only: bool,
    pub documentation: Option<String>,
}

fn split_decl(line: &str, keyword: &str) -> Option<(String, Option<String>, Option<String>)> {
    let line = line.trim();
    let rest = line.strip_prefix(keyword)?.trim_start();
    let name_end = rest
        .find(|ch: char| ch == ':' || ch == '=' || ch.is_whitespace() || ch == '(')
        .unwrap_or(rest.len());
    let name = rest[..name_end].trim().to_string();
    if name.is_empty() {
        return None;
    }

    let tail = rest[name_end..].trim();
    let mut type_name = None;
    let mut default = None;
    if let Some(tail) = tail.strip_prefix(':') {
        let tail = tail.trim();
        if let Some((decl_type, value)) = tail.split_once('=') {
            type_name = Some(decl_type.trim().to_string());
            default = Some(value.trim().to_string());
        } else {
            type_name = Some(tail.to_string());
        }
    } else if let Some(tail) = tail.strip_prefix('=') {
        default = Some(tail.trim().to_string());
    }
    Some((name, type_name, default))
}

pub fn metadata_for_snapshot(snapshot: &DocumentSnapshot) -> Vec<MemberMetadata> {
    let mut result = Vec::new();
    for line in snapshot.text().lines() {
        for (keyword, kind) in [
            ("attr", "attribute"),
            ("event", "event"),
            ("const", "const"),
            ("alias", "alias"),
            ("func", "declarative function"),
        ] {
            if let Some((name, type_name, default)) = split_decl(line, keyword) {
                result.push(MemberMetadata {
                    name,
                    kind: kind.to_string(),
                    type_name,
                    default,
                    read_only: matches!(keyword, "const" | "alias"),
                    documentation: Some(format!("Enaml {kind} declaration")),
                });
            }
        }
    }
    result
}

pub fn static_member_metadata(component: &str, name: &str) -> Option<MemberMetadata> {
    match (component, name) {
        ("Label" | "PushButton" | "CheckBox" | "Field", "text") => Some(MemberMetadata {
            name: name.to_string(),
            kind: "attribute".to_string(),
            type_name: Some("str".to_string()),
            default: Some("\"\"".to_string()),
            read_only: false,
            documentation: Some("Static Enaml text metadata".to_string()),
        }),
        ("PushButton" | "CheckBox", "clicked") => Some(MemberMetadata {
            name: name.to_string(),
            kind: "event".to_string(),
            type_name: None,
            default: None,
            read_only: false,
            documentation: Some("Static Enaml click event metadata".to_string()),
        }),
        ("Container" | "Window" | "Label", "children") => Some(MemberMetadata {
            name: name.to_string(),
            kind: "attribute".to_string(),
            type_name: Some("list".to_string()),
            default: Some("[]".to_string()),
            read_only: true,
            documentation: Some("Static Enaml children metadata".to_string()),
        }),
        _ => None,
    }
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
            r#"enamldef MainWindow(Window):
    attr title: str = "Hello"
    event changed
    const suffix: str = "!"
    alias root: Label
"#,
        );
        let metadata = metadata_for_snapshot(&snapshot);

        let title = metadata.iter().find(|item| item.name == "title").unwrap();
        assert_eq!(title.type_name.as_deref(), Some("str"));
        assert_eq!(title.default.as_deref(), Some("\"Hello\""));
        assert!(!title.read_only);

        let changed = metadata.iter().find(|item| item.name == "changed").unwrap();
        assert_eq!(changed.kind, "event");

        let suffix = metadata.iter().find(|item| item.name == "suffix").unwrap();
        assert!(suffix.read_only);
    }

    #[test]
    fn static_component_metadata_is_available_without_import() {
        let text = static_member_metadata("Label", "text").unwrap();
        assert_eq!(text.type_name.as_deref(), Some("str"));
        assert_eq!(text.default.as_deref(), Some("\"\""));

        let clicked = static_member_metadata("PushButton", "clicked").unwrap();
        assert_eq!(clicked.kind, "event");
    }
}
