use lsp_types::{
    Documentation, ParameterInformation, ParameterLabel,
    Position as LspPosition, SignatureHelp, SignatureInformation,
};

use crate::{LineIndex, snapshot::DocumentSnapshot};

fn call_name_and_segment(text: &str, offset: usize) -> Option<(String, String)> {
    let bytes = text.as_bytes();
    let end = offset.min(bytes.len());
    let mut depth = 0usize;
    let mut open = None;
    let mut index = end;
    while index > 0 {
        index -= 1;
        match bytes[index] {
            b')' => depth += 1,
            b'(' => {
                if depth == 0 {
                    open = Some(index);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let open = open?;
    let mut name_end = open;
    while name_end > 0 {
        let ch = text.as_bytes()[name_end - 1];
        if ch.is_ascii_alphanumeric() || ch == b'_' {
            name_end -= 1;
        } else {
            break;
        }
    }
    let name = text[name_end..open].trim().to_string();
    if name.is_empty() {
        return None;
    }
    let segment = text[open + 1..end].to_string();
    Some((name, segment))
}

fn split_parameters(params: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (index, ch) in params.char_indices() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                let parameter = params[start..index].trim();
                if !parameter.is_empty() {
                    result.push(parameter.to_string());
                }
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    let parameter = params[start..].trim();
    if !parameter.is_empty() {
        result.push(parameter.to_string());
    }
    result
}

fn declaration_parameters(text: &str, name: &str) -> Option<Vec<String>> {
    for line in text.lines() {
        let line = line.trim();
        let rest = if let Some(rest) = line.strip_prefix("async def ") {
            Some(rest)
        } else if let Some(rest) = line.strip_prefix("def ") {
            Some(rest)
        } else if let Some(rest) = line.strip_prefix("func ") {
            Some(rest)
        } else if let Some(rest) = line.strip_prefix("async func ") {
            Some(rest)
        } else if let Some(rest) = line.strip_prefix("template ") {
            Some(rest)
        } else {
            None
        };
        let Some(rest) = rest else {
            continue;
        };
        let open = rest.find('(')?;
        let declared = rest[..open].trim();
        if declared == name {
            let close = rest[open + 1..].find(')').unwrap_or(rest.len());
            let params = &rest[open + 1..open + 1 + close];
            return Some(split_parameters(params));
        }
    }
    None
}

fn active_parameter(segment: &str) -> u32 {
    let mut depth = 0i32;
    let mut commas = 0u32;
    for ch in segment.chars() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => commas += 1,
            _ => {}
        }
    }
    commas
}

pub fn signature_help_for_position(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
) -> Option<SignatureHelp> {
    let index = LineIndex::new(snapshot.text());
    let offset = index
        .position_to_offset(crate::Position {
            line: position.line,
            character: position.character,
        })
        .ok()? as usize;
    let (name, segment) = call_name_and_segment(snapshot.text(), offset)?;
    let parameters = declaration_parameters(snapshot.text(), &name)?;
    let label = format!(
        "{}({})",
        name,
        parameters.join(", ")
    );
    let parameter_info = parameters
        .iter()
        .map(|parameter| ParameterInformation {
            label: ParameterLabel::Simple(parameter.clone()),
            documentation: None,
        })
        .collect::<Vec<_>>();
    let active = active_parameter(&segment).min(parameters.len().saturating_sub(1) as u32);
    Some(SignatureHelp {
        signatures: vec![SignatureInformation {
            label,
            documentation: Some(Documentation::String(
                "Python or declarative function signature".to_string(),
            )),
            parameters: Some(parameter_info),
            active_parameter: Some(active),
        }],
        active_signature: Some(0),
        active_parameter: Some(active),
    })
}

#[cfg(test)]
mod tests {
    use super::signature_help_for_position;
    use crate::snapshot::DocumentSnapshot;
    use lsp_types::Position;

    #[test]
    fn python_call_signature_tracks_active_positional_parameters() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.py",
            1,
            "def update(first, second=2, *args, **kwargs):\n    pass\n\nupdate(1, ",
        );
        let help = signature_help_for_position(
            &snapshot,
            Position::new(3, 9),
        )
        .unwrap();

        assert_eq!(help.signatures.len(), 1);
        assert_eq!(help.signatures[0].label, "update(first, second=2, *args, **kwargs)");
        assert_eq!(help.active_parameter, Some(1));
        assert_eq!(help.signatures[0].parameters.as_ref().unwrap().len(), 4);
    }

    #[test]
    fn declarative_function_signature_is_available_inside_calls() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            "enamldef Main(Window):\n    func update(self, value: int):\n        pass\n    update(, ",
        );
        let help = signature_help_for_position(
            &snapshot,
            Position::new(3, 11),
        )
        .unwrap();

        assert_eq!(help.signatures[0].label, "update(self, value: int)");
        assert_eq!(help.active_parameter, Some(0));
    }

    #[test]
    fn incomplete_call_without_declaration_returns_none() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.py",
            3,
            "unknown(",
        );
        assert!(signature_help_for_position(
            &snapshot,
            Position::new(0, 8),
        )
        .is_none());
    }

    #[test]
    fn template_signature_tracks_default_variadic_and_incomplete_arguments() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            "template LabelPanel(item: int, specialized = \"x\", *rest):\n    pass\n\nenamldef Main(Window):\n    LabelPanel(1, ",
        );
        let help = signature_help_for_position(
            &snapshot,
            Position::new(4, 18),
        )
        .unwrap();

        assert_eq!(
            help.signatures[0].label,
            "LabelPanel(item: int, specialized = \"x\", *rest)"
        );
        assert_eq!(help.active_parameter, Some(1));
        assert_eq!(help.signatures[0].parameters.as_ref().unwrap().len(), 3);
    }
}
